use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::pathkey;
use crate::textcodec;
use crate::{Error, Result};

/// 文件树节点。
///
/// - `name` 是展示名（非 UTF-8 文件名会尝试按 GB18030 解码）；
/// - `key` 是无损路径键，前端原样回传即可操作任意文件名的文件；
/// - `path` 是仅用于展示的相对路径。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub name: String,
    pub key: String,
    pub path: String,
    pub is_dir: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub children: Option<Vec<FileEntry>>,
}

/// 移动操作的结果。
///
/// `open_key` 仅当调用方传入了 `open_key` 且该文件位于被移动的文件/目录内时返回，
/// 表示移动后对应的新路径键，便于前端同步当前打开的编辑器状态。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MoveResult {
    pub entry: FileEntry,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open_key: Option<String>,
}

/// 读取到的文本文件及其原始编码信息，保存时按同一编码写回。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TextFile {
    pub content: String,
    /// encoding_rs 的编码名称，例如 `UTF-8`、`GBK`、`UTF-16LE`
    pub encoding: String,
    pub has_bom: bool,
}

const IGNORED_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    ".idea",
    ".vscode",
    "__pycache__",
];
const MAX_READ_BYTES: u64 = 5 * 1024 * 1024;

/// 受限在工作区根目录内的文件访问器。对外使用无损路径键（见 [`crate::pathkey`]）。
pub struct Workspace {
    root: PathBuf,
}

impl Workspace {
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref().canonicalize()?;
        if !root.is_dir() {
            return Err(Error::Other(format!("不是目录: {}", root.display())));
        }
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn name(&self) -> String {
        pathkey::display_name(self.root.file_name().unwrap_or(self.root.as_os_str()))
    }

    /// 把相对路径解析为绝对路径，拒绝 `..`、绝对路径以及通过符号链接逃逸出根目录的路径。
    pub fn resolve(&self, rel: &Path) -> Result<PathBuf> {
        if rel.is_absolute() {
            return Err(Error::PathEscape(rel.display().to_string()));
        }
        let mut clean = PathBuf::new();
        for comp in rel.components() {
            match comp {
                Component::Normal(part) => clean.push(part),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(Error::PathEscape(rel.display().to_string()));
                }
            }
        }
        let candidate = self.root.join(&clean);

        // 不存在的路径无法直接 canonicalize：向上找到最近的已存在祖先校验真实位置，再拼回尾部。
        let mut probe = candidate.as_path();
        let mut tail: Vec<&std::ffi::OsStr> = Vec::new();
        while !probe.exists() {
            let Some(parent) = probe.parent() else { break };
            if let Some(name) = probe.file_name() {
                tail.push(name);
            }
            probe = parent;
        }
        let real = probe.canonicalize()?;
        if !real.starts_with(&self.root) {
            return Err(Error::PathEscape(rel.display().to_string()));
        }
        let mut out = real;
        for seg in tail.into_iter().rev() {
            out.push(seg);
        }
        Ok(out)
    }

    /// 路径键 -> 沙箱内绝对路径。
    pub fn resolve_key(&self, key: &str) -> Result<PathBuf> {
        self.resolve(&pathkey::decode(key)?)
    }

    /// 绝对路径（必须位于工作区内）-> 路径键。
    pub fn key_of(&self, abs: &Path) -> Result<String> {
        let rel = abs
            .strip_prefix(&self.root)
            .map_err(|_| Error::PathEscape(abs.display().to_string()))?;
        Ok(pathkey::encode(rel))
    }

    /// 绝对路径 -> 展示用相对路径（非 UTF-8 字节以替换符显示）。
    pub fn display_rel(&self, abs: &Path) -> String {
        let rel = abs.strip_prefix(&self.root).unwrap_or(abs);
        rel.components()
            .map(|c| pathkey::display_name(c.as_os_str()))
            .collect::<Vec<_>>()
            .join("/")
    }

    fn entry_of(&self, abs: &Path, is_dir: bool) -> Result<FileEntry> {
        Ok(FileEntry {
            name: abs
                .file_name()
                .map(pathkey::display_name)
                .unwrap_or_default(),
            key: self.key_of(abs)?,
            path: self.display_rel(abs),
            is_dir,
            children: None,
        })
    }

    pub fn list_dir(&self, rel: &Path) -> Result<Vec<FileEntry>> {
        let dir = self.resolve(rel)?;
        if !dir.is_dir() {
            return Err(Error::Other(format!(
                "不是目录: {}",
                self.display_rel(&dir)
            )));
        }
        let mut entries: Vec<FileEntry> = Vec::new();
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let name_os = entry.file_name();
            let name_lossy = name_os.to_string_lossy();
            if name_lossy.starts_with('.') || IGNORED_DIRS.contains(&name_lossy.as_ref()) {
                continue;
            }
            let is_dir = entry.file_type()?.is_dir();
            entries.push(self.entry_of(&entry.path(), is_dir)?);
        }
        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(entries)
    }

    pub fn list_dir_key(&self, key: &str) -> Result<Vec<FileEntry>> {
        self.list_dir(&pathkey::decode(key)?)
    }

    /// 递归文件树，`depth` 为目录展开层数（0 表示只列当前层）。
    pub fn tree(&self, rel: &Path, depth: usize) -> Result<Vec<FileEntry>> {
        let mut entries = self.list_dir(rel)?;
        if depth > 0 {
            for entry in &mut entries {
                if entry.is_dir {
                    let child_rel = pathkey::decode(&entry.key).unwrap_or_default();
                    let children = self.tree(&child_rel, depth - 1).unwrap_or_default();
                    entry.children = Some(children);
                }
            }
        }
        Ok(entries)
    }

    /// 读取文本：自动识别 UTF-8 / UTF-16（BOM）/ GBK 等编码，并返回原编码供保存时写回。
    pub fn read_text(&self, rel: &Path) -> Result<TextFile> {
        let path = self.resolve(rel)?;
        let meta = std::fs::metadata(&path)?;
        if !meta.is_file() {
            return Err(Error::Other(format!(
                "不是文件: {}",
                self.display_rel(&path)
            )));
        }
        if meta.len() > MAX_READ_BYTES {
            return Err(Error::Other(format!(
                "文件过大（{} 字节），暂不支持直接编辑",
                meta.len()
            )));
        }
        let bytes = std::fs::read(&path)?;
        let decoded = textcodec::decode(&bytes)?;
        Ok(TextFile {
            content: decoded.content,
            encoding: decoded.encoding.name().to_string(),
            has_bom: decoded.has_bom,
        })
    }

    pub fn read_text_key(&self, key: &str) -> Result<TextFile> {
        self.read_text(&pathkey::decode(key)?)
    }

    /// 写入文本。先写同目录临时文件再 rename，避免保存过程中崩溃留下半截文件。
    pub fn write_text(
        &self,
        rel: &Path,
        content: &str,
        encoding: Option<&str>,
        has_bom: bool,
    ) -> Result<()> {
        let path = self.resolve(rel)?;
        if path == self.root || path.is_dir() {
            return Err(Error::Other(format!(
                "目标不是文件: {}",
                self.display_rel(&path)
            )));
        }
        let bytes = textcodec::encode(content, encoding.unwrap_or("UTF-8"), has_bom);
        let parent = path
            .parent()
            .ok_or_else(|| Error::Other(format!("非法路径: {}", self.display_rel(&path))))?;
        let mut tmp_name = OsString::from(".");
        tmp_name.push(path.file_name().unwrap_or_default());
        tmp_name.push(".devpad-tmp");
        let tmp = parent.join(tmp_name);
        std::fs::write(&tmp, &bytes)?;
        if let Err(err) = std::fs::rename(&tmp, &path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err.into());
        }
        Ok(())
    }

    pub fn write_text_key(
        &self,
        key: &str,
        content: &str,
        encoding: Option<&str>,
        has_bom: bool,
    ) -> Result<()> {
        self.write_text(&pathkey::decode(key)?, content, encoding, has_bom)
    }

    /// 在 `base_key` 所在目录下新建文件或目录。
    ///
    /// `base_key` 可以指向一个目录（在其中新建）、一个文件（在同级目录新建）或空串（工作区根目录）。
    pub fn create_entry(&self, base_key: &str, name: &str, is_dir: bool) -> Result<FileEntry> {
        let name = validate_name(name)?;
        let base_rel = pathkey::decode(base_key)?;
        let base_abs = self.resolve(&base_rel)?;
        let parent_rel = if base_abs.is_dir() {
            base_rel
        } else {
            base_rel.parent().map(Path::to_path_buf).unwrap_or_default()
        };
        let target = self.resolve(&parent_rel.join(name))?;
        if target.exists() {
            return Err(Error::Other(format!("已存在: {name}")));
        }
        if is_dir {
            std::fs::create_dir_all(&target)?;
        } else {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&target, "")?;
        }
        self.entry_of(&target, is_dir)
    }

    /// 在同一目录内重命名。
    pub fn rename_entry(&self, key: &str, new_name: &str) -> Result<FileEntry> {
        let new_name = validate_name(new_name)?;
        let rel = pathkey::decode(key)?;
        let src = self.resolve(&rel)?;
        if src == self.root {
            return Err(Error::Other("不能重命名工作区根目录".into()));
        }
        if !src.exists() {
            return Err(Error::Other("源文件不存在".into()));
        }
        let parent_rel = rel.parent().map(Path::to_path_buf).unwrap_or_default();
        let dst = self.resolve(&parent_rel.join(new_name))?;
        if dst == src {
            return self.entry_of(&dst, src.is_dir());
        }
        if dst.exists() {
            return Err(Error::Other(format!("目标已存在: {new_name}")));
        }
        std::fs::rename(&src, &dst)?;
        self.entry_of(&dst, dst.is_dir())
    }

    /// 把文件或目录移动到另一个目录下（`target_dir_key` 为空串表示工作区根目录）。
    ///
    /// 拒绝移动根目录、目标不是目录、把目录移动到自身或子目录内、目标位置已有同名项。
    /// 若源已在目标目录中则视为无操作直接返回当前条目。
    pub fn move_entry(
        &self,
        key: &str,
        target_dir_key: &str,
        open_key: Option<&str>,
    ) -> Result<MoveResult> {
        let rel = pathkey::decode(key)?;
        let src = self.resolve(&rel)?;
        if src == self.root {
            return Err(Error::Other("不能移动工作区根目录".into()));
        }
        if !src.exists() {
            return Err(Error::Other("源文件不存在".into()));
        }
        let name = src
            .file_name()
            .ok_or_else(|| Error::Other("非法路径".into()))?
            .to_os_string();
        let target_rel = pathkey::decode(target_dir_key)?;
        let target_dir = self.resolve(&target_rel)?;
        if !target_dir.is_dir() {
            return Err(Error::Other("目标不是文件夹".into()));
        }
        let dst = self.resolve(&target_rel.join(&name))?;

        if dst == src {
            // 已经在目标目录中，无需移动
            let entry = self.entry_of(&dst, dst.is_dir())?;
            return Ok(MoveResult {
                entry,
                open_key: open_key.map(str::to_string),
            });
        }
        // 目录不能移动到自身内部
        if dst.starts_with(&src) {
            return Err(Error::Other("不能把文件夹移动到自身或其子目录中".into()));
        }
        if dst.exists() {
            return Err(Error::Other(format!(
                "目标位置已存在同名项: {}",
                pathkey::display_name(&name)
            )));
        }
        std::fs::rename(&src, &dst)?;

        let entry = self.entry_of(&dst, dst.is_dir())?;
        let open_key = match open_key {
            Some(open) => {
                let open_rel = pathkey::decode(open)?;
                if open_rel == rel || open_rel.starts_with(&rel) {
                    let suffix = open_rel.strip_prefix(&rel).unwrap_or(Path::new(""));
                    let base = target_rel.join(&name);
                    // 注意不要用 Path::join("")，否则会多出结尾分隔符导致路径键不一致
                    let new_rel = if suffix.as_os_str().is_empty() {
                        base
                    } else {
                        base.join(suffix)
                    };
                    Some(pathkey::encode(&new_rel))
                } else {
                    None
                }
            }
            None => None,
        };
        Ok(MoveResult { entry, open_key })
    }

    pub fn delete_entry(&self, key: &str) -> Result<()> {
        let rel = pathkey::decode(key)?;
        let path = self.resolve(&rel)?;
        if path == self.root {
            return Err(Error::Other("不能删除工作区根目录".into()));
        }
        if path.is_dir() {
            std::fs::remove_dir_all(&path)?;
        } else {
            std::fs::remove_file(&path)?;
        }
        Ok(())
    }
}

/// 校验用户输入的单段名称，返回去除首尾空白后的名称。
fn validate_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
        return Err(Error::InvalidName(name.to_string()));
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(rel: &str) -> String {
        pathkey::encode(Path::new(rel))
    }

    fn setup() -> (tempfile::TempDir, Workspace) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("docs")).unwrap();
        std::fs::write(dir.path().join("README.md"), "# hi").unwrap();
        std::fs::write(dir.path().join("docs/a.md"), "a").unwrap();
        std::fs::create_dir_all(dir.path().join(".git")).unwrap();
        std::fs::create_dir_all(dir.path().join("node_modules/x")).unwrap();
        let ws = Workspace::open(dir.path()).unwrap();
        (dir, ws)
    }

    #[test]
    fn rejects_escape_paths() {
        let (_dir, ws) = setup();
        assert!(matches!(
            ws.resolve(Path::new("../etc/passwd")),
            Err(Error::PathEscape(_))
        ));
        assert!(matches!(
            ws.resolve(Path::new("/etc/passwd")),
            Err(Error::PathEscape(_))
        ));
        assert!(matches!(
            ws.read_text(Path::new("../secret")),
            Err(Error::PathEscape(_))
        ));
        // 路径键里塞绝对路径或 .. 同样被沙箱拒绝
        assert!(matches!(
            ws.read_text_key(&pathkey::encode(Path::new("/etc/passwd"))),
            Err(Error::PathEscape(_))
        ));
        assert!(matches!(
            ws.read_text_key(&pathkey::encode(Path::new("../secret"))),
            Err(Error::PathEscape(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_escape() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.txt"), "secret").unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("link")).unwrap();
        let ws = Workspace::open(dir.path()).unwrap();
        assert!(matches!(
            ws.read_text(Path::new("link/secret.txt")),
            Err(Error::PathEscape(_))
        ));
        assert!(matches!(
            ws.write_text(Path::new("link/new.txt"), "x", None, false),
            Err(Error::PathEscape(_))
        ));
    }

    #[test]
    fn list_dir_skips_hidden_and_noise() {
        let (_dir, ws) = setup();
        let names: Vec<String> = ws
            .list_dir_key("")
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, vec!["docs", "README.md"]);
    }

    #[test]
    fn tree_and_file_operations_via_keys() {
        let (_dir, ws) = setup();
        let tree = ws.tree(Path::new(""), 2).unwrap();
        let docs = tree.iter().find(|e| e.name == "docs").unwrap();
        let children = docs.children.as_ref().unwrap();
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].path, "docs/a.md");
        assert_eq!(children[0].key, key("docs/a.md"));

        let created = ws.create_entry(&key("docs"), "new.md", false).unwrap();
        assert_eq!(created.path, "docs/new.md");
        ws.write_text_key(&created.key, "hello", None, false)
            .unwrap();
        assert_eq!(ws.read_text_key(&created.key).unwrap().content, "hello");

        let renamed = ws.rename_entry(&created.key, "renamed.md").unwrap();
        assert_eq!(renamed.path, "docs/renamed.md");
        assert!(!ws.resolve(Path::new("docs/new.md")).unwrap().exists());
        assert!(ws.resolve(Path::new("docs/renamed.md")).unwrap().exists());

        ws.delete_entry(&renamed.key).unwrap();
        assert!(ws.read_text_key(&renamed.key).is_err());

        // 以文件为基准新建时落在同级目录
        let sibling = ws.create_entry(&key("docs/a.md"), "b.md", false).unwrap();
        assert_eq!(sibling.path, "docs/b.md");
        // 根目录新建
        let root_file = ws.create_entry("", "root.md", false).unwrap();
        assert_eq!(root_file.path, "root.md");
        assert!(ws.create_entry("", "root.md", false).is_err());
    }

    #[test]
    fn moves_files_and_dirs_with_key_remapping() {
        let (dir, ws) = setup();
        std::fs::create_dir_all(dir.path().join("archive")).unwrap();

        // 文件移动到子目录，并同步重映射当前打开文件
        let moved = ws
            .move_entry(&key("README.md"), &key("archive"), Some(&key("README.md")))
            .unwrap();
        assert_eq!(moved.entry.path, "archive/README.md");
        assert_eq!(
            moved.open_key.as_deref(),
            Some(key("archive/README.md").as_str())
        );
        assert!(!dir.path().join("README.md").exists());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("archive/README.md")).unwrap(),
            "# hi"
        );

        // 已在目标目录中：无操作，打开文件键保持不变
        let noop = ws
            .move_entry(
                &key("archive/README.md"),
                &key("archive"),
                Some(&key("archive/README.md")),
            )
            .unwrap();
        assert_eq!(noop.entry.path, "archive/README.md");
        assert_eq!(
            noop.open_key.as_deref(),
            Some(key("archive/README.md").as_str())
        );

        // 移动目录到另一目录下，内部打开文件键跟着变
        let moved_dir = ws
            .move_entry(&key("docs"), &key("archive"), Some(&key("docs/a.md")))
            .unwrap();
        assert_eq!(moved_dir.entry.path, "archive/docs");
        assert_eq!(
            moved_dir.open_key.as_deref(),
            Some(key("archive/docs/a.md").as_str())
        );
        assert!(dir.path().join("archive/docs/a.md").exists());

        // 再把目录移回根目录
        let moved_back = ws
            .move_entry(&key("archive/docs"), "", Some(&key("archive/docs/a.md")))
            .unwrap();
        assert_eq!(moved_back.entry.path, "docs");
        assert_eq!(
            moved_back.open_key.as_deref(),
            Some(key("docs/a.md").as_str())
        );
        assert!(dir.path().join("docs/a.md").exists());

        // 打开的文件不在被移动范围内时不返回 openKey
        let other = ws
            .move_entry(
                &key("archive/README.md"),
                "",
                Some(&key("archive/docs/a.md")),
            )
            .unwrap();
        assert_eq!(other.entry.path, "README.md");
        assert_eq!(other.open_key, None);
    }

    #[test]
    fn move_entry_rejects_invalid_targets() {
        let (dir, ws) = setup();
        std::fs::create_dir_all(dir.path().join("docs/sub")).unwrap();
        std::fs::write(dir.path().join("docs/sub/note.md"), "n").unwrap();
        std::fs::write(dir.path().join("archive.md"), "x").unwrap();

        // 不能移动到自身或子目录
        assert!(ws.move_entry(&key("docs"), &key("docs"), None).is_err());
        assert!(ws.move_entry(&key("docs"), &key("docs/sub"), None).is_err());
        // 目标不是目录
        assert!(
            ws.move_entry(&key("docs/a.md"), &key("archive.md"), None)
                .is_err()
        );
        // 目标已存在同名项
        std::fs::write(dir.path().join("docs/README.md"), "conflict").unwrap();
        assert!(
            ws.move_entry(&key("README.md"), &key("docs"), None)
                .is_err()
        );
        // 越界路径
        assert!(
            ws.move_entry(
                &key("README.md"),
                &pathkey::encode(Path::new("../outside")),
                None
            )
            .is_err()
        );
        assert!(
            ws.move_entry(&key("../README.md"), &key("docs"), None)
                .is_err()
        );
    }

    #[test]
    fn rejects_bad_names() {
        let (_dir, ws) = setup();
        for bad in ["", "  ", "..", ".", "a/b", "a\\b"] {
            assert!(
                matches!(ws.create_entry("", bad, false), Err(Error::InvalidName(_))),
                "应拒绝名称 {bad:?}"
            );
        }
        assert!(matches!(
            ws.rename_entry(&key("README.md"), "../x.md"),
            Err(Error::InvalidName(_))
        ));
    }

    #[test]
    fn write_text_leaves_no_temp_file() {
        let (dir, ws) = setup();
        ws.write_text_key(&key("README.md"), "updated", None, false)
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("README.md")).unwrap(),
            "updated"
        );
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains("devpad-tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn reads_gbk_file_and_writes_back_same_encoding() {
        let dir = tempfile::tempdir().unwrap();
        // "中文笔记" 的 GBK 字节
        let gbk = vec![0xD6, 0xD0, 0xCE, 0xC4, 0xB1, 0xCA, 0xBC, 0xC7];
        std::fs::write(dir.path().join("note.md"), &gbk).unwrap();
        let ws = Workspace::open(dir.path()).unwrap();
        let file = ws.read_text_key(&key("note.md")).unwrap();
        assert_eq!(file.content, "中文笔记");
        assert_ne!(file.encoding, "UTF-8");
        ws.write_text_key(
            &key("note.md"),
            &file.content,
            Some(&file.encoding),
            file.has_bom,
        )
        .unwrap();
        assert_eq!(std::fs::read(dir.path().join("note.md")).unwrap(), gbk);
    }

    // macOS 的 APFS 不接受非 UTF-8 文件名（EILSEQ），这类测试只在允许任意字节文件名的平台上运行
    #[cfg(target_os = "linux")]
    #[test]
    fn handles_non_utf8_filenames() {
        use std::os::unix::ffi::OsStringExt;
        let dir = tempfile::tempdir().unwrap();
        // GBK 编码的目录名 "资料" 与文件名 "中文.txt"
        let dir_name = OsString::from_vec(vec![0xD7, 0xCA, 0xC1, 0xCF]);
        let file_name = OsString::from_vec(vec![0xD6, 0xD0, 0xCE, 0xC4, b'.', b't', b'x', b't']);
        std::fs::create_dir(dir.path().join(&dir_name)).unwrap();
        std::fs::write(dir.path().join(&dir_name).join(&file_name), "内容").unwrap();

        let ws = Workspace::open(dir.path()).unwrap();
        let entries = ws.list_dir_key("").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(
            entries[0].name, "资料",
            "非 UTF-8 目录名应按 GB18030 解码展示"
        );

        let files = ws.list_dir_key(&entries[0].key).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "中文.txt");
        assert_eq!(ws.read_text_key(&files[0].key).unwrap().content, "内容");

        // 用键重命名/删除非 UTF-8 文件名也能正常工作
        let renamed = ws.rename_entry(&files[0].key, "新名字.txt").unwrap();
        assert_eq!(renamed.name, "新名字.txt");
        ws.delete_entry(&renamed.key).unwrap();
        assert!(ws.list_dir_key(&entries[0].key).unwrap().is_empty());
    }
}

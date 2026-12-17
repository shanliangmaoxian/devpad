//! 本地文件管理：目录浏览、递归搜索、文件操作、预览与回收站。
//!
//! 与 `workspace` 不同，这里的路径不限于某个工作区，可以访问本机任意目录；
//! 所有路径对前端都通过无损路径键（见 [`crate::pathkey`]）传递，保证中文与非 UTF-8 文件名可用。

use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Serialize};

use crate::pathkey;
use crate::textcodec;
use crate::{Error, Result};

/// 文本预览最多读取的字节数（超出部分截断并提示）。
pub const PREVIEW_TEXT_BYTES: usize = 64 * 1024;
/// 图片预览的大小上限。
pub const PREVIEW_IMAGE_BYTES: u64 = 4 * 1024 * 1024;
/// 递归搜索最多返回的结果数。
const SEARCH_LIMIT: usize = 300;
/// 递归搜索的最大目录深度。
const SEARCH_MAX_DEPTH: usize = 10;
/// 搜索与复制时跳过的常见大目录。
const SKIP_DIRS: &[&str] = &["node_modules", "target", ".git", "__pycache__"];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsEntry {
    pub name: String,
    pub key: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    /// 普通文件的大小；目录为 `None`
    pub size: Option<u64>,
    pub modified_ms: Option<i64>,
    pub created_ms: Option<i64>,
    /// Unix 权限位（如 `rwxr-xr-x`），非 Unix 平台为空串
    pub mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FsCrumb {
    pub name: String,
    pub key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsListing {
    pub key: String,
    pub display: String,
    pub parent_key: Option<String>,
    pub crumbs: Vec<FsCrumb>,
    pub entries: Vec<FsEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsHit {
    pub name: String,
    pub key: String,
    pub is_dir: bool,
    pub size: Option<u64>,
    pub modified_ms: Option<i64>,
    /// 相对于搜索起点的上级目录展示路径（位于根目录时为空串）
    pub rel_dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsLocation {
    pub id: String,
    pub label: String,
    pub key: String,
    pub display: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsPreview {
    /// `text` / `image` / `binary` / `dir`
    pub kind: String,
    pub text: Option<String>,
    pub encoding: Option<String>,
    pub has_bom: bool,
    pub truncated: bool,
    pub size: u64,
    /// 图片的 data URL；图片超过大小上限时为 `None`
    pub data_url: Option<String>,
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// 绝对路径的展示文本：逐段用 GB18030 兜底解码，避免非 UTF-8 文件名变成替换符。
pub fn display_path(path: &Path) -> String {
    let mut prefix = String::new();
    let mut parts: Vec<String> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::RootDir => prefix.push('/'),
            Component::Prefix(p) => {
                prefix.push_str(&p.as_os_str().to_string_lossy());
                if prefix.ends_with(':') {
                    prefix.push('/');
                }
            }
            Component::Normal(n) => parts.push(pathkey::display_name(n)),
            _ => {}
        }
    }
    format!("{prefix}{}", parts.join("/"))
}

fn invalid(msg: impl Into<String>) -> Error {
    Error::Other(msg.into())
}

fn system_time_ms(time: std::io::Result<SystemTime>) -> Option<i64> {
    time.ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
}

#[cfg(unix)]
fn mode_string(meta: &fs::Metadata) -> String {
    use std::os::unix::fs::PermissionsExt;
    let mode = meta.permissions().mode();
    let mut out = String::with_capacity(9);
    for (bit, ch) in [
        (0o400, 'r'),
        (0o200, 'w'),
        (0o100, 'x'),
        (0o040, 'r'),
        (0o020, 'w'),
        (0o010, 'x'),
        (0o004, 'r'),
        (0o002, 'w'),
        (0o001, 'x'),
    ] {
        out.push(if mode & bit != 0 { ch } else { '-' });
    }
    out
}

#[cfg(not(unix))]
fn mode_string(_meta: &fs::Metadata) -> String {
    String::new()
}

/// 读取单个路径的元数据并转换成列表条目。
pub fn entry_from_path(path: &Path) -> Result<FsEntry> {
    let link_meta = fs::symlink_metadata(path)
        .map_err(|e| invalid(format!("读取文件信息失败 {}: {e}", display_path(path))))?;
    let is_symlink = link_meta.file_type().is_symlink();
    // 符号链接尽量跟随目标；断链时退回链接自身的信息
    let meta = if is_symlink {
        fs::metadata(path).unwrap_or(link_meta)
    } else {
        link_meta
    };
    let is_dir = meta.is_dir();
    let name = path
        .file_name()
        .map(pathkey::display_name)
        .unwrap_or_else(|| display_path(path));
    Ok(FsEntry {
        name,
        key: pathkey::encode(path),
        is_dir,
        is_symlink,
        size: if is_dir { None } else { Some(meta.len()) },
        modified_ms: system_time_ms(meta.modified()),
        created_ms: system_time_ms(meta.created()),
        mode: mode_string(&meta),
    })
}

/// 生成面包屑：从根到当前目录的每一级路径键。
fn crumbs(path: &Path) -> Vec<FsCrumb> {
    let mut out = Vec::new();
    let mut acc = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::RootDir => {
                acc.push(comp);
                out.push(FsCrumb {
                    name: "/".to_string(),
                    key: pathkey::encode(&acc),
                });
            }
            Component::Prefix(p) => {
                acc.push(comp);
                out.push(FsCrumb {
                    name: p.as_os_str().to_string_lossy().into_owned(),
                    key: pathkey::encode(&acc),
                });
            }
            Component::Normal(n) => {
                acc.push(n);
                out.push(FsCrumb {
                    name: pathkey::display_name(n),
                    key: pathkey::encode(&acc),
                });
            }
            _ => {}
        }
    }
    out
}

/// 列出目录内容：文件夹优先，其次按名称不区分大小写排序。
pub fn list_dir(dir: &Path, include_hidden: bool) -> Result<FsListing> {
    let dir = dir
        .canonicalize()
        .map_err(|e| invalid(format!("无法打开目录 {}: {e}", display_path(dir))))?;
    if !dir.is_dir() {
        return Err(invalid(format!("不是目录: {}", display_path(&dir))));
    }
    let mut entries = Vec::new();
    for entry in fs::read_dir(&dir).map_err(|e| invalid(format!("读取目录失败: {e}")))? {
        let entry = entry.map_err(|e| invalid(format!("读取目录失败: {e}")))?;
        let name = pathkey::display_name(&entry.file_name());
        if !include_hidden && name.starts_with('.') {
            continue;
        }
        match entry_from_path(&entry.path()) {
            Ok(item) => entries.push(item),
            // 单个条目元数据读取失败（例如权限不足）不影响其他条目
            Err(_) => continue,
        }
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(FsListing {
        parent_key: dir.parent().map(pathkey::encode),
        display: display_path(&dir),
        crumbs: crumbs(&dir),
        key: pathkey::encode(&dir),
        entries,
    })
}

/// 在指定目录下递归按名称搜索（不区分大小写）。
pub fn search_dir(root: &Path, query: &str, include_hidden: bool) -> Result<Vec<FsHit>> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let root = root
        .canonicalize()
        .map_err(|e| invalid(format!("无法打开目录 {}: {e}", display_path(root))))?;
    if !root.is_dir() {
        return Err(invalid(format!("不是目录: {}", display_path(&root))));
    }
    let mut hits: Vec<FsHit> = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.clone(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        if hits.len() >= SEARCH_LIMIT || depth > SEARCH_MAX_DEPTH {
            continue;
        }
        let Ok(read) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.flatten() {
            let path = entry.path();
            let name = pathkey::display_name(&entry.file_name());
            if !include_hidden && name.starts_with('.') {
                continue;
            }
            let Ok(link_meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            let is_symlink = link_meta.file_type().is_symlink();
            let meta = if is_symlink {
                fs::metadata(&path).unwrap_or(link_meta)
            } else {
                link_meta
            };
            let is_dir = meta.is_dir();
            if name.to_lowercase().contains(&query) {
                let rel_dir = path
                    .strip_prefix(&root)
                    .ok()
                    .and_then(|p| p.parent())
                    .map(display_path)
                    .unwrap_or_default();
                hits.push(FsHit {
                    name: name.clone(),
                    key: pathkey::encode(&path),
                    is_dir,
                    size: if is_dir { None } else { Some(meta.len()) },
                    modified_ms: system_time_ms(meta.modified()),
                    rel_dir,
                });
                if hits.len() >= SEARCH_LIMIT {
                    break;
                }
            }
            // 不跟随符号链接目录，避免循环；跳过常见的依赖 / 缓存目录
            if is_dir
                && !is_symlink
                && !SKIP_DIRS.contains(&name.as_str())
                && depth < SEARCH_MAX_DEPTH
            {
                stack.push((path, depth + 1));
            }
        }
    }
    hits.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(hits)
}

fn validate_name(name: &str) -> Result<&str> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(invalid("名称不能为空"));
    }
    if trimmed == "." || trimmed == ".." {
        return Err(invalid("名称不合法"));
    }
    if trimmed.contains(['/', '\\', '\0']) {
        return Err(invalid("名称不能包含路径分隔符"));
    }
    if trimmed.chars().count() > 255 {
        return Err(invalid("名称过长"));
    }
    Ok(trimmed)
}

fn resolve_dir(dir: &Path) -> Result<PathBuf> {
    let dir = dir
        .canonicalize()
        .map_err(|e| invalid(format!("无法打开目录 {}: {e}", display_path(dir))))?;
    if !dir.is_dir() {
        return Err(invalid(format!("不是目录: {}", display_path(&dir))));
    }
    Ok(dir)
}

/// 在目录下新建文件或文件夹。
pub fn create_entry(parent: &Path, name: &str, is_dir: bool) -> Result<FsEntry> {
    let name = validate_name(name)?;
    let parent = resolve_dir(parent)?;
    let target = parent.join(name);
    if fs::symlink_metadata(&target).is_ok() {
        return Err(invalid(format!("已存在同名项目：{name}")));
    }
    let result = if is_dir {
        fs::create_dir(&target).map_err(|e| invalid(format!("新建文件夹失败: {e}")))
    } else {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .map(|_| ())
            .map_err(|e| invalid(format!("新建文件失败: {e}")))
    };
    result?;
    entry_from_path(&target)
}

/// 重命名文件或文件夹（只改名字，不移动位置）。
pub fn rename_entry(path: &Path, new_name: &str) -> Result<FsEntry> {
    let new_name = validate_name(new_name)?;
    fs::symlink_metadata(path)
        .map_err(|e| invalid(format!("文件不存在 {}: {e}", display_path(path))))?;
    let parent = path.parent().ok_or_else(|| invalid("无法重命名根目录"))?;
    if path.file_name() == Some(OsStr::new(new_name)) {
        return entry_from_path(path);
    }
    let target = parent.join(new_name);
    if fs::symlink_metadata(&target).is_ok() {
        return Err(invalid(format!("已存在同名项目：{new_name}")));
    }
    fs::rename(path, &target).map_err(|e| invalid(format!("重命名失败: {e}")))?;
    entry_from_path(&target)
}

fn split_name(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        // 以点开头的隐藏文件（如 .bashrc）视为没有扩展名
        Some(idx) if idx > 0 => (&name[..idx], &name[idx..]),
        _ => (name, ""),
    }
}

/// 在同一目录下为副本生成不冲突的名字：`name 副本.ext`、`name 副本 2.ext`…
fn unique_copy_target(dest_dir: &Path, file_name: &OsStr) -> PathBuf {
    let name = file_name.to_string_lossy();
    let (stem, ext) = split_name(&name);
    let mut index = 1usize;
    loop {
        let candidate = if index == 1 {
            format!("{stem} 副本{ext}")
        } else {
            format!("{stem} 副本 {index}{ext}")
        };
        let path = dest_dir.join(&candidate);
        if fs::symlink_metadata(&path).is_err() {
            return path;
        }
        index += 1;
    }
}

fn remove_any(path: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_dir() && !meta.file_type().is_symlink() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

fn copy_symlink(src: &Path, dst: &Path) -> Result<()> {
    let target = fs::read_link(src)
        .map_err(|e| invalid(format!("读取符号链接失败 {}: {e}", display_path(src))))?;
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&target, dst)
            .map_err(|e| invalid(format!("复制符号链接失败 {}: {e}", display_path(src))))
    }
    #[cfg(windows)]
    {
        let is_dir = fs::metadata(src).map(|m| m.is_dir()).unwrap_or(false);
        let result = if is_dir {
            std::os::windows::fs::symlink_dir(&target, dst)
        } else {
            std::os::windows::fs::symlink_file(&target, dst)
        };
        result.map_err(|e| invalid(format!("复制符号链接失败 {}: {e}", display_path(src))))
    }
}

fn copy_recursive(src: &Path, dst: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(src)
        .map_err(|e| invalid(format!("读取源文件失败 {}: {e}", display_path(src))))?;
    if meta.file_type().is_symlink() {
        return copy_symlink(src, dst);
    }
    if meta.is_dir() {
        fs::create_dir_all(dst)
            .map_err(|e| invalid(format!("创建目录失败 {}: {e}", display_path(dst))))?;
        let read = fs::read_dir(src)
            .map_err(|e| invalid(format!("读取目录失败 {}: {e}", display_path(src))))?;
        for entry in read {
            let entry = entry.map_err(|e| invalid(format!("读取目录失败: {e}")))?;
            copy_recursive(&entry.path(), &dst.join(entry.file_name()))?;
        }
        return Ok(());
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| invalid(format!("创建目录失败 {}: {e}", display_path(parent))))?;
    }
    fs::copy(src, dst)
        .map(|_| ())
        .map_err(|e| invalid(format!("复制失败 {}: {e}", display_path(src))))
}

fn move_path(src: &Path, dst: &Path) -> Result<()> {
    match fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(rename_err) => {
            // 跨设备移动时 rename 会失败，回退为复制后删除源
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| invalid(format!("创建目录失败 {}: {e}", display_path(parent))))?;
            }
            copy_recursive(src, dst)
                .map_err(|_| invalid(format!("移动失败 {}: {rename_err}", display_path(src))))?;
            if let Err(e) = remove_any(src) {
                let _ = remove_any(dst);
                return Err(invalid(format!(
                    "复制到目标位置成功，但删除源失败 {}: {e}",
                    display_path(src)
                )));
            }
            Ok(())
        }
    }
}

/// 复制文件或文件夹到目标目录。
///
/// - 复制到同一目录时自动生成 `xxx 副本` 名称，不会覆盖源文件；
/// - 目标已存在同名项目时：`overwrite` 为 false 返回错误，为 true 先删除再复制。
pub fn copy_into(sources: &[PathBuf], dest_dir: &Path, overwrite: bool) -> Result<Vec<PathBuf>> {
    let dest_dir = resolve_dir(dest_dir)?;
    let mut plan: Vec<(PathBuf, PathBuf)> = Vec::new();
    for src in sources {
        let meta = fs::symlink_metadata(src)
            .map_err(|e| invalid(format!("源文件不存在 {}: {e}", display_path(src))))?;
        let Some(file_name) = src.file_name() else {
            return Err(invalid("无法复制根目录"));
        };
        if meta.is_dir() && !meta.file_type().is_symlink() {
            let src_canon = src.canonicalize().unwrap_or_else(|_| src.clone());
            if dest_dir == src_canon || dest_dir.starts_with(&src_canon) {
                return Err(invalid(format!(
                    "不能把文件夹“{}”复制到它自己内部",
                    pathkey::display_name(file_name)
                )));
            }
        }
        let same_dir = src
            .parent()
            .and_then(|p| p.canonicalize().ok())
            .map(|p| p == dest_dir)
            .unwrap_or(false);
        let mut target = dest_dir.join(file_name);
        if same_dir {
            target = unique_copy_target(&dest_dir, file_name);
        } else if !overwrite && fs::symlink_metadata(&target).is_ok() {
            return Err(invalid(format!(
                "已存在同名项目：{}",
                pathkey::display_name(file_name)
            )));
        }
        plan.push((src.clone(), target));
    }
    let mut created = Vec::with_capacity(plan.len());
    for (src, target) in plan {
        if fs::symlink_metadata(&target).is_ok() {
            remove_any(&target)
                .map_err(|e| invalid(format!("覆盖目标失败 {}: {e}", display_path(&target))))?;
        }
        copy_recursive(&src, &target)?;
        created.push(target);
    }
    Ok(created)
}

/// 移动文件或文件夹到目标目录。
pub fn move_into(sources: &[PathBuf], dest_dir: &Path, overwrite: bool) -> Result<Vec<PathBuf>> {
    let dest_dir = resolve_dir(dest_dir)?;
    let mut plan: Vec<(PathBuf, PathBuf)> = Vec::new();
    for src in sources {
        let meta = fs::symlink_metadata(src)
            .map_err(|e| invalid(format!("源文件不存在 {}: {e}", display_path(src))))?;
        let Some(file_name) = src.file_name() else {
            return Err(invalid("无法移动根目录"));
        };
        let src_dir = src.parent().and_then(|p| p.canonicalize().ok());
        if src_dir.as_deref() == Some(dest_dir.as_path()) {
            // 已经位于目标目录，无需操作
            continue;
        }
        if meta.is_dir() && !meta.file_type().is_symlink() {
            let src_canon = src.canonicalize().unwrap_or_else(|_| src.clone());
            if dest_dir == src_canon || dest_dir.starts_with(&src_canon) {
                return Err(invalid(format!(
                    "不能把文件夹“{}”移动到它自己内部",
                    pathkey::display_name(file_name)
                )));
            }
        }
        let target = dest_dir.join(file_name);
        if fs::symlink_metadata(&target).is_ok() && !overwrite {
            return Err(invalid(format!(
                "已存在同名项目：{}",
                pathkey::display_name(file_name)
            )));
        }
        plan.push((src.clone(), target));
    }
    let mut moved = Vec::with_capacity(plan.len());
    for (src, target) in plan {
        if fs::symlink_metadata(&target).is_ok() {
            remove_any(&target)
                .map_err(|e| invalid(format!("覆盖目标失败 {}: {e}", display_path(&target))))?;
        }
        move_path(&src, &target)?;
        moved.push(target);
    }
    Ok(moved)
}

/// 把文件或文件夹移到系统废纸篓（macOS 废纸篓 / Windows 回收站 / Linux Trash）。
pub fn trash_paths(paths: &[PathBuf]) -> Result<()> {
    for path in paths {
        if path.parent().is_none() || path.file_name().is_none() {
            return Err(invalid("无法把根目录移到废纸篓"));
        }
        trash::delete(path)
            .map_err(|e| invalid(format!("移到废纸篓失败 {}: {e}", display_path(path))))?;
    }
    Ok(())
}

/// 永久删除文件或文件夹（不经过废纸篓，调用方需二次确认）。
pub fn remove_permanently(paths: &[PathBuf]) -> Result<()> {
    for path in paths {
        if path.parent().is_none() || path.file_name().is_none() {
            return Err(invalid("拒绝删除根目录"));
        }
        remove_any(path).map_err(|e| invalid(format!("删除失败 {}: {e}", display_path(path))))?;
    }
    Ok(())
}

fn is_image(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "avif"
    )
}

fn image_mime(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        _ => "application/octet-stream",
    }
}

/// 截断读取时如果恰好切在多字节 UTF-8 字符中间，回退到最后一个完整字符边界。
fn trim_incomplete_utf8(bytes: &mut Vec<u8>) {
    if let Err(err) = std::str::from_utf8(bytes) {
        if err.error_len().is_none() {
            bytes.truncate(err.valid_up_to());
        }
    }
}

/// 读取文件预览：文本（带编码探测与截断）、图片（data URL）或标记为二进制。
pub fn preview(path: &Path) -> Result<FsPreview> {
    let meta = fs::metadata(path)
        .map_err(|e| invalid(format!("读取文件信息失败 {}: {e}", display_path(path))))?;
    if meta.is_dir() {
        return Ok(FsPreview {
            kind: "dir".to_string(),
            text: None,
            encoding: None,
            has_bom: false,
            truncated: false,
            size: 0,
            data_url: None,
        });
    }
    let size = meta.len();
    if is_image(path) {
        let data_url = if size <= PREVIEW_IMAGE_BYTES {
            let bytes = fs::read(path)
                .map_err(|e| invalid(format!("读取图片失败 {}: {e}", display_path(path))))?;
            Some(format!(
                "data:{};base64,{}",
                image_mime(path),
                B64.encode(bytes)
            ))
        } else {
            None
        };
        return Ok(FsPreview {
            kind: "image".to_string(),
            text: None,
            encoding: None,
            has_bom: false,
            truncated: false,
            size,
            data_url,
        });
    }

    let truncated = size > PREVIEW_TEXT_BYTES as u64;
    let bytes = if truncated {
        let file = fs::File::open(path)
            .map_err(|e| invalid(format!("读取文件失败 {}: {e}", display_path(path))))?;
        let mut buf = Vec::with_capacity(PREVIEW_TEXT_BYTES);
        file.take(PREVIEW_TEXT_BYTES as u64)
            .read_to_end(&mut buf)
            .map_err(|e| invalid(format!("读取文件失败: {e}")))?;
        trim_incomplete_utf8(&mut buf);
        buf
    } else {
        fs::read(path).map_err(|e| invalid(format!("读取文件失败 {}: {e}", display_path(path))))?
    };

    // UTF-16（带 BOM）文本里天然含 NUL，先排除；其余含 NUL 的内容按二进制处理
    let utf16_bom = bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]);
    if !utf16_bom && bytes.contains(&0) {
        return Ok(FsPreview {
            kind: "binary".to_string(),
            text: None,
            encoding: None,
            has_bom: false,
            truncated: false,
            size,
            data_url: None,
        });
    }

    match textcodec::decode(&bytes) {
        Ok(decoded) => Ok(FsPreview {
            kind: "text".to_string(),
            text: Some(decoded.content),
            encoding: Some(decoded.encoding.name().to_string()),
            has_bom: decoded.has_bom,
            truncated,
            size,
            data_url: None,
        }),
        Err(_) => Ok(FsPreview {
            kind: "binary".to_string(),
            text: None,
            encoding: None,
            has_bom: false,
            truncated: false,
            size,
            data_url: None,
        }),
    }
}

/// 左侧快捷位置：主目录、桌面、下载、文档，以及当前工作区（已打开时）。
pub fn locations(workspace: Option<&Path>) -> Vec<FsLocation> {
    let home = home_dir();
    let mut out = Vec::new();
    let mut push = |id: &str, label: &str, dir: PathBuf| {
        if dir.is_dir() {
            out.push(FsLocation {
                id: id.to_string(),
                label: label.to_string(),
                key: pathkey::encode(&dir),
                display: display_path(&dir),
            });
        }
    };
    push("home", "主目录", home.clone());
    push("desktop", "桌面", home.join("Desktop"));
    push("downloads", "下载", home.join("Downloads"));
    push("documents", "文档", home.join("Documents"));
    if let Some(ws) = workspace {
        push("workspace", "当前工作区", ws.to_path_buf());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn lists_entries_with_metadata_hidden_and_crumbs() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir(root.join("folder")).unwrap();
        write(&root.join("note.md"), b"hello");
        write(&root.join(".hidden"), b"x");

        let listing = list_dir(root, false).unwrap();
        let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["folder", "note.md"]);
        assert!(listing.entries[0].is_dir);
        assert_eq!(listing.entries[0].size, None);
        assert_eq!(listing.entries[1].size, Some(5));
        assert!(listing.entries[1].modified_ms.is_some());
        #[cfg(unix)]
        assert!(!listing.entries[1].mode.is_empty());
        assert!(listing.parent_key.is_some());
        assert_eq!(listing.crumbs.last().unwrap().key, listing.key);
        assert_eq!(
            listing.crumbs.last().unwrap().name,
            root.file_name().unwrap().to_string_lossy()
        );

        let with_hidden = list_dir(root, true).unwrap();
        assert_eq!(with_hidden.entries.len(), 3);
        assert!(with_hidden.entries.iter().any(|e| e.name == ".hidden"));
    }

    #[test]
    fn creates_renames_and_rejects_bad_names() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();

        let dir = create_entry(root, "新文件夹", true).unwrap();
        assert!(dir.is_dir);
        assert!(create_entry(root, "新文件夹", true).is_err());

        let file = create_entry(root, "a.txt", false).unwrap();
        assert_eq!(file.size, Some(0));
        assert!(create_entry(root, "a.txt", false).is_err());

        for bad in ["", "   ", ".", "..", "a/b", "a\\b", "x\0y"] {
            assert!(create_entry(root, bad, false).is_err(), "应拒绝 {bad:?}");
        }

        let renamed = rename_entry(&root.join("a.txt"), "b.txt").unwrap();
        assert_eq!(renamed.name, "b.txt");
        assert!(!root.join("a.txt").exists());
        assert!(root.join("b.txt").exists());
        assert!(rename_entry(&root.join("b.txt"), "新文件夹").is_err());
        // 改成同名视为无操作
        assert!(rename_entry(&root.join("b.txt"), "b.txt").is_ok());
    }

    #[test]
    fn copies_files_and_directories_with_conflict_rules() {
        let tmp = tempfile::tempdir().unwrap();
        let root = &tmp.path().canonicalize().unwrap();
        let src_dir = root.join("src");
        write(&src_dir.join("a.txt"), b"alpha");
        write(&src_dir.join("sub/b.txt"), b"beta");
        let dest = root.join("dest");
        fs::create_dir(&dest).unwrap();

        let created = copy_into(std::slice::from_ref(&src_dir), &dest, false).unwrap();
        assert_eq!(created, vec![dest.join("src")]);
        assert_eq!(fs::read(dest.join("src/a.txt")).unwrap(), b"alpha");
        assert_eq!(fs::read(dest.join("src/sub/b.txt")).unwrap(), b"beta");

        // 目标已存在：不覆盖时报错，覆盖时替换
        fs::write(src_dir.join("a.txt"), b"alpha2").unwrap();
        assert!(copy_into(std::slice::from_ref(&src_dir), &dest, false).is_err());
        copy_into(std::slice::from_ref(&src_dir), &dest, true).unwrap();
        assert_eq!(fs::read(dest.join("src/a.txt")).unwrap(), b"alpha2");

        // 复制到同一目录生成“副本”
        let copy_in_place = copy_into(&[dest.join("src/a.txt")], &dest.join("src"), false).unwrap();
        assert_eq!(copy_in_place[0].file_name().unwrap(), "a 副本.txt");
        assert!(dest.join("src/a 副本.txt").exists());

        // 不能把目录复制进它自己内部
        assert!(copy_into(&[dest.join("src")], &dest.join("src/sub"), false).is_err());
    }

    #[test]
    fn moves_files_and_rejects_moving_into_self() {
        let tmp = tempfile::tempdir().unwrap();
        let root = &tmp.path().canonicalize().unwrap();
        write(&root.join("one.txt"), b"1");
        write(&root.join("two.txt"), b"2");
        let dest = root.join("dest");
        fs::create_dir(&dest).unwrap();

        let moved = move_into(&[root.join("one.txt")], &dest, false).unwrap();
        assert_eq!(moved, vec![dest.join("one.txt")]);
        assert!(!root.join("one.txt").exists());
        assert_eq!(fs::read(dest.join("one.txt")).unwrap(), b"1");

        // 目标已存在同名文件
        write(&root.join("one.txt"), b"new");
        assert!(move_into(&[root.join("one.txt")], &dest, false).is_err());
        move_into(&[root.join("one.txt")], &dest, true).unwrap();
        assert_eq!(fs::read(dest.join("one.txt")).unwrap(), b"new");

        // 不能移动到自身内部
        let sub = dest.join("sub");
        fs::create_dir(&sub).unwrap();
        assert!(move_into(std::slice::from_ref(&dest), &sub, false).is_err());

        // 已位于目标目录时跳过
        let same = move_into(&[root.join("two.txt")], root, false).unwrap();
        assert!(same.is_empty());
        assert!(root.join("two.txt").exists());
    }

    #[test]
    fn searches_recursively_and_respects_hidden() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(&root.join("notes.md"), b"");
        write(&root.join("a/b/readme.txt"), b"");
        write(&root.join("a/deep/notes-2.md"), b"");
        write(&root.join(".hidden/secret-notes.md"), b"");
        write(&root.join("node_modules/pkg/notes.md"), b"");

        let hits = search_dir(root, "notes", false).unwrap();
        let names: Vec<&str> = hits.iter().map(|h| h.name.as_str()).collect();
        assert!(names.contains(&"notes.md"));
        assert!(names.contains(&"notes-2.md"));
        assert!(!names.contains(&"secret-notes.md"));
        // node_modules 被跳过
        assert_eq!(names.iter().filter(|n| **n == "notes.md").count(), 1);
        let nested = hits.iter().find(|h| h.name == "notes-2.md").unwrap();
        assert_eq!(nested.rel_dir, "a/deep");

        let upper = search_dir(root, "READ", false).unwrap();
        assert_eq!(upper.len(), 1);
        assert_eq!(upper[0].name, "readme.txt");
        assert_eq!(upper[0].rel_dir, "a/b");

        let hidden = search_dir(root, "secret", true).unwrap();
        assert_eq!(hidden.len(), 1);
        assert_eq!(hidden[0].name, "secret-notes.md");

        assert!(search_dir(root, "   ", false).unwrap().is_empty());
    }

    #[test]
    fn previews_text_image_binary_and_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();

        let text = root.join("note.md");
        fs::write(&text, "你好，世界").unwrap();
        let p = preview(&text).unwrap();
        assert_eq!(p.kind, "text");
        assert_eq!(p.text.as_deref(), Some("你好，世界"));
        assert_eq!(p.encoding.as_deref(), Some("UTF-8"));
        assert!(!p.truncated);

        // GBK 编码文本
        let gbk = root.join("gbk.txt");
        fs::write(&gbk, textcodec::encode("中文内容", "GBK", false)).unwrap();
        let p = preview(&gbk).unwrap();
        assert_eq!(p.kind, "text");
        assert_eq!(p.text.as_deref(), Some("中文内容"));

        // 大文本截断且不切坏 UTF-8 字符
        let big = root.join("big.txt");
        fs::write(&big, "中".repeat(30_000)).unwrap();
        let p = preview(&big).unwrap();
        assert!(p.truncated);
        let content = p.text.unwrap();
        assert!(content.chars().count() > 10_000);
        assert!(!content.contains('\u{FFFD}'));

        // 图片返回 data URL
        let img = root.join("pic.png");
        fs::write(&img, [0x89, b'P', b'N', b'G', 0, 0, 0, 0]).unwrap();
        let p = preview(&img).unwrap();
        assert_eq!(p.kind, "image");
        assert!(p.data_url.unwrap().starts_with("data:image/png;base64,"));

        // 含 NUL 的二进制
        let bin = root.join("data.bin");
        fs::write(&bin, [0u8, 1, 2, 3, 0, 4]).unwrap();
        let p = preview(&bin).unwrap();
        assert_eq!(p.kind, "binary");
        assert!(p.text.is_none());

        let dir = root.join("sub");
        fs::create_dir(&dir).unwrap();
        assert_eq!(preview(&dir).unwrap().kind, "dir");
    }

    #[test]
    fn removes_permanently_and_refuses_root() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(&root.join("f.txt"), b"x");
        write(&root.join("dir/inner.txt"), b"y");

        remove_permanently(&[root.join("f.txt"), root.join("dir")]).unwrap();
        assert!(!root.join("f.txt").exists());
        assert!(!root.join("dir").exists());

        assert!(remove_permanently(&[PathBuf::from("/")]).is_err());
        assert!(trash_paths(&[PathBuf::from("/")]).is_err());
        assert!(trash_paths(&[]).is_ok());
    }
}

use std::path::Path;
use std::time::SystemTime;

use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};

use crate::Result;
use crate::markdown;
use crate::pathkey;
use crate::textcodec;

const MAX_FILE_BYTES: u64 = 1024 * 1024;
const MAX_NOTES: usize = 5000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NoteDoc {
    /// 无损路径键，用于打开文件
    pub key: String,
    /// 展示用相对路径
    pub path: String,
    pub title: String,
    pub tags: Vec<String>,
    pub body: String,
    pub modified_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub key: String,
    pub path: String,
    pub title: String,
    pub tags: Vec<String>,
    pub score: i32,
    pub snippet: String,
}

/// 工作区内 Markdown 笔记的内存索引。笔记规模在几千篇以内时全量重建只需百毫秒级。
#[derive(Debug, Default)]
pub struct NoteIndex {
    docs: Vec<NoteDoc>,
}

impl NoteIndex {
    /// 扫描工作区内的 `.md` / `.markdown` 文件并建立索引，遵循 `.gitignore`，跳过隐藏目录和常见构建目录。
    pub fn build(root: &Path) -> Result<Self> {
        let mut docs = Vec::new();
        let walker = WalkBuilder::new(root)
            .hidden(true)
            .git_ignore(true)
            .git_global(true)
            .git_exclude(true)
            .filter_entry(|e| {
                !matches!(
                    e.file_name().to_str(),
                    Some("node_modules" | "target" | "dist" | ".git")
                )
            })
            .build();

        for entry in walker.flatten() {
            if docs.len() >= MAX_NOTES {
                break;
            }
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                continue;
            }
            let path = entry.path();
            if !is_markdown(path) {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if meta.len() > MAX_FILE_BYTES {
                continue;
            }
            let Ok(bytes) = std::fs::read(path) else {
                continue;
            };
            // 与编辑器一致：GBK 等非 UTF-8 笔记也能被索引
            let Ok(decoded) = textcodec::decode(&bytes) else {
                continue;
            };
            let source = decoded.content;
            let rel_path = path.strip_prefix(root).unwrap_or(path);
            let key = pathkey::encode(rel_path);
            let rel = rel_path
                .components()
                .map(|c| pathkey::display_name(c.as_os_str()))
                .collect::<Vec<_>>()
                .join("/");
            let title = markdown::extract_title(&source).unwrap_or_else(|| {
                path.file_stem()
                    .map(pathkey::display_name)
                    .unwrap_or_default()
            });
            let modified_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            docs.push(NoteDoc {
                key,
                path: rel,
                title,
                tags: extract_tags(&source),
                body: markdown::plain_text(&source),
                modified_ms,
            });
        }
        docs.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Self { docs })
    }

    pub fn len(&self) -> usize {
        self.docs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.docs.is_empty()
    }

    pub fn docs(&self) -> &[NoteDoc] {
        &self.docs
    }

    /// 子串搜索：多个关键词按 AND 组合，标题/标签命中权重高于正文。对中文无需分词即可工作。
    pub fn search(&self, query: &str, limit: usize) -> Vec<SearchHit> {
        let q = query.trim().to_lowercase();
        if q.is_empty() || limit == 0 {
            return Vec::new();
        }
        let terms: Vec<&str> = q.split_whitespace().collect();
        let mut hits = Vec::new();

        for doc in &self.docs {
            let title_l = doc.title.to_lowercase();
            let body_l = doc.body.to_lowercase();
            let tags_l: Vec<String> = doc.tags.iter().map(|t| t.to_lowercase()).collect();

            let mut score = 0;
            let mut all_match = true;
            for term in &terms {
                let in_title = title_l.contains(term);
                let in_tags = tags_l.iter().any(|t| t.contains(term));
                let body_count = body_l.matches(term).count();
                if !in_title && !in_tags && body_count == 0 {
                    all_match = false;
                    break;
                }
                if in_title {
                    score += 12;
                }
                if in_tags {
                    score += 8;
                }
                score += (body_count.min(10) as i32) * 2;
            }
            if !all_match {
                continue;
            }
            if title_l == q {
                score += 20;
            }
            hits.push(SearchHit {
                key: doc.key.clone(),
                path: doc.path.clone(),
                title: doc.title.clone(),
                tags: doc.tags.clone(),
                score,
                snippet: make_snippet(&doc.body, &body_l, &terms),
            });
        }

        hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(&b.title)));
        hits.truncate(limit);
        hits
    }
}

fn is_markdown(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("md" | "markdown")
    )
}

/// 生成以首个命中词为中心的摘要片段，保证按字符边界截断。
fn make_snippet(body: &str, body_lower: &str, terms: &[&str]) -> String {
    let Some(pos) = terms.iter().filter_map(|t| body_lower.find(t)).min() else {
        return body.chars().take(80).collect();
    };
    let char_idx = body_lower[..pos].chars().count();
    let chars: Vec<char> = body.chars().collect();
    let start = char_idx.saturating_sub(30);
    let end = (char_idx + 70).min(chars.len());
    let mut snippet = String::new();
    if start > 0 {
        snippet.push('…');
    }
    snippet.extend(&chars[start..end]);
    if end < chars.len() {
        snippet.push('…');
    }
    snippet
}

/// 判断一行是否是 ATX 标题（1~6 个 `#` 后跟空白或行尾），标题行里的 `#` 不算标签。
fn is_atx_heading(trimmed: &str) -> bool {
    let hashes = trimmed.chars().take_while(|c| *c == '#').count();
    (1..=6).contains(&hashes)
        && trimmed[hashes..]
            .chars()
            .next()
            .is_none_or(|c| c == ' ' || c == '\t')
}

/// 提取标签：支持 YAML frontmatter 的 `tags`（行内列表或多行列表）以及正文里的 `#tag`（忽略代码块与标题行）。
pub fn extract_tags(source: &str) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    let mut push = |tag: &str| {
        let t = tag
            .trim()
            .trim_matches(['"', '\''])
            .trim_start_matches('#')
            .to_lowercase();
        if !t.is_empty() && t.chars().count() <= 32 && !tags.contains(&t) {
            tags.push(t);
        }
    };

    let (body, frontmatter) = markdown::split_frontmatter(source);
    if let Some(fm) = frontmatter {
        let mut in_tags = false;
        for line in fm.lines().skip(1) {
            let trimmed = line.trim();
            if in_tags {
                if let Some(item) = trimmed.strip_prefix("- ") {
                    push(item);
                    continue;
                }
                in_tags = false;
            }
            if let Some(rest) = trimmed.strip_prefix("tags:") {
                let rest = rest.trim();
                if rest.is_empty() {
                    in_tags = true;
                } else {
                    for item in rest.trim_matches(['[', ']']).split(',') {
                        push(item);
                    }
                }
            }
        }
    }

    let mut in_fence = false;
    for line in body.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || is_atx_heading(trimmed) {
            continue;
        }
        let chars: Vec<char> = line.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            if chars[i] == '#' {
                let prev_ok =
                    i == 0 || chars[i - 1].is_whitespace() || "（(，,。".contains(chars[i - 1]);
                let next_ok = chars
                    .get(i + 1)
                    .is_some_and(|c| c.is_alphabetic() || *c == '_');
                if prev_ok && next_ok {
                    let mut j = i + 1;
                    while j < chars.len()
                        && (chars[j].is_alphanumeric() || matches!(chars[j], '_' | '-' | '/'))
                    {
                        j += 1;
                    }
                    let tag: String = chars[i + 1..j].iter().collect();
                    push(&tag);
                    i = j;
                    continue;
                }
            }
            i += 1;
        }
    }
    tags
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_frontmatter_and_inline_tags() {
        let src = "---\ntitle: x\ntags: [Rust, \"Tauri\"]\n---\n\n# Heading #notatag\n\nLearn #async stuff and #中文 标签. C# is not a tag. See http://a.b#frag\n\n```sh\n# comment\necho #nottag\n```\n";
        let tags = extract_tags(src);
        assert_eq!(tags, vec!["rust", "tauri", "async", "中文"]);
    }

    #[test]
    fn extracts_multiline_frontmatter_tags() {
        let src = "---\ntags:\n  - one\n  - two\nother: x\n---\nbody #three\n";
        assert_eq!(extract_tags(src), vec!["one", "two", "three"]);
    }

    #[test]
    fn index_builds_and_searches() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("a.md"),
            "# Rust 异步编程\n\n介绍 tokio 运行时。\n\n#rust\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("sub")).unwrap();
        std::fs::write(
            dir.path().join("sub/b.md"),
            "# 笔记\n\n今天学了 Tauri 命令。\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("c.txt"), "rust rust rust").unwrap();
        std::fs::create_dir_all(dir.path().join("node_modules")).unwrap();
        std::fs::write(dir.path().join("node_modules/d.md"), "# rust").unwrap();

        let index = NoteIndex::build(dir.path()).unwrap();
        assert_eq!(index.len(), 2);
        assert!(
            index
                .docs()
                .iter()
                .any(|d| d.path == "a.md" && d.tags == vec!["rust"])
        );

        let hits = index.search("rust", 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, "a.md");
        assert_eq!(pathkey::decode(&hits[0].key).unwrap(), Path::new("a.md"));
        assert!(hits[0].score > 0);
        assert!(hits[0].snippet.contains("Rust"));

        let hits = index.search("tauri 命令", 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, "sub/b.md");

        assert!(index.search("不存在的词", 10).is_empty());
        assert!(index.search("   ", 10).is_empty());
    }

    #[test]
    fn snippet_handles_cjk_boundaries() {
        let body = "开头".repeat(50) + "关键词" + &"结尾".repeat(50);
        let lower = body.to_lowercase();
        let snippet = make_snippet(&body, &lower, &["关键词"]);
        assert!(snippet.contains("关键词"));
        assert!(snippet.starts_with('…'));
        assert!(snippet.ends_with('…'));
    }
}

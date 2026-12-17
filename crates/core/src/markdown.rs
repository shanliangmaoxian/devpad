use comrak::nodes::{AstNode, NodeValue};
use comrak::{Anchorizer, Arena, Options, format_html, parse_document};
use serde::{Deserialize, Serialize};

/// 预览页的目录项，`id` 与渲染结果中标题的 `id` 一致。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TocItem {
    pub level: u8,
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Rendered {
    pub html: String,
    pub toc: Vec<TocItem>,
}

/// GFM 风格选项。`unsafe` 关闭：文档里的原始 HTML 会被省略为注释，避免本地笔记执行脚本。
pub fn options() -> Options<'static> {
    let mut options = Options::default();
    options.extension.strikethrough = true;
    options.extension.table = true;
    options.extension.autolink = true;
    options.extension.tasklist = true;
    options.extension.footnotes = true;
    options.extension.description_lists = true;
    options.extension.alerts = true;
    // 空前缀：标题 id 就是 Anchorizer 生成的 slug，TOC 用同一算法可得到相同结果。
    options.extension.header_id_prefix = Some(String::new());
    options.render.r#unsafe = false;
    options.render.github_pre_lang = true;
    options
}

/// 渲染 Markdown 为 HTML 并提取目录。
pub fn render(source: &str) -> Rendered {
    let (body, _) = split_frontmatter(source);
    let arena = Arena::new();
    let options = options();
    let root = parse_document(&arena, body, &options);

    let mut toc = Vec::new();
    let mut anchorizer = Anchorizer::new();
    for node in root.descendants() {
        let level = match &node.data.borrow().value {
            NodeValue::Heading(h) => Some(h.level),
            _ => None,
        };
        if let Some(level) = level {
            let text = inline_text(node);
            if !text.is_empty() {
                let id = anchorizer.anchorize(&text);
                toc.push(TocItem { level, id, text });
            }
        }
    }

    let mut html = String::new();
    // 写入 String 不会失败
    format_html(root, &options, &mut html).expect("format_html to String");
    Rendered { html, toc }
}

/// 提取 Markdown 的纯文本（用于笔记索引和摘要）。
pub fn plain_text(source: &str) -> String {
    let (body, _) = split_frontmatter(source);
    let arena = Arena::new();
    let options = options();
    let root = parse_document(&arena, body, &options);
    let mut out = String::new();
    collect_text(root, &mut out);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn collect_text<'a>(node: &'a AstNode<'a>, out: &mut String) {
    for child in node.children() {
        match &child.data.borrow().value {
            NodeValue::Text(t) => out.push_str(t),
            NodeValue::Code(c) => {
                out.push(' ');
                out.push_str(&c.literal);
                out.push(' ');
            }
            NodeValue::CodeBlock(cb) => {
                out.push(' ');
                out.push_str(&cb.literal);
                out.push(' ');
            }
            NodeValue::SoftBreak | NodeValue::LineBreak => out.push(' '),
            NodeValue::HtmlBlock(_) | NodeValue::HtmlInline(_) => {}
            NodeValue::Paragraph
            | NodeValue::Heading(_)
            | NodeValue::Item(_)
            | NodeValue::TableCell => {
                collect_text(child, out);
                out.push(' ');
            }
            _ => collect_text(child, out),
        }
    }
}

/// 文档标题：优先第一个一级标题，其次第一行非空文本，都没有则返回 `None`。
pub fn extract_title(source: &str) -> Option<String> {
    let (body, _) = split_frontmatter(source);
    let arena = Arena::new();
    let options = options();
    let root = parse_document(&arena, body, &options);
    for node in root.descendants() {
        let is_h1 = matches!(&node.data.borrow().value, NodeValue::Heading(h) if h.level == 1);
        if is_h1 {
            let text = inline_text(node);
            if !text.is_empty() {
                return Some(text);
            }
        }
    }
    body.lines()
        .map(|l| l.trim().trim_start_matches('#').trim())
        .find(|l| !l.is_empty())
        .map(|l| l.chars().take(60).collect())
}

fn inline_text<'a>(node: &'a AstNode<'a>) -> String {
    let mut out = String::new();
    for child in node.descendants().skip(1) {
        match &child.data.borrow().value {
            NodeValue::Text(t) => out.push_str(t),
            NodeValue::Code(c) => out.push_str(&c.literal),
            NodeValue::SoftBreak | NodeValue::LineBreak => out.push(' '),
            _ => {}
        }
    }
    out.trim().to_string()
}

/// 拆出 YAML frontmatter（文档开头 `---` 到闭合 `---`/`...`），返回 (正文, 可选 frontmatter 块)。
pub fn split_frontmatter(source: &str) -> (&str, Option<&str>) {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let Some(rest) = source.strip_prefix("---") else {
        return (source, None);
    };
    let Some(rest) = rest
        .strip_prefix("\r\n")
        .or_else(|| rest.strip_prefix('\n'))
    else {
        return (source, None);
    };
    let mut offset = source.len() - rest.len();
    for line in rest.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed == "---" || trimmed == "..." {
            let body_start = offset + line.len();
            return (&source[body_start..], Some(&source[..body_start]));
        }
        offset += line.len();
    }
    (source, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_gfm_and_builds_toc() {
        let md = "# 标题\n\n## Hello World\n\n- [x] done\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n~~del~~\n";
        let r = render(md);
        assert!(r.html.contains("<h1 id=\"标题\">"));
        assert!(r.html.contains("type=\"checkbox\""));
        assert!(r.html.contains("<table>"));
        assert!(r.html.contains("<del>del</del>"));
        let toc: Vec<_> = r
            .toc
            .iter()
            .map(|t| (t.level, t.id.as_str(), t.text.as_str()))
            .collect();
        assert_eq!(
            toc,
            vec![(1, "标题", "标题"), (2, "hello-world", "Hello World")]
        );
    }

    #[test]
    fn duplicate_headings_get_unique_ids() {
        let r = render("# Same\n\n# Same\n");
        assert_eq!(r.toc[0].id, "same");
        assert_eq!(r.toc[1].id, "same-1");
        assert!(r.html.contains("id=\"same-1\""));
    }

    #[test]
    fn omits_raw_html() {
        let r = render("<script>alert(1)</script>\n\nhi <b>x</b>\n");
        assert!(!r.html.contains("<script>"));
        assert!(!r.html.contains("<b>"));
        assert!(r.html.contains("raw HTML omitted"));
    }

    #[test]
    fn strips_frontmatter_from_output() {
        let md = "---\ntitle: x\ntags: [a, b]\n---\n\n# Body\n";
        let (body, fm) = split_frontmatter(md);
        assert!(fm.unwrap().contains("title: x"));
        assert_eq!(body.trim(), "# Body");
        let r = render(md);
        assert!(!r.html.contains("title: x"));
        assert!(r.html.contains("Body"));
    }

    #[test]
    fn plain_text_removes_markup() {
        let text =
            plain_text("# Title\n\nSome **bold** and `code`.\n\n```rust\nfn main() {}\n```\n");
        assert!(text.contains("Title"));
        assert!(text.contains("Some bold and code"));
        assert!(text.contains("fn main()"));
        assert!(!text.contains("**"));
        assert!(!text.contains('#'));
    }

    #[test]
    fn extracts_title() {
        assert_eq!(
            extract_title("---\ntitle: fm\n---\n# Real Title\n\nbody").as_deref(),
            Some("Real Title")
        );
        assert_eq!(
            extract_title("plain first line\nmore").as_deref(),
            Some("plain first line")
        );
        assert_eq!(extract_title("   \n\n"), None);
    }
}

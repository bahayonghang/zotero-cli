//! Shared, offline projections of Zotero note HTML.
use ego_tree::iter::Edge;
use scraper::{Html, Node};
use url::Url;

use crate::{NoteLink, NoteLinkKind};

#[derive(Default)]
pub struct NoteBody {
    pub content: String,
    pub markdown: String,
    pub links: Vec<NoteLink>,
}

impl NoteBody {
    pub fn from_html(html: &str) -> Self {
        let document = Html::parse_fragment(html);
        let mut body = Self::default();
        let mut anchor = None;
        let mut heading_start = 0;
        let mut section = None;
        // Track byte offsets in the decoded text, including nested inline elements.
        let mut rendered = 0;
        for edge in document.tree.root().traverse() {
            let (node, opening) = match edge {
                Edge::Open(node) => (node, true),
                Edge::Close(node) => (node, false),
            };
            let el = match node.value() {
                Node::Text(text) if opening => {
                    body.content.push_str(&text.replace('\u{a0}', " "));
                    continue;
                }
                Node::Element(el) => el,
                _ => continue,
            };
            match (el.name(), opening) {
                ("br", true) | ("li", false) => body.content.push('\n'),
                ("p", false) => body.content.push_str("\n\n"),
                ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", true) => {
                    heading_start = body.content.len();
                }
                ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", false) => {
                    section = label_kind(&body.content[heading_start..]);
                }
                ("a", true) => anchor = Some(body.content.len()),
                ("a", false) => {
                    let Some(start) = anchor.take() else { continue };
                    let Some(href) = el.attr("href") else {
                        continue;
                    };
                    let Some(link) = NoteLink::parse(href, &body.content[start..], section) else {
                        continue;
                    };
                    escape_text(&mut body.markdown, &body.content[rendered..start]);
                    link.write_markdown(&mut body.markdown);
                    rendered = body.content.len();
                    body.links.push(link);
                }
                _ => {}
            }
        }
        escape_text(&mut body.markdown, &body.content[rendered..]);
        body.content = body.content.trim().to_owned();
        body.markdown = body.markdown.trim().to_owned();
        body
    }
}

impl NoteLink {
    fn parse(href: &str, text: &str, section: Option<NoteLinkKind>) -> Option<Self> {
        let href = href.trim();
        if href.contains(['<', '>']) || href.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return None;
        }
        // Validate and classify with a parsed URL, but retain the decoded href verbatim.
        let (_, authority) = href.split_once("://")?;
        let url = Url::parse(href).ok()?;
        if !url.has_host() || authority.starts_with('/') {
            return None;
        }
        let text = text.trim();
        let kind = match url.scheme() {
            "zotero" => NoteLinkKind::Other,
            "http" | "https" => label_kind(text)
                .or(section)
                .unwrap_or_else(|| host_kind(&url)),
            _ => return None,
        };
        Some(Self {
            text: text.to_owned(),
            href: href.to_owned(),
            kind,
        })
    }

    fn write_markdown(&self, out: &mut String) {
        out.push('[');
        escape_text(
            out,
            if self.text.is_empty() {
                &self.href
            } else {
                &self.text
            },
        );
        out.push_str("](");
        for c in self.href.chars() {
            if matches!(c, '(' | ')' | '\\') {
                out.push('\\');
            }
            out.push(c);
        }
        out.push(')');
    }
}

fn label_kind(label: &str) -> Option<NoteLinkKind> {
    match label
        .trim()
        .trim_end_matches([':', '：'])
        .to_ascii_lowercase()
        .as_str()
    {
        "interpretation" | "解读" | "中文解读" | "论文解读" => {
            Some(NoteLinkKind::Interpretation)
        }
        "code" | "source code" | "代码" | "源码" | "代码仓库" => Some(NoteLinkKind::Code),
        "data" | "dataset" | "datasets" | "数据" | "数据集" => Some(NoteLinkKind::Dataset),
        "homepage" | "project page" | "project homepage" | "项目主页" | "项目页面" => {
            Some(NoteLinkKind::Project)
        }
        _ => None,
    }
}

fn host_kind(url: &Url) -> NoteLinkKind {
    match url.host_str() {
        Some("github.com" | "gitlab.com" | "bitbucket.org")
            if url.path().trim_matches('/').split('/').count() >= 2 =>
        {
            NoteLinkKind::Code
        }
        Some("huggingface.co" | "kaggle.com" | "www.kaggle.com")
            if url.path().starts_with("/datasets/") =>
        {
            NoteLinkKind::Dataset
        }
        _ => NoteLinkKind::Other,
    }
}

fn escape_text(out: &mut String, text: &str) {
    for c in text.chars() {
        if matches!(c, '\\' | '[' | ']' | '<' | '>' | '*' | '_' | '`') {
            out.push('\\');
        }
        out.push(c);
    }
}

//! Native Markdown preview: pulldown-cmark events -> GtkTextBuffer with tags.
//! No WebKit. Proportional font, monospace only for code/tables.

use gtk::prelude::*;
use gtk4 as gtk;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub type ImageCache = HashMap<PathBuf, (Option<SystemTime>, Option<gtk::gdk::Texture>)>;

pub struct PreviewTab {
    pub view: gtk::TextView,
    pub scrolled: gtk::ScrolledWindow,
    pub buffer: gtk::TextBuffer,
    pub source_path: PathBuf,
    /// Decoded local images by path, keyed with their mtime so an
    /// unchanged image is never re-decoded on re-render.
    pub image_cache: RefCell<ImageCache>,
}

impl PreviewTab {
    pub fn new(source_path: PathBuf) -> Self {
        let buffer = gtk::TextBuffer::new(None);
        // Create the tag table in the buffer (apply inserts by name).
        let _ = make_tags(&buffer);
        let view = gtk::TextView::builder()
            .buffer(&buffer)
            .editable(false)
            .cursor_visible(false)
            .wrap_mode(gtk::WrapMode::WordChar)
            .left_margin(36)
            .right_margin(36)
            .top_margin(28)
            .bottom_margin(28)
            .vexpand(true)
            .hexpand(true)
            .build();
        view.add_css_class("preview-view");
        let scrolled = gtk::ScrolledWindow::builder()
            .child(&view)
            .vexpand(true)
            .hexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .max_content_width(640)
            .build();
        Self {
            view,
            scrolled,
            buffer,
            source_path,
            image_cache: RefCell::new(HashMap::new()),
        }
    }

    pub fn title(&self) -> String {
        let name = self
            .source_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        format!("{name} — Preview")
    }
}

// Tags carry weight/size/family/underline only; colors come from the
// system GTK theme (REQUIREMENTS.md §3). body first: tags added later have
// higher priority, so headings and inline styles must come after it.
fn make_tags(buffer: &gtk::TextBuffer) -> HashMap<String, gtk::TextTag> {
    let mk = |name: &str, props: &[(&str, &dyn glib::value::ToValue)]| {
        buffer
            .create_tag(Some(name), props)
            .unwrap_or_else(|| gtk::TextTag::new(Some(name)))
    };
    let mut m = HashMap::new();
    m.insert("body".into(), mk("body", &[("size", &(pango::SCALE * 15))]));
    let mono = "monospace";
    m.insert(
        "h1".into(),
        mk("h1", &[("weight", &700), ("size", &(pango::SCALE * 28))]),
    );
    m.insert(
        "h2".into(),
        mk("h2", &[("weight", &700), ("size", &(pango::SCALE * 21))]),
    );
    m.insert(
        "h3".into(),
        mk("h3", &[("weight", &700), ("size", &(pango::SCALE * 17))]),
    );
    m.insert(
        "h4".into(),
        mk("h4", &[("weight", &700), ("size", &(pango::SCALE * 15))]),
    );
    m.insert("bold".into(), mk("bold", &[("weight", &700)]));
    m.insert(
        "italic".into(),
        mk("italic", &[("style", &pango::Style::Italic)]),
    );
    m.insert("strike".into(), mk("strike", &[("strikethrough", &true)]));
    m.insert(
        "code".into(),
        mk("code", &[("family", &mono), ("size", &(pango::SCALE * 13))]),
    );
    m.insert(
        "codeblock".into(),
        mk(
            "codeblock",
            &[("family", &mono), ("size", &(pango::SCALE * 13))],
        ),
    );
    m.insert(
        "link".into(),
        mk("link", &[("underline", &pango::Underline::Single)]),
    );
    m.insert("quote".into(), mk("quote", &[]));
    m.insert(
        "table".into(),
        mk(
            "table",
            &[("family", &mono), ("size", &(pango::SCALE * 13))],
        ),
    );
    m.insert("muted".into(), mk("muted", &[]));
    m
}

/// One unit of rendered output: a text run with its tag names, or an
/// image to embed. Produced by `parse` on the worker thread, applied
/// to the GtkTextBuffer on the main thread by `apply`.
#[derive(Debug, PartialEq)]
pub enum RenderOp {
    Text { text: String, tags: Vec<String> },
    Image { url: String },
}

/// Parse markdown into render ops. Pure: no GTK, safe off-thread.
pub fn parse(markdown: &str) -> Vec<RenderOp> {
    let opts = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_HEADING_ATTRIBUTES
        | Options::ENABLE_SMART_PUNCTUATION;
    let parser = Parser::new_ext(markdown, opts);
    let mut ops: Vec<RenderOp> = Vec::new();
    // Stack of active tag names (innermost last) plus list context.
    let mut active: Vec<String> = vec!["body".into()];
    let mut list_depth: usize = 0;
    let mut in_table = false;
    let mut table_cells: Vec<String> = Vec::new();
    let mut link_url: Option<String> = None;
    let mut at_line_start = true;

    macro_rules! push_text {
        ($text:expr, $tags:expr) => {{
            let t: String = $text.to_string();
            if !t.is_empty() {
                at_line_start = t.ends_with('\n');
                ops.push(RenderOp::Text {
                    text: t,
                    tags: $tags,
                });
            }
        }};
    }
    macro_rules! push_active {
        ($text:expr) => {
            push_text!($text, active.clone())
        };
    }

    for event in parser {
        match event {
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => {
                    active.push(
                        match level {
                            pulldown_cmark::HeadingLevel::H1 => "h1",
                            pulldown_cmark::HeadingLevel::H2 => "h2",
                            pulldown_cmark::HeadingLevel::H3 => "h3",
                            _ => "h4",
                        }
                        .into(),
                    );
                }
                Tag::Emphasis => active.push("italic".into()),
                Tag::Strong => active.push("bold".into()),
                Tag::Strikethrough => active.push("strike".into()),
                Tag::CodeBlock(_) => {
                    active.push("codeblock".into());
                }
                Tag::List(_) => {
                    list_depth += 1;
                }
                Tag::BlockQuote(_) => {
                    active.push("quote".into());
                }
                Tag::Link { dest_url, .. } => {
                    link_url = Some(dest_url.to_string());
                    active.push("link".into());
                }
                Tag::Image { dest_url, .. } => {
                    // Alt text arrives as Text events (rendered muted);
                    // the image itself is emitted as an op at End.
                    active.push("__image__".into());
                    link_url = Some(dest_url.to_string());
                }
                Tag::Table(_) => {
                    in_table = true;
                    table_cells.clear();
                }
                Tag::TableHead => {}
                Tag::TableRow => {}
                Tag::TableCell => {
                    table_cells.push(String::new());
                }
                Tag::FootnoteDefinition(..) => {}
                Tag::HtmlBlock => {}
                Tag::MetadataBlock(_) => {}
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Heading(_) => {
                    active.pop();
                    push_text!("\n\n", vec!["body".into()]);
                }
                TagEnd::Paragraph => {
                    if !in_table {
                        push_text!("\n\n", vec!["body".into()]);
                    }
                }
                TagEnd::Emphasis => {
                    active.pop();
                }
                TagEnd::Strong => {
                    active.pop();
                }
                TagEnd::Strikethrough => {
                    active.pop();
                }
                TagEnd::CodeBlock => {
                    active.pop();
                    push_text!("\n", vec!["body".into()]);
                }
                TagEnd::List(_) => {
                    list_depth = list_depth.saturating_sub(1);
                    push_text!("\n", vec!["body".into()]);
                }
                TagEnd::Item => {
                    push_text!("\n", vec!["body".into()]);
                }
                TagEnd::BlockQuote(_) => {
                    active.pop();
                    push_text!("\n\n", vec!["body".into()]);
                }
                TagEnd::Link => {
                    active.pop();
                    link_url = None;
                }
                TagEnd::Image => {
                    let url = link_url.take().unwrap_or_default();
                    active.pop();
                    ops.push(RenderOp::Image { url });
                }
                TagEnd::Table => {
                    in_table = false;
                    if !table_cells.is_empty() {
                        flush_table_row_ops(&mut ops, &mut table_cells);
                    }
                }
                TagEnd::TableHead | TagEnd::TableRow => {
                    flush_table_row_ops(&mut ops, &mut table_cells);
                }
                TagEnd::TableCell => {}
                TagEnd::FootnoteDefinition => {}
                TagEnd::HtmlBlock => {}
                TagEnd::MetadataBlock(_) => {}
                _ => {}
            },
            Event::Text(text) => {
                if active.last().map(|s| s == "__image__").unwrap_or(false) {
                    push_text!(&text, vec!["muted".into()]);
                } else if in_table {
                    if table_cells.last().is_none() {
                        table_cells.push(String::new());
                    }
                    table_cells.last_mut().unwrap().push_str(&text);
                } else {
                    if list_depth > 0 && at_line_start && !text.trim_start().is_empty() {
                        // Bullet prefix on the first text of an item.
                        push_text!("• ", vec!["body".into()]);
                    }
                    push_active!(&text);
                }
            }
            Event::Code(text) => {
                if in_table {
                    if table_cells.last().is_none() {
                        table_cells.push(String::new());
                    }
                    table_cells.last_mut().unwrap().push_str(&text);
                } else {
                    push_text!(&text, vec!["code".into()]);
                }
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                push_text!(&html, vec!["muted".into()]);
            }
            Event::SoftBreak => push_active!(" "),
            Event::HardBreak => push_text!("\n", vec!["body".into()]),
            Event::Rule => push_text!("─".repeat(48).as_str(), vec!["muted".into()]),
            Event::TaskListMarker(checked) => {
                push_text!(if checked { "[x] " } else { "[ ] " }, vec!["body".into()]);
            }
            Event::FootnoteReference(_) => {}
            _ => {}
        }
    }
    ops
}

fn flush_table_row_ops(ops: &mut Vec<RenderOp>, cells: &mut Vec<String>) {
    if cells.is_empty() {
        return;
    }
    let widths: Vec<usize> = cells.iter().map(|c| c.chars().count()).collect();
    let line: String = cells
        .iter()
        .enumerate()
        .map(|(i, c)| format!("{c:<width$}", width = widths[i]))
        .collect::<Vec<_>>()
        .join("  |  ");
    ops.push(RenderOp::Text {
        text: line,
        tags: vec!["table".into()],
    });
    ops.push(RenderOp::Text {
        text: "\n".into(),
        tags: vec!["body".into()],
    });
    cells.clear();
}

/// Apply parsed ops to the preview buffer (main thread only).
pub fn apply(tab: &PreviewTab, ops: &[RenderOp]) {
    let buf = tab.buffer.clone();
    buf.set_text("");
    let base_dir = tab
        .source_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_default();
    for op in ops {
        match op {
            RenderOp::Text { text, tags } => {
                let names: Vec<&str> = tags.iter().map(|s| s.as_str()).collect();
                buf.insert_with_tags_by_name(&mut buf.end_iter(), text, &names);
            }
            RenderOp::Image { url } => {
                insert_image_or_placeholder(&buf, tab, &base_dir, url);
            }
        }
    }
}

/// Render markdown text into the preview buffer (parse + apply).
/// Kept for tests; the app path parses on the worker and applies here.
pub fn render(tab: &PreviewTab, markdown: &str) {
    let ops = parse(markdown);
    apply(tab, &ops);
}

fn insert_image_or_placeholder(
    buf: &gtk::TextBuffer,
    tab: &PreviewTab,
    base_dir: &Path,
    url: &str,
) {
    if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("data:") {
        buf.insert(&mut buf.end_iter(), &format!(" [image: {url}]"));
        return;
    }
    let path: PathBuf = if Path::new(url).is_absolute() {
        PathBuf::from(url)
    } else {
        base_dir.join(url)
    };
    // Cache by path + mtime: an unchanged image is never re-decoded.
    let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    let cached = tab
        .image_cache
        .borrow()
        .get(&path)
        .filter(|(cached_mtime, _)| *cached_mtime == mtime)
        .and_then(|(_, texture)| texture.clone());
    let texture = match cached {
        Some(texture) => Some(texture),
        None => {
            let decoded = gtk::gdk::Texture::from_filename(&path).ok();
            tab.image_cache
                .borrow_mut()
                .insert(path.clone(), (mtime, decoded.clone()));
            decoded
        }
    };
    match texture {
        Some(texture) => {
            let mut iter = buf.end_iter();
            let anchor = buf.create_child_anchor(&mut iter);
            let image = gtk::Image::from_paintable(Some(&texture));
            // Size to the texture's natural width, capped at 560 px.
            image.set_pixel_size(texture.width().min(560));
            tab.view.add_child_at_anchor(&image, &anchor);
            buf.insert(&mut buf.end_iter(), "\n");
        }
        None => {
            buf.insert(
                &mut buf.end_iter(),
                &format!(
                    " [image: {}]",
                    path.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| url.into())
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // Pure parse() tests: no GTK needed, so they run without a display.
    fn texts(ops: &[RenderOp]) -> Vec<(&str, &[String])> {
        ops.iter()
            .filter_map(|op| match op {
                RenderOp::Text { text, tags } => Some((text.as_str(), tags.as_slice())),
                RenderOp::Image { .. } => None,
            })
            .collect()
    }
    #[test]
    fn parse_heading_and_emphasis_tags() {
        let ops = parse("# Title\n\nHello **bold** and *italic*.\n");
        assert!(
            texts(&ops).contains(&("Title", &["body".to_string(), "h1".to_string()])),
            "ops: {ops:?}"
        );
        assert!(texts(&ops).contains(&("bold", &["body".to_string(), "bold".to_string()])));
        assert!(texts(&ops).contains(&("italic", &["body".to_string(), "italic".to_string()])));
    }
    #[test]
    fn parse_list_table_and_image() {
        let ops = parse("- one\n- two\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n![alt](pic.png)\n");
        let joined: String = texts(&ops).iter().map(|(t, _)| *t).collect();
        assert!(joined.contains("one") && joined.contains("two"), "{joined}");
        assert!(
            texts(&ops)
                .iter()
                .any(|(_, tags)| *tags == ["table".to_string()]),
            "ops: {ops:?}"
        );
        assert!(ops
            .iter()
            .any(|op| matches!(op, RenderOp::Image { url } if url == "pic.png")));
    }
    #[gtk::test]
    fn render_basic() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"));
        render(&tab, "# Title\n\nHello **bold** world.\n\n- one\n- two\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n![alt](https://example.com/x.png)\n");
        let start = tab.buffer.start_iter();
        let end = tab.buffer.end_iter();
        let text = tab.buffer.text(&start, &end, false).to_string();
        assert!(text.contains("Title"), "heading missing: {text}");
        assert!(
            text.contains("Hello bold world."),
            "paragraph missing: {text}"
        );
        assert!(text.contains("1"), "table missing: {text}");
        assert!(
            text.contains("image:"),
            "remote image placeholder missing: {text}"
        );
    }
    fn rendered_text(tab: &PreviewTab) -> String {
        let s = tab.buffer.start_iter();
        let e = tab.buffer.end_iter();
        tab.buffer.text(&s, &e, false).to_string()
    }
    fn tag_names_at(tab: &PreviewTab, offset: i32) -> Vec<String> {
        tab.buffer
            .iter_at_offset(offset)
            .tags()
            .iter()
            .filter_map(|t| t.name().map(|n| n.to_string()))
            .collect()
    }
    #[gtk::test]
    fn heading_levels_get_tags() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"));
        render(&tab, "# H1\n\n## H2\n\n### H3\n");
        assert!(
            tag_names_at(&tab, 0).contains(&"h1".to_string()),
            "h1 tag missing: {:?}",
            tag_names_at(&tab, 0)
        );
        let t = rendered_text(&tab);
        let h2_off = t.find("H2").unwrap() as i32;
        assert!(
            tag_names_at(&tab, h2_off).contains(&"h2".to_string()),
            "h2 tag missing: {:?}",
            tag_names_at(&tab, h2_off)
        );
        let h3_off = t.find("H3").unwrap() as i32;
        assert!(
            tag_names_at(&tab, h3_off).contains(&"h3".to_string()),
            "h3 tag missing"
        );
    }
    #[gtk::test]
    fn code_blocks_and_inline() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"));
        render(&tab, "```rust\nfn main() {}\n```\n\nUse `let` here.\n");
        let t = rendered_text(&tab);
        assert!(t.contains("fn main() {}"), "fenced code missing: {t}");
        assert!(t.contains("let"), "inline code missing: {t}");
        let off = t.find("fn main").unwrap() as i32;
        assert!(
            tag_names_at(&tab, off).contains(&"codeblock".to_string()),
            "codeblock tag missing: {:?}",
            tag_names_at(&tab, off)
        );
        let ioff = t.find("let").unwrap() as i32;
        assert!(
            tag_names_at(&tab, ioff).contains(&"code".to_string()),
            "inline code tag missing: {:?}",
            tag_names_at(&tab, ioff)
        );
    }
    #[gtk::test]
    fn quote_link_and_emphasis() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"));
        render(
            &tab,
            "> quoted words\n\n[Example](https://example.com) and *italic* text.\n",
        );
        let t = rendered_text(&tab);
        assert!(t.contains("quoted words"), "quote missing: {t}");
        assert!(t.contains("Example"), "link text missing: {t}");
        assert!(t.contains("italic"), "emphasis missing: {t}");
        let off = t.find("quoted").unwrap() as i32;
        assert!(
            tag_names_at(&tab, off).contains(&"quote".to_string()),
            "quote tag missing: {:?}",
            tag_names_at(&tab, off)
        );
        let loff = t.find("Example").unwrap() as i32;
        assert!(
            tag_names_at(&tab, loff).contains(&"link".to_string()),
            "link tag missing: {:?}",
            tag_names_at(&tab, loff)
        );
    }
    #[gtk::test]
    fn empty_and_missing_image() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"));
        render(&tab, "");
        assert_eq!(rendered_text(&tab), "", "empty input should render empty");
        render(&tab, "![alt](missing-image-xyz.png)\n");
        let t = rendered_text(&tab);
        assert!(
            t.contains("image:"),
            "missing local image should fall back to placeholder: {t}"
        );
    }
    #[gtk::test]
    fn ordered_list_and_table_cells() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"));
        render(
            &tab,
            "1. first\n2. second\n\n| name | val |\n|------|-----|\n| alpha | 9 |\n",
        );
        let t = rendered_text(&tab);
        assert!(
            t.contains("first") && t.contains("second"),
            "ordered list missing: {t}"
        );
        assert!(
            t.contains("alpha") && t.contains("9"),
            "table cells missing: {t}"
        );
    }
}

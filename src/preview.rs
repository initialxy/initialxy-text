//! Native Markdown preview: pulldown-cmark events -> GtkTextBuffer with tags.
//! No WebKit. Proportional font, monospace only for code/tables.

use gtk::prelude::*;
use gtk4 as gtk;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub struct PreviewTab {
    pub view: gtk::TextView,
    pub scrolled: gtk::ScrolledWindow,
    pub buffer: gtk::TextBuffer,
    pub source_path: PathBuf,
    pub tags: HashMap<String, gtk::TextTag>,
}

impl PreviewTab {
    pub fn new(source_path: PathBuf, font_size: f64) -> Self {
        let buffer = gtk::TextBuffer::new(None);
        let tags = make_tags(&buffer);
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
        let _ = font_size;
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
            tags,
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

    pub fn apply_font(&self, _size: f64) {
        // Font size via app-wide CSS provider (.preview-view).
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

fn tag_of<'a>(tags: &'a HashMap<String, gtk::TextTag>, name: &str) -> Option<&'a gtk::TextTag> {
    tags.get(name)
}

/// Render markdown text into the preview buffer. `base_dir` resolves relative images.
pub fn render(tab: &PreviewTab, markdown: &str) {
    let opts = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_HEADING_ATTRIBUTES
        | Options::ENABLE_SMART_PUNCTUATION;
    let parser = Parser::new_ext(markdown, opts);
    let buf = tab.buffer.clone();
    buf.set_text("");
    let base_dir = tab
        .source_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_default();

    // Stack of active tag names (innermost last) plus list context.
    let mut active: Vec<String> = vec!["body".into()];
    let mut in_code_block = false;
    let mut list_depth: usize = 0;
    let mut list_counter: usize = 0;
    let mut in_table = false;
    let mut table_cells: Vec<String> = Vec::new();
    let mut table_aligns: Vec<pulldown_cmark::Alignment> = Vec::new();
    let mut quote_depth: usize = 0;
    let mut link_url: Option<String> = None;

    let insert = |text: &str, _tab: &PreviewTab, active: &[String], in_code_block: bool| {
        if text.is_empty() {
            return;
        }
        // Insert with tags atomically (avoids TextIter invalidation across
        // the mutation and matches the canonical GTK approach).
        let names: Vec<&str> = active.iter().map(|s| s.as_str()).collect();
        buf.insert_with_tags_by_name(&mut buf.end_iter(), text, &names);
        let _ = in_code_block;
    };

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
                Tag::Paragraph => {
                    if in_table { /* handled via cells */ }
                }
                Tag::Emphasis => active.push("italic".into()),
                Tag::Strong => active.push("bold".into()),
                Tag::Strikethrough => active.push("strike".into()),
                Tag::CodeBlock(_) => {
                    in_code_block = true;
                    active.push("codeblock".into());
                }
                Tag::List(start) => {
                    list_depth += 1;
                    if start.is_none() {
                        list_counter = 0;
                    }
                }
                Tag::Item => {
                    if list_counter > 0 || true { /* marker emitted on first text via counter */ }
                }
                Tag::BlockQuote(_) => {
                    quote_depth += 1;
                    active.push("quote".into());
                }
                Tag::Link { dest_url, .. } => {
                    link_url = Some(dest_url.to_string());
                    active.push("link".into());
                }
                Tag::Image { dest_url, .. } => {
                    // Images handled on End? Render placeholder/inline here by peeking alt is not available;
                    // pulldown emits Text events for alt between Start/End. Buffer them via a flag.
                    active.push("__image__".into());
                    // Store URL in a side slot via link_url reuse.
                    link_url = Some(dest_url.to_string());
                }
                Tag::Table(aligns) => {
                    in_table = true;
                    table_aligns = aligns;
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
                    insert("\n\n", tab, &["body".into()], false);
                }
                TagEnd::Paragraph => {
                    if !in_table {
                        insert("\n\n", tab, &["body".into()], false);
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
                    in_code_block = false;
                    active.pop();
                    insert("\n", tab, &["body".into()], false);
                }
                TagEnd::List(_) => {
                    list_depth = list_depth.saturating_sub(1);
                    insert("\n", tab, &["body".into()], false);
                }
                TagEnd::Item => {
                    insert("\n", tab, &["body".into()], false);
                }
                TagEnd::BlockQuote(_) => {
                    quote_depth = quote_depth.saturating_sub(1);
                    active.pop();
                    insert("\n\n", tab, &["body".into()], false);
                }
                TagEnd::Link => {
                    active.pop();
                    link_url = None;
                }
                TagEnd::Image => {
                    // Alt text was inserted as muted placeholder text already; replace last segment?
                    // Simpler: insert inline image now (alt already rendered as text; acceptable v1 fallback:
                    // we clear alt by inserting image after it only for local files).
                    let url = link_url.take().unwrap_or_default();
                    active.pop();
                    insert_image_or_placeholder(&buf, tab, &base_dir, &url);
                }
                TagEnd::Table => {
                    in_table = false;
                    if !table_cells.is_empty() {
                        // Cells accumulated one row at a time are flushed on TableRow end; final flush safety:
                        flush_table_row(&buf, tab, &mut table_cells, &table_aligns);
                    }
                }
                TagEnd::TableHead | TagEnd::TableRow => {
                    flush_table_row(&buf, tab, &mut table_cells, &table_aligns);
                }
                TagEnd::TableCell => {}
                TagEnd::FootnoteDefinition => {}
                TagEnd::HtmlBlock => {}
                TagEnd::MetadataBlock(_) => {}
                _ => {}
            },
            Event::Text(text) => {
                if active.last().map(|s| s == "__image__").unwrap_or(false) {
                    // Alt text: render as muted placeholder text; image inserted at End.
                    insert(&text, tab, &["muted".into()], false);
                } else if in_table {
                    // Collect into current cell buffer (last element of table_cells).
                    if table_cells.last().is_none() {
                        table_cells.push(String::new());
                    }
                    table_cells.last_mut().unwrap().push_str(&text);
                } else {
                    // List marker on first text of an item.
                    if list_depth > 0 && !text.trim_start().is_empty() {
                        // Heuristic: first Text of an item gets a bullet/number prefix.
                        // pulldown gives no per-item marker info; use bullet for all, task handled via TaskListMarker.
                        // (Numbered lists still read correctly with bullets in this native v1 renderer.)
                        // Only prefix once per item: track via a marker inserted flag encoded in active? Use simple: prefix if previous char is newline.
                        let prev_is_nl = buf.end_iter().offset() == 0
                            || buf
                                .iter_at_offset(buf.end_iter().offset().saturating_sub(1))
                                .char()
                                == '\n';
                        if prev_is_nl {
                            insert("• ", tab, &["body".into()], false);
                        }
                    }
                    insert(&text, tab, &active, in_code_block);
                }
            }
            Event::Code(text) => {
                if in_table {
                    if table_cells.last().is_none() {
                        table_cells.push(String::new());
                    }
                    table_cells.last_mut().unwrap().push_str(&text);
                } else {
                    insert(&text, tab, &["code".into()], false);
                }
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                // Raw HTML: show as muted text (native preview, no HTML rendering).
                insert(&html, tab, &["muted".into()], false);
            }
            Event::SoftBreak => insert(" ", tab, &active, in_code_block),
            Event::HardBreak => insert("\n", tab, &["body".into()], false),
            Event::Rule => insert("─".repeat(48).as_str(), tab, &["muted".into()], false),
            Event::TaskListMarker(checked) => {
                insert(
                    if checked { "[x] " } else { "[ ] " },
                    tab,
                    &["body".into()],
                    false,
                );
            }
            Event::FootnoteReference(_) => {}
            _ => {}
        }
    }
    let _ = tag_of;
    let _ = quote_depth;
}

fn flush_table_row(
    buf: &gtk::TextBuffer,
    tab: &PreviewTab,
    cells: &mut Vec<String>,
    _aligns: &[pulldown_cmark::Alignment],
) {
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
    let start_offset = buf.end_iter().offset();
    buf.insert(&mut buf.end_iter(), &line);
    let start = buf.iter_at_offset(start_offset);
    let end2 = buf.end_iter();
    if let Some(t) = tab.tags.get("table") {
        buf.apply_tag(t, &start, &end2);
    }
    buf.insert(&mut buf.end_iter(), "\n");
    cells.clear();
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
    match gtk::gdk::Texture::from_filename(&path) {
        Ok(texture) => {
            let mut iter = buf.end_iter();
            let anchor = buf.create_child_anchor(&mut iter);
            let image = gtk::Image::from_paintable(Some(&texture));
            // Size to the texture's natural width, capped at 560 px.
            image.set_pixel_size(texture.width().min(560));
            tab.view.add_child_at_anchor(&image, &anchor);
            buf.insert(&mut buf.end_iter(), "\n");
        }
        Err(_) => {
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
    #[gtk::test]
    fn render_basic() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 15.0);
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
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 15.0);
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
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 15.0);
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
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 15.0);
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
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 15.0);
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
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 15.0);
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

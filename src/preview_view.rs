//! Native Markdown preview: pulldown-cmark events -> GtkTextBuffer with tags.
//! No WebKit. Proportional font, monospace only for code/tables.

use crate::preview::RenderOp;
use gtk::prelude::*;
use gtk4 as gtk;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub type ImageCache = HashMap<PathBuf, (Option<SystemTime>, Option<gtk::gdk::Texture>)>;

pub struct PreviewTab {
    pub view: gtk::TextView,
    pub scrolled: gtk::ScrolledWindow,
    pub buffer: gtk::TextBuffer,
    pub source_path: PathBuf,
    /// True until the initial worker parse has been applied.
    pub loading: Cell<bool>,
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
            loading: Cell::new(true),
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
// system GTK theme (docs/REQUIREMENTS.md §3). body first: tags added later have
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
    tab.loading.set(false);
}

/// Render markdown text into the preview buffer (parse + apply).
/// Kept for tests; the app path parses on the worker and applies here.
#[cfg(test)]
pub fn render(tab: &PreviewTab, markdown: &str) {
    let ops = crate::preview::parse(markdown);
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

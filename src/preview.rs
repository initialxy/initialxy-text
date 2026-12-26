//! Pure Markdown parsing into typed render operations.
//! GTK rendering and image decoding live in `preview_view.rs`.

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

/// One unit of rendered output: a text run with its tag names, or an
/// image to embed. Produced by `parse` on the worker thread, applied
/// to the GtkTextBuffer on the main thread by `preview_view::apply`.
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
}

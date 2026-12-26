//! Pure Markdown parsing into typed render operations.
//! GTK rendering and image decoding live in `preview_view.rs`.

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

/// One unit of rendered output: a text run with its tag names, or an
/// image to embed. Produced by `parse` on the worker thread, applied
/// to the GtkTextBuffer on the main thread by `preview_view::apply`.
#[derive(Debug, PartialEq)]
pub enum RenderOp {
    Text {
        text: String,
        tags: Vec<String>,
    },
    /// A run of link text and its destination. The renderer records the
    /// corresponding buffer range for native click hit-testing.
    Link {
        url: String,
        text: String,
        tags: Vec<String>,
    },
    Image {
        url: String,
    },
    /// A complete GFM table, ready for native GTK grid rendering.
    Table {
        rows: Vec<Vec<String>>,
    },
    /// A horizontal rule, rendered as a full-width separator widget
    /// (a fixed run of dashes never reaches the column edge).
    Rule,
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
    let mut table_rows: Vec<Vec<String>> = Vec::new();
    let mut link_url: Option<String> = None;
    let mut image_url: Option<String> = None;
    let mut at_line_start = true;
    // Code blocks accumulate raw text so the whole block can be
    // syntax-highlighted on End instead of streaming plain text ops.
    let mut in_code_block = false;
    let mut code_lang = String::new();
    let mut code_buf = String::new();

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
        ($text:expr) => {{
            let t: String = $text.to_string();
            if !t.is_empty() {
                at_line_start = t.ends_with('\n');
                if let Some(url) = link_url.clone() {
                    ops.push(RenderOp::Link {
                        url,
                        text: t,
                        tags: active.clone(),
                    });
                } else {
                    ops.push(RenderOp::Text {
                        text: t,
                        tags: active.clone(),
                    });
                }
            }
        }};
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
                Tag::CodeBlock(kind) => {
                    in_code_block = true;
                    code_lang = match &kind {
                        pulldown_cmark::CodeBlockKind::Fenced(info) => {
                            info.split_whitespace().next().unwrap_or("").to_string()
                        }
                        pulldown_cmark::CodeBlockKind::Indented => String::new(),
                    };
                    code_buf.clear();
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
                    image_url = Some(dest_url.to_string());
                }
                Tag::Table(_) => {
                    in_table = true;
                    table_cells.clear();
                    table_rows.clear();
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
                    in_code_block = false;
                    let code = std::mem::take(&mut code_buf);
                    ops.extend(highlight_code(&code_lang, &code));
                    // One newline: the code text already ends with
                    // its own trailing newline, so this yields a
                    // single blank line below the box, matching the
                    // single blank line above it.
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
                    let url = image_url.take().unwrap_or_default();
                    active.pop();
                    if !in_table {
                        ops.push(RenderOp::Image { url });
                    }
                }
                TagEnd::Table => {
                    flush_table_row(&mut table_rows, &mut table_cells);
                    in_table = false;
                    let rows = std::mem::take(&mut table_rows);
                    if !rows.is_empty() {
                        ops.push(RenderOp::Table { rows });
                    }
                }
                TagEnd::TableHead | TagEnd::TableRow => {
                    flush_table_row(&mut table_rows, &mut table_cells);
                }
                TagEnd::TableCell => {}
                TagEnd::FootnoteDefinition => {}
                TagEnd::HtmlBlock => {}
                TagEnd::MetadataBlock(_) => {}
                _ => {}
            },
            Event::Text(text) => {
                if in_code_block {
                    code_buf.push_str(&text);
                } else if in_table {
                    append_table_cell(&mut table_cells, &text);
                } else if active.last().map(|s| s == "__image__").unwrap_or(false) {
                    push_text!(&text, vec!["muted".into()]);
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
                    append_table_cell(&mut table_cells, &text);
                } else {
                    // Keep the enclosing tags (heading/bold/...) so inline
                    // code inherits their size/weight instead of resetting
                    // to the plain `code` tag's defaults.
                    let mut tags = active.clone();
                    tags.push("code".into());
                    if let Some(url) = link_url.clone() {
                        ops.push(RenderOp::Link {
                            url,
                            text: text.to_string(),
                            tags,
                        });
                    } else {
                        push_text!(&text, tags);
                    }
                }
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                if in_table {
                    append_table_cell(&mut table_cells, &html);
                } else {
                    push_text!(&html, vec!["muted".into()]);
                }
            }
            Event::SoftBreak => {
                if in_table {
                    append_table_cell(&mut table_cells, " ");
                } else {
                    push_active!(" ");
                }
            }
            Event::HardBreak => {
                if in_table {
                    append_table_cell(&mut table_cells, "\n");
                } else {
                    push_active!("\n");
                }
            }
            Event::Rule => {
                // Own line, blank lines either side: the rule must not be
                // glued onto the surrounding paragraph text.
                push_text!("\n", vec!["body".into()]);
                ops.push(RenderOp::Rule);
                push_text!("\n\n", vec!["body".into()]);
            }
            Event::TaskListMarker(checked) => {
                let marker = if checked { "[x] " } else { "[ ] " };
                if in_table {
                    append_table_cell(&mut table_cells, marker);
                } else {
                    push_text!(marker, vec!["body".into()]);
                }
            }
            Event::FootnoteReference(_) => {}
            _ => {}
        }
    }
    ops
}

/// Keyword sets by language family, keyed by the fence info string
/// (case-insensitive, first word). Unknown languages still get
/// string/comment/number highlighting, just no keywords.
fn keywords_for(lang: &str) -> &'static [&'static str] {
    match lang.to_ascii_lowercase().as_str() {
        "rust" | "rs" => &[
            "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
            "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod",
            "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super",
            "trait", "true", "type", "unsafe", "use", "where", "while",
        ],
        "py" | "python" => &[
            "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del",
            "elif", "else", "except", "finally", "for", "from", "global", "if", "import", "in",
            "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
            "with", "yield", "True", "False", "None",
        ],
        "js" | "javascript" | "ts" | "typescript" | "mjs" | "cjs" => &[
            "async",
            "await",
            "break",
            "case",
            "catch",
            "class",
            "const",
            "continue",
            "default",
            "delete",
            "do",
            "else",
            "export",
            "extends",
            "false",
            "finally",
            "for",
            "function",
            "if",
            "import",
            "in",
            "instanceof",
            "let",
            "new",
            "null",
            "of",
            "return",
            "static",
            "super",
            "switch",
            "this",
            "throw",
            "true",
            "try",
            "typeof",
            "var",
            "void",
            "while",
            "yield",
            "interface",
            "type",
            "enum",
            "namespace",
            "implements",
            "readonly",
            "private",
            "public",
            "protected",
            "abstract",
            "as",
            "from",
        ],
        "sh" | "bash" | "zsh" | "shell" => &[
            "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case",
            "esac", "function", "in", "select", "time", "local", "export", "readonly", "return",
            "exit", "set", "unset", "source", "cd", "echo", "true", "false",
        ],
        "json" => &["true", "false", "null"],
        "toml" | "yaml" | "yml" => &["true", "false", "null", "yes", "no", "on", "off"],
        "c" | "h" => &[
            "auto",
            "break",
            "case",
            "char",
            "const",
            "continue",
            "default",
            "do",
            "double",
            "else",
            "enum",
            "extern",
            "float",
            "for",
            "goto",
            "if",
            "inline",
            "int",
            "long",
            "register",
            "restrict",
            "return",
            "short",
            "signed",
            "sizeof",
            "static",
            "struct",
            "switch",
            "typedef",
            "union",
            "unsigned",
            "void",
            "volatile",
            "while",
            "_Bool",
            "_Complex",
            "_Imaginary",
        ],
        "cpp" | "c++" | "cc" | "cxx" | "hpp" => &[
            "alignas",
            "alignof",
            "and",
            "auto",
            "bool",
            "break",
            "case",
            "catch",
            "char",
            "class",
            "const",
            "constexpr",
            "continue",
            "decltype",
            "default",
            "delete",
            "do",
            "double",
            "else",
            "enum",
            "explicit",
            "export",
            "extern",
            "false",
            "float",
            "for",
            "friend",
            "goto",
            "if",
            "inline",
            "int",
            "long",
            "mutable",
            "namespace",
            "new",
            "noexcept",
            "nullptr",
            "operator",
            "private",
            "protected",
            "public",
            "register",
            "return",
            "short",
            "signed",
            "sizeof",
            "static",
            "static_assert",
            "struct",
            "switch",
            "template",
            "this",
            "throw",
            "true",
            "try",
            "typedef",
            "typename",
            "union",
            "unsigned",
            "using",
            "virtual",
            "void",
            "volatile",
            "while",
        ],
        "go" => &[
            "break",
            "case",
            "chan",
            "const",
            "continue",
            "default",
            "defer",
            "else",
            "fallthrough",
            "for",
            "func",
            "go",
            "goto",
            "if",
            "import",
            "interface",
            "map",
            "package",
            "range",
            "return",
            "select",
            "struct",
            "switch",
            "type",
            "var",
            "true",
            "false",
            "nil",
            "iota",
        ],
        "java" | "kotlin" | "kt" | "scala" => &[
            "abstract",
            "assert",
            "boolean",
            "break",
            "byte",
            "case",
            "catch",
            "char",
            "class",
            "const",
            "continue",
            "default",
            "do",
            "double",
            "else",
            "enum",
            "extends",
            "false",
            "final",
            "finally",
            "float",
            "for",
            "goto",
            "if",
            "implements",
            "import",
            "instanceof",
            "int",
            "interface",
            "long",
            "native",
            "new",
            "null",
            "package",
            "private",
            "protected",
            "public",
            "return",
            "short",
            "static",
            "strictfp",
            "super",
            "switch",
            "synchronized",
            "this",
            "throw",
            "throws",
            "transient",
            "true",
            "try",
            "void",
            "volatile",
            "while",
            "var",
            "val",
            "fun",
            "object",
            "when",
            "is",
            "in",
            "as",
            "data",
            "sealed",
            "override",
        ],
        "sql" => &[
            "select",
            "from",
            "where",
            "insert",
            "into",
            "values",
            "update",
            "set",
            "delete",
            "create",
            "table",
            "drop",
            "alter",
            "index",
            "primary",
            "key",
            "foreign",
            "references",
            "not",
            "null",
            "and",
            "or",
            "in",
            "is",
            "like",
            "between",
            "join",
            "left",
            "right",
            "inner",
            "outer",
            "on",
            "group",
            "by",
            "order",
            "limit",
            "offset",
            "having",
            "distinct",
            "as",
            "union",
            "all",
            "case",
            "when",
            "then",
            "else",
            "end",
            "exists",
            "grant",
            "revoke",
        ],
        "html" | "xml" => &["true", "false"],
        _ => &[],
    }
}

/// Highlight a fenced code block into render ops. Single-pass scanner:
/// line/block comments, quoted strings, numbers and keywords get a
/// highlight tag on top of the shared `codeblock` tag; everything else
/// stays plain codeblock text. Bounded by the block size, no recursion.
pub fn highlight_code(lang: &str, code: &str) -> Vec<RenderOp> {
    let keywords = keywords_for(lang);
    let chars: Vec<char> = code.chars().collect();
    let mut ops: Vec<RenderOp> = Vec::new();
    let mut buf = String::new();
    let mut buf_tag: Option<&'static str> = None;
    let flush = |ops: &mut Vec<RenderOp>, buf: &mut String, tag: &mut Option<&'static str>| {
        if !buf.is_empty() {
            let mut tags = vec!["codeblock".to_string()];
            if let Some(t) = *tag {
                tags.push(t.to_string());
            }
            ops.push(RenderOp::Text {
                text: std::mem::take(buf),
                tags,
            });
            *tag = None;
        }
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let rest: String = chars[i..].iter().take(2).collect();
        // Comments: // and # (not in strings, handled by scan order).
        let line_comment = rest == "//" || c == '#';
        if line_comment {
            flush(&mut ops, &mut buf, &mut buf_tag);
            let start = i;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            ops.push(RenderOp::Text {
                text: chars[start..i].iter().collect(),
                tags: vec!["codeblock".into(), "hl-comment".into()],
            });
            continue;
        }
        if rest == "/*" {
            flush(&mut ops, &mut buf, &mut buf_tag);
            let start = i;
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(chars.len());
            ops.push(RenderOp::Text {
                text: chars[start..i].iter().collect(),
                tags: vec!["codeblock".into(), "hl-comment".into()],
            });
            continue;
        }
        // Strings: ' " ` with backslash escapes (backtick = raw in most
        // languages used here; escape handling is harmless either way).
        if c == '\'' || c == '"' || c == '`' {
            flush(&mut ops, &mut buf, &mut buf_tag);
            let quote = c;
            let start = i;
            i += 1;
            while i < chars.len() {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    i += 2;
                    continue;
                }
                if chars[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            ops.push(RenderOp::Text {
                text: chars[start..i].iter().collect(),
                tags: vec!["codeblock".into(), "hl-string".into()],
            });
            continue;
        }
        if c.is_ascii_digit() {
            flush(&mut ops, &mut buf, &mut buf_tag);
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || chars[i] == '.' || chars[i] == '_')
            {
                i += 1;
            }
            ops.push(RenderOp::Text {
                text: chars[start..i].iter().collect(),
                tags: vec!["codeblock".into(), "hl-number".into()],
            });
            continue;
        }
        if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            if keywords.contains(&word.as_str()) {
                flush(&mut ops, &mut buf, &mut buf_tag);
                ops.push(RenderOp::Text {
                    text: word,
                    tags: vec!["codeblock".into(), "hl-keyword".into()],
                });
            } else {
                if buf_tag.is_some() {
                    flush(&mut ops, &mut buf, &mut buf_tag);
                }
                buf.push_str(&word);
            }
            continue;
        }
        if buf_tag.is_some() {
            flush(&mut ops, &mut buf, &mut buf_tag);
        }
        buf.push(c);
        i += 1;
    }
    flush(&mut ops, &mut buf, &mut buf_tag);
    ops
}

fn append_table_cell(cells: &mut Vec<String>, text: &str) {
    if cells.last().is_none() {
        cells.push(String::new());
    }
    cells.last_mut().unwrap().push_str(text);
}

fn flush_table_row(rows: &mut Vec<Vec<String>>, cells: &mut Vec<String>) {
    if !cells.is_empty() {
        rows.push(std::mem::take(cells));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // Pure parse() tests: no GTK needed, so they run without a display.
    fn texts(ops: &[RenderOp]) -> Vec<(&str, &[String])> {
        ops.iter()
            .filter_map(|op| match op {
                RenderOp::Text { text, tags } | RenderOp::Link { text, tags, .. } => {
                    Some((text.as_str(), tags.as_slice()))
                }
                RenderOp::Image { .. } | RenderOp::Table { .. } | RenderOp::Rule => None,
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
    fn requirements_tech_stack_table_is_structured() {
        let ops = parse(include_str!("../docs/REQUIREMENTS.md"));
        let rows = ops
            .iter()
            .find_map(|op| match op {
                RenderOp::Table { rows }
                    if rows
                        .first()
                        .is_some_and(|row| row.first().map(String::as_str) == Some("Layer")) =>
                {
                    Some(rows)
                }
                _ => None,
            })
            .expect("tech stack table");
        assert!(rows.len() >= 6);
        assert!(rows.iter().all(|row| row.len() == 3));
        assert_eq!(
            rows[0].iter().map(String::as_str).collect::<Vec<_>>(),
            ["Layer", "Choice", "Why"]
        );
        assert!(rows
            .iter()
            .any(|row| row.first().map(String::as_str) == Some("Language")));
    }
    #[test]
    fn links_keep_their_destination_and_inline_tags() {
        let ops = parse("[Example **bold**](https://example.com/a?b=1)\n");
        assert!(ops.iter().any(|op| matches!(
            op,
            RenderOp::Link { url, text, tags }
                if url == "https://example.com/a?b=1"
                    && text == "Example "
                    && tags.contains(&"link".to_string())
        )));
        assert!(ops.iter().any(|op| matches!(
            op,
            RenderOp::Link { text, tags, .. }
                if text == "bold" && tags.contains(&"bold".to_string())
        )));
    }

    #[test]
    fn rule_is_on_its_own_line() {
        let ops = parse("Before.\n\n---\n\nAfter.\n");
        let rule_pos = ops
            .iter()
            .position(|op| matches!(op, RenderOp::Rule))
            .expect("rule op missing");
        // The rule sits between blank-line separators, on its own line.
        assert!(matches!(&ops[rule_pos - 1], RenderOp::Text { text, .. } if text == "\n"));
        assert!(matches!(&ops[rule_pos + 1], RenderOp::Text { text, .. } if text == "\n\n"));
        let joined: String = texts(&ops).iter().map(|(t, _)| *t).collect();
        assert!(joined.contains("Before."), "{joined}");
        assert!(joined.contains("After."), "{joined}");
    }
    #[test]
    fn inline_code_in_heading_keeps_heading_tag() {
        let ops = parse("# Use `let` now\n");
        assert!(
            texts(&ops).contains(&(
                "let",
                &["body".to_string(), "h1".to_string(), "code".to_string()]
            )),
            "inline code must keep heading tags: {ops:?}"
        );
    }
    #[test]
    fn code_block_is_highlighted_by_language() {
        let ops = parse("```rust\n// hi\nlet s = \"x\"; let n = 42;\n```\n");
        assert!(
            texts(&ops).contains(&(
                "// hi",
                &["codeblock".to_string(), "hl-comment".to_string()]
            )),
            "comment highlight missing: {ops:?}"
        );
        assert!(
            texts(&ops).contains(&("\"x\"", &["codeblock".to_string(), "hl-string".to_string()])),
            "string highlight missing: {ops:?}"
        );
        assert!(
            texts(&ops).contains(&("42", &["codeblock".to_string(), "hl-number".to_string()])),
            "number highlight missing: {ops:?}"
        );
        assert!(
            texts(&ops).contains(&("let", &["codeblock".to_string(), "hl-keyword".to_string()])),
            "keyword highlight missing: {ops:?}"
        );
    }
    #[test]
    fn parse_list_table_and_image() {
        let ops = parse("- one\n- two\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n![alt](pic.png)\n");
        let joined: String = texts(&ops).iter().map(|(t, _)| *t).collect();
        assert!(joined.contains("one") && joined.contains("two"), "{joined}");
        assert!(
            ops.contains(&RenderOp::Table {
                rows: vec![vec!["a".into(), "b".into()], vec!["1".into(), "2".into()],],
            }),
            "ops: {ops:?}"
        );
        assert!(ops
            .iter()
            .any(|op| matches!(op, RenderOp::Image { url } if url == "pic.png")));
    }
}

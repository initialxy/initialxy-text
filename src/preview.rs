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
                    push_text!(&text, vec!["body".into(), "muted".into()]);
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
                    push_text!(&html, vec!["body".into(), "muted".into()]);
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

/// Keyword sets keyed by a Markdown fence alias. The sets are generated
/// from the retained specs and their shared dependencies. Unknown languages
/// still get string/comment/number highlighting, just no keywords.
fn keywords_for(lang: &str) -> &'static [&'static str] {
    crate::language::markdown_keywords(lang)
}

// Lexical scanning helpers. All operate on character slices and return
// bounded ranges; the public renderer below converts them to render ops.
fn delimiter_len_at(chars: &[char], start: usize, delimiter: &str) -> Option<usize> {
    if delimiter.is_empty() {
        return None;
    }
    let len = delimiter.chars().count();
    if start + len > chars.len() {
        return None;
    }
    delimiter
        .chars()
        .enumerate()
        .all(|(offset, expected)| chars[start + offset] == expected)
        .then_some(len)
}

fn block_comment_end(chars: &[char], mut i: usize, start: &str, end: &str, nested: bool) -> usize {
    let start_len = start.chars().count();
    let end_len = end.chars().count();
    let mut depth = 1usize;
    while i < chars.len() {
        if nested && delimiter_len_at(chars, i, start).is_some() {
            depth += 1;
            i += start_len;
            continue;
        }
        if delimiter_len_at(chars, i, end).is_some() {
            depth -= 1;
            i += end_len;
            if depth == 0 {
                return i;
            }
            continue;
        }
        i += 1;
    }
    chars.len()
}

fn raw_string_end(chars: &[char], start: usize, prefixes: &[&str]) -> Option<usize> {
    for prefix in prefixes {
        let Some(prefix_len) = delimiter_len_at(chars, start, prefix) else {
            continue;
        };
        let mut i = start + prefix_len;
        let mut hashes = 0usize;
        while chars.get(i) == Some(&'#') {
            hashes += 1;
            i += 1;
        }
        if chars.get(i) != Some(&'"') {
            continue;
        }
        let mut cursor = i + 1;
        while cursor < chars.len() {
            if chars[cursor] == '"' {
                let mut end = cursor + 1;
                let mut matched = 0usize;
                while matched < hashes && chars.get(end) == Some(&'#') {
                    matched += 1;
                    end += 1;
                }
                if matched == hashes {
                    return Some(end);
                }
            }
            cursor += 1;
        }
        return Some(chars.len());
    }
    None
}

fn triple_string_end(chars: &[char], start: usize, quote: char) -> usize {
    let mut i = start + 3;
    while i + 2 < chars.len() {
        if chars[i] == quote && chars[i + 1] == quote && chars[i + 2] == quote {
            return i + 3;
        }
        i += 1;
    }
    chars.len()
}

fn quoted_string_end(
    chars: &[char],
    start: usize,
    quote: char,
    backslash_escapes: bool,
    doubled_quote_escapes: bool,
) -> usize {
    let mut i = start + 1;
    while i < chars.len() {
        if backslash_escapes && chars[i] == '\\' && i + 1 < chars.len() {
            i += 2;
            continue;
        }
        if chars[i] == quote {
            if doubled_quote_escapes && chars.get(i + 1) == Some(&quote) {
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += 1;
    }
    chars.len()
}

fn rust_lifetime_end(chars: &[char], start: usize) -> Option<usize> {
    if chars.get(start) != Some(&'\'') {
        return None;
    }
    let mut i = start + 1;
    if !chars.get(i).is_some_and(|c| c.is_alphabetic() || *c == '_') {
        return None;
    }
    i += 1;
    while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
        i += 1;
    }
    // A closing quote makes this a character literal, not a lifetime.
    (chars.get(i) != Some(&'\'')).then_some(i)
}

fn scan_number(chars: &[char], start: usize, mode: crate::language::NumberMode) -> usize {
    let mut i = start;
    if mode == crate::language::NumberMode::CDlike
        && chars.get(i) == Some(&'0')
        && i + 1 < chars.len()
    {
        let radix = match chars[i + 1] {
            'x' | 'X' => Some(16),
            'b' | 'B' => Some(2),
            'o' | 'O' => Some(8),
            _ => None,
        };
        if let Some(radix) = radix {
            let mut j = i + 2;
            let mut digits = 0usize;
            while j < chars.len() && (chars[j] == '_' || chars[j].is_digit(radix)) {
                digits += usize::from(chars[j] != '_');
                j += 1;
            }
            if digits > 0 {
                return j;
            }
        }
    }

    let mut digits = 0usize;
    while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '_') {
        digits += usize::from(chars[i] != '_');
        i += 1;
    }
    if digits == 0 {
        return start + 1;
    }
    if chars.get(i) == Some(&'.') && chars.get(i + 1).is_some_and(|c| c.is_ascii_digit()) {
        i += 1;
        while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '_') {
            i += 1;
        }
    }
    if i < chars.len() && matches!(chars[i], 'e' | 'E') {
        let mut exponent = i + 1;
        if matches!(chars.get(exponent), Some('+' | '-')) {
            exponent += 1;
        }
        let mut exponent_digits = 0usize;
        while exponent < chars.len() && (chars[exponent].is_ascii_digit() || chars[exponent] == '_')
        {
            exponent_digits += usize::from(chars[exponent] != '_');
            exponent += 1;
        }
        if exponent_digits > 0 {
            i = exponent;
        }
    }
    i
}

fn keyword_matches(chars: &[char], keyword: &str, case_sensitive: bool) -> bool {
    if case_sensitive {
        chars.iter().copied().eq(keyword.chars())
    } else {
        chars
            .iter()
            .map(|c| c.to_ascii_lowercase())
            .eq(keyword.chars().map(|c| c.to_ascii_lowercase()))
    }
}

fn push_plain_code(ops: &mut Vec<RenderOp>, plain: &mut String) {
    if !plain.is_empty() {
        ops.push(RenderOp::Text {
            text: std::mem::take(plain),
            tags: vec!["codeblock".into()],
        });
    }
}

fn push_styled_code(ops: &mut Vec<RenderOp>, plain: &mut String, text: String, tag: &str) {
    push_plain_code(ops, plain);
    ops.push(RenderOp::Text {
        text,
        tags: vec!["codeblock".into(), tag.into()],
    });
}

/// Highlight a fenced code block into render ops using the language's
/// lexical metadata. The scanner is single-pass and bounded by the block
/// size; unknown languages use the generic fallback rules.
pub fn highlight_code(lang: &str, code: &str) -> Vec<RenderOp> {
    let lexical = crate::language::lexical_for_markdown(lang);
    let keywords = keywords_for(lang);
    let chars: Vec<char> = code.chars().collect();
    let mut ops = Vec::new();
    let mut plain = String::new();
    let mut i = 0usize;

    while i < chars.len() {
        let mut line_comment_len = 0usize;
        for delimiter in lexical.line_comments {
            line_comment_len =
                line_comment_len.max(delimiter_len_at(&chars, i, delimiter).unwrap_or(0));
        }
        if line_comment_len > 0 {
            let start = i;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            push_styled_code(
                &mut ops,
                &mut plain,
                chars[start..i].iter().collect(),
                "hl-comment",
            );
            continue;
        }

        let mut block_comment: Option<(usize, &str, &str)> = None;
        for (start_delimiter, end_delimiter) in lexical.block_comments {
            if let Some(len) = delimiter_len_at(&chars, i, start_delimiter) {
                if block_comment
                    .as_ref()
                    .is_none_or(|(best, _, _)| len > *best)
                {
                    block_comment = Some((len, start_delimiter, end_delimiter));
                }
            }
        }
        if let Some((_, start_delimiter, end_delimiter)) = block_comment {
            let start = i;
            i = block_comment_end(
                &chars,
                i + start_delimiter.chars().count(),
                start_delimiter,
                end_delimiter,
                lexical.nested_block_comments,
            );
            push_styled_code(
                &mut ops,
                &mut plain,
                chars[start..i].iter().collect(),
                "hl-comment",
            );
            continue;
        }

        if lexical.triple_quoted
            && matches!(chars[i], '\'' | '"')
            && chars.get(i + 1) == Some(&chars[i])
            && chars.get(i + 2) == Some(&chars[i])
        {
            let start = i;
            i = triple_string_end(&chars, i, chars[i]);
            push_styled_code(
                &mut ops,
                &mut plain,
                chars[start..i].iter().collect(),
                "hl-string",
            );
            continue;
        }

        if let Some(end) = raw_string_end(&chars, i, lexical.raw_string_prefixes) {
            let start = i;
            i = end;
            push_styled_code(
                &mut ops,
                &mut plain,
                chars[start..i].iter().collect(),
                "hl-string",
            );
            continue;
        }

        if lexical.rust_lifetimes {
            if let Some(end) = rust_lifetime_end(&chars, i) {
                plain.extend(chars[i..end].iter().copied());
                i = end;
                continue;
            }
        }

        if lexical.string_quotes.contains(&chars[i]) {
            let start = i;
            let quote = chars[i];
            i = quoted_string_end(
                &chars,
                i,
                quote,
                lexical.backslash_escapes,
                lexical.doubled_quote_escapes,
            );
            push_styled_code(
                &mut ops,
                &mut plain,
                chars[start..i].iter().collect(),
                "hl-string",
            );
            continue;
        }

        if chars[i].is_ascii_digit() {
            let start = i;
            i = scan_number(&chars, i, lexical.number_mode);
            if i > start {
                push_styled_code(
                    &mut ops,
                    &mut plain,
                    chars[start..i].iter().collect(),
                    "hl-number",
                );
                continue;
            }
        }

        if chars[i].is_alphabetic() || chars[i] == '_' {
            let start = i;
            i += 1;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            if keywords.iter().any(|keyword| {
                keyword_matches(&chars[start..i], keyword, lexical.keywords_case_sensitive)
            }) {
                push_styled_code(
                    &mut ops,
                    &mut plain,
                    chars[start..i].iter().collect(),
                    "hl-keyword",
                );
            } else {
                plain.extend(chars[start..i].iter().copied());
            }
            continue;
        }

        plain.push(chars[i]);
        i += 1;
    }
    push_plain_code(&mut ops, &mut plain);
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
    fn tagged_text(ops: &[RenderOp], tag: &str) -> Vec<String> {
        texts(ops)
            .into_iter()
            .filter(|(_, tags)| tags.iter().any(|candidate| candidate == tag))
            .map(|(text, _)| text.to_string())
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

        for (fence, keyword) in [("typescript", "async"), ("php", "echo"), ("sql", "select")] {
            let ops = parse(&format!("```{fence}\n{keyword} example;\n```\n"));
            assert!(
                texts(&ops).contains(&(
                    keyword,
                    &["codeblock".to_string(), "hl-keyword".to_string()]
                )),
                "{fence} keyword highlight missing: {ops:?}"
            );
        }
    }
    #[test]
    fn c_sql_and_python_comments_follow_language_rules() {
        for language in ["c", "cpp"] {
            let ops = parse(&format!(
                "```{language}\n#include <stdio.h>\n// comment\nint value = 42;\n```\n"
            ));
            let comments = tagged_text(&ops, "hl-comment");
            assert!(comments.contains(&"// comment".to_string()));
            assert!(!comments.iter().any(|text| text.contains("#include")));
        }

        let ops = parse("```sql\n-- comment\nSELECT 'it''s';\n```\n");
        assert!(tagged_text(&ops, "hl-comment").contains(&"-- comment".to_string()));
        assert!(tagged_text(&ops, "hl-string").contains(&"'it''s'".to_string()));
        assert!(tagged_text(&ops, "hl-keyword").contains(&"SELECT".to_string()));

        let ops = parse("```python\n\"\"\"doc\"\"\"\n# comment\n```\n");
        assert!(tagged_text(&ops, "hl-string").contains(&"\"\"\"doc\"\"\"".to_string()));
        assert!(tagged_text(&ops, "hl-comment").contains(&"# comment".to_string()));
    }

    #[test]
    fn rust_raw_strings_and_lifetimes_are_distinguished() {
        let ops = parse("```rust\nlet x: &'static str = r#\"raw # text\"#;\nlet c = 'x';\n```\n");
        let strings = tagged_text(&ops, "hl-string");
        assert!(strings.contains(&"r#\"raw # text\"#".to_string()));
        assert!(strings.contains(&"'x'".to_string()));
        assert!(!strings.iter().any(|text| text.contains("'static")));
    }

    #[test]
    fn keyword_case_and_numeric_boundaries_are_language_aware() {
        let ops = parse("```rust\nlet Let = 123abc;\nlet other = 1..2;\nlet hex = 0xFF;\n```\n");
        let keywords = tagged_text(&ops, "hl-keyword");
        assert!(keywords.contains(&"let".to_string()));
        assert!(!keywords.contains(&"Let".to_string()));
        let numbers = tagged_text(&ops, "hl-number");
        assert!(numbers.contains(&"123".to_string()));
        assert!(numbers.contains(&"0xFF".to_string()));
        assert!(!numbers.iter().any(|text| text.contains("123abc")));
        assert!(!numbers.iter().any(|text| text.contains("1..2")));
    }

    #[test]
    fn unknown_language_uses_generic_fallback() {
        let ops = parse("```unknown\n# comment\n\"text\"\n123abc\n```\n");
        assert!(tagged_text(&ops, "hl-comment").contains(&"# comment".to_string()));
        assert!(tagged_text(&ops, "hl-string").contains(&"\"text\"".to_string()));
        let numbers = tagged_text(&ops, "hl-number");
        assert!(numbers.contains(&"123".to_string()));
        assert!(!numbers.iter().any(|text| text.contains("123abc")));
        assert!(tagged_text(&ops, "hl-keyword").is_empty());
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

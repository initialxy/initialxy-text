//! Pure Markdown parsing into typed documents and render operations.
//! GTK rendering and image decoding live in `preview_view.rs`.

use crate::document::{
    assign_stable_ids, Block, BlockId, BlockKind, CodeBlock, Document, ImageBlock, Inline,
    SourceMap, SourceRange, TableBlock,
};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::ops::Range;

/// One unit of rendered output: a text run with its tag names, or an
/// image to embed. `render_batch` produces these on the worker thread;
/// `preview_view::apply` applies them to the GtkTextBuffer on the main
/// thread. `parse` retains the flat compatibility stream.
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
    /// A horizontal rule, painted full-width by the native backing
    /// decoration layer rather than a fixed run of dashes.
    Rule,
}

/// The operation range belonging to one typed document block. These
/// ranges let the GTK adapter record buffer offsets without adding
/// marker operations to the compatibility `parse()` stream.
#[derive(Debug, PartialEq)]
pub struct RenderedBlock {
    pub id: BlockId,
    pub op_start: usize,
    pub op_end: usize,
}

#[derive(Debug, PartialEq)]
pub struct RenderBatch {
    pub ops: Vec<RenderOp>,
    pub blocks: Vec<RenderedBlock>,
}

impl RenderBatch {
    /// Build a batch for tests and compatibility callers that already
    /// have a flat operation stream. Real parses use `render_batch` so
    /// every typed block retains its identity.
    #[cfg(test)]
    pub fn from_ops(ops: Vec<RenderOp>) -> Self {
        let op_end = ops.len();
        let blocks = (op_end > 0)
            .then_some(RenderedBlock {
                id: BlockId(0),
                op_start: 0,
                op_end,
            })
            .into_iter()
            .collect();
        Self { ops, blocks }
    }
}

struct Flow {
    inlines: Vec<Inline>,
    start: usize,
    end: usize,
}

/// Builds the pure document while retaining the existing event-driven
/// inline behavior. Structural blocks are flushed in source order.
struct DocumentBuilder<'a> {
    document: Document,
    source_map: SourceMap<'a>,
    next_id: u64,
    flow: Option<Flow>,
    current_range: SourceRange,
}

impl<'a> DocumentBuilder<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            document: Document::default(),
            source_map: SourceMap::new(source),
            next_id: 1,
            flow: None,
            current_range: SourceRange::default(),
        }
    }

    fn set_range(&mut self, range: Range<usize>) {
        self.current_range = self.source_map.range(range);
    }

    fn push_inline(
        &mut self,
        text: String,
        tags: Vec<String>,
        link: Option<String>,
        source_range: SourceRange,
    ) {
        if text.is_empty() {
            return;
        }
        let flow = self.flow.get_or_insert_with(|| Flow {
            inlines: Vec::new(),
            start: source_range.start,
            end: source_range.end,
        });
        flow.start = flow.start.min(source_range.start);
        flow.end = flow.end.max(source_range.end);
        flow.inlines.push(Inline {
            text,
            tags,
            link,
            source_range,
        });
    }

    fn push_generated(&mut self, text: String, tags: Vec<String>) {
        let point = self.current_range.end;
        self.push_inline(
            text,
            tags,
            None,
            SourceRange {
                start: point,
                end: point,
            },
        );
    }

    fn finish_flow(&mut self) {
        let Some(flow) = self.flow.take() else {
            return;
        };
        if flow.inlines.is_empty() {
            return;
        }
        let id = BlockId(self.next_id);
        self.next_id += 1;
        self.document.blocks.push(Block {
            id,
            source_range: SourceRange {
                start: flow.start,
                end: flow.end,
            },
            kind: BlockKind::Text {
                inlines: flow.inlines,
            },
        });
    }

    fn push_block(&mut self, source_range: SourceRange, kind: BlockKind) {
        self.finish_flow();
        let id = BlockId(self.next_id);
        self.next_id += 1;
        self.document.blocks.push(Block {
            id,
            source_range,
            kind,
        });
    }

    fn finish(mut self) -> Document {
        self.finish_flow();
        assign_stable_ids(&mut self.document);
        self.document
    }
}

/// Convert a typed document to flat operations plus per-block ranges.
/// The operation stream remains compatible with the existing renderer;
/// the ranges let it derive buffer anchors for scroll restoration.
pub fn render_batch(document: &Document) -> RenderBatch {
    let mut ops = Vec::new();
    let mut blocks = Vec::new();
    for block in &document.blocks {
        let op_start = ops.len();
        match &block.kind {
            BlockKind::Text { inlines } => {
                for inline in inlines {
                    if let Some(url) = &inline.link {
                        ops.push(RenderOp::Link {
                            url: url.clone(),
                            text: inline.text.clone(),
                            tags: inline.tags.clone(),
                        });
                    } else {
                        ops.push(RenderOp::Text {
                            text: inline.text.clone(),
                            tags: inline.tags.clone(),
                        });
                    }
                }
            }
            BlockKind::Code(code) => {
                if code.text.is_empty() {
                    // Preserve an explicit zero-width code block so the
                    // native decoration layer can draw an empty fence.
                    ops.push(RenderOp::Text {
                        text: String::new(),
                        tags: vec!["codeblock".into()],
                    });
                } else {
                    ops.extend(highlight_code(&code.language, &code.text));
                }
            }
            BlockKind::Rule => ops.push(RenderOp::Rule),
            BlockKind::Table(table) => {
                if !table.rows.is_empty() {
                    ops.push(RenderOp::Table {
                        rows: table.rows.clone(),
                    });
                }
            }
            BlockKind::Image(image) => ops.push(RenderOp::Image {
                url: image.url.clone(),
            }),
        }
        blocks.push(RenderedBlock {
            id: block.id,
            op_start,
            op_end: ops.len(),
        });
    }
    RenderBatch { ops, blocks }
}

/// Compatibility adapter for callers that only need the flat stream.
pub fn render_document(document: &Document) -> Vec<RenderOp> {
    render_batch(document).ops
}

/// Parse markdown into render ops. Pure: no GTK, safe off-thread.
/// Retained as the compatibility API for existing callers and tests.
#[allow(dead_code)]
pub fn parse(markdown: &str) -> Vec<RenderOp> {
    render_document(&parse_document(markdown))
}

/// Parse markdown into the pure typed document model.
pub fn parse_document(markdown: &str) -> Document {
    let opts = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_HEADING_ATTRIBUTES
        | Options::ENABLE_SMART_PUNCTUATION;
    let parser = Parser::new_ext(markdown, opts).into_offset_iter();
    let mut builder = DocumentBuilder::new(markdown);
    let mut code_start = 0;
    let mut table_start = 0;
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
                let range = builder.current_range;
                builder.push_inline(t, $tags, None, range);
            }
        }};
    }
    macro_rules! push_generated {
        ($text:expr, $tags:expr) => {{
            let t: String = $text.to_string();
            if !t.is_empty() {
                at_line_start = t.ends_with('\n');
                builder.push_generated(t, $tags);
            }
        }};
    }
    macro_rules! push_active {
        ($text:expr) => {{
            let t: String = $text.to_string();
            if !t.is_empty() {
                at_line_start = t.ends_with('\n');
                let range = builder.current_range;
                builder.push_inline(t, active.clone(), link_url.clone(), range);
            }
        }};
    }

    for (event, range) in parser {
        builder.set_range(range);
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
                    builder.finish_flow();
                    code_start = builder.current_range.start;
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
                    builder.finish_flow();
                    table_start = builder.current_range.start;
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
                    push_generated!("\n\n", vec!["body".into()]);
                    builder.finish_flow();
                }
                TagEnd::Paragraph => {
                    if !in_table {
                        push_generated!("\n\n", vec!["body".into()]);
                        builder.finish_flow();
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
                    let language = std::mem::take(&mut code_lang);
                    let range = SourceRange {
                        start: code_start,
                        end: builder.current_range.end,
                    };
                    builder.push_block(
                        range,
                        BlockKind::Code(CodeBlock {
                            language,
                            text: code,
                        }),
                    );
                    // One newline: the code text already ends with
                    // its own trailing newline, so this yields a
                    // single blank line below the box, matching the
                    // single blank line above it.
                    push_generated!("\n", vec!["body".into()]);
                }
                TagEnd::List(_) => {
                    list_depth = list_depth.saturating_sub(1);
                    push_generated!("\n", vec!["body".into()]);
                }
                TagEnd::Item => {
                    push_generated!("\n", vec!["body".into()]);
                }
                TagEnd::BlockQuote(_) => {
                    active.pop();
                    push_generated!("\n\n", vec!["body".into()]);
                }
                TagEnd::Link => {
                    active.pop();
                    link_url = None;
                }
                TagEnd::Image => {
                    let url = image_url.take().unwrap_or_default();
                    active.pop();
                    if !in_table {
                        let range = builder.current_range;
                        builder.push_block(range, BlockKind::Image(ImageBlock { url }));
                    }
                }
                TagEnd::Table => {
                    flush_table_row(&mut table_rows, &mut table_cells);
                    in_table = false;
                    let rows = std::mem::take(&mut table_rows);
                    if !rows.is_empty() {
                        let range = SourceRange {
                            start: table_start,
                            end: builder.current_range.end,
                        };
                        builder.push_block(range, BlockKind::Table(TableBlock { rows }));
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
                        push_generated!("• ", vec!["body".into()]);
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
                    let range = builder.current_range;
                    let link = link_url.clone();
                    if link.is_none() && !text.is_empty() {
                        at_line_start = text.ends_with('\n');
                    }
                    builder.push_inline(text.to_string(), tags, link, range);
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
                push_generated!("\n", vec!["body".into()]);
                let range = builder.current_range;
                builder.push_block(range, BlockKind::Rule);
                push_generated!("\n\n", vec!["body".into()]);
            }
            Event::TaskListMarker(checked) => {
                let marker = if checked { "[x] " } else { "[ ] " };
                if in_table {
                    append_table_cell(&mut table_cells, marker);
                } else {
                    push_generated!(marker, vec!["body".into()]);
                }
            }
            Event::FootnoteReference(_) => {}
            _ => {}
        }
    }
    builder.finish()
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

fn verbatim_string_end(chars: &[char], start: usize, prefixes: &[&str]) -> Option<usize> {
    for prefix in prefixes {
        let Some(prefix_len) = delimiter_len_at(chars, start, prefix) else {
            continue;
        };
        let quote = start + prefix_len;
        if chars.get(quote) != Some(&'"') {
            continue;
        }
        let mut i = quote + 1;
        while i < chars.len() {
            if chars[i] == '"' {
                if chars.get(i + 1) == Some(&'"') {
                    i += 2;
                    continue;
                }
                return Some(i + 1);
            }
            i += 1;
        }
        return Some(chars.len());
    }
    None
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
        if let Some((block_len, start_delimiter, end_delimiter)) = block_comment {
            // A long comment such as Lua's --[[ ... ]] starts with the
            // line-comment delimiter too. Prefer the longer delimiter.
            if line_comment_len == 0 || block_len > line_comment_len {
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

        if let Some(end) = verbatim_string_end(&chars, i, lexical.verbatim_string_prefixes) {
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

        if lexical.raw_string_quotes.contains(&chars[i]) {
            let start = i;
            i = quoted_string_end(&chars, i, chars[i], false, false);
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
    fn find_code(document: &Document) -> (&Block, &CodeBlock) {
        document
            .blocks
            .iter()
            .find_map(|block| match &block.kind {
                BlockKind::Code(code) => Some((block, code)),
                _ => None,
            })
            .expect("code block")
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
    fn additional_language_lexical_rules() {
        let go = parse("```go\n// comment\nvar s = `raw // text`\nvar n = 0x2a\n```\n");
        assert!(tagged_text(&go, "hl-comment").contains(&"// comment".to_string()));
        assert!(tagged_text(&go, "hl-string").contains(&"`raw // text`".to_string()));
        assert!(!tagged_text(&go, "hl-comment")
            .iter()
            .any(|text| text.contains("raw //")));
        assert!(tagged_text(&go, "hl-number").contains(&"0x2a".to_string()));

        let java = parse("```java\n# not a comment\nclass Example {}\n```\n");
        assert!(!tagged_text(&java, "hl-comment")
            .iter()
            .any(|text| text.contains("# not")));

        let lua = parse("```lua\n-- line\n--[[ long\ncomment ]]\nlocal x = 8 // 2\n```\n");
        let lua_comments = tagged_text(&lua, "hl-comment");
        assert!(lua_comments.contains(&"-- line".to_string()));
        assert!(lua_comments.contains(&"--[[ long\ncomment ]]".to_string()));
        assert!(!lua_comments.iter().any(|text| text.contains("// 2")));

        let haskell =
            parse("```haskell\n-- line\n{- outer {- inner -} outer -}\nfoo' = \"text\"\n```\n");
        assert!(tagged_text(&haskell, "hl-comment")
            .contains(&"{- outer {- inner -} outer -}".to_string()));
        assert!(tagged_text(&haskell, "hl-string").contains(&"\"text\"".to_string()));
        assert!(!tagged_text(&haskell, "hl-string")
            .iter()
            .any(|text| text.contains("foo'")));
    }

    #[test]
    fn curated_json_rules_are_strict() {
        let ops = parse(
            "```json\n// not a comment\n# not a comment\n'not a string' \"ok\" NULL null 0x2a\n```\n",
        );
        assert!(tagged_text(&ops, "hl-comment").is_empty());
        let strings = tagged_text(&ops, "hl-string");
        assert!(strings.contains(&"\"ok\"".to_string()));
        assert!(!strings.iter().any(|text| text.contains("not a string")));
        let keywords = tagged_text(&ops, "hl-keyword");
        assert!(keywords.contains(&"null".to_string()));
        assert!(!keywords.iter().any(|text| text == "NULL"));
        assert!(!tagged_text(&ops, "hl-number")
            .iter()
            .any(|text| text.contains("0x2a")));
    }

    #[test]
    fn curated_ruby_keywords_are_case_sensitive() {
        let ops = parse("```ruby\n# comment\ndef value\nDef other\n\"text\"\n```\n");
        assert!(tagged_text(&ops, "hl-comment").contains(&"# comment".to_string()));
        let keywords = tagged_text(&ops, "hl-keyword");
        assert!(keywords.contains(&"def".to_string()));
        assert!(!keywords.contains(&"Def".to_string()));
        assert!(tagged_text(&ops, "hl-string").contains(&"\"text\"".to_string()));
    }

    #[test]
    fn curated_csharp_verbatim_strings_keep_doubled_quotes() {
        let ops = parse(
            "```csharp\nvar text = @\"a \"\"quoted\"\" // value\";\nvar other = $@\"x \"\"y\"\"\";\nvar third = @$\"z\";\n```\n",
        );
        let strings = tagged_text(&ops, "hl-string");
        assert!(strings.contains(&"@\"a \"\"quoted\"\" // value\"".to_string()));
        assert!(strings.contains(&"$@\"x \"\"y\"\"\"".to_string()));
        assert!(strings.contains(&"@$\"z\"".to_string()));
        assert!(!tagged_text(&ops, "hl-comment")
            .iter()
            .any(|text| text.contains("// value")));
    }

    #[test]
    fn unicode_tokens_keep_character_boundaries() {
        let ops = parse("```rust\nlet 🦀 = 0x2a; // 🦀\n```\n");
        assert!(tagged_text(&ops, "hl-keyword").contains(&"let".to_string()));
        assert!(tagged_text(&ops, "hl-number").contains(&"0x2a".to_string()));
        assert!(tagged_text(&ops, "hl-comment").contains(&"// 🦀".to_string()));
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
    fn document_has_explicit_blocks_and_deterministic_ids() {
        let markdown = "Before\n\n```unknown\none\ntwo\n```\n\n---\n\nAfter\n";
        let document = parse_document(markdown);
        let (_, code) = find_code(&document);
        assert_eq!(code.language, "unknown");
        assert_eq!(code.text, "one\ntwo\n");
        assert!(document
            .blocks
            .iter()
            .any(|block| { matches!(block.kind, BlockKind::Rule) }));

        let ids: Vec<BlockId> = document.blocks.iter().map(|block| block.id).collect();
        let unique: std::collections::BTreeSet<BlockId> = ids.iter().copied().collect();
        assert_eq!(ids.len(), unique.len());
        for block in &document.blocks {
            assert!(document
                .block(block.id)
                .is_some_and(|found| found.id == block.id));
            assert!(block.source_range.start <= block.source_range.end);
            assert!(block.source_range.end <= markdown.chars().count());
        }
        assert_eq!(document, parse_document(markdown));
    }

    #[test]
    fn insertion_before_keeps_unchanged_block_ids() {
        let original = parse_document("Intro\n\n```rust\nlet crab = 1;\n```\n\nAfter\n");
        let edited = parse_document(
            "A new paragraph before everything.\n\nIntro\n\n```rust\nlet crab = 1;\n```\n\nAfter\n",
        );
        let (original_block, _) = find_code(&original);
        let (edited_block, _) = find_code(&edited);
        assert_eq!(original_block.id, edited_block.id);
        assert_ne!(original_block.source_range, edited_block.source_range);
    }

    #[test]
    fn code_model_covers_empty_indented_and_multiline_blocks() {
        for (markdown, expected, language) in [
            ("```\n```\n", "", ""),
            ("    indented\n    text\n", "indented\ntext\n", ""),
            ("```unknown\none\ntwo\n```\n", "one\ntwo\n", "unknown"),
        ] {
            let document = parse_document(markdown);
            let (_, code) = find_code(&document);
            assert_eq!(code.text, expected, "markdown: {markdown:?}");
            assert_eq!(code.language, language, "markdown: {markdown:?}");
            let _ = render_document(&document);
        }
    }

    #[test]
    fn rules_are_explicit_at_document_boundaries() {
        for (markdown, expected) in [("---\n", 1), ("---\n\n***\n", 2)] {
            let document = parse_document(markdown);
            let rules: Vec<&Block> = document
                .blocks
                .iter()
                .filter(|block| matches!(block.kind, BlockKind::Rule))
                .collect();
            assert_eq!(rules.len(), expected, "markdown: {markdown:?}");
            for rule in rules {
                assert!(rule.source_range.start <= rule.source_range.end);
                assert!(rule.source_range.end <= markdown.chars().count());
            }
            assert_eq!(
                render_document(&document)
                    .iter()
                    .filter(|op| matches!(op, RenderOp::Rule))
                    .count(),
                expected
            );
        }
    }

    #[test]
    fn unicode_ranges_and_unchanged_block_anchors_are_stable() {
        let markdown = "Hello 🦀\n\n```rust\nlet crab = '🦀';\n```\n\nAfter 🦀\n";
        let document = parse_document(markdown);
        let (code_block, _) = find_code(&document);
        let fence_start = markdown.find("```rust").unwrap();
        let fence_end = markdown.rfind("```").unwrap() + 3;
        assert_eq!(
            code_block.source_range.start,
            markdown[..fence_start].chars().count()
        );
        assert_eq!(
            code_block.source_range.end,
            markdown[..fence_end].chars().count()
        );

        let inline = document
            .blocks
            .iter()
            .flat_map(|block| match &block.kind {
                BlockKind::Text { inlines } => inlines.as_slice(),
                _ => &[],
            })
            .find(|inline| inline.text.contains("Hello"))
            .expect("Unicode text inline");
        assert_eq!(inline.source_range.start, 0);
        assert_eq!(
            inline.source_range.end,
            markdown[..inline.text.len()].chars().count()
        );

        let extended = parse_document(&format!("{markdown}\nNew paragraph.\n"));
        let (extended_code, _) = find_code(&extended);
        assert_eq!(extended_code.id, code_block.id);
        assert_eq!(extended_code.source_range, code_block.source_range);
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

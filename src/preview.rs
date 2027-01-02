//! Pure Markdown parsing into typed documents and render operations.
//! GTK rendering and image decoding live in `preview_view.rs`.

use crate::document::{
    assign_stable_ids, Block, BlockId, BlockKind, CodeBlock, Document, HeadingBlock, HeadingLevel,
    ImageBlock, Inline, QuoteBlock, SourceMap, SourceRange, TableBlock, TableCell,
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
        alt: String,
    },
    /// A complete GFM table, ready for native GTK grid rendering.
    Table {
        rows: Vec<Vec<TableCell>>,
    },
    /// A horizontal rule, painted full-width by the native backing
    /// decoration layer rather than a fixed run of dashes.
    Rule,
    /// Enter a typed quote container. The view records the corresponding
    /// buffer range and paints its decoration after all child ops.
    QuoteStart {
        id: BlockId,
        depth: usize,
    },
    QuoteEnd {
        id: BlockId,
    },
}

/// The operation range belonging to one typed document block. These
/// ranges let the GTK adapter record buffer offsets without adding
/// marker operations to the compatibility `parse()` stream.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderedBlock {
    pub id: BlockId,
    pub op_start: usize,
    pub op_end: usize,
    pub heading_slug: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct RenderBatch {
    pub ops: Vec<RenderOp>,
    /// Top-level blocks whose ops are applied by the view.
    pub blocks: Vec<RenderedBlock>,
    /// Every block, including nested quote children, in source order for
    /// anchor/range lookup and innermost-first scroll restoration.
    pub anchor_blocks: Vec<RenderedBlock>,
}

impl RenderBatch {
    /// Build a batch from a flat operation stream. Real parses use
    /// `render_batch` so every typed block retains its identity.
    pub fn from_ops(ops: Vec<RenderOp>) -> Self {
        let op_end = ops.len();
        let blocks: Vec<RenderedBlock> = (op_end > 0)
            .then_some(RenderedBlock {
                id: BlockId(0),
                op_start: 0,
                op_end,
                heading_slug: None,
            })
            .into_iter()
            .collect();
        let anchor_blocks = blocks.clone();
        Self {
            ops,
            blocks,
            anchor_blocks,
        }
    }
}

struct Flow {
    inlines: Vec<Inline>,
    start: usize,
    end: usize,
}

struct ListContext {
    /// `Some(next)` is an ordered list; `None` is unordered.
    next_ordered: Option<u64>,
}

struct QuoteContext {
    start: SourceRange,
    children: Vec<Block>,
}

impl ListContext {
    fn next_marker(&mut self) -> String {
        match self.next_ordered {
            Some(next) => {
                self.next_ordered = Some(next.saturating_add(1));
                format!("{next}. ")
            }
            None => "• ".into(),
        }
    }
}

/// Builds the pure document while retaining the existing event-driven
/// inline behavior. Structural blocks are flushed in source order.
struct DocumentBuilder<'a> {
    document: Document,
    source_map: SourceMap<'a>,
    next_id: u64,
    flow: Option<Flow>,
    current_range: SourceRange,
    heading_level: Option<HeadingLevel>,
    /// While `Some`, inline events belong to the current table cell rather
    /// than to a document-level text block.
    table_cell: Option<Vec<Inline>>,
    quote_stack: Vec<QuoteContext>,
}

impl<'a> DocumentBuilder<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            document: Document::default(),
            source_map: SourceMap::new(source),
            next_id: 1,
            flow: None,
            current_range: SourceRange::default(),
            heading_level: None,
            table_cell: None,
            quote_stack: Vec::new(),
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
        let inline = Inline {
            text,
            tags,
            link,
            source_range,
        };
        if let Some(inlines) = self.table_cell.as_mut() {
            inlines.push(inline);
            return;
        }
        let flow = self.flow.get_or_insert_with(|| Flow {
            inlines: Vec::new(),
            start: source_range.start,
            end: source_range.end,
        });
        flow.start = flow.start.min(source_range.start);
        flow.end = flow.end.max(source_range.end);
        flow.inlines.push(inline);
    }

    fn push_generated_at(&mut self, text: String, tags: Vec<String>, point: usize) {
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

    fn push_generated(&mut self, text: String, tags: Vec<String>) {
        let point = self.current_range.end;
        self.push_generated_at(text, tags, point);
    }

    fn push_block_to_container(&mut self, block: Block) {
        if let Some(quote) = self.quote_stack.last_mut() {
            quote.children.push(block);
        } else {
            self.document.blocks.push(block);
        }
    }

    fn start_quote(&mut self) {
        self.finish_flow();
        self.quote_stack.push(QuoteContext {
            start: self.current_range,
            children: Vec::new(),
        });
    }

    fn end_quote(&mut self) {
        self.finish_flow();
        let Some(context) = self.quote_stack.pop() else {
            return;
        };
        let block = Block {
            id: BlockId(self.next_id),
            source_range: SourceRange {
                start: context.start.start,
                end: self.current_range.end,
            },
            kind: BlockKind::Quote(QuoteBlock {
                children: context.children,
            }),
        };
        self.next_id += 1;
        self.push_block_to_container(block);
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
        let kind = match self.heading_level {
            Some(level) => BlockKind::Heading(HeadingBlock {
                level,
                inlines: flow.inlines,
                slug: String::new(),
            }),
            None => BlockKind::Text {
                inlines: flow.inlines,
            },
        };
        self.push_block_to_container(Block {
            id,
            source_range: SourceRange {
                start: flow.start,
                end: flow.end,
            },
            kind,
        });
    }

    fn push_block(&mut self, source_range: SourceRange, kind: BlockKind) {
        self.finish_flow();
        let id = BlockId(self.next_id);
        self.next_id += 1;
        self.push_block_to_container(Block {
            id,
            source_range,
            kind,
        });
    }

    fn finish(mut self) -> Document {
        while !self.quote_stack.is_empty() {
            self.end_quote();
        }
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
    let mut anchor_blocks = Vec::new();
    for block in &document.blocks {
        blocks.push(render_block(block, &mut ops, &mut anchor_blocks, 0));
    }
    // render_block visits children before their parent. Restore source
    // order so the view's reverse containing-block search selects the
    // innermost nested quote rather than its outer container.
    anchor_blocks.sort_by_key(|block| (block.op_start, std::cmp::Reverse(block.op_end)));
    RenderBatch {
        ops,
        blocks,
        anchor_blocks,
    }
}

fn render_block(
    block: &Block,
    ops: &mut Vec<RenderOp>,
    anchor_blocks: &mut Vec<RenderedBlock>,
    depth: usize,
) -> RenderedBlock {
    let op_start = ops.len();
    match &block.kind {
        BlockKind::Text { inlines } | BlockKind::Heading(HeadingBlock { inlines, .. }) => {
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
        BlockKind::Quote(quote) => {
            ops.push(RenderOp::QuoteStart {
                id: block.id,
                depth: depth + 1,
            });
            for child in &quote.children {
                render_block(child, ops, anchor_blocks, depth + 1);
            }
            ops.push(RenderOp::QuoteEnd { id: block.id });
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
                let lexical = if code.fenced {
                    crate::language::lexical_for_markdown(&code.language)
                } else {
                    &crate::language::GENERIC_LEXICAL
                };
                ops.extend(highlight_code_with_lexical(
                    &code.language,
                    &code.text,
                    lexical,
                ));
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
            alt: image.alt.clone(),
        }),
    }
    let rendered = RenderedBlock {
        id: block.id,
        op_start,
        op_end: ops.len(),
        heading_slug: match &block.kind {
            BlockKind::Heading(heading) => Some(heading.slug.clone()),
            _ => None,
        },
    };
    anchor_blocks.push(rendered.clone());
    rendered
}

/// Compatibility adapter for callers that only need the flat stream.
pub fn render_document(document: &Document) -> Vec<RenderOp> {
    // Structural quote markers are an implementation detail of the typed
    // render batch. Keep the historical flat parse() stream compatible.
    render_batch(document)
        .ops
        .into_iter()
        .filter(|op| !matches!(op, RenderOp::QuoteStart { .. } | RenderOp::QuoteEnd { .. }))
        .collect()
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
    // A stack keeps independent counters for nested lists.
    let mut lists: Vec<ListContext> = Vec::new();
    let mut in_table = false;
    let mut table_cells: Vec<TableCell> = Vec::new();
    let mut table_rows: Vec<Vec<TableCell>> = Vec::new();
    let mut link_url: Option<String> = None;
    let mut current_image: Option<ImageBlock> = None;
    // Code blocks accumulate raw text so the whole block can be
    // syntax-highlighted on End instead of streaming plain text ops.
    let mut in_code_block = false;
    let mut code_lang = String::new();
    let mut code_fenced = false;
    let mut code_buf = String::new();

    macro_rules! push_text {
        ($text:expr, $tags:expr) => {{
            let t: String = $text.to_string();
            if !t.is_empty() {
                let range = builder.current_range;
                builder.push_inline(t, $tags, None, range);
            }
        }};
    }
    macro_rules! push_generated {
        ($text:expr, $tags:expr) => {{
            let t: String = $text.to_string();
            if !t.is_empty() {
                builder.push_generated(t, $tags);
            }
        }};
    }
    macro_rules! push_active {
        ($text:expr) => {{
            let t: String = $text.to_string();
            if !t.is_empty() {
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
                    let (tag, heading_level) = match level {
                        pulldown_cmark::HeadingLevel::H1 => ("h1", HeadingLevel::H1),
                        pulldown_cmark::HeadingLevel::H2 => ("h2", HeadingLevel::H2),
                        pulldown_cmark::HeadingLevel::H3 => ("h3", HeadingLevel::H3),
                        _ => ("h4", HeadingLevel::H4),
                    };
                    builder.heading_level = Some(heading_level);
                    active.push(tag.into());
                }
                Tag::Emphasis => active.push("italic".into()),
                Tag::Strong => active.push("bold".into()),
                Tag::Strikethrough => active.push("strike".into()),
                Tag::CodeBlock(kind) => {
                    builder.finish_flow();
                    code_start = builder.current_range.start;
                    in_code_block = true;
                    code_fenced = matches!(&kind, pulldown_cmark::CodeBlockKind::Fenced(_));
                    code_lang = match &kind {
                        pulldown_cmark::CodeBlockKind::Fenced(info) => {
                            info.split_whitespace().next().unwrap_or("").to_string()
                        }
                        pulldown_cmark::CodeBlockKind::Indented => String::new(),
                    };
                    code_buf.clear();
                    active.push("codeblock".into());
                }
                Tag::List(start) => {
                    lists.push(ListContext {
                        next_ordered: start,
                    });
                }
                Tag::Item => {
                    if let Some(list) = lists.last_mut() {
                        let point = builder.current_range.start;
                        builder.push_generated_at(list.next_marker(), vec!["body".into()], point);
                    }
                }
                Tag::BlockQuote(_) => {
                    builder.start_quote();
                    active.push("quote".into());
                }
                Tag::Link { dest_url, .. } => {
                    link_url = Some(dest_url.to_string());
                    active.push("link".into());
                }
                Tag::Image { dest_url, .. } => {
                    // Collect alt text for accessibility and placeholders,
                    // but do not turn it into visible preview prose. The
                    // event branches below retain alt-text bookkeeping.
                    current_image = Some(ImageBlock {
                        url: dest_url.to_string(),
                        alt: String::new(),
                    });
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
                    builder.table_cell = Some(Vec::new());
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
                    builder.heading_level = None;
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
                            fenced: code_fenced,
                        }),
                    );
                    code_fenced = false;
                    // One newline: the code text already ends with
                    // its own trailing newline, so this yields a
                    // single blank line below the box, matching the
                    // single blank line above it.
                    push_generated!("\n", vec!["body".into()]);
                }
                TagEnd::List(_) => {
                    lists.pop();
                    push_generated!("\n", vec!["body".into()]);
                }
                TagEnd::Item => {
                    push_generated!("\n", vec!["body".into()]);
                }
                TagEnd::BlockQuote(_) => {
                    active.pop();
                    // Paragraph ends already provide separators between
                    // quote children. Add one only for a trailing inline
                    // flow, then close the typed quote container.
                    if builder.flow.is_some() {
                        push_generated!("\n\n", vec!["body".into()]);
                    }
                    builder.end_quote();
                }
                TagEnd::Link => {
                    active.pop();
                    link_url = None;
                }
                TagEnd::Image => {
                    if let Some(image) = current_image.take() {
                        if !in_table {
                            let range = builder.current_range;
                            builder.push_block(range, BlockKind::Image(image));
                        }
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
                TagEnd::TableCell => {
                    if let Some(inlines) = builder.table_cell.take() {
                        table_cells.push(TableCell { inlines });
                    }
                }
                TagEnd::FootnoteDefinition => {}
                TagEnd::HtmlBlock => {}
                TagEnd::MetadataBlock(_) => {}
                _ => {}
            },
            Event::Text(text) => {
                if in_code_block {
                    code_buf.push_str(&text);
                } else if in_table {
                    push_active!(&text);
                } else if let Some(image) = current_image.as_mut() {
                    image.alt.push_str(&text);
                } else {
                    push_active!(&text);
                }
            }
            Event::Code(text) => {
                if in_table {
                    let mut tags = active.clone();
                    tags.push("code".into());
                    let range = builder.current_range;
                    let link = link_url.clone();
                    builder.push_inline(text.to_string(), tags, link, range);
                } else if let Some(image) = current_image.as_mut() {
                    image.alt.push_str(&text);
                } else {
                    // Keep the enclosing tags (heading/bold/...) so inline
                    // code inherits their size/weight instead of resetting
                    // to the plain `code` tag's defaults.
                    let mut tags = active.clone();
                    tags.push("code".into());
                    let range = builder.current_range;
                    let link = link_url.clone();
                    builder.push_inline(text.to_string(), tags, link, range);
                }
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                if in_table {
                    push_text!(&html, vec!["body".into(), "muted".into()]);
                } else if let Some(image) = current_image.as_mut() {
                    image.alt.push_str(&html);
                } else {
                    push_text!(&html, vec!["body".into(), "muted".into()]);
                }
            }
            Event::SoftBreak => {
                if in_table {
                    push_active!(" ");
                } else if let Some(image) = current_image.as_mut() {
                    image.alt.push(' ');
                } else {
                    push_active!(" ");
                }
            }
            Event::HardBreak => {
                if in_table {
                    push_active!("\n");
                } else if let Some(image) = current_image.as_mut() {
                    image.alt.push(' ');
                } else {
                    push_active!("\n");
                }
            }
            Event::Rule => {
                // The prefix newline is tagged as the rule's own line. The
                // preceding block already supplies the separator above it;
                // emit only one separator below it so both sides have the
                // same blank-line count.
                push_generated!("\n", vec!["body".into()]);
                let range = builder.current_range;
                builder.push_block(range, BlockKind::Rule);
                push_generated!("\n", vec!["body".into()]);
            }
            Event::TaskListMarker(checked) => {
                let marker = if checked { "[x] " } else { "[ ] " };
                push_generated!(marker, vec!["body".into()]);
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
    highlight_code_with_lexical(lang, code, crate::language::lexical_for_markdown(lang))
}

fn highlight_code_with_lexical(
    lang: &str,
    code: &str,
    lexical: &'static crate::language::LexicalSpec,
) -> Vec<RenderOp> {
    if !lexical.tokenize {
        return if code.is_empty() {
            Vec::new()
        } else {
            vec![RenderOp::Text {
                text: code.to_string(),
                tags: vec!["codeblock".into()],
            }]
        };
    }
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

fn flush_table_row(rows: &mut Vec<Vec<TableCell>>, cells: &mut Vec<TableCell>) {
    if !cells.is_empty() {
        rows.push(std::mem::take(cells));
    }
}

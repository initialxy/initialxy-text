//! Pure Markdown document values shared by parsing and rendering.
//!
//! Source ranges use character offsets, matching GTK text-buffer offsets.
//! Generated inline markers have a zero-width range at their insertion point.

use pulldown_cmark::Options;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::ops::Range;

/// Parser options shared by the preview and spellcheck walks. The
/// two parsers deliberately differ only in smart punctuation: the
/// preview enables it for display, spellcheck must keep exact source
/// ranges (see `spellcheck::prose_words`). Starting both from this
/// base keeps every other extension in lock-step.
pub fn parser_base_options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_HEADING_ATTRIBUTES
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockId(pub u64);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SourceRange {
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inline {
    pub text: String,
    pub tags: Vec<String>,
    pub link: Option<String>,
    pub source_range: SourceRange,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeBlock {
    pub language: String,
    pub text: String,
    /// Whether this block came from a fenced code block. Indented blocks
    /// retain the generic fallback because they have no fence info string.
    pub fenced: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableCell {
    pub inlines: Vec<Inline>,
}

impl From<&str> for TableCell {
    fn from(text: &str) -> Self {
        Self::from_text(text)
    }
}

impl TableCell {
    /// Plain text is retained for compatibility with simple table clients.
    /// Renderers should use `inlines` to preserve links and semantic styles.
    pub fn text(&self) -> String {
        self.inlines
            .iter()
            .map(|inline| inline.text.as_str())
            .collect()
    }

    pub fn from_text(text: &str) -> Self {
        let inlines = (!text.is_empty())
            .then(|| Inline {
                text: text.to_string(),
                tags: vec!["body".into()],
                link: None,
                source_range: SourceRange::default(),
            })
            .into_iter()
            .collect();
        Self { inlines }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableBlock {
    pub rows: Vec<Vec<TableCell>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HeadingLevel {
    H1,
    H2,
    H3,
    H4,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadingBlock {
    pub level: HeadingLevel,
    pub inlines: Vec<Inline>,
    /// GitHub/VS Code-style fragment, assigned after parsing so duplicate
    /// headings receive deterministic suffixes.
    pub slug: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuoteBlock {
    pub children: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageBlock {
    pub url: String,
    /// Alt text is metadata for accessibility and failure placeholders;
    /// successful images do not emit it as visible prose.
    pub alt: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlockKind {
    /// A run of inline content. Newlines and list markers are explicit
    /// inline values, so the render adapter does not infer block spacing.
    Text {
        inlines: Vec<Inline>,
    },
    Heading(HeadingBlock),
    Quote(QuoteBlock),
    Code(CodeBlock),
    Rule,
    Table(TableBlock),
    Image(ImageBlock),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub id: BlockId,
    pub source_range: SourceRange,
    pub kind: BlockKind,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Document {
    pub blocks: Vec<Block>,
}

impl Document {
    pub fn block(&self, id: BlockId) -> Option<&Block> {
        fn find(blocks: &[Block], id: BlockId) -> Option<&Block> {
            for block in blocks {
                if block.id == id {
                    return Some(block);
                }
                if let BlockKind::Quote(quote) = &block.kind {
                    if let Some(found) = find(&quote.children, id) {
                        return Some(found);
                    }
                }
            }
            None
        }
        find(&self.blocks, id)
    }
}

/// Assign content-derived identities after parsing. Source ranges are
/// deliberately excluded: inserting text before a block moves its range
/// without changing the block's identity. Occurrence suffixes keep
/// repeated blocks unique without making ordinary edits renumber them.
pub(crate) fn assign_stable_ids(document: &mut Document) {
    let mut occurrences = BTreeMap::<u64, u64>::new();
    let mut used = BTreeSet::<u64>::new();
    assign_block_ids(&mut document.blocks, &mut occurrences, &mut used);
    assign_heading_slugs(document);
}

fn assign_block_ids(
    blocks: &mut [Block],
    occurrences: &mut BTreeMap<u64, u64>,
    used: &mut BTreeSet<u64>,
) {
    for block in blocks {
        let base = stable_block_hash(&block.kind);
        let occurrence = occurrences.entry(base).or_insert(0);
        let mut candidate = base.wrapping_add(*occurrence);
        while !used.insert(candidate) {
            candidate = candidate.wrapping_add(1);
        }
        *occurrence += 1;
        block.id = BlockId(candidate);
        if let BlockKind::Quote(quote) = &mut block.kind {
            assign_block_ids(&mut quote.children, occurrences, used);
        }
    }
}

fn stable_block_hash(kind: &BlockKind) -> u64 {
    let mut hasher = DefaultHasher::new();
    match kind {
        BlockKind::Text { inlines } => {
            0u8.hash(&mut hasher);
            hash_inlines(inlines, &mut hasher);
        }
        BlockKind::Heading(heading) => {
            5u8.hash(&mut hasher);
            heading.level.hash(&mut hasher);
            hash_inlines(&heading.inlines, &mut hasher);
        }
        BlockKind::Quote(quote) => {
            6u8.hash(&mut hasher);
            quote.children.len().hash(&mut hasher);
            for child in &quote.children {
                stable_block_hash(&child.kind).hash(&mut hasher);
            }
        }
        BlockKind::Code(code) => {
            1u8.hash(&mut hasher);
            code.language.hash(&mut hasher);
            code.text.hash(&mut hasher);
            // Fence style affects rendering, not content identity.
        }
        BlockKind::Rule => 2u8.hash(&mut hasher),
        BlockKind::Table(table) => {
            3u8.hash(&mut hasher);
            table.rows.len().hash(&mut hasher);
            for row in &table.rows {
                row.len().hash(&mut hasher);
                for cell in row {
                    hash_inlines(&cell.inlines, &mut hasher);
                }
            }
        }
        BlockKind::Image(image) => {
            4u8.hash(&mut hasher);
            // Alt text is metadata; editing it should not move the image's
            // scroll anchor when the image URL stays the same.
            image.url.hash(&mut hasher);
        }
    }
    hasher.finish()
}

fn hash_inlines<H: Hasher>(inlines: &[Inline], hasher: &mut H) {
    inlines.len().hash(hasher);
    for inline in inlines {
        // Inline source ranges move with edits and are not part of the
        // block's identity.
        inline.text.hash(hasher);
        inline.tags.hash(hasher);
        inline.link.hash(hasher);
    }
}

/// Produce a GitHub/VS Code-style heading fragment. GitHub lowercases
/// headings, removes punctuation (while retaining letters, numbers,
/// underscores, and hyphens), and turns spaces into hyphens.
pub fn github_slug(text: &str) -> String {
    let mut slug = String::new();
    for ch in text.chars().flat_map(char::to_lowercase) {
        if ch == ' ' {
            slug.push('-');
        } else if ch.is_control()
            || (ch.is_ascii() && ch.is_ascii_punctuation() && ch != '-' && ch != '_')
        {
            continue;
        } else {
            slug.push(ch);
        }
    }
    slug
}

fn assign_heading_slugs(document: &mut Document) {
    let mut used = BTreeSet::<String>::new();
    let mut occurrences = BTreeMap::<String, usize>::new();
    assign_heading_slugs_in_blocks(&mut document.blocks, &mut used, &mut occurrences);
}

fn assign_heading_slugs_in_blocks(
    blocks: &mut [Block],
    used: &mut BTreeSet<String>,
    occurrences: &mut BTreeMap<String, usize>,
) {
    for block in blocks {
        match &mut block.kind {
            BlockKind::Heading(heading) => {
                // Generated newlines/list markers have zero-width source
                // ranges; they are layout, not heading text.
                let text: String = heading
                    .inlines
                    .iter()
                    .filter(|inline| inline.source_range.start != inline.source_range.end)
                    .map(|inline| inline.text.as_str())
                    .collect();
                let base = github_slug(&text);
                let occurrence = occurrences.entry(base.clone()).or_insert(0);
                let mut candidate = if *occurrence == 0 {
                    base.clone()
                } else {
                    format!("{base}-{}", *occurrence)
                };
                while used.contains(&candidate) {
                    *occurrence += 1;
                    candidate = format!("{base}-{}", *occurrence);
                }
                *occurrence += 1;
                used.insert(candidate.clone());
                heading.slug = candidate;
            }
            BlockKind::Quote(quote) => {
                assign_heading_slugs_in_blocks(&mut quote.children, used, occurrences);
            }
            _ => {}
        }
    }
}

/// Convert pulldown-cmark's UTF-8 byte ranges to character ranges.
/// ASCII documents need no auxiliary table; Unicode documents use one
/// binary-searched table built in a single pass over the snapshot.
pub struct SourceMap<'a> {
    source: &'a str,
    char_starts: Option<Vec<usize>>,
}

impl<'a> SourceMap<'a> {
    pub fn new(source: &'a str) -> Self {
        let char_starts = (!source.is_ascii()).then(|| {
            let mut starts: Vec<usize> = source.char_indices().map(|(index, _)| index).collect();
            starts.push(source.len());
            starts
        });
        Self {
            source,
            char_starts,
        }
    }

    pub fn range(&self, range: Range<usize>) -> SourceRange {
        SourceRange {
            start: self.offset(range.start),
            end: self.offset(range.end),
        }
    }

    fn offset(&self, byte_offset: usize) -> usize {
        let Some(starts) = &self.char_starts else {
            return byte_offset;
        };
        debug_assert!(byte_offset <= self.source.len());
        starts
            .partition_point(|&start| start <= byte_offset)
            .saturating_sub(1)
    }
}

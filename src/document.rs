//! Pure Markdown document values shared by parsing and rendering.
//!
//! Source ranges use character offsets, matching GTK text-buffer offsets.
//! Generated inline markers have a zero-width range at their insertion point.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::ops::Range;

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableBlock {
    pub rows: Vec<Vec<String>>,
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
        self.blocks.iter().find(|block| block.id == id)
    }
}

/// Assign content-derived identities after parsing. Source ranges are
/// deliberately excluded: inserting text before a block moves its range
/// without changing the block's identity. Occurrence suffixes keep
/// repeated blocks unique without making ordinary edits renumber them.
pub(crate) fn assign_stable_ids(document: &mut Document) {
    let mut occurrences = BTreeMap::<u64, u64>::new();
    let mut used = BTreeSet::<u64>::new();
    for block in &mut document.blocks {
        let base = stable_block_hash(&block.kind);
        let occurrence = occurrences.entry(base).or_insert(0);
        let mut candidate = base.wrapping_add(*occurrence);
        while !used.insert(candidate) {
            candidate = candidate.wrapping_add(1);
        }
        *occurrence += 1;
        block.id = BlockId(candidate);
    }
}

fn stable_block_hash(kind: &BlockKind) -> u64 {
    let mut hasher = DefaultHasher::new();
    match kind {
        BlockKind::Text { inlines } => {
            0u8.hash(&mut hasher);
            inlines.len().hash(&mut hasher);
            for inline in inlines {
                // Inline source ranges move with edits and are not
                // part of the block's identity.
                inline.text.hash(&mut hasher);
                inline.tags.hash(&mut hasher);
                inline.link.hash(&mut hasher);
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
            table.rows.hash(&mut hasher);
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

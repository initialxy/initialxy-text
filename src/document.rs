//! Pure Markdown document values shared by parsing and rendering.
//!
//! Source ranges use character offsets, matching GTK text-buffer offsets.
//! Generated inline markers have a zero-width range at their insertion point.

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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableBlock {
    pub rows: Vec<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageBlock {
    pub url: String,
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

/// Convert pulldown-cmark's UTF-8 byte ranges to character ranges.
/// ASCII documents need no auxiliary table; Unicode documents use one
/// binary-searched table built in a single pass over the snapshot.
pub(crate) struct SourceMap<'a> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_map_uses_character_offsets() {
        let ascii = SourceMap::new("abc");
        assert_eq!(ascii.range(1..3), SourceRange { start: 1, end: 3 });

        let unicode = SourceMap::new("a🦀b");
        assert_eq!(unicode.range(1..5), SourceRange { start: 1, end: 2 });
        assert_eq!(unicode.range(0..6), SourceRange { start: 0, end: 3 });
    }
}

use initialxy_text::document::{SourceMap, SourceRange};

#[test]
fn source_map_uses_character_offsets() {
    let ascii = SourceMap::new("abc");
    assert_eq!(ascii.range(1..3), SourceRange { start: 1, end: 3 });

    let unicode = SourceMap::new("a🦀b");
    assert_eq!(unicode.range(1..5), SourceRange { start: 1, end: 2 });
    assert_eq!(unicode.range(0..6), SourceRange { start: 0, end: 3 });
}

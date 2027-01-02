use initialxy_text::document::{Block, BlockId, BlockKind, CodeBlock, Document};
use initialxy_text::preview::{
    highlight_code, parse, parse_document, render_batch, render_document, RenderOp,
};

// Pure parse() tests: no GTK needed, so they run without a display.
fn texts(ops: &[RenderOp]) -> Vec<(&str, &[String])> {
    ops.iter()
        .filter_map(|op| match op {
            RenderOp::Text { text, tags } | RenderOp::Link { text, tags, .. } => {
                Some((text.as_str(), tags.as_slice()))
            }
            RenderOp::Image { .. }
            | RenderOp::Table { .. }
            | RenderOp::Rule
            | RenderOp::QuoteStart { .. }
            | RenderOp::QuoteEnd { .. } => None,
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
fn heading_and_inline_tags() {
    let ops = parse("# Title\n\nHello **bold** and *italic*.\n");
    assert!(
        texts(&ops).contains(&("Title", &["body".to_string(), "h1".to_string()])),
        "ops: {ops:?}"
    );
    assert!(texts(&ops).contains(&("bold", &["body".to_string(), "bold".to_string()])));
    assert!(texts(&ops).contains(&("italic", &["body".to_string(), "italic".to_string()])));
    // Inline code inside a heading keeps the heading tag.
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
fn table_cells_preserve_inline_links_and_styles() {
    let document = parse_document(
        "| A | B |\n|---|---|\n| [link **bold**](https://example.com/#target) | `code` |\n",
    );
    let table = document
        .blocks
        .iter()
        .find_map(|block| match &block.kind {
            BlockKind::Table(table) => Some(table),
            _ => None,
        })
        .expect("table block");
    let linked = &table.rows[1][0];
    assert_eq!(linked.text(), "link bold");
    assert!(linked.inlines.iter().any(|inline| {
        inline.link.as_deref() == Some("https://example.com/#target")
            && inline.tags.iter().any(|tag| tag == "bold")
    }));
    assert!(table.rows[1][1]
        .inlines
        .iter()
        .any(|inline| inline.tags.iter().any(|tag| tag == "code")));
}

#[test]
fn heading_slugs_are_stable_and_deduplicated() {
    let document = parse_document("# Hello, World!\n\n# Hello, World!\n\n## Crème brûlée\n");
    let slugs: Vec<&str> = document
        .blocks
        .iter()
        .filter_map(|block| match &block.kind {
            BlockKind::Heading(heading) => Some(heading.slug.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(slugs, ["hello-world", "hello-world-1", "crème-brûlée"]);
    assert_eq!(
        initialxy_text::document::github_slug("Hello, World!"),
        "hello-world"
    );
}

#[test]
fn quotes_are_typed_nested_containers() {
    let document = parse_document("> outer\n>\n> > inner\n>\n> outer again\n\nafter\n");
    let (outer_id, outer) = document
        .blocks
        .iter()
        .find_map(|block| match &block.kind {
            BlockKind::Quote(quote) => Some((block.id, quote)),
            _ => None,
        })
        .expect("outer quote");
    assert_eq!(outer.children.len(), 3);
    let nested_id = outer.children[1].id;
    let nested = match &outer.children[1].kind {
        BlockKind::Quote(quote) => quote,
        other => panic!("nested quote missing: {other:?}"),
    };
    assert_eq!(nested.children.len(), 1);
    assert!(document
        .blocks
        .iter()
        .any(|block| matches!(&block.kind, BlockKind::Text { .. })));

    let batch = render_batch(&document);
    assert!(batch
        .ops
        .iter()
        .any(|op| matches!(op, RenderOp::QuoteStart { depth: 1, .. })));
    assert!(batch
        .ops
        .iter()
        .any(|op| matches!(op, RenderOp::QuoteStart { depth: 2, .. })));
    assert!(batch.anchor_blocks.len() > batch.blocks.len());
    let outer_anchor = batch
        .anchor_blocks
        .iter()
        .position(|block| block.id == outer_id)
        .expect("outer anchor");
    let nested_anchor = batch
        .anchor_blocks
        .iter()
        .position(|block| block.id == nested_id)
        .expect("nested anchor");
    assert!(
        outer_anchor < nested_anchor,
        "anchor blocks must be in source order: {:?}",
        batch.anchor_blocks
    );
}

#[test]
fn quoted_headings_keep_anchor_metadata() {
    let document = parse_document("> # Quoted Heading\n");
    let batch = render_batch(&document);
    assert!(batch
        .anchor_blocks
        .iter()
        .any(|block| block.heading_slug.as_deref() == Some("quoted-heading")));
}

#[test]
fn parse_blocks_and_inlines() {
    let ops = parse(include_str!("../docs/REQUIREMENTS.md"));
    let rows = ops
        .iter()
        .find_map(|op| match op {
            RenderOp::Table { rows }
                if rows
                    .first()
                    .is_some_and(|row| row.first().is_some_and(|cell| cell.text() == "Layer")) =>
            {
                Some(rows)
            }
            _ => None,
        })
        .expect("tech stack table");
    assert!(rows.len() >= 6);
    assert!(rows.iter().all(|row| row.len() == 3));
    assert_eq!(
        rows[0].iter().map(|cell| cell.text()).collect::<Vec<_>>(),
        ["Layer".to_string(), "Choice".to_string(), "Why".to_string()]
    );
    assert!(rows
        .iter()
        .any(|row| row.first().is_some_and(|cell| cell.text() == "Language")));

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

    let ops = parse("Before.\n\n---\n\nAfter.\n");
    let rule_pos = ops
        .iter()
        .position(|op| matches!(op, RenderOp::Rule))
        .expect("rule op missing");
    // The rule sits between matching blank-line separators, on its own line.
    assert!(matches!(&ops[rule_pos - 1], RenderOp::Text { text, .. } if text == "\n"));
    assert!(matches!(&ops[rule_pos + 1], RenderOp::Text { text, .. } if text == "\n"));
    let joined: String = texts(&ops).iter().map(|(t, _)| *t).collect();
    assert_eq!(joined, "Before.\n\n\n\nAfter.\n\n");

    let ops = parse("- one\n- two\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n![alt](pic.png)\n");
    let joined: String = texts(&ops).iter().map(|(t, _)| *t).collect();
    assert!(joined.contains("one") && joined.contains("two"), "{joined}");
    let table = ops
        .iter()
        .find_map(|op| match op {
            RenderOp::Table { rows } => Some(rows),
            _ => None,
        })
        .expect("table op");
    assert_eq!(table.len(), 2);
    assert_eq!(
        table[0].iter().map(|cell| cell.text()).collect::<Vec<_>>(),
        ["a".to_string(), "b".to_string()]
    );
    assert_eq!(
        table[1].iter().map(|cell| cell.text()).collect::<Vec<_>>(),
        ["1".to_string(), "2".to_string()]
    );
    assert!(ops
        .iter()
        .any(|op| matches!(op, RenderOp::Image { url, alt } if url == "pic.png" && alt == "alt")));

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
fn list_markers_preserve_order_and_start() {
    let ops = parse("1. hello\n2. world\n\n- bullet\n");
    let joined: String = texts(&ops).iter().map(|(text, _)| *text).collect();
    assert!(
        joined.starts_with("1. hello\n2. world\n"),
        "ordered markers missing: {joined:?}"
    );
    assert!(
        joined.contains("• bullet\n"),
        "unordered marker changed: {joined:?}"
    );

    let ops = parse("3. third\n4. fourth\n");
    let joined: String = texts(&ops).iter().map(|(text, _)| *text).collect();
    assert!(
        joined.starts_with("3. third\n4. fourth\n"),
        "ordered list start was not preserved: {joined:?}"
    );

    let ops = parse("1. parent\n\n   3. child\n   4. child two\n2. next\n");
    let markers: Vec<&str> = texts(&ops)
        .into_iter()
        .filter_map(|(text, _)| text.ends_with(". ").then_some(text))
        .collect();
    assert_eq!(markers, ["1. ", "3. ", "4. ", "2. "]);

    let markdown = "1. hello\n2. world\n";
    let document = parse_document(markdown);
    let markers: Vec<_> = document
        .blocks
        .iter()
        .flat_map(|block| match &block.kind {
            BlockKind::Text { inlines } => inlines.as_slice(),
            _ => &[],
        })
        .filter(|inline| inline.text.ends_with(". "))
        .collect();
    assert_eq!(markers.len(), 2);
    assert_eq!(
        (markers[0].source_range.start, markers[0].source_range.end),
        (0, 0)
    );
    let second_start = markdown[..markdown.find("2.").unwrap()].chars().count();
    assert_eq!(
        (markers[1].source_range.start, markers[1].source_range.end),
        (second_start, second_start)
    );
}

#[test]
fn plain_text_code_blocks_do_not_treat_apostrophes_as_strings() {
    for fence in ["", "text", "txt", "plain", "plaintext", "plain-text"] {
        let markdown = format!(
            "```{fence}\nIt's pretty good\nbut has a highlighting issue after apostrophe\n123 # plain\n```\n"
        );
        let ops = parse(&markdown);
        for tag in ["hl-string", "hl-comment", "hl-number", "hl-keyword"] {
            assert!(
                tagged_text(&ops, tag).is_empty(),
                "plain-text fence {fence:?} produced {tag}: {ops:?}"
            );
        }
        let code: String = texts(&ops)
            .into_iter()
            .filter(|(_, tags)| tags.iter().any(|tag| tag == "codeblock"))
            .map(|(text, _)| text)
            .collect();
        assert_eq!(
            code,
            "It's pretty good\nbut has a highlighting issue after apostrophe\n123 # plain\n"
        );
    }

    let ops = highlight_code("plain text", "It's plain\n123 # plain\n");
    for tag in ["hl-string", "hl-comment", "hl-number", "hl-keyword"] {
        assert!(tagged_text(&ops, tag).is_empty());
    }
}

#[test]
fn indented_code_keeps_generic_highlighting() {
    let ops = parse("    # comment\n    \"text\"\n    42\n");
    assert!(tagged_text(&ops, "hl-comment")
        .iter()
        .any(|text| text == "# comment"));
    assert!(tagged_text(&ops, "hl-string")
        .iter()
        .any(|text| text == "\"text\""));
    assert!(tagged_text(&ops, "hl-number")
        .iter()
        .any(|text| text == "42"));
}

#[test]
fn image_alt_is_metadata_not_visible_prose() {
    let ops = parse("Before\n\n![**Demo**](pic.png)\n\nAfter\n");
    assert!(ops.contains(&RenderOp::Image {
        url: "pic.png".into(),
        alt: "Demo".into(),
    }));
    assert!(
        !texts(&ops).iter().any(|(text, _)| text.contains("Demo")),
        "alt text must not become a visible preview run: {ops:?}"
    );

    let linked = parse("[![CI](badge.png)](https://example.com)\n");
    assert!(linked.contains(&RenderOp::Image {
        url: "badge.png".into(),
        alt: "CI".into(),
    }));
    assert!(
        !texts(&linked).iter().any(|(text, _)| text.contains("CI")),
        "linked image alt text must also remain metadata: {linked:?}"
    );
}

#[test]
fn lexical_rules_are_language_aware() {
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
    assert!(
        tagged_text(&haskell, "hl-comment").contains(&"{- outer {- inner -} outer -}".to_string())
    );
    assert!(tagged_text(&haskell, "hl-string").contains(&"\"text\"".to_string()));
    assert!(!tagged_text(&haskell, "hl-string")
        .iter()
        .any(|text| text.contains("foo'")));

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

    let ops = parse("```ruby\n# comment\ndef value\nDef other\n\"text\"\n```\n");
    assert!(tagged_text(&ops, "hl-comment").contains(&"# comment".to_string()));
    let keywords = tagged_text(&ops, "hl-keyword");
    assert!(keywords.contains(&"def".to_string()));
    assert!(!keywords.contains(&"Def".to_string()));
    assert!(tagged_text(&ops, "hl-string").contains(&"\"text\"".to_string()));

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

    let ops = parse("```rust\nlet 🦀 = 0x2a; // 🦀\n```\n");
    assert!(tagged_text(&ops, "hl-keyword").contains(&"let".to_string()));
    assert!(tagged_text(&ops, "hl-number").contains(&"0x2a".to_string()));
    assert!(tagged_text(&ops, "hl-comment").contains(&"// 🦀".to_string()));

    let ops = parse("```rust\nlet x: &'static str = r#\"raw # text\"#;\nlet c = 'x';\n```\n");
    let strings = tagged_text(&ops, "hl-string");
    assert!(strings.contains(&"r#\"raw # text\"#".to_string()));
    assert!(strings.contains(&"'x'".to_string()));
    assert!(!strings.iter().any(|text| text.contains("'static")));

    let ops = parse("```rust\nlet Let = 123abc;\nlet other = 1..2;\nlet hex = 0xFF;\n```\n");
    let keywords = tagged_text(&ops, "hl-keyword");
    assert!(keywords.contains(&"let".to_string()));
    assert!(!keywords.contains(&"Let".to_string()));
    let numbers = tagged_text(&ops, "hl-number");
    assert!(numbers.contains(&"123".to_string()));
    assert!(numbers.contains(&"0xFF".to_string()));
    assert!(!numbers.iter().any(|text| text.contains("123abc")));
    assert!(!numbers.iter().any(|text| text.contains("1..2")));

    let ops = parse("```unknown\n# comment\n\"text\"\n123abc\n```\n");
    assert!(tagged_text(&ops, "hl-comment").contains(&"# comment".to_string()));
    assert!(tagged_text(&ops, "hl-string").contains(&"\"text\"".to_string()));
    let numbers = tagged_text(&ops, "hl-number");
    assert!(numbers.contains(&"123".to_string()));
    assert!(!numbers.iter().any(|text| text.contains("123abc")));
    assert!(tagged_text(&ops, "hl-keyword").is_empty());
}

#[test]
fn document_model_blocks_and_ids() {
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
fn block_ids_and_anchors_are_stable() {
    let original = parse_document("Intro\n\n```rust\nlet crab = 1;\n```\n\nAfter\n");
    let edited = parse_document(
        "A new paragraph before everything.\n\nIntro\n\n```rust\nlet crab = 1;\n```\n\nAfter\n",
    );
    let (original_block, _) = find_code(&original);
    let (edited_block, _) = find_code(&edited);
    assert_eq!(original_block.id, edited_block.id);
    assert_ne!(original_block.source_range, edited_block.source_range);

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

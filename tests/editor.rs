use gtk4 as gtk;
use initialxy_text::config::Config;
use initialxy_text::editor::{byte_range_from_chars, char_range_from_bytes, EditorTab};
use initialxy_text::text;
use sourceview5::prelude::*;
use std::path::PathBuf;

fn tab_with(text: &str) -> EditorTab {
    let mut tab = EditorTab::new(&Config::default(), None);
    tab.set_text(text);
    tab
}
#[gtk::test]
fn suggest_picks_most_frequent() {
    // "function" appears twice, "format" once; typing "fun" should
    // complete to "function".
    let mut tab = tab_with("function function format fun");
    tab.place_cursor(tab.text().len());
    assert!(tab.maybe_suggest(3), "expected a suggestion");
    assert!(
        tab.text().ends_with("function"),
        "ghost should complete to function: {}",
        tab.text()
    );
    assert!(tab.ghost.is_some());
}
#[gtk::test]
fn suggest_respects_min_length() {
    let mut tab = tab_with("hello he");
    tab.place_cursor(tab.text().len());
    assert!(!tab.maybe_suggest(3), "prefix 'he' shorter than min_length");
    assert!(tab.ghost.is_none());
}
#[gtk::test]
fn no_suggest_mid_word() {
    // Cursor inside a word: no suggestion.
    let mut tab = tab_with("function funx");
    tab.place_cursor(8); // inside "function"
    assert!(!tab.maybe_suggest(3));
}
#[gtk::test]
fn document_text_omits_unaccepted_ghost() {
    let mut tab = tab_with("variable variable var");
    tab.place_cursor(tab.text().len());
    assert!(tab.maybe_suggest(3));
    assert_eq!(tab.text(), "variable variable variable");
    assert_eq!(tab.document_text(), "variable variable var");
    tab.accept_ghost();
    assert_eq!(tab.document_text(), "variable variable variable");
}

#[gtk::test]
fn dismiss_restores_text_and_accept_keeps() {
    let mut tab = tab_with("variable variable var");
    tab.place_cursor(tab.text().len());
    assert!(tab.maybe_suggest(3));
    tab.dismiss_ghost();
    assert_eq!(
        tab.text(),
        "variable variable var",
        "dismiss must remove the ghost suffix"
    );
    assert!(tab.ghost.is_none());
    assert!(tab.maybe_suggest(3));
    tab.accept_ghost();
    assert_eq!(tab.text(), "variable variable variable");
    assert!(tab.ghost.is_none());
    assert!(tab.dirty, "accepting marks dirty");
}
#[gtk::test]
fn no_suggestion_when_nothing_longer_matches() {
    let mut tab = tab_with("unique xyz");
    tab.place_cursor(tab.text().len());
    assert!(!tab.maybe_suggest(3), "no longer word with prefix 'xyz'");
    // Prefix equal to a full word: nothing longer exists.
    let mut tab = tab_with("word word");
    tab.place_cursor(tab.text().len());
    assert!(!tab.maybe_suggest(3));
}
#[gtk::test]
fn join_lines_no_selection_joins_with_next() {
    let mut tab = tab_with("    hello\nworld\nnext\n");
    tab.place_cursor(0);
    tab.join_lines();
    assert_eq!(tab.text(), "    hello world\nnext\n");
    assert!(tab.dirty);
}
#[gtk::test]
fn join_lines_selection_trims_and_preserves_indent() {
    let mut tab = tab_with("  one  \n  two\n\tthree\nfour\n");
    let s = tab.buffer.iter_at_offset(0);
    let e = tab
        .buffer
        .iter_at_offset("  one  \n  two\n\tthree\n".chars().count() as i32);
    tab.buffer.select_range(&s, &e);
    tab.join_lines();
    assert_eq!(tab.text(), "  one two three\nfour\n");
}
#[gtk::test]
fn join_lines_last_line_is_noop() {
    let mut tab = tab_with("only");
    tab.place_cursor(0);
    tab.join_lines();
    assert_eq!(tab.text(), "only");
    assert!(!tab.dirty);
}
#[gtk::test]
fn sort_lines_ascending_and_descending() {
    let mut tab = tab_with("banana\napple\ncherry\n");
    let s = tab.buffer.iter_at_offset(0);
    let e = tab.buffer.end_iter();
    tab.buffer.select_range(&s, &e);
    tab.sort_lines(true);
    assert_eq!(tab.text(), "apple\nbanana\ncherry\n");
    let s = tab.buffer.iter_at_offset(0);
    let e = tab.buffer.end_iter();
    tab.buffer.select_range(&s, &e);
    tab.sort_lines(false);
    assert_eq!(tab.text(), "cherry\nbanana\napple\n");
}
#[gtk::test]
fn format_json_pretty_prints() {
    let mut tab = tab_with("{\"b\":1,\"a\":[1,2]}");
    assert!(tab.format_json());
    // Key order is preserved (serde_json preserve_order feature).
    assert_eq!(
        tab.text(),
        "{\n  \"b\": 1,\n  \"a\": [\n    1,\n    2\n  ]\n}"
    );
    assert!(tab.dirty);
}
#[gtk::test]
fn format_json_invalid_leaves_buffer_untouched() {
    let mut tab = tab_with("{not json");
    assert!(!tab.format_json());
    assert_eq!(tab.text(), "{not json");
    assert!(!tab.dirty);
}
#[gtk::test]
fn format_jsonl_formats_each_line() {
    let mut tab = tab_with("{\"a\":1}\n{\"b\":2}\n");
    tab.path = Some(PathBuf::from("data.jsonl"));
    assert!(tab.format_json());
    assert_eq!(tab.text(), "{\n  \"a\": 1\n}\n{\n  \"b\": 2\n}\n");
    let mut bad = tab_with("{\"a\":1}\nnope\n");
    bad.path = Some(PathBuf::from("data.jsonl"));
    assert!(!bad.format_json());
    assert_eq!(bad.text(), "{\"a\":1}\nnope\n");
}
#[gtk::test]
fn json_syntax_highlighting_loads() {
    initialxy_text::install_language_specs();
    let scheme = sourceview5::StyleSchemeManager::default().scheme("Adwaita-dark");
    let mut tab = EditorTab::new(&Config::default(), scheme.as_ref());
    tab.path = Some(PathBuf::from("highlight.json"));
    tab.set_text(r#"{"key": "value", "enabled": true, "nothing": null, "count": 42}"#);

    let language = tab.buffer.language().expect("JSON language must load");
    assert_eq!(language.id(), "json");
    let styles = language.style_ids();
    for style in [
        "json:keyname",
        "json:string",
        "json:boolean",
        "json:null-value",
        "json:decimal",
    ] {
        assert!(
            styles.iter().any(|id| id.as_str() == style),
            "missing JSON style {style}: {styles:?}"
        );
    }

    // A failed language load still returns a Language object, but has
    // no styles or context classes. Check the parser as well as the ID.
    tab.buffer
        .ensure_highlight(&tab.buffer.start_iter(), &tab.buffer.end_iter());
    let text = tab.text();
    for needle in ["\"key\"", "\"value\""] {
        let iter = tab
            .buffer
            .iter_at_offset(text.find(needle).unwrap() as i32 + 1);
        let classes = tab.buffer.context_classes_at_iter(&iter);
        assert!(
            classes.iter().any(|class| class.as_str() == "string"),
            "JSON strings were not parsed for {needle}: {classes:?}"
        );
    }
}

#[gtk::test]
fn javascript_and_php_syntax_highlighting_load() {
    initialxy_text::install_language_specs();
    let scheme = sourceview5::StyleSchemeManager::default().scheme("Adwaita-dark");
    for (path, id, text, required_styles) in [
        (
            "highlight.js",
            "js",
            "const message = \"hello\";",
            &["js:keyword", "js:string", "js:boolean", "js:null-value"][..],
        ),
        (
            "highlight.php",
            "php",
            "<?php echo \"hello\";",
            &["php:keyword", "php:string", "php:boolean", "php:null-value"][..],
        ),
    ] {
        let mut tab = EditorTab::new(&Config::default(), scheme.as_ref());
        tab.path = Some(PathBuf::from(path));
        tab.set_text(text);
        let language = tab
            .buffer
            .language()
            .unwrap_or_else(|| panic!("{id} language must load"));
        assert_eq!(language.id(), id);
        let styles = language.style_ids();
        for style in required_styles {
            assert!(
                styles.iter().any(|candidate| candidate.as_str() == *style),
                "missing {id} style {style}: {styles:?}"
            );
        }
        tab.buffer
            .ensure_highlight(&tab.buffer.start_iter(), &tab.buffer.end_iter());
        let string_start = text.find("\"hello\"").unwrap() as i32 + 1;
        let classes = tab
            .buffer
            .context_classes_at_iter(&tab.buffer.iter_at_offset(string_start));
        assert!(
            classes.iter().any(|class| class.as_str() == "string"),
            "{id} strings were not parsed: {classes:?}"
        );
    }
}

#[gtk::test]
fn language_override_persists_across_edits() {
    let mut tab = tab_with("fn main() {}");
    tab.set_language(Some("rust"));
    assert_eq!(tab.language_override.as_deref(), Some("rust"));
    tab.set_text("changed");
    assert_eq!(
        tab.language_override.as_deref(),
        Some("rust"),
        "override survives set_text"
    );
    tab.set_language(None);
    assert_eq!(tab.language_override, None);
}
#[test]
fn suggest_suffix_pure() {
    // Worker path: pure fn over a snapshot, no GTK.
    let text = "function function format fun";
    assert_eq!(
        text::suggest_suffix(text, text.chars().count(), 3),
        Some("ction".to_string())
    );
    assert_eq!(
        text::suggest_suffix("hello he", 8, 3),
        None,
        "below min_length"
    );
    assert_eq!(
        text::suggest_suffix("function funx", 8, 3),
        None,
        "mid-word"
    );
    // Tie on frequency: earliest occurrence wins.
    assert_eq!(
        text::suggest_suffix("apple apply ap", 14, 2),
        Some("ple".to_string())
    );
    // Non-ASCII prefix counts chars, not bytes.
    assert_eq!(
        text::suggest_suffix("héllo hé", 8, 2),
        Some("llo".to_string())
    );
}
#[test]
fn char_byte_range_round_trip() {
    let text = "héllo héllo";
    assert_eq!(byte_range_from_chars(text, 0, 5), (0, 6));
    assert_eq!(byte_range_from_chars(text, 6, 11), (7, 13));
    assert_eq!(char_range_from_bytes(text, 0, 6), (0, 5));
    assert_eq!(char_range_from_bytes(text, 7, 13), (6, 11));
    assert_eq!(byte_range_from_chars(text, 11, 11), (13, 13));
}
#[gtk::test]
fn delete_line_removes_cursor_line() {
    let mut tab = tab_with("one\ntwo\nthree\n");
    tab.place_cursor(4); // start of "two"
    tab.delete_line();
    assert_eq!(tab.text(), "one\nthree\n");
    assert!(tab.dirty);
}
#[gtk::test]
fn move_line_swaps_with_neighbour() {
    let mut tab = tab_with("one\ntwo\nthree\n");
    tab.place_cursor(4);
    tab.move_line(-1);
    assert_eq!(tab.text(), "two\none\nthree\n");
    tab.place_cursor(0); // back on "two"
    tab.move_line(1);
    assert_eq!(tab.text(), "one\ntwo\nthree\n");
    tab.place_cursor(0);
    tab.move_line(-1);
    assert_eq!(tab.text(), "one\ntwo\nthree\n", "top line: no-op");
}
#[gtk::test]
fn toggle_comment_round_trips() {
    let mut tab = tab_with("let x = 1;\nlet y = 2;\n");
    tab.place_cursor(0);
    tab.toggle_comment();
    assert_eq!(tab.text(), "// let x = 1;\nlet y = 2;\n");
    tab.toggle_comment();
    assert_eq!(tab.text(), "let x = 1;\nlet y = 2;\n");
}
#[gtk::test]
fn select_next_occurrence_advances_and_wraps() {
    let mut tab = tab_with("foo bar foo baz foo");
    tab.place_cursor(3); // end of first "foo"
    tab.select_next_occurrence();
    let (s, e) = tab.buffer.selection_bounds().unwrap();
    assert_eq!((s.offset(), e.offset()), (8, 11));
    tab.select_next_occurrence();
    let (s, e) = tab.buffer.selection_bounds().unwrap();
    assert_eq!((s.offset(), e.offset()), (16, 19));
    tab.select_next_occurrence();
    let (s, e) = tab.buffer.selection_bounds().unwrap();
    assert_eq!(
        (s.offset(), e.offset()),
        (8, 11),
        "wraps to previous occurrence"
    );
    tab.select_next_occurrence();
    let (s, e) = tab.buffer.selection_bounds().unwrap();
    assert_eq!((s.offset(), e.offset()), (16, 19), "forward again");
}
#[gtk::test]
fn tie_breaks_to_earliest_occurrence() {
    let mut tab = tab_with("apple apply ap");
    tab.place_cursor(tab.text().len());
    assert!(tab.maybe_suggest(2));
    assert!(
        tab.text().ends_with("apple"),
        "earliest of equal-frequency candidates wins: {}",
        tab.text()
    );
}

/// Compare representative lexical contexts where GtkSourceView exposes
/// context classes. This is coverage, not a claim of full parity.
#[gtk::test]
fn representative_gtk_and_preview_language_cases() {
    initialxy_text::install_language_specs();
    let scheme = sourceview5::StyleSchemeManager::default().scheme("Adwaita-dark");
    for (path, fence, source, token, editor_class, preview_tag) in [
        (
            "sample.rs",
            "rust",
            "let x = \"text\"; // comment\n",
            "text",
            "string",
            "hl-string",
        ),
        (
            "sample.py",
            "python",
            "# comment\n\"text\"\n",
            "comment",
            "comment",
            "hl-comment",
        ),
        (
            "sample.java",
            "java",
            "class Example { String s = \"raw\"; }\n",
            "raw",
            "string",
            "hl-string",
        ),
        (
            "sample.lua",
            "lua",
            "--[[ long ]]\n",
            "long",
            "comment",
            "hl-comment",
        ),
        (
            "sample.sql",
            "sql",
            "SELECT 'x';\n",
            "x",
            "string",
            "hl-string",
        ),
    ] {
        let mut tab = EditorTab::new(&Config::default(), scheme.as_ref());
        tab.path = Some(PathBuf::from(path));
        tab.set_text(source);
        tab.buffer
            .ensure_highlight(&tab.buffer.start_iter(), &tab.buffer.end_iter());
        let offset = source.find(token).expect("test token") as i32;
        let classes = tab
            .buffer
            .context_classes_at_iter(&tab.buffer.iter_at_offset(offset));
        assert!(
            classes.iter().any(|class| class.as_str() == editor_class),
            "{path}: GtkSourceView classes for {token:?} were {classes:?}"
        );

        let ops = initialxy_text::preview::parse(&format!("```{fence}\n{source}```\n"));
        let has_preview_tag = ops.iter().any(|op| match op {
            initialxy_text::preview::RenderOp::Text { text, tags }
            | initialxy_text::preview::RenderOp::Link { text, tags, .. } => {
                text.contains(token) && tags.iter().any(|tag| tag == preview_tag)
            }
            _ => false,
        });
        assert!(
            has_preview_tag,
            "{path}: preview did not tag {token:?} as {preview_tag}: {ops:?}"
        );
    }
}

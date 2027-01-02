use gtk4 as gtk;
use initialxy_text::config::Config;
use initialxy_text::editor::{
    byte_range_from_chars, char_range_from_bytes, ruler_column_x, EditorTab,
};
use initialxy_text::font::{FontInputs, FontModel};
use initialxy_text::text;
use sourceview5::prelude::*;
use std::path::PathBuf;

fn tab_with(text: &str) -> EditorTab {
    let config = Config::default();
    let mut tab = EditorTab::new(&config, None);
    // Generic families keep the geometry test independent of host fonts.
    let inputs = FontInputs {
        font_name: Some("sans-serif 10".to_string()),
        monospace_font_name: Some("monospace 10".to_string()),
        gtk_font_name: None,
    };
    let model = FontModel::resolve(&config, &inputs, None);
    tab.apply_font(&model);
    tab.set_text(text);
    tab
}

fn pump() {
    let context = glib::MainContext::default();
    for _ in 0..100 {
        context.iteration(false);
    }
}

#[gtk::test]
fn ruler() {
    let mut tab = tab_with("ruler");
    assert!(tab.ruler.is_visible());
    assert!(
        !tab.view.shows_right_margin(),
        "native painting is disabled"
    );
    assert_eq!(tab.view.right_margin_position(), 120);

    let mut cfg = Config::default();
    cfg.editor.ruler = 80;
    tab.apply_settings(&cfg);
    assert!(tab.ruler.is_visible());
    assert_eq!(tab.view.right_margin_position(), 80);

    cfg.editor.ruler = 1001;
    tab.apply_settings(&cfg);
    assert!(tab.ruler.is_visible());
    assert_eq!(tab.view.right_margin_position(), 1000);

    cfg.editor.ruler = 0;
    tab.apply_settings(&cfg);
    assert!(!tab.ruler.is_visible());

    let mut tab = tab_with("");
    // Disable wrapping: with WordChar wrapping, offset 120 lands on a
    // wrapped visual line whenever the viewport (or Xvfb screen) is
    // narrower than column 120, so its x no longer measures the column.
    // The ruler itself is a column position, independent of wrapping.
    let mut cfg = Config::default();
    cfg.editor.wrap = false;
    tab.apply_settings(&cfg);
    let window = gtk::Window::new();
    window.set_child(Some(&tab.container));
    window.set_default_size(1200, 640);
    window.present();
    pump();
    assert!(tab.ruler.is_visible());
    assert_eq!(tab.ruler.width(), tab.container.width());
    assert_eq!(tab.ruler.height(), tab.container.height());
    assert!(
        !tab.ruler.can_target(),
        "the ruler must not intercept input"
    );
    let empty_x = ruler_column_x(&tab.view, 120).expect("ruler x");

    tab.set_text(&"x".repeat(120));
    pump();
    let iter = tab.buffer.iter_at_offset(120);
    let location = tab.view.iter_location(&iter);
    let (text_x, _) =
        tab.view
            .buffer_to_window_coords(gtk::TextWindowType::Widget, location.x(), location.y());
    assert!(
        (empty_x - text_x).abs() <= 1,
        "ruler must align with column 120 (empty={empty_x}, text={text_x})"
    );

    tab.set_text("");
    pump();
    assert_eq!(
        ruler_column_x(&tab.view, 120),
        Some(empty_x),
        "empty rows must not change the ruler position"
    );

    tab.set_text(&"x".repeat(300));
    // Force overflow without relying on asynchronous natural-size propagation
    // in the shared GTK test context.
    tab.view.set_size_request(2400, 100);
    let mut cfg = Config::default();
    cfg.editor.wrap = false;
    tab.apply_settings(&cfg);
    tab.container
        .size_allocate(&gtk::gdk::Rectangle::new(0, 0, 1200, 640), -1);
    tab.scrolled.hadjustment().set_value(100.0);
    pump();
    assert_eq!(tab.scrolled.hadjustment().value(), 100.0);
    let scrolled_x = ruler_column_x(&tab.view, 120).expect("scrolled ruler x");
    assert!(
        scrolled_x < empty_x,
        "horizontal scrolling moves the guide (empty={empty_x}, scrolled={scrolled_x}, adjustment={}, visible={:?})",
        tab.scrolled.hadjustment().value(),
        tab.view.visible_rect()
    );
    let iter = tab.buffer.iter_at_offset(120);
    let location = tab.view.iter_location(&iter);
    let (text_x, _) =
        tab.view
            .buffer_to_window_coords(gtk::TextWindowType::Widget, location.x(), location.y());
    assert!(
        (scrolled_x - text_x).abs() <= 1,
        "scrolled ruler must stay aligned (ruler={scrolled_x}, text={text_x})"
    );
}

#[gtk::test]
fn select_word_extends_selection_in_both_directions() {
    let tab = tab_with("one two three");
    tab.place_cursor(3);
    tab.select_word(1);
    let (start, end) = tab.buffer.selection_bounds().expect("right selection");
    assert_eq!((start.offset(), end.offset()), (3, 7));
    assert_eq!(tab.buffer.text(&start, &end, false), " two");

    tab.place_cursor(7);
    tab.select_word(-1);
    let (start, end) = tab.buffer.selection_bounds().expect("left selection");
    assert_eq!((start.offset(), end.offset()), (4, 7));
    assert_eq!(tab.buffer.text(&start, &end, false), "two");

    let tab = tab_with("one café au lait");
    tab.place_cursor(4);
    tab.select_word(1);
    let (start, end) = tab.buffer.selection_bounds().expect("Unicode selection");
    assert_eq!((start.offset(), end.offset()), (4, 8));
    assert_eq!(tab.buffer.text(&start, &end, false), "café");
}

/// The production suggestion composition: compute with the pure
/// `suggest_suffix` (the worker path) and insert via `insert_ghost`.
fn suggest(tab: &mut EditorTab, min_length: usize) -> bool {
    if tab.ghost.is_some() {
        return false;
    }
    let cursor = tab.cursor_offset();
    match text::suggest_suffix(&tab.text(), cursor, min_length) {
        Some(suffix) => tab.insert_ghost(cursor, &suffix),
        None => false,
    }
}

#[gtk::test]
fn suggestions_and_ghost_lifecycle() {
    // Most frequent candidate wins.
    let mut tab = tab_with("function function format fun");
    tab.place_cursor(tab.text().len());
    assert!(suggest(&mut tab, 3), "expected a suggestion");
    assert!(tab.text().ends_with("function"), "ghost: {}", tab.text());
    assert!(tab.ghost.is_some());
    // Equal-frequency candidates: earliest occurrence wins.
    let mut tab = tab_with("apple apply ap");
    tab.place_cursor(tab.text().len());
    assert!(suggest(&mut tab, 2));
    assert!(
        tab.text().ends_with("apple"),
        "earliest wins: {}",
        tab.text()
    );
    // Prefix shorter than min_length, mid-word cursor, and no longer
    // candidate all refuse.
    let mut tab = tab_with("hello he");
    tab.place_cursor(tab.text().len());
    assert!(!suggest(&mut tab, 3), "prefix 'he' shorter than min_length");
    assert!(tab.ghost.is_none());
    let mut tab = tab_with("function funx");
    tab.place_cursor(8); // inside "function"
    assert!(!suggest(&mut tab, 3));
    let mut tab = tab_with("unique xyz");
    tab.place_cursor(tab.text().len());
    assert!(!suggest(&mut tab, 3), "no longer word with prefix 'xyz'");
    let mut tab = tab_with("word word");
    tab.place_cursor(tab.text().len());
    assert!(!suggest(&mut tab, 3), "prefix equal to a full word");
    // The document text omits an unaccepted ghost, accepts keep it.
    // `feature_snapshot` (the worker-bound form) omits it too.
    let mut tab = tab_with("variable variable var");
    tab.place_cursor(tab.text().len());
    assert!(suggest(&mut tab, 3));
    assert_eq!(tab.text(), "variable variable variable");
    assert_eq!(tab.document_text(), "variable variable var");
    assert_eq!(tab.feature_snapshot(), "variable variable var");
    tab.accept_ghost();
    assert_eq!(tab.document_text(), "variable variable variable");
    // Dismiss restores the text; re-suggesting then accepting keeps
    // the completion and marks the tab dirty.
    let mut tab = tab_with("variable variable var");
    tab.place_cursor(tab.text().len());
    assert!(suggest(&mut tab, 3));
    tab.dismiss_ghost();
    assert_eq!(
        tab.text(),
        "variable variable var",
        "dismiss removes the ghost"
    );
    assert!(tab.ghost.is_none());
    assert!(suggest(&mut tab, 3));
    tab.accept_ghost();
    assert_eq!(tab.text(), "variable variable variable");
    assert!(tab.ghost.is_none());
    assert!(tab.dirty, "accepting marks dirty");
}

#[gtk::test]
fn join_lines() {
    // No selection: join with the next line, keeping the indent.
    let mut tab = tab_with("    hello\nworld\nnext\n");
    tab.place_cursor(0);
    tab.join_lines();
    assert_eq!(tab.text(), "    hello world\nnext\n");
    assert!(tab.dirty);
    // Selection across lines: trimmed, indent preserved.
    let mut tab = tab_with("  one  \n  two\n\tthree\nfour\n");
    let start = tab.buffer.iter_at_offset(0);
    let end = tab
        .buffer
        .iter_at_offset("  one  \n  two\n\tthree\n".chars().count() as i32);
    tab.buffer.select_range(&start, &end);
    tab.join_lines();
    assert_eq!(tab.text(), "  one two three\nfour\n");
    // Last line: no-op, not dirty.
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
fn format_json() {
    // Pretty-prints and preserves key order.
    let mut tab = tab_with("{\"b\":1,\"a\":[1,2]}");
    assert!(tab.format_json());
    assert_eq!(
        tab.text(),
        "{\n  \"b\": 1,\n  \"a\": [\n    1,\n    2\n  ]\n}"
    );
    assert!(tab.dirty);
    // Invalid input leaves the buffer untouched.
    let mut tab = tab_with("{not json");
    assert!(!tab.format_json());
    assert_eq!(tab.text(), "{not json");
    assert!(!tab.dirty);
    // .jsonl formats each line; one bad line rejects the whole file.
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
fn syntax_highlighting_loads() {
    initialxy_text::install_language_specs();
    let scheme = sourceview5::StyleSchemeManager::default().scheme("Adwaita-dark");
    // (path, id, source, required styles, tokens that must parse as strings)
    for (path, id, source, required_styles, string_tokens) in [
        (
            "highlight.json",
            "json",
            r#"{"key": "value", "enabled": true, "nothing": null, "count": 42}"#,
            &[
                "json:keyname",
                "json:string",
                "json:boolean",
                "json:null-value",
                "json:decimal",
            ][..],
            &["\"key\"", "\"value\""][..],
        ),
        (
            "highlight.js",
            "js",
            "const message = \"hello\";",
            &["js:keyword", "js:string", "js:boolean", "js:null-value"][..],
            &["\"hello\""][..],
        ),
        (
            "highlight.php",
            "php",
            "<?php echo \"hello\";",
            &["php:keyword", "php:string", "php:boolean", "php:null-value"][..],
            &["\"hello\""][..],
        ),
    ] {
        let mut tab = EditorTab::new(&Config::default(), scheme.as_ref());
        tab.path = Some(PathBuf::from(path));
        tab.set_text(source);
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
        let text = tab.text();
        for needle in string_tokens {
            let iter = tab
                .buffer
                .iter_at_offset(text.find(needle).unwrap() as i32 + 1);
            let classes = tab.buffer.context_classes_at_iter(&iter);
            assert!(
                classes.iter().any(|class| class.as_str() == "string"),
                "{id} strings were not parsed for {needle}: {classes:?}"
            );
        }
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
fn pure_editor_helpers() {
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

    let text = "héllo héllo";
    assert_eq!(byte_range_from_chars(text, 0, 5), (0, 6));
    assert_eq!(byte_range_from_chars(text, 6, 11), (7, 13));
    assert_eq!(char_range_from_bytes(text, 0, 6), (0, 5));
    assert_eq!(char_range_from_bytes(text, 7, 13), (6, 11));
    assert_eq!(byte_range_from_chars(text, 11, 11), (13, 13));
}

#[gtk::test]
fn line_editing() {
    let mut tab = tab_with("one\ntwo\nthree\n");
    tab.place_cursor(4); // start of "two"
    tab.delete_line();
    assert_eq!(tab.text(), "one\nthree\n");
    assert!(tab.dirty);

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

    let mut tab = tab_with("let x = 1;\nlet y = 2;\n");
    tab.place_cursor(0);
    tab.toggle_comment();
    assert_eq!(tab.text(), "// let x = 1;\nlet y = 2;\n");
    tab.toggle_comment();
    assert_eq!(tab.text(), "let x = 1;\nlet y = 2;\n");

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

#[gtk::test]
fn indentation_modes_and_selection_editing() {
    use initialxy_text::indent::IndentUnit;

    let mut tab = tab_with("");
    tab.set_indent_unit(IndentUnit::Tabs);
    tab.set_tab_size(4);
    tab.set_text("value");
    tab.place_cursor(0);
    tab.tab(false);
    assert_eq!(tab.text(), "\tvalue");
    assert_eq!(tab.view.tab_width(), 4);
    assert!(!tab.view.is_insert_spaces_instead_of_tabs());
    tab.tab(true);
    assert_eq!(tab.text(), "value");

    tab.set_indent_unit(IndentUnit::Spaces);
    tab.set_tab_size(4);
    tab.place_cursor(0);
    tab.tab(false);
    assert_eq!(tab.text(), "    value");
    assert!(tab.view.is_insert_spaces_instead_of_tabs());
    tab.tab(true);
    assert_eq!(tab.text(), "value");

    tab.set_text("one\ntwo");
    tab.set_indent_unit(IndentUnit::Tabs);
    tab.set_tab_size(2);
    tab.buffer
        .select_range(&tab.buffer.start_iter(), &tab.buffer.end_iter());
    tab.tab(false);
    assert_eq!(tab.text(), "\tone\n\ttwo");
    tab.buffer
        .select_range(&tab.buffer.start_iter(), &tab.buffer.end_iter());
    tab.tab(true);
    assert_eq!(tab.text(), "one\ntwo");

    tab.set_text("é\n🙂");
    tab.set_indent_unit(IndentUnit::Spaces);
    tab.set_tab_size(2);
    tab.buffer
        .select_range(&tab.buffer.start_iter(), &tab.buffer.end_iter());
    tab.tab(false);
    assert_eq!(tab.text(), "  é\n  🙂");
}

#[gtk::test]
fn indentation_state_is_per_tab_and_survives_config_reload() {
    use initialxy_text::indent::IndentUnit;

    let mut first = tab_with("");
    let second = tab_with("");
    first.set_indent_unit(IndentUnit::Spaces);
    first.set_tab_size(4);
    assert_eq!(
        second.indentation_policy(),
        initialxy_text::indent::IndentPolicy::new(IndentUnit::Tabs, 2)
    );

    let mut cfg = Config::default();
    cfg.editor.default_indent_with_space = false;
    cfg.editor.default_tab_size = 8;
    first.apply_settings(&cfg);
    assert_eq!(
        first.indentation_policy(),
        initialxy_text::indent::IndentPolicy::new(IndentUnit::Spaces, 4)
    );
    let fresh = EditorTab::new(&cfg, None);
    assert_eq!(
        fresh.indentation_policy(),
        initialxy_text::indent::IndentPolicy::new(IndentUnit::Tabs, 8)
    );
}

#[gtk::test]
fn native_auto_indent_is_preserved() {
    let tab = tab_with("    value");
    assert!(tab.view.is_auto_indent());
    assert!(tab.view.is_indent_on_tab());
}

#[gtk::test]
fn spellcheck_ranges_apply_and_clear_on_the_main_thread() {
    let tab = tab_with("good mispeling");
    tab.set_spellcheck_ranges(&[
        initialxy_text::spellcheck::SpellRange { start: 5, end: 14 },
        initialxy_text::spellcheck::SpellRange {
            start: 999,
            end: 1000,
        },
    ]);
    let has_tag = |offset| {
        tab.buffer
            .iter_at_offset(offset)
            .tags()
            .iter()
            .any(|tag| tag.name().as_deref() == Some("spellcheck"))
    };
    assert!(!has_tag(0));
    assert!(has_tag(5));
    assert!(has_tag(13));
    tab.clear_spellcheck();
    assert!(!has_tag(5));
}

#[gtk::test]
fn accepting_ghost_advances_the_document_revision() {
    let mut tab = tab_with("one");
    tab.place_cursor(3);
    assert!(tab.insert_ghost(3, " two"));
    let before = tab.document_revision();
    tab.accept_ghost();
    assert_eq!(tab.text(), "one two");
    assert!(tab.document_revision() > before);
}

#[gtk::test]
fn spellcheck_underline_is_solid() {
    let tab = EditorTab::new(&Config::default(), None);
    assert_eq!(
        tab.spellcheck_tag.property::<pango::Underline>("underline"),
        pango::Underline::Single
    );
}

#[gtk::test]
fn spellcheck_underline_uses_an_independent_scheme_color() {
    let dir = std::env::temp_dir().join(format!("editor-spellcheck-scheme-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let id = format!("editor-spellcheck-probe-{}", std::process::id());
    std::fs::write(
        dir.join(format!("{id}.xml")),
        format!(
            r##"<?xml version="1.0" encoding="UTF-8"?>
<style-scheme id="{id}" _name="{id}" parent-scheme="Adwaita-dark" version="1.0">
  <style name="def:error" foreground="#ff00ff"/>
</style-scheme>
"##
        ),
    )
    .unwrap();
    initialxy_text::appearance::install_theme_search_path(&dir);
    let scheme = sourceview5::StyleSchemeManager::default()
        .scheme(&id)
        .expect("spellcheck probe scheme");
    let tab = EditorTab::new(&Config::default(), Some(&scheme));
    let color = tab
        .spellcheck_tag
        .property::<Option<gtk::gdk::RGBA>>("underline-rgba")
        .expect("scheme underline color");
    assert!((color.red() - 1.0).abs() < 0.001);
    assert!(color.green().abs() < 0.001);
    assert!((color.blue() - 1.0).abs() < 0.001);
    assert!(tab.spellcheck_tag.property::<bool>("underline-rgba-set"));
    assert!(
        !tab.spellcheck_tag.property::<bool>("foreground-set"),
        "the text foreground must remain untouched"
    );

    tab.set_style_scheme(None);
    assert!(!tab.spellcheck_tag.property::<bool>("underline-rgba-set"));
    let _ = std::fs::remove_dir_all(&dir);
}

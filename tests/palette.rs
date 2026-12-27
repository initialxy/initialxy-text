use gtk::prelude::*;
use gtk4 as gtk;
use initialxy_text::commands::{PaletteItem, PaletteTarget};
use initialxy_text::palette::{
    quick_open_listing, split_cd, word_backward_range, Palette, PaletteMode,
};
use std::path::PathBuf;

fn quick_open_fixture() -> (Palette, PathBuf) {
    let root = std::env::temp_dir().join(format!("initialxy-quickopen-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src/sub")).unwrap();
    std::fs::create_dir_all(root.join("src/szz")).unwrap();
    std::fs::create_dir_all(root.join("data")).unwrap();
    std::fs::create_dir_all(root.join("docs")).unwrap();
    std::fs::write(root.join("src/main.rs"), "").unwrap();
    std::fs::write(root.join("src/lib.rs"), "").unwrap();
    std::fs::write(root.join("src/szz/test.md"), "").unwrap();
    std::fs::write(root.join("README.md"), "").unwrap();
    std::fs::write(root.join("AGENTS.md"), "").unwrap();
    let mut palette = Palette::new();
    palette.set_quick_open_dir(root.clone());
    palette.open(PaletteMode::QuickOpen);
    palette.refresh();
    (palette, root)
}

#[gtk::test]
fn quick_open_tab_completes_directory_and_keeps_entry_focus() {
    let (mut palette, root) = quick_open_fixture();
    palette.entry.set_text("sr");
    palette.refresh();
    palette.complete_tab();
    assert_eq!(palette.entry.text().as_str(), "src/");
    assert!(palette.is_visible(), "palette must stay open on Tab");
    // Next segment filters inside src/.
    palette.entry.set_text("src/ma");
    palette.refresh();
    let labels: Vec<&str> = palette.items().iter().map(|i| i.label.as_str()).collect();
    assert!(labels.contains(&"main.rs"), "items: {labels:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[gtk::test]
fn quick_open_prefix_matches_are_ranked_before_substring_matches() {
    let (mut palette, root) = quick_open_fixture();
    palette.entry.set_text("a");
    palette.refresh();
    let labels: Vec<&str> = palette.items().iter().map(|i| i.label.as_str()).collect();
    assert_eq!(labels.first(), Some(&"AGENTS.md"), "items: {labels:?}");
    assert!(labels.contains(&"data/"), "items: {labels:?}");

    palette.entry.set_text("s");
    palette.refresh();
    let labels: Vec<&str> = palette.items().iter().map(|i| i.label.as_str()).collect();
    assert_eq!(labels.first(), Some(&"src/"), "items: {labels:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[gtk::test]
fn quick_open_explicit_selection_tab_uses_selected_nested_directory() {
    let (mut palette, root) = quick_open_fixture();
    palette.entry.set_text("src/s");
    palette.refresh();
    // The first row is the implicit prefix match; move to another row and
    // ensure Tab uses that row rather than running another prefix search.
    palette.move_selection(1);
    let selected = palette.selected_item().unwrap();
    palette.complete_tab();
    let expected = format!("src/{}/", selected.label.trim_end_matches('/'));
    assert_eq!(palette.entry.text().as_str(), expected);
    assert_eq!(palette.quick_open_dir(), root);

    palette.entry.set_text("src/s");
    palette.refresh();
    palette.move_selection(1);
    assert_eq!(palette.enter_quick_open(), None);
    assert_eq!(palette.entry.text().as_str(), expected);
    assert_eq!(palette.quick_open_dir(), root);
    let _ = std::fs::remove_dir_all(&root);
}

#[gtk::test]
fn quick_open_empty_final_segment_tab_and_enter_use_highlighted_row() {
    let (mut palette, root) = quick_open_fixture();
    palette.entry.set_text("src/");
    palette.refresh();
    let first = palette.selected_item().unwrap();
    assert_eq!(first.label, "sub/");
    palette.complete_tab();
    assert_eq!(palette.entry.text().as_str(), "src/sub/");
    assert_eq!(palette.quick_open_dir(), root);

    palette.entry.set_text("src/");
    palette.refresh();
    assert_eq!(palette.enter_quick_open(), None);
    assert_eq!(palette.entry.text().as_str(), "src/sub/");
    assert_eq!(palette.quick_open_dir(), root);
    let _ = std::fs::remove_dir_all(&root);
}

#[gtk::test]
fn quick_open_empty_final_segment_file_enter_opens_and_tab_populates() {
    let (mut palette, root) = quick_open_fixture();
    palette.entry.set_text("src/szz/");
    palette.refresh();
    assert_eq!(palette.selected_item().unwrap().label, "test.md");
    assert_eq!(
        palette.enter_quick_open(),
        Some(PaletteTarget::OpenPath(root.join("src/szz/test.md")))
    );

    palette.entry.set_text("src/szz/");
    palette.refresh();
    palette.complete_tab();
    assert_eq!(palette.entry.text().as_str(), "src/szz/test.md");
    assert!(palette.is_visible());
    let _ = std::fs::remove_dir_all(&root);
}

#[gtk::test]
fn quick_open_explicit_file_selection_enter_opens_and_tab_populates() {
    let (mut palette, root) = quick_open_fixture();
    palette.entry.set_text("src/ma");
    palette.refresh();
    palette.move_selection(1);
    let selected = palette.selected_item().unwrap();
    let path = match selected.target {
        PaletteTarget::OpenPath(path) => path,
        other => panic!("expected a file, got {other:?}"),
    };
    assert_eq!(
        palette.enter_quick_open(),
        Some(PaletteTarget::OpenPath(path.clone()))
    );

    palette.entry.set_text("src/ma");
    palette.refresh();
    palette.move_selection(1);
    palette.complete_tab();
    assert_eq!(palette.entry.text().as_str(), "src/main.rs");
    assert!(
        palette.is_visible(),
        "Tab populates a file without opening it"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[gtk::test]
fn quick_open_mouse_directory_populates_instead_of_cd() {
    let (mut palette, root) = quick_open_fixture();
    palette.entry.set_text("s");
    palette.refresh();
    let target = palette
        .items()
        .iter()
        .find_map(|item| match &item.target {
            PaletteTarget::NavigateDir(path) if path == &root.join("src") => {
                Some(item.target.clone())
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(palette.activate_target(target), None);
    assert_eq!(palette.entry.text().as_str(), "src/");
    assert_eq!(palette.quick_open_dir(), root);
    let _ = std::fs::remove_dir_all(&root);
}

#[gtk::test]
fn quick_open_completion_leaves_cursor_at_end_unselected() {
    let (mut palette, root) = quick_open_fixture();
    palette.entry.set_text("sr");
    palette.refresh();
    palette.complete_tab();
    assert_eq!(palette.entry.text().as_str(), "src/");
    palette.entry.grab_focus();
    assert_eq!(
        gtk::prelude::EditableExt::selection_bounds(&palette.entry),
        None,
        "no selection may remain after completion"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[gtk::test]
fn quick_open_enter_on_directory_extends_path_and_on_file_opens() {
    let (mut palette, root) = quick_open_fixture();
    palette.entry.set_text("src");
    assert_eq!(
        palette.enter_quick_open(),
        None,
        "dir should stay in palette"
    );
    assert_eq!(palette.entry.text().as_str(), "src/");
    palette.entry.set_text("src/main.rs");
    assert_eq!(
        palette.enter_quick_open(),
        Some(PaletteTarget::OpenPath(root.join("src/main.rs")))
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[gtk::test]
fn quick_open_cd_rebases_and_dotdot_navigates() {
    let (mut palette, root) = quick_open_fixture();
    palette.entry.set_text("cd src");
    assert_eq!(palette.enter_quick_open(), None);
    assert_eq!(palette.quick_open_dir(), root.join("src"));
    assert_eq!(palette.entry.text().as_str(), "");
    palette.entry.set_text("../README.md");
    assert_eq!(
        palette.enter_quick_open(),
        Some(PaletteTarget::OpenPath(root.join("README.md")))
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[gtk::test]
fn quick_open_cd_persists_across_reopenings() {
    let (mut palette, root) = quick_open_fixture();
    palette.entry.set_text("cd src");
    assert_eq!(palette.enter_quick_open(), None);
    assert_eq!(palette.quick_open_dir(), root.join("src"));
    // Reopening Quick Open must not forget the `cd` directory.
    palette.close();
    palette.open(PaletteMode::QuickOpen);
    palette.refresh();
    assert_eq!(palette.quick_open_dir(), root.join("src"));
    let labels: Vec<&str> = palette.items().iter().map(|i| i.label.as_str()).collect();
    assert!(labels.contains(&"main.rs"), "items: {labels:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[gtk::test]
fn quick_open_lists_and_navigates_dotfiles() {
    let (mut palette, root) = quick_open_fixture();
    std::fs::create_dir(root.join(".config")).unwrap();
    std::fs::write(root.join(".config/initialxy-text.toml"), "").unwrap();
    std::fs::write(root.join(".env"), "").unwrap();
    palette.refresh();

    let labels: Vec<&str> = palette.items().iter().map(|i| i.label.as_str()).collect();
    assert!(labels.contains(&".config/"), "items: {labels:?}");
    assert!(labels.contains(&".env"), "items: {labels:?}");

    palette.entry.set_text(".config");
    assert_eq!(palette.enter_quick_open(), None);
    assert_eq!(palette.entry.text().as_str(), ".config/");
    let labels: Vec<&str> = palette.items().iter().map(|i| i.label.as_str()).collect();
    assert!(labels.contains(&"initialxy-text.toml"), "items: {labels:?}");
    let _ = std::fs::remove_dir_all(&root);
}

fn apply_word_backward(text: &str, cursor: usize) -> Option<String> {
    let (start, end) = word_backward_range(text, cursor)?;
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<char> = chars[..start].to_vec();
    out.extend_from_slice(&chars[end..]);
    Some(out.into_iter().collect())
}

#[test]
fn word_backward_range_deletes_one_path_segment() {
    assert_eq!(apply_word_backward("src/main.rs", 11), Some("src/".into()));
    assert_eq!(apply_word_backward("src/sub/", 8), Some("src/".into()));
    assert_eq!(apply_word_backward("src/", 4), Some(String::new()));
    assert_eq!(apply_word_backward("/usr/local/", 11), Some("/usr/".into()));
    assert_eq!(apply_word_backward("../README.md", 12), Some("../".into()));
    // Mid-word cursor: only the run behind the cursor is removed.
    assert_eq!(
        apply_word_backward("src/main.rs", 7),
        Some("src/n.rs".into())
    );
    // Cursor at a segment boundary deletes the preceding segment.
    assert_eq!(
        apply_word_backward("src/main.rs", 4),
        Some("main.rs".into())
    );
    assert_eq!(apply_word_backward("", 0), None);
    assert_eq!(apply_word_backward("src", 0), None);
}

#[test]
fn word_backward_range_discards_whitespace_with_the_word() {
    assert_eq!(apply_word_backward("cd src", 6), Some("cd ".into()));
    assert_eq!(apply_word_backward("cd ", 3), Some(String::new()));
    assert_eq!(apply_word_backward("foo bar   ", 10), Some("foo ".into()));
    // Non-ASCII segments are counted in characters, not bytes.
    assert_eq!(
        apply_word_backward("src/ma\u{00f1}ana.rs", 13),
        Some("src/".into())
    );
}

#[gtk::test]
fn quick_open_alt_backspace_deletes_word_backward_and_refreshes() {
    let (mut palette, root) = quick_open_fixture();
    palette.entry.set_text("src/main.rs");
    gtk::prelude::EditableExt::set_position(&palette.entry, 11);
    palette.refresh();
    assert!(palette.delete_word_backward());
    assert_eq!(palette.entry.text().as_str(), "src/");
    assert_eq!(gtk::prelude::EditableExt::position(&palette.entry), 4);
    let labels: Vec<&str> = palette.items().iter().map(|i| i.label.as_str()).collect();
    assert!(labels.contains(&"main.rs"), "items: {labels:?}");

    // Repeated presses walk up one directory at a time.
    palette.entry.set_text("src/sub/");
    gtk::prelude::EditableExt::set_position(&palette.entry, 8);
    palette.refresh();
    assert!(palette.delete_word_backward());
    assert_eq!(palette.entry.text().as_str(), "src/");
    assert!(palette.delete_word_backward());
    assert_eq!(palette.entry.text().as_str(), "");
    assert!(!palette.delete_word_backward(), "empty entry is a no-op");
    let _ = std::fs::remove_dir_all(&root);
}

#[gtk::test]
fn quick_open_alt_backspace_uses_cursor_and_selection() {
    let (mut palette, root) = quick_open_fixture();
    palette.entry.set_text("src/main.rs");
    palette.refresh();
    gtk::prelude::EditableExt::set_position(&palette.entry, 7);
    assert!(palette.delete_word_backward());
    assert_eq!(palette.entry.text().as_str(), "src/n.rs");
    assert_eq!(gtk::prelude::EditableExt::position(&palette.entry), 4);

    palette.entry.set_text("src/main.rs");
    palette.refresh();
    gtk::prelude::EditableExt::select_region(&palette.entry, 4, 8);
    assert!(palette.delete_word_backward());
    assert_eq!(palette.entry.text().as_str(), "src/.rs");
    assert_eq!(gtk::prelude::EditableExt::position(&palette.entry), 4);
    let _ = std::fs::remove_dir_all(&root);
}

#[gtk::test]
fn alt_backspace_is_quick_open_only() {
    let (mut palette, root) = quick_open_fixture();
    palette.open(PaletteMode::Commands);
    palette.entry.set_text("file");
    assert!(!palette.delete_word_backward());
    assert_eq!(palette.entry.text().as_str(), "file");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn quick_open_listing_splits_path_expression() {
    let base = PathBuf::from("/home/user/proj");
    assert_eq!(
        quick_open_listing(&base, "src/ma"),
        (base.join("src"), "ma".to_string(), true)
    );
    assert_eq!(
        quick_open_listing(&base, "src/"),
        (base.join("src"), String::new(), true)
    );
    assert_eq!(
        quick_open_listing(&base, "main"),
        (base.clone(), "main".to_string(), false)
    );
    assert_eq!(split_cd("cd src"), (true, "src"));
    assert_eq!(split_cd("src"), (false, "src"));
}

#[test]
fn palette_targets_remain_typed() {
    let path = PathBuf::from("/tmp/example.rs");
    let item = PaletteItem {
        label: "example.rs".into(),
        hint: String::new(),
        target: PaletteTarget::OpenPath(path.clone()),
    };
    assert_eq!(item.target, PaletteTarget::OpenPath(path));
    assert_eq!(
        PaletteItem::action(initialxy_text::commands::Action::Find).target,
        PaletteTarget::Action(initialxy_text::commands::Action::Find)
    );
}

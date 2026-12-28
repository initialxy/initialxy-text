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
    std::fs::write(root.join("notes-alpha.txt"), "").unwrap();
    std::fs::write(root.join("notes-beta.txt"), "").unwrap();
    let mut palette = Palette::new();
    palette.set_quick_open_dir(root.clone());
    palette.open(PaletteMode::QuickOpen);
    palette.refresh();
    (palette, root)
}

#[gtk::test]
fn palette_modes_use_specific_placeholder_text() {
    let mut palette = Palette::new();

    palette.open(PaletteMode::Commands);
    assert_eq!(
        palette.entry.placeholder_text().as_deref(),
        Some("Search commands to run")
    );

    palette.open(PaletteMode::QuickOpen);
    assert_eq!(
        palette.entry.placeholder_text().as_deref(),
        Some("Open a file · Tab completes · cd sets base dir")
    );

    palette.open(PaletteMode::Commands);
    assert_eq!(
        palette.entry.placeholder_text().as_deref(),
        Some("Search commands to run")
    );
}

#[gtk::test]
fn quick_open_tab_completes_paths_and_keeps_entry_focus() {
    let (mut palette, root) = quick_open_fixture();
    palette.entry.set_text("sr");
    palette.refresh();
    palette.complete_tab();
    assert_eq!(palette.entry.text().as_str(), "src/");
    assert!(palette.is_visible(), "palette must stay open on Tab");
    // Completion leaves the cursor at the end, unselected.
    palette.entry.grab_focus();
    assert_eq!(
        gtk::prelude::EditableExt::selection_bounds(&palette.entry),
        None,
        "no selection may remain after completion"
    );
    // A unique file match is inserted in full without an explicit selection.
    palette.entry.set_text("src/ma");
    palette.refresh();
    palette.complete_tab();
    assert_eq!(palette.entry.text().as_str(), "src/main.rs");
    assert!(palette.is_visible(), "Tab must not open the completed file");

    // Multiple file matches extend only to their longest common prefix.
    palette.entry.set_text("no");
    palette.refresh();
    palette.complete_tab();
    assert_eq!(palette.entry.text().as_str(), "notes-");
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
fn quick_open_explicit_selection_uses_the_selected_row() {
    let (mut palette, root) = quick_open_fixture();
    // Directory: Tab uses the selected row, not a fresh prefix search.
    palette.entry.set_text("src/s");
    palette.refresh();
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
    // File: Enter opens the selected file, Tab only populates it.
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
fn quick_open_empty_final_segment_uses_highlighted_row() {
    let (mut palette, root) = quick_open_fixture();
    // Directory: Tab and Enter both take the highlighted row.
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
    // File: Enter opens it, Tab only populates the path.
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
fn quick_open_cd_rebases_and_persists() {
    let (mut palette, root) = quick_open_fixture();
    // File candidates must not leak into `cd` completion.
    palette.entry.set_text("cd README");
    palette.complete_tab();
    assert_eq!(palette.entry.text().as_str(), "cd README");

    palette.entry.set_text("cd src");
    assert_eq!(palette.enter_quick_open(), None);
    assert_eq!(palette.quick_open_dir(), root.join("src"));
    assert_eq!(palette.entry.text().as_str(), "");
    // `..` resolves against the rebased directory.
    palette.entry.set_text("../README.md");
    assert_eq!(
        palette.enter_quick_open(),
        Some(PaletteTarget::OpenPath(root.join("README.md")))
    );
    // Reopening Quick Open must not forget the `cd` directory.
    palette.entry.set_text("cd src");
    assert_eq!(palette.enter_quick_open(), None);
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
fn word_backward_range_cases() {
    // (text, cursor, expected after deleting one word backwards)
    for (text, cursor, expected) in [
        ("src/main.rs", 11, Some("src/".to_string())),
        ("src/sub/", 8, Some("src/".to_string())),
        ("src/", 4, Some(String::new())),
        ("/usr/local/", 11, Some("/usr/".to_string())),
        ("../README.md", 12, Some("../".to_string())),
        // Mid-word cursor: only the run behind the cursor is removed.
        ("src/main.rs", 7, Some("src/n.rs".to_string())),
        // Cursor at a segment boundary deletes the preceding segment.
        ("src/main.rs", 4, Some("main.rs".to_string())),
        // Whitespace is discarded with the word.
        ("cd src", 6, Some("cd ".to_string())),
        ("cd ", 3, Some(String::new())),
        ("foo bar   ", 10, Some("foo ".to_string())),
        // Non-ASCII segments are counted in characters, not bytes.
        ("src/ma\u{00f1}ana.rs", 13, Some("src/".to_string())),
        ("", 0, None),
        ("src", 0, None),
    ] {
        assert_eq!(
            apply_word_backward(text, cursor),
            expected,
            "{text:?}@{cursor}"
        );
    }
}

#[gtk::test]
fn quick_open_alt_backspace() {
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
fn palette_pure_helpers() {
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

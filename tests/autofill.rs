use gtk4 as gtk;
use initialxy_text::config::Config;
use initialxy_text::editor::EditorTab;
use initialxy_text::features::autofill::{AutofillController, GhostKey};
use initialxy_text::tab::TabId;
use initialxy_text::worker::WorkerResult;

fn editor_with_ghost() -> EditorTab {
    let mut editor = EditorTab::new(&Config::default(), None);
    editor.set_text("function fun");
    let cursor = editor.text().chars().count();
    assert!(editor.insert_ghost(cursor, "ction"));
    editor
}

#[gtk::test]
fn ghost_keys_accept_and_dismiss() {
    let controller = AutofillController::new();
    let mut editor = editor_with_ghost();
    assert_eq!(
        controller.handle_key(gtk::gdk::Key::Tab, false, false, &mut editor),
        GhostKey::Handled
    );
    assert!(editor.ghost.is_none());
    assert!(
        editor.text().ends_with("function"),
        "text: {}",
        editor.text()
    );

    let mut editor = editor_with_ghost();
    assert_eq!(
        controller.handle_key(gtk::gdk::Key::Escape, false, false, &mut editor),
        GhostKey::Handled
    );
    assert!(editor.ghost.is_none());
    assert_eq!(editor.text(), "function fun");
}

#[gtk::test]
fn results_reject_stale_generation_and_moved_cursor() {
    let controller = AutofillController::new();
    let generation = controller.invalidate();
    let mut editor = EditorTab::new(&Config::default(), None);
    editor.set_text("abc");
    editor.place_cursor(1);
    let stale = WorkerResult::Autofill {
        generation: generation + 1,
        tab_uid: TabId(1),
        cursor: 1,
        suggestion: Some("x".into()),
    };
    assert!(!controller.apply(stale, &mut editor, TabId(1)));
    let moved = WorkerResult::Autofill {
        generation,
        tab_uid: TabId(1),
        cursor: 0,
        suggestion: Some("x".into()),
    };
    assert!(!controller.apply(moved, &mut editor, TabId(1)));
    assert!(editor.ghost.is_none());
}

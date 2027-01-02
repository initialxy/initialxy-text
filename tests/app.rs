use gtk::prelude::*;
use gtk4 as gtk;
use initialxy_text::app::{schedule_preview_for, App};
use initialxy_text::editor::{ruler_column_x, EditorTab};
use initialxy_text::features::find::FindController;
use initialxy_text::palette::PaletteMode;
use initialxy_text::tab::TabKind;
use initialxy_text::workspace::{Dir, LeafId, LeafState, Tree};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::Ordering;

fn test_app() -> Rc<RefCell<App>> {
    App::new(gtk::Window::new())
}

fn tab_counts(app: &App) -> Vec<usize> {
    app.all_leaves()
        .iter()
        .map(|id| app.workspace.leaf(*id).unwrap().tabs.len())
        .collect()
}

fn focused_leaf(app: &App) -> LeafId {
    app.workspace.focused_leaf.unwrap()
}

fn focused_find(app: &App) -> &FindController {
    &app.find[&focused_leaf(app)]
}

fn focused_find_mut(app: &mut App) -> &mut FindController {
    let leaf_id = focused_leaf(app);
    app.find.get_mut(&leaf_id).unwrap()
}

fn leaf_state(app: &App, id: LeafId) -> LeafState {
    app.workspace.leaf(id).unwrap().clone()
}

fn stack_visible_uid(app: &App, leaf_id: LeafId) -> Option<String> {
    app.pane_view
        .leaf_view(leaf_id)
        .unwrap()
        .stack
        .visible_child_name()
        .map(|name| name.to_string())
}

fn replace_all_result(app: &App, replacement: &str) -> initialxy_text::worker::WorkerResult {
    let editor = app.focused_editor().unwrap();
    let editor = editor.borrow();
    initialxy_text::worker::WorkerResult::ReplaceAll {
        generation: focused_find(app).replace_generation.load(Ordering::SeqCst),
        document_revision: editor.document_revision(),
        leaf_id: focused_leaf(app),
        tab_uid: app.focused_tab().unwrap().uid,
        outcome: Ok(replacement.into()),
    }
}

fn tmp_file(name: &str, contents: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("initialxy-test-{}-{name}", std::process::id()));
    std::fs::write(&path, contents).unwrap();
    path
}

#[gtk::test]
fn tab_activation_and_closing() {
    let app = test_app();
    app.borrow_mut().new_tab();
    let app = app.borrow();
    assert_eq!(tab_counts(&app), vec![1]);
    assert_eq!(Some(focused_leaf(&app)), app.all_leaves().first().copied());

    let app = test_app();
    for _ in 0..2 {
        app.borrow_mut().new_tab();
    }
    let leaf_id = focused_leaf(&app.borrow());
    for (requested, expected) in [(1, 1), (0, 0), (99, 1)] {
        app.borrow_mut().activate_tab(leaf_id, requested);
        assert_eq!(leaf_state(&app.borrow(), leaf_id).active, expected);
    }

    let app = test_app();
    for _ in 0..3 {
        app.borrow_mut().new_tab();
    }
    let leaf_id = focused_leaf(&app.borrow());
    for expected in [0, 1, 2] {
        app.borrow_mut().next_tab(1);
        assert_eq!(leaf_state(&app.borrow(), leaf_id).active, expected);
    }

    let app = test_app();
    for _ in 0..3 {
        app.borrow_mut().new_tab();
    }
    let leaf_id = focused_leaf(&app.borrow());
    app.borrow_mut().close_tab_checked(leaf_id, 0);
    let leaf = leaf_state(&app.borrow(), leaf_id);
    assert_eq!(leaf.tabs.len(), 2);
    assert!(leaf.active < leaf.tabs.len());

    let app = test_app();
    app.borrow_mut().new_tab();
    let leaf_id = focused_leaf(&app.borrow());
    app.borrow_mut().close_tab_checked(leaf_id, 0);
    assert!(matches!(app.borrow().workspace.tree, Tree::Empty));
}

#[gtk::test]
fn move_tab_splits() {
    let app = test_app();
    app.borrow_mut().new_tab();
    app.borrow_mut().new_tab();
    app.borrow_mut().move_tab(Dir::Right);
    let app = app.borrow();
    let mut counts = tab_counts(&app);
    counts.sort_unstable();
    assert_eq!(counts, vec![1, 1]);
    assert_eq!(app.all_leaves().len(), 2);

    let app = test_app();
    app.borrow_mut().new_tab();
    app.borrow_mut().move_tab(Dir::Right);
    let app = app.borrow();
    assert!(matches!(app.workspace.tree, Tree::Leaf(_)));
    assert_eq!(tab_counts(&app), vec![1]);

    let app = test_app();
    app.borrow_mut().new_tab();
    app.borrow_mut().new_tab();
    app.borrow_mut().move_tab(Dir::Left);
    let app = app.borrow();
    assert!(matches!(app.workspace.tree, Tree::Split { .. }));
    assert_eq!(leaf_state(&app, focused_leaf(&app)).tabs.len(), 1);

    let app = test_app();
    app.borrow_mut().new_tab();
    app.borrow_mut().new_tab();
    app.borrow_mut().move_tab(Dir::Right);
    app.borrow_mut().move_tab(Dir::Left);
    let app = app.borrow();
    assert!(matches!(app.workspace.tree, Tree::Leaf(_)));
    assert_eq!(tab_counts(&app), vec![2]);
    let leaf = leaf_state(&app, focused_leaf(&app));
    let uid = leaf.tabs[leaf.active];
    assert_eq!(
        stack_visible_uid(&app, focused_leaf(&app)),
        Some(format!("tab-{uid}"))
    );
}

#[gtk::test]
fn move_then_close_keeps_remaining_leaf_visible() {
    let app = test_app();
    app.borrow_mut().new_tab();
    app.borrow_mut().new_tab();
    app.borrow_mut().move_tab(Dir::Right);
    let (moving, remaining) = {
        let app = app.borrow();
        let moving = focused_leaf(&app);
        let remaining = app
            .all_leaves()
            .into_iter()
            .find(|id| *id != moving)
            .unwrap();
        (moving, remaining)
    };
    app.borrow_mut().close_tab_checked(moving, 0);
    pump();
    let app = app.borrow();
    assert!(matches!(app.workspace.tree, Tree::Leaf(_)));
    assert_eq!(leaf_state(&app, remaining).tabs.len(), 1);
    let uid = leaf_state(&app, remaining).tabs[0];
    assert_eq!(
        stack_visible_uid(&app, remaining),
        Some(format!("tab-{uid}"))
    );
    assert!(app
        .pane_view
        .leaf_view(remaining)
        .unwrap()
        .container
        .parent()
        .is_some());

    let window = gtk::Window::new();
    let app = App::new(window.clone());
    window.present();
    app.borrow_mut().new_tab();
    app.borrow_mut().new_tab();
    app.borrow_mut().move_tab(Dir::Right);
    pump();
    let (moving, remaining) = {
        let app = app.borrow();
        let moving = focused_leaf(&app);
        let remaining = app
            .all_leaves()
            .into_iter()
            .find(|id| *id != moving)
            .unwrap();
        (moving, remaining)
    };
    app.borrow_mut().close_tab_checked(moving, 0);
    pump();
    let app = app.borrow();
    assert!(matches!(app.workspace.tree, Tree::Leaf(_)));
    assert!(app
        .pane_view
        .leaf_view(remaining)
        .unwrap()
        .container
        .is_mapped());

    let window = gtk::Window::new();
    let app = App::new(window.clone());
    window.present();
    let first = tmp_file("mv1.rs", "fn a() {}\n");
    let second = tmp_file("mv2.rs", "fn b() {}\n");
    app.borrow_mut().new_tab();
    app.borrow_mut().open_path(first.clone());
    app.borrow_mut().open_path(second.clone());
    pump();
    app.borrow_mut().move_tab(Dir::Right);
    pump();
    let (moving, remaining) = {
        let app = app.borrow();
        let moving = focused_leaf(&app);
        let remaining = app
            .all_leaves()
            .into_iter()
            .find(|id| *id != moving)
            .unwrap();
        (moving, remaining)
    };
    let index = leaf_state(&app.borrow(), moving).active;
    app.borrow_mut().close_tab_checked(moving, index);
    pump();
    let app = app.borrow();
    assert!(matches!(app.workspace.tree, Tree::Leaf(_)));
    let leaf = leaf_state(&app, remaining);
    let expected = format!("tab-{}", leaf.tabs[leaf.active]);
    assert_eq!(stack_visible_uid(&app, remaining), Some(expected));
    assert!(app
        .pane_view
        .leaf_view(remaining)
        .unwrap()
        .container
        .is_mapped());
    drop(app);
    let _ = std::fs::remove_file(first);
    let _ = std::fs::remove_file(second);
}

fn tag_names_at(editor: &EditorTab, offset: i32) -> Vec<String> {
    editor
        .buffer
        .iter_at_offset(offset)
        .tags()
        .iter()
        .filter_map(|tag| tag.name().map(|name| name.to_string()))
        .collect()
}

fn emit_file_drop(target: &gtk::DropTarget, value: glib::Value) -> bool {
    // GtkDropTarget::drop declares a GValue parameter; BoxedValue wraps
    // the concrete FileList/GFile value for a safe synthetic emission.
    target.emit_by_name("drop", &[&glib::BoxedValue(value), &0.0_f64, &0.0_f64])
}

fn pump() {
    let context = glib::MainContext::default();
    for _ in 0..20 {
        context.iteration(false);
    }
}

fn clipboard_text() -> String {
    let clipboard = gtk::gdk::Display::default()
        .expect("clipboard display")
        .clipboard();
    glib::MainContext::default()
        .block_on(clipboard.read_text_future())
        .expect("clipboard read")
        .expect("clipboard text")
        .to_string()
}

/// Pump the main context until the leaf's find matches equal
/// `expected` (debounce + worker round trip) or the deadline passes.
fn pump_until_matches(app: &Rc<RefCell<App>>, leaf: LeafId, expected: &[(usize, usize)]) -> bool {
    let context = glib::MainContext::default();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while std::time::Instant::now() < deadline {
        context.iteration(false);
        if app.borrow().find[&leaf].matches.as_slice() == expected {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    app.borrow().find[&leaf].matches.as_slice() == expected
}

fn ruler_text_x(app: &App) -> (i32, i32) {
    let editor = app.focused_editor().unwrap();
    let editor = editor.borrow();
    let ruler_x = ruler_column_x(&editor.view, 120).expect("ruler x");
    let iter = editor.buffer.iter_at_offset(120);
    let location = editor.view.iter_location(&iter);
    let (text_x, _) = editor.view.buffer_to_window_coords(
        gtk::TextWindowType::Widget,
        location.x(),
        location.y(),
    );
    (ruler_x, text_x)
}

fn pump_until(mut condition: impl FnMut() -> bool) -> bool {
    for _ in 0..100 {
        pump();
        if condition() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    condition()
}

#[gtk::test]
fn find_next_moves_only_current_tag() {
    let app = test_app();
    app.borrow_mut().new_tab();
    let editor = app.borrow().focused_editor().unwrap();
    editor.borrow_mut().set_text("foo bar foo");
    {
        let mut app = app.borrow_mut();
        focused_find_mut(&mut app).matches = vec![(0, 3), (8, 11)];
        focused_find_mut(&mut app).current = 0;
        app.apply_find_highlights(&editor);
    }
    assert!(tag_names_at(&editor.borrow(), 1).contains(&"find-current".to_string()));
    app.borrow_mut().find_next();
    let editor = editor.borrow();
    assert!(!tag_names_at(&editor, 1).contains(&"find-current".to_string()));
    assert!(tag_names_at(&editor, 9).contains(&"find-current".to_string()));
    assert!(tag_names_at(&editor, 1).contains(&"find-match".to_string()));
}

#[gtk::test]
fn find_controllers_are_independent_per_pane() {
    let app = test_app();
    app.borrow().window.present();
    pump();
    app.borrow_mut().new_tab();
    let first_leaf = focused_leaf(&app.borrow());
    let first_editor = app.borrow().focused_editor().unwrap();
    first_editor.borrow_mut().set_text("foo foo");
    let entry = app.borrow_mut().new_editor_entry(None);
    app.borrow_mut().split_with_new_tab(entry, true, false);
    let second_leaf = focused_leaf(&app.borrow());
    let second_editor = app.borrow().focused_editor().unwrap();
    second_editor.borrow_mut().set_text("bar bar");

    app.borrow_mut().workspace.focused_leaf = Some(first_leaf);
    app.borrow_mut().open_find(false);
    app.borrow_mut()
        .find
        .get_mut(&first_leaf)
        .unwrap()
        .entry
        .set_text("foo");
    app.borrow_mut().workspace.focused_leaf = Some(second_leaf);
    app.borrow_mut().open_find(false);
    app.borrow_mut()
        .find
        .get_mut(&second_leaf)
        .unwrap()
        .entry
        .set_text("bar");

    let (first_tab, second_tab, first_generation, second_generation) = {
        let app = app.borrow();
        let first_tab = app.workspace.active_tab(first_leaf).unwrap();
        let second_tab = app.workspace.active_tab(second_leaf).unwrap();
        (
            first_tab,
            second_tab,
            app.find[&first_leaf].generation.load(Ordering::SeqCst),
            app.find[&second_leaf].generation.load(Ordering::SeqCst),
        )
    };
    // A result for the other pane is valid even while this pane has
    // keyboard focus: each leaf owns its own search state.
    app.borrow_mut()
        .apply_worker_result(initialxy_text::worker::WorkerResult::Find {
            generation: first_generation,
            leaf_id: first_leaf,
            tab_uid: first_tab,
            outcome: Ok(vec![(0, 3), (4, 7)]),
        });
    assert!(tag_names_at(&first_editor.borrow(), 1).contains(&"find-current".to_string()));
    assert!(!tag_names_at(&second_editor.borrow(), 1).contains(&"find-current".to_string()));

    app.borrow_mut()
        .apply_worker_result(initialxy_text::worker::WorkerResult::Find {
            generation: second_generation,
            leaf_id: second_leaf,
            tab_uid: second_tab,
            outcome: Ok(vec![(0, 3), (4, 7)]),
        });
    assert!(tag_names_at(&second_editor.borrow(), 1).contains(&"find-current".to_string()));
    let app = app.borrow();
    assert_eq!(app.find.len(), 2);
    assert!(app.find[&first_leaf].is_open());
    assert!(app.find[&second_leaf].is_open());
    assert_eq!(app.find[&first_leaf].entry.text(), "foo");
    assert_eq!(app.find[&second_leaf].entry.text(), "bar");
}

#[gtk::test]
fn replace_one_advances_on_the_refresh_result_not_the_stale_list() {
    let app = test_app();
    app.borrow_mut().new_tab();
    let editor = app.borrow().focused_editor().unwrap();
    editor.borrow_mut().set_text("foo bar foo foo");
    let (leaf, tab_uid) = {
        let app = app.borrow();
        (focused_leaf(&app), app.focused_tab().unwrap().uid)
    };
    {
        let mut app = app.borrow_mut();
        let controller = app.find.get_mut(&leaf).unwrap();
        controller.entry.set_text("foo");
        controller.replace_entry.set_text("baz");
        controller.matches = vec![(0, 3), (8, 11), (12, 15)];
        controller.current = 0;
    }
    app.borrow_mut().replace_one_for_leaf(leaf);
    assert_eq!(editor.borrow().text(), "baz bar foo foo");
    // No stale `next()` against the pre-replacement list.
    assert_eq!(app.borrow().find[&leaf].current, 0);
    let generation = app.borrow().find[&leaf].generation.load(Ordering::SeqCst);
    let cursor_before = editor.borrow().cursor_offset();
    app.borrow_mut()
        .apply_worker_result(initialxy_text::worker::WorkerResult::Find {
            generation,
            leaf_id: leaf,
            tab_uid,
            outcome: Ok(vec![(8, 11), (12, 15)]),
        });
    // Advance consumed within the new list: second remaining match.
    assert_eq!(app.borrow().find[&leaf].current, 1);
    assert!(tag_names_at(&editor.borrow(), 13).contains(&"find-current".to_string()));
    // Scrolling to the current match must not steal the caret.
    assert_eq!(editor.borrow().cursor_offset(), cursor_before);
}

#[gtk::test]
fn editing_invalidates_and_researches_open_find() {
    let app = test_app();
    app.borrow_mut().new_tab();
    let editor = app.borrow().focused_editor().unwrap();
    editor.borrow_mut().set_text("foo bar foo");
    let leaf = focused_leaf(&app.borrow());
    app.borrow_mut().open_find(false);
    {
        // The test App is not UI-wired, so the entry-changed callback
        // is absent; re-opening find refreshes from the entry text.
        let mut app = app.borrow_mut();
        focused_find_mut(&mut app).entry.set_text("foo");
    }
    app.borrow_mut().open_find(false);
    assert!(
        pump_until_matches(&app, leaf, &[(0, 3), (8, 11)]),
        "initial search did not land"
    );
    assert!(tag_names_at(&editor.borrow(), 1).contains(&"find-current".to_string()));

    // Typing inserts text: stale matches must drop immediately (the
    // changed handler invalidates synchronously or on the idle retry),
    // then the debounced worker re-search finds the new match set.
    {
        let mut iter = editor.borrow().buffer.start_iter();
        editor.borrow_mut().buffer.insert(&mut iter, "foo ");
    }
    pump();
    assert!(
        app.borrow().find[&leaf].matches.is_empty(),
        "stale matches survived an edit"
    );
    assert!(!tag_names_at(&editor.borrow(), 1).contains(&"find-current".to_string()));
    assert!(
        pump_until_matches(&app, leaf, &[(0, 3), (4, 7), (12, 15)]),
        "debounced re-search after edit did not land"
    );

    // Undo fires `changed` too, so it re-searches back to the old set.
    editor.borrow().buffer.undo();
    pump();
    assert!(app.borrow().find[&leaf].matches.is_empty());
    assert!(
        pump_until_matches(&app, leaf, &[(0, 3), (8, 11)]),
        "re-search after undo did not land"
    );
}

#[gtk::test]
fn replace_all_result_is_routed_to_its_originating_pane() {
    let app = test_app();
    app.borrow_mut().new_tab();
    let first_leaf = focused_leaf(&app.borrow());
    let first_editor = app.borrow().focused_editor().unwrap();
    first_editor.borrow_mut().set_text("foo foo");
    let entry = app.borrow_mut().new_editor_entry(None);
    app.borrow_mut().split_with_new_tab(entry, true, false);
    let second_leaf = focused_leaf(&app.borrow());
    let second_editor = app.borrow().focused_editor().unwrap();
    second_editor.borrow_mut().set_text("bar bar");
    app.borrow_mut().workspace.focused_leaf = Some(second_leaf);

    let (first_tab, generation, revision) = {
        let app = app.borrow();
        (
            app.workspace.active_tab(first_leaf).unwrap(),
            app.find[&first_leaf]
                .replace_generation
                .load(Ordering::SeqCst),
            first_editor.borrow().document_revision(),
        )
    };
    app.borrow_mut()
        .apply_worker_result(initialxy_text::worker::WorkerResult::ReplaceAll {
            generation,
            document_revision: revision,
            leaf_id: first_leaf,
            tab_uid: first_tab,
            outcome: Ok("new new".into()),
        });
    assert_eq!(first_editor.borrow().text(), "new new");
    assert_eq!(second_editor.borrow().text(), "bar bar");
}

#[gtk::test]
fn pane_focus() {
    let app = test_app();
    app.borrow_mut().new_tab();
    let first_leaf = focused_leaf(&app.borrow());
    let first_editor = app.borrow().focused_editor().unwrap();
    // Split a second pane; focus moves to the new leaf.
    let entry = app.borrow_mut().new_editor_entry(None);
    app.borrow_mut().split_with_new_tab(entry, true, false);
    assert_ne!(focused_leaf(&app.borrow()), first_leaf);
    // Clicking back into the first pane's editor view must make
    // it the focused leaf again (this is what Ctrl+Z relies on).
    first_editor.borrow().view.grab_focus();
    assert_eq!(focused_leaf(&app.borrow()), first_leaf);

    let app = test_app();
    app.borrow().window.present();
    app.borrow_mut().wire_ui();
    app.borrow_mut().new_tab();
    let first_leaf = focused_leaf(&app.borrow());
    let entry = app.borrow_mut().new_editor_entry(None);
    app.borrow_mut().split_with_new_tab(entry, true, false);
    let second_leaf = focused_leaf(&app.borrow());

    app.borrow_mut().workspace.focused_leaf = Some(second_leaf);
    app.borrow_mut().open_find(false);
    pump();
    assert!(app
        .borrow_mut()
        .handle_key(gtk::gdk::Key::k, gtk::gdk::ModifierType::CONTROL_MASK));
    assert!(app
        .borrow_mut()
        .handle_key(gtk::gdk::Key::Left, gtk::gdk::ModifierType::CONTROL_MASK));
    pump();
    assert_eq!(focused_leaf(&app.borrow()), first_leaf);

    let second_entry = app.borrow().find[&second_leaf].entry.clone();
    second_entry.grab_focus();
    pump();
    assert_eq!(focused_leaf(&app.borrow()), second_leaf);
}

#[gtk::test]
fn moving_tabs_preserves_pane_focus_with_find() {
    let app = test_app();
    app.borrow().window.present();
    app.borrow_mut().wire_ui();
    app.borrow_mut().new_tab();
    app.borrow_mut().new_tab();
    let source_leaf = focused_leaf(&app.borrow());
    app.borrow_mut().open_find(false);
    pump();
    app.borrow_mut().move_tab(Dir::Right);
    pump();
    let target_leaf = focused_leaf(&app.borrow());
    assert_ne!(target_leaf, source_leaf);
    assert_eq!(app.borrow().all_leaves().len(), 2);
    assert!(app.borrow().find[&source_leaf].is_open());
    assert!(!app.borrow().find[&target_leaf].is_open());

    let app = test_app();
    app.borrow().window.present();
    app.borrow_mut().wire_ui();
    app.borrow_mut().new_tab();
    app.borrow_mut().new_tab();
    let source_leaf = focused_leaf(&app.borrow());
    let third = app.borrow_mut().new_editor_entry(None);
    app.borrow_mut().split_with_new_tab(third, true, false);
    let target_leaf = focused_leaf(&app.borrow());
    app.borrow_mut().workspace.focused_leaf = Some(source_leaf);
    app.borrow_mut().open_find(false);
    app.borrow_mut().workspace.focused_leaf = Some(target_leaf);
    app.borrow_mut().open_find(false);
    pump();
    app.borrow_mut().move_tab(Dir::Left);
    pump();
    assert_eq!(app.borrow().all_leaves(), vec![source_leaf]);
    assert_eq!(focused_leaf(&app.borrow()), source_leaf);
    assert!(app.borrow().find[&source_leaf].is_open());
}

#[gtk::test]
fn preview_find_highlights_and_navigates_rendered_text() {
    let app = test_app();
    app.borrow_mut().new_tab();
    let path = tmp_file("preview-find.md", "# Hello\n\nHello again\n");
    let editor = app.borrow().focused_editor().unwrap();
    {
        let mut editor = editor.borrow_mut();
        editor.path = Some(path.clone());
        editor.set_text("# Hello\n\nHello again\n");
    }
    app.borrow_mut().open_preview(false);
    let (leaf_id, tab_id, preview) = {
        let app = app.borrow();
        let leaf_id = focused_leaf(&app);
        let tab_id = app.workspace.active_tab(leaf_id).unwrap();
        let TabKind::Preview(preview) = &app.tabs[&tab_id].kind else {
            panic!("expected preview tab");
        };
        (leaf_id, tab_id, preview.clone())
    };
    initialxy_text::preview_view::render(&preview.borrow(), "# Hello\n\nHello again\n");
    app.borrow_mut().open_find(false);
    let (generation, matches) = {
        let app = app.borrow();
        let generation = app.find[&leaf_id].generation.load(Ordering::SeqCst);
        let text = {
            let preview = preview.borrow();
            let start = preview.buffer.start_iter();
            let end = preview.buffer.end_iter();
            preview.buffer.text(&start, &end, false).to_string()
        };
        let matches = initialxy_text::find::compute_find(
            &text,
            &initialxy_text::find::Search {
                pattern: "Hello".into(),
                use_regex: false,
                case: true,
                word: false,
            },
        )
        .unwrap();
        (generation, matches)
    };
    assert!(matches.len() >= 2);
    app.borrow_mut()
        .apply_worker_result(initialxy_text::worker::WorkerResult::Find {
            generation,
            leaf_id,
            tab_uid: tab_id,
            outcome: Ok(matches.clone()),
        });
    assert!(
        tag_names_at_preview(&preview.borrow(), matches[0].0 as i32 + 1)
            .contains(&"find-current".to_string())
    );
    app.borrow_mut().find_next_for_leaf(leaf_id);
    assert!(
        tag_names_at_preview(&preview.borrow(), matches[1].0 as i32 + 1)
            .contains(&"find-current".to_string())
    );
    let _ = std::fs::remove_file(path);
}

fn tag_names_at_preview(
    preview: &initialxy_text::preview_view::PreviewTab,
    offset: i32,
) -> Vec<String> {
    preview
        .buffer
        .iter_at_offset(offset)
        .tags()
        .iter()
        .filter_map(|tag| tag.name().map(|name| name.to_string()))
        .collect()
}

#[gtk::test]
fn open_path() {
    let app = test_app();
    let first = tmp_file("a.rs", "fn a() {}\n");
    let second = tmp_file("b.rs", "fn b() {}\n");
    app.borrow_mut().open_path(first.clone());
    app.borrow_mut().open_path(first.clone());
    assert_eq!(tab_counts(&app.borrow()), vec![1]);
    app.borrow_mut().open_path(second.clone());
    assert_eq!(tab_counts(&app.borrow()), vec![2]);
    let _ = std::fs::remove_file(first);
    let _ = std::fs::remove_file(second);

    let app = test_app();
    let file = tmp_file("untitled-close.rs", "fn x() {}\n");
    app.borrow_mut().new_tab(); // clean Untitled placeholder
    app.borrow_mut().open_path(file.clone());
    assert_eq!(
        tab_counts(&app.borrow()),
        vec![1],
        "clean Untitled should close"
    );
    // A dirty Untitled has work and must survive opening a file.
    app.borrow_mut().new_tab();
    let editor = app.borrow().focused_editor().unwrap();
    editor.borrow_mut().set_text("unsaved work");
    let second = tmp_file("untitled-dirty.rs", "fn y() {}\n");
    app.borrow_mut().open_path(second.clone());
    assert_eq!(
        tab_counts(&app.borrow()),
        vec![2],
        "dirty Untitled must be kept"
    );
    let _ = std::fs::remove_file(file);
    let _ = std::fs::remove_file(second);
}

#[gtk::test]
fn markdown_spellcheck_loads_and_config_disable_clears_markers() {
    let path = tmp_file("spellcheck.md", "good mispeling\n");
    let app = test_app();
    app.borrow().window.present();
    app.borrow_mut().wire_ui();
    app.borrow_mut().open_path(path.clone());
    let editor = app.borrow().focused_editor().unwrap();
    assert!(
        pump_until(|| {
            let editor = editor.borrow();
            editor.text() == "good mispeling\n"
                && tag_names_at(&editor, 5).contains(&"spellcheck".to_string())
        }),
        "en_US spellcheck did not mark the loaded Markdown prose"
    );

    app.borrow_mut().config.editor.use_spell_check = false;
    app.borrow_mut().apply_editor_settings();
    assert!(!tag_names_at(&editor.borrow(), 5).contains(&"spellcheck".to_string()));

    app.borrow_mut().config.editor.use_spell_check = true;
    app.borrow_mut().apply_editor_settings();
    assert!(pump_until(|| {
        tag_names_at(&editor.borrow(), 5).contains(&"spellcheck".to_string())
    }));
    app.borrow_mut().open_palette(PaletteMode::SetLanguage);
    app.borrow().palette.entry.set_text("Plain Text");
    app.borrow_mut().refresh_palette();
    assert!(app
        .borrow_mut()
        .handle_key(gtk::gdk::Key::Return, gtk::gdk::ModifierType::empty()));
    assert!(!tag_names_at(&editor.borrow(), 5).contains(&"spellcheck".to_string()));

    app.borrow_mut().open_palette(PaletteMode::SetLanguage);
    app.borrow().palette.entry.set_text("Markdown");
    app.borrow_mut().refresh_palette();
    assert!(app
        .borrow_mut()
        .handle_key(gtk::gdk::Key::Return, gtk::gdk::ModifierType::empty()));
    assert!(pump_until(|| {
        tag_names_at(&editor.borrow(), 5).contains(&"spellcheck".to_string())
    }));
    let _ = std::fs::remove_file(path);
}

#[gtk::test]
fn file_drop_opens_local_files() {
    let app = test_app();
    app.borrow_mut().new_tab();
    let first = tmp_file("drop-a.rs", "fn dropped_a() {}\n");
    let second = tmp_file("drop-b.rs", "fn dropped_b() {}\n");
    let third = tmp_file("drop-c.rs", "fn dropped_c() {}\n");
    let drop_target = {
        let app = app.borrow();
        app.window
            .observe_controllers()
            .snapshot()
            .into_iter()
            .filter_map(|object| object.downcast::<gtk::EventController>().ok())
            .find_map(|controller| controller.downcast::<gtk::DropTarget>().ok())
            .expect("window file drop target")
    };
    assert_eq!(
        drop_target.propagation_phase(),
        gtk::PropagationPhase::Capture
    );
    assert_eq!(
        drop_target.types().as_slice(),
        &[
            gtk::gdk::FileList::static_type(),
            gtk::gio::File::static_type(),
        ]
    );

    let files = gtk::gdk::FileList::from_array(&[
        gtk::gio::File::for_path(&first),
        gtk::gio::File::for_path(&second),
        gtk::gio::File::for_path(std::env::temp_dir()),
        gtk::gio::File::for_uri("https://example.com/ignored.txt"),
    ]);
    let ignored = gtk::gdk::FileList::from_array(&[
        gtk::gio::File::for_path(std::env::temp_dir()),
        gtk::gio::File::for_uri("https://example.com/ignored.txt"),
    ]);
    assert!(!emit_file_drop(&drop_target, ignored.to_value()));
    assert_eq!(tab_counts(&app.borrow()), vec![1]);

    assert!(emit_file_drop(&drop_target, files.to_value()));
    assert_eq!(tab_counts(&app.borrow()), vec![2]);

    let third_file = gtk::gio::File::for_path(&third);
    assert!(emit_file_drop(&drop_target, third_file.to_value()));
    assert_eq!(tab_counts(&app.borrow()), vec![3]);

    let mut paths: Vec<PathBuf> = app
        .borrow()
        .tabs
        .values()
        .filter_map(|tab| match &tab.kind {
            TabKind::Editor(editor) => editor.borrow().path.clone(),
            TabKind::Preview(_) => None,
        })
        .collect();
    paths.sort();
    let mut expected = vec![first.clone(), second.clone(), third.clone()];
    expected.sort();
    assert_eq!(paths, expected);
    assert!(pump_until(|| {
        let app = app.borrow();
        let mut editors: Vec<String> = app
            .tabs
            .values()
            .filter_map(|tab| match &tab.kind {
                TabKind::Editor(editor) => Some(editor.borrow().text()),
                TabKind::Preview(_) => None,
            })
            .collect();
        editors.sort();
        editors
            == vec![
                "fn dropped_a() {}\n".to_string(),
                "fn dropped_b() {}\n".to_string(),
                "fn dropped_c() {}\n".to_string(),
            ]
    }));

    let _ = std::fs::remove_file(first);
    let _ = std::fs::remove_file(second);
    let _ = std::fs::remove_file(third);
}

#[gtk::test]
fn zoom_reset_uses_configured_default() {
    let app = test_app();
    app.borrow_mut().new_tab();
    {
        let mut app = app.borrow_mut();
        app.config.editor.monospace_font = Some("DejaVu Sans Mono 18".into());
        app.set_zoom(24.0);
        app.set_zoom(29.0);
        app.reset_zoom();
        assert_eq!(app.zoom(), 24.0);
    }

    let app = test_app();
    app.borrow_mut().new_tab();
    {
        let mut app = app.borrow_mut();
        app.config.editor.monospace_font = Some("DejaVu Sans Mono 18".into());
        app.set_zoom(24.0);
        app.set_zoom(29.0);
    }
    let control = gtk::gdk::ModifierType::CONTROL_MASK;
    assert!(app.borrow_mut().handle_key(gtk::gdk::Key::KP_0, control));
    assert_eq!(app.borrow().zoom(), 24.0);
    // Top-row 0 still resets, and KP_1..KP_9 stay unbound.
    app.borrow_mut().set_zoom(23.0);
    assert!(app.borrow_mut().handle_key(gtk::gdk::Key::_0, control));
    assert_eq!(app.borrow().zoom(), 24.0);
    assert!(!app.borrow_mut().handle_key(gtk::gdk::Key::KP_1, control));
}

#[gtk::test]
fn ruler_tracks_zoom_and_configured_font() {
    let app = test_app();
    app.borrow().window.set_default_size(1800, 640);
    app.borrow().window.present();
    app.borrow_mut().wire_ui();
    // Compare single-line column geometry; wrapping changes the iterator's x.
    app.borrow_mut().config.editor.wrap = false;
    app.borrow_mut().new_tab();
    let editor = app.borrow().focused_editor().unwrap();
    editor.borrow_mut().set_text(&"x".repeat(120));
    app.borrow_mut().set_zoom(8.0);
    let initial_settled = pump_until(|| {
        let (ruler, text) = ruler_text_x(&app.borrow());
        (ruler - text).abs() <= 1 && ruler < 1200
    });
    let (initial_ruler, initial_text) = ruler_text_x(&app.borrow());
    assert!(
        initial_settled,
        "initial geometry did not settle: ruler={initial_ruler} text={initial_text} zoom={}",
        app.borrow().zoom()
    );
    assert!((initial_ruler - initial_text).abs() <= 1);

    {
        let mut app = app.borrow_mut();
        // 15 pt = 20 px, preserving the geometry baseline.
        app.config.editor.monospace_font = Some("DejaVu Sans Mono 15".into());
        app.reset_zoom();
    }
    assert!(pump_until(|| {
        let (ruler, text) = ruler_text_x(&app.borrow());
        (ruler - text).abs() <= 1 && ruler > initial_ruler + 100
    }));
    let (configured_ruler, configured_text) = ruler_text_x(&app.borrow());
    assert!((configured_ruler - configured_text).abs() <= 1);

    let old_zoom = app.borrow().zoom();
    let zoom_modifiers = gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::SHIFT_MASK;
    assert!(app
        .borrow_mut()
        .handle_key(gtk::gdk::Key::plus, zoom_modifiers));
    assert_eq!(app.borrow().zoom(), old_zoom + 1.0);
    assert!(pump_until(|| {
        let (ruler, text) = ruler_text_x(&app.borrow());
        (ruler - text).abs() <= 1 && ruler > configured_ruler
    }));
    let (zoomed_ruler, zoomed_text) = ruler_text_x(&app.borrow());
    assert!(
        (zoomed_ruler - zoomed_text).abs() <= 1,
        "zoomed ruler={zoomed_ruler} text={zoomed_text}"
    );
}

#[gtk::test]
fn handle_key_tab_cycling() {
    let app = test_app();
    let control = gtk::gdk::ModifierType::CONTROL_MASK;
    assert!(app.borrow_mut().handle_key(gtk::gdk::Key::n, control));
    assert!(app.borrow_mut().handle_key(gtk::gdk::Key::n, control));
    assert_eq!(tab_counts(&app.borrow()), vec![2]);
    assert!(app.borrow_mut().handle_key(gtk::gdk::Key::Tab, control));
    assert_eq!(
        leaf_state(&app.borrow(), focused_leaf(&app.borrow())).active,
        0
    );

    let app = test_app();
    let control = gtk::gdk::ModifierType::CONTROL_MASK;
    let control_shift = control | gtk::gdk::ModifierType::SHIFT_MASK;
    assert!(app.borrow_mut().handle_key(gtk::gdk::Key::n, control));
    assert!(app.borrow_mut().handle_key(gtk::gdk::Key::n, control));
    // Two tabs, second active. Real Shift+Tab reports ISO_Left_Tab
    // (with or without the shift modifier in the state).
    assert!(app
        .borrow_mut()
        .handle_key(gtk::gdk::Key::ISO_Left_Tab, control));
    assert_eq!(
        leaf_state(&app.borrow(), focused_leaf(&app.borrow())).active,
        0
    );
    assert!(app
        .borrow_mut()
        .handle_key(gtk::gdk::Key::ISO_Left_Tab, control_shift));
    assert_eq!(
        leaf_state(&app.borrow(), focused_leaf(&app.borrow())).active,
        1
    );
    // Synthetic Tab with Shift also goes backwards.
    assert!(app
        .borrow_mut()
        .handle_key(gtk::gdk::Key::Tab, control_shift));
    assert_eq!(
        leaf_state(&app.borrow(), focused_leaf(&app.borrow())).active,
        0
    );
}

#[gtk::test]
fn editor_tab_indents_without_changing_global_tab_cycling() {
    use initialxy_text::indent::IndentUnit;

    let app = test_app();
    app.borrow().window.present();
    app.borrow_mut().wire_ui();
    app.borrow_mut().new_tab();
    let first = app.borrow().focused_editor().unwrap();
    {
        let mut editor = first.borrow_mut();
        editor.set_text("value");
        editor.set_indent_unit(IndentUnit::Spaces);
        editor.set_tab_size(4);
        editor.place_cursor(0);
    }
    first.borrow().view.grab_focus();
    pump();

    assert!(app
        .borrow_mut()
        .handle_key(gtk::gdk::Key::Tab, gtk::gdk::ModifierType::empty()));
    assert_eq!(first.borrow().text(), "    value");

    // A ghost is real accepted text, not an indentation command.
    {
        let mut editor = first.borrow_mut();
        editor.place_cursor(editor.text().chars().count());
        let cursor = editor.cursor_offset();
        assert!(editor.insert_ghost(cursor, " ghost"));
    }
    assert!(app
        .borrow_mut()
        .handle_key(gtk::gdk::Key::Tab, gtk::gdk::ModifierType::empty()));
    assert_eq!(first.borrow().text(), "    value ghost");
    assert!(first.borrow().ghost.is_none());

    assert!(app
        .borrow_mut()
        .handle_key(gtk::gdk::Key::n, gtk::gdk::ModifierType::CONTROL_MASK));
    assert_eq!(
        leaf_state(&app.borrow(), focused_leaf(&app.borrow())).active,
        1
    );
    assert!(app
        .borrow_mut()
        .handle_key(gtk::gdk::Key::Tab, gtk::gdk::ModifierType::CONTROL_MASK));
    assert_eq!(
        leaf_state(&app.borrow(), focused_leaf(&app.borrow())).active,
        0
    );

    first.borrow().view.grab_focus();
    pump();
    assert!(app
        .borrow_mut()
        .handle_key(gtk::gdk::Key::ISO_Left_Tab, gtk::gdk::ModifierType::empty()));
    assert_eq!(first.borrow().text(), "value ghost");
    assert_eq!(
        leaf_state(&app.borrow(), focused_leaf(&app.borrow())).active,
        0
    );
    // Return is deliberately left to GtkSourceView's native auto-indent.
    assert!(!app
        .borrow_mut()
        .handle_key(gtk::gdk::Key::Return, gtk::gdk::ModifierType::empty()));
}

#[gtk::test]
fn palette_return_is_consumed_by_dispatcher() {
    let app = test_app();
    app.borrow_mut().new_tab();
    app.borrow().window.present();
    app.borrow_mut().open_palette(PaletteMode::Commands);
    app.borrow().palette.entry.set_text("File: New Tab");
    app.borrow_mut().refresh_palette();
    assert!(app
        .borrow_mut()
        .handle_key(gtk::gdk::Key::Return, gtk::gdk::ModifierType::empty()));
    assert!(!app.borrow().palette.is_visible());
    assert_eq!(tab_counts(&app.borrow()), vec![2]);
}

#[gtk::test]
fn command_palette_hotkey_toggles() {
    let app = test_app();
    app.borrow().window.present();
    let modifiers = gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::SHIFT_MASK;

    assert!(app.borrow_mut().handle_key(gtk::gdk::Key::p, modifiers));
    assert!(app.borrow().palette.is_visible());
    assert!(!app.borrow().palette.is_quick_open());

    assert!(app.borrow_mut().handle_key(gtk::gdk::Key::p, modifiers));
    assert!(!app.borrow().palette.is_visible());
}

#[gtk::test]
fn ctrl_shift_arrows_select_word() {
    let app = test_app();
    app.borrow().window.present();
    app.borrow_mut().wire_ui();
    app.borrow_mut().new_tab();
    let editor = app.borrow().focused_editor().unwrap();
    editor.borrow_mut().set_text("one two three");
    editor.borrow_mut().place_cursor(3);
    editor.borrow().view.grab_focus();
    pump();

    let modifiers = gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::SHIFT_MASK;
    assert!(app.borrow_mut().handle_key(gtk::gdk::Key::Right, modifiers));
    let editor = editor.borrow();
    let (start, end) = editor.buffer.selection_bounds().expect("word selection");
    assert_eq!(editor.buffer.text(&start, &end, false), " two");
    assert_eq!(tab_counts(&app.borrow()), vec![1]);

    let app = test_app();
    app.borrow().window.present();
    app.borrow_mut().wire_ui();
    app.borrow_mut().new_tab();
    let editor = app.borrow().focused_editor().unwrap();
    {
        let mut editor = editor.borrow_mut();
        editor.set_text("one");
        editor.place_cursor(3);
        assert!(editor.insert_ghost(3, " two"));
    }
    editor.borrow().view.grab_focus();
    pump();

    let modifiers = gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::SHIFT_MASK;
    assert!(app.borrow_mut().handle_key(gtk::gdk::Key::Right, modifiers));
    let editor = editor.borrow();
    assert!(
        editor.ghost.is_none(),
        "cursor movement must be able to dismiss the ghost"
    );
    assert_eq!(editor.text(), "one");
}

#[gtk::test]
fn copy_path_hotkeys_use_the_focused_file_and_quick_open_reference() {
    let app = test_app();
    app.borrow().window.present();
    pump();
    let root = std::env::temp_dir().join(format!("initialxy-copy-path-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).unwrap();
    let path = root.join("src/main.rs");
    std::fs::write(&path, "fn main() {}\n").unwrap();
    app.borrow_mut().open_path(path.clone());
    app.borrow_mut().palette.set_quick_open_dir(root.clone());

    let copy = gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::ALT_MASK;
    assert!(app.borrow_mut().handle_key(gtk::gdk::Key::c, copy));
    assert_eq!(clipboard_text(), path.to_string_lossy());

    let copy_relative = copy | gtk::gdk::ModifierType::SHIFT_MASK;
    assert!(app.borrow_mut().handle_key(gtk::gdk::Key::C, copy_relative));
    assert_eq!(clipboard_text(), "src/main.rs");

    // Use the real Quick Open `cd` path, then leave the palette before
    // invoking the global copy command.
    app.borrow_mut().open_palette(PaletteMode::QuickOpen);
    app.borrow().palette.entry.set_text("cd src");
    app.borrow_mut().refresh_palette();
    assert!(app
        .borrow_mut()
        .handle_key(gtk::gdk::Key::Return, gtk::gdk::ModifierType::empty()));
    assert_eq!(app.borrow().palette.quick_open_dir(), root.join("src"));
    assert!(app
        .borrow_mut()
        .handle_key(gtk::gdk::Key::Escape, gtk::gdk::ModifierType::empty()));
    assert!(app.borrow_mut().handle_key(gtk::gdk::Key::c, copy_relative));
    assert_eq!(clipboard_text(), "main.rs");

    // An untitled buffer has no path and must not erase the clipboard.
    app.borrow_mut().new_tab();
    assert!(app.borrow_mut().handle_key(gtk::gdk::Key::c, copy));
    assert_eq!(clipboard_text(), "main.rs");
    let _ = std::fs::remove_dir_all(&root);
}

#[gtk::test]
fn ctrl_alt_arrow_moves_tab() {
    let app = test_app();
    app.borrow_mut().new_tab();
    app.borrow_mut().new_tab();
    let modifiers = gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::ALT_MASK;
    assert!(app.borrow_mut().handle_key(gtk::gdk::Key::Right, modifiers));
    assert_eq!(app.borrow().all_leaves().len(), 2);

    let app = test_app();
    app.borrow_mut().new_tab();
    app.borrow_mut().new_tab();
    assert!(app
        .borrow_mut()
        .handle_key(gtk::gdk::Key::k, gtk::gdk::ModifierType::CONTROL_MASK));
    let modifiers = gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::ALT_MASK;
    assert!(app.borrow_mut().handle_key(gtk::gdk::Key::Right, modifiers));
    assert!(!app.borrow().pending_k);
    assert_eq!(app.borrow().all_leaves().len(), 2);
}

#[gtk::test]
fn ctrl_shift_k_deletes_line_instead_of_starting_chord() {
    let app = test_app();
    app.borrow_mut().new_tab();
    let editor = app.borrow().focused_editor().unwrap();
    editor.borrow_mut().set_text("one\ntwo\nthree");
    editor.borrow_mut().place_cursor(4);
    let modifiers = gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::SHIFT_MASK;
    assert!(app.borrow_mut().handle_key(gtk::gdk::Key::k, modifiers));
    assert_eq!(editor.borrow().text(), "one\nthree");
    assert!(!app.borrow().pending_k);
}

#[gtk::test]
fn replace_all_revision_gating() {
    let app = test_app();
    app.borrow_mut().new_tab();
    let editor = app.borrow().focused_editor().unwrap();
    editor.borrow_mut().set_text("foo foo");
    let result = replace_all_result(&app.borrow(), "bar bar");
    {
        let editor = editor.borrow_mut();
        let mut end = editor.buffer.end_iter();
        editor.buffer.insert(&mut end, " user");
    }
    app.borrow_mut().apply_worker_result(result);
    assert_eq!(editor.borrow().text(), "foo foo user");

    let app = test_app();
    app.borrow_mut().new_tab();
    let editor = app.borrow().focused_editor().unwrap();
    editor.borrow_mut().set_text("foo");
    {
        let mut app = app.borrow_mut();
        focused_find_mut(&mut app).entry.set_text("foo");
        focused_find_mut(&mut app).replace_entry.set_text("bar");
    }
    app.borrow_mut().replace_all();
    let stale_result = replace_all_result(&app.borrow(), "stale");
    app.borrow_mut().replace_all();
    app.borrow_mut().apply_worker_result(stale_result);
    assert_eq!(editor.borrow().text(), "foo");

    let app = test_app();
    app.borrow_mut().new_tab();
    let editor = app.borrow().focused_editor().unwrap();
    editor.borrow_mut().set_text("foo foo");
    let result = replace_all_result(&app.borrow(), "bar bar");
    app.borrow_mut().apply_worker_result(result);
    assert_eq!(editor.borrow().text(), "bar bar");
    assert!(editor.borrow().dirty);
}

#[gtk::test]
fn replace_option_changes_invalidate_pending_replace() {
    let app = test_app();
    app.borrow_mut().new_tab();
    app.borrow_mut().wire_ui();
    let before = focused_find(&app.borrow())
        .replace_generation
        .load(Ordering::SeqCst);
    {
        let mut app = app.borrow_mut();
        focused_find_mut(&mut app).replace_entry.set_text("new");
    }
    assert!(
        focused_find(&app.borrow())
            .replace_generation
            .load(Ordering::SeqCst)
            > before
    );
}

#[gtk::test]
fn preview_request_gating() {
    let app = test_app();
    app.borrow_mut().new_tab();
    let editor = app.borrow().focused_editor().unwrap();
    let markdown = tmp_file("preview-gate.md", "# Hello\n");
    let rust = tmp_file("preview-gate.rs", "fn main() {}\n");

    editor.borrow_mut().path = Some(markdown.clone());
    let weak = app.borrow().self_rc();
    schedule_preview_for(&weak, editor.clone());
    {
        let app = app.borrow();
        assert!(app.try_submit_preview_for(&editor));
        assert_eq!(app.preview.generation_value(&markdown), 0);
    }

    app.borrow_mut().open_preview(false);
    assert!(app.borrow().preview.generation_value(&markdown) > 0);

    // Attach a non-Markdown preview directly to exercise the gate
    // even though the normal open-preview action rejects it.
    {
        let mut app = app.borrow_mut();
        let app = &mut *app;
        let model = app.font_model();
        let entry = app
            .preview
            .create_tab(rust.clone(), &mut app.workspace, &model);
        let uid = entry.uid;
        app.tabs.insert(uid, entry.clone());
        let leaf = app.workspace.focused_leaf.unwrap();
        app.add_tab_to_leaf(leaf, entry);
    }
    editor.borrow_mut().path = Some(rust.clone());
    let weak = app.borrow().self_rc();
    schedule_preview_for(&weak, editor.clone());
    {
        let app = app.borrow();
        assert!(app.try_submit_preview_for(&editor));
        assert_eq!(app.preview.generation_value(&rust), 0);
    }
    // The preview gate is override-aware, like spellcheck and
    // highlighting: a .txt set to Markdown opens a preview, a .md
    // set to Plain Text does not. Re-activate the editor first:
    // the previous open_preview left a preview tab active.
    let activate_editor = |app: &Rc<RefCell<App>>| {
        let mut app = app.borrow_mut();
        for leaf_id in app.all_leaves() {
            let Some(leaf) = app.workspace.leaf(leaf_id) else {
                continue;
            };
            for (index, tab_id) in leaf.tabs.iter().enumerate() {
                if let Some(TabKind::Editor(candidate)) = app.tabs.get(tab_id).map(|t| &t.kind) {
                    if Rc::ptr_eq(candidate, &editor) {
                        app.activate_tab(leaf_id, index);
                        return;
                    }
                }
            }
        }
    };
    let txt = tmp_file("preview-gate-override.txt", "# Hello\n");
    {
        let mut editor = editor.borrow_mut();
        editor.path = Some(txt.clone());
        editor.language_override = Some("Markdown".to_string());
    }
    activate_editor(&app);
    app.borrow_mut().open_preview(false);
    assert!(app.borrow().preview.generation_value(&txt) > 0);
    {
        let mut editor = editor.borrow_mut();
        editor.path = Some(markdown.clone());
        editor.language_override = Some("Plain Text".to_string());
    }
    activate_editor(&app);
    let before = app.borrow().preview.generation_value(&markdown);
    app.borrow_mut().open_preview(false);
    assert_eq!(app.borrow().preview.generation_value(&markdown), before);
    let _ = std::fs::remove_file(txt);
    let _ = std::fs::remove_file(markdown);
    let _ = std::fs::remove_file(rust);

    let app = test_app();
    app.borrow_mut().new_tab();
    let path = tmp_file("preview-loading.md", "# Hello\n");
    let editor = app.borrow().focused_editor().unwrap();
    {
        let mut editor = editor.borrow_mut();
        editor.path = Some(path.clone());
        editor.set_text("# Hello\n");
    }
    app.borrow_mut().open_preview(false);
    let (leaf, index) = {
        let app = app.borrow();
        app.preview
            .locate(&app.tabs, &app.workspace, &path)
            .unwrap()
    };
    {
        let app = app.borrow();
        let tab_id = app.workspace.leaf(leaf).unwrap().tabs[index];
        let tab = app.tabs.get(&tab_id).unwrap();
        let TabKind::Preview(preview) = &tab.kind else {
            panic!("expected preview tab");
        };
        preview.borrow().loading.set(true);
    }
    let before = app.borrow().preview.generation_value(&path);
    {
        let app = app.borrow();
        app.refresh_loading_preview(leaf);
    }
    assert!(app.borrow().preview.generation_value(&path) > before);
    let _ = std::fs::remove_file(path);
}

#[gtk::test]
fn save_tab() {
    let app = test_app();
    let path = tmp_file("save.rs", "original\n");
    app.borrow_mut().open_path(path.clone());
    let editor = app.borrow().focused_editor().unwrap();
    editor.borrow_mut().set_text("changed content\n");
    editor.borrow_mut().mark_dirty(true);
    assert!(app.borrow_mut().save_tab(&editor));
    assert!(!editor.borrow().dirty);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "changed content\n");
    let _ = std::fs::remove_file(path);

    // Regression: saving the config file used to re-borrow RefCell<App>
    // from inside save_tab while the caller's borrow was still alive
    // ("RefCell already borrowed" panic on the Ctrl+S config path).
    let dir = std::env::temp_dir().join(format!("initialxy-test-{}-xdg", std::process::id()));
    let cfg_dir = dir.join("initialxy-text");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    let cfg = cfg_dir.join("initialxy-text.toml");
    std::fs::write(&cfg, "[editor]\nruler = 120\n").unwrap();
    let prev = std::env::var("XDG_CONFIG_HOME").ok();
    std::env::set_var("XDG_CONFIG_HOME", &dir);
    let app = test_app();
    app.borrow_mut().open_path(cfg.clone());
    let editor = app.borrow().focused_editor().unwrap();
    editor.borrow_mut().set_text("[editor]\nruler = 100\n");
    editor.borrow_mut().mark_dirty(true);
    // The borrow_mut guard stays alive across the call, exactly like
    // the request_save/save_all callers.
    assert!(app.borrow_mut().save_tab(&editor));
    assert_eq!(
        std::fs::read_to_string(&cfg).unwrap(),
        "[editor]\nruler = 100\n"
    );
    match prev {
        Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
        None => std::env::remove_var("XDG_CONFIG_HOME"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[gtk::test]
fn preview_internal_link_opens_file_in_app() {
    use initialxy_text::preview_view::PreviewLinkTarget;
    let app = test_app();
    app.borrow_mut().new_tab();
    let dir = std::env::temp_dir().join(format!(
        "initialxy-test-{}-preview-link",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("target.txt");
    std::fs::write(&target, "linked content\n").unwrap();
    let source = dir.join("docs").join("guide.md");
    std::fs::create_dir_all(source.parent().unwrap()).unwrap();
    std::fs::write(&source, "[Target](../target.txt)\n").unwrap();
    let editor = app.borrow().focused_editor().unwrap();
    {
        let mut editor = editor.borrow_mut();
        editor.path = Some(source.clone());
        editor.set_text("[Target](../target.txt)\n");
    }
    app.borrow_mut().open_preview(false);
    let preview = {
        let app = app.borrow();
        let leaf_id = focused_leaf(&app);
        let tab_id = app.workspace.active_tab(leaf_id).unwrap();
        let TabKind::Preview(preview) = &app.tabs[&tab_id].kind else {
            panic!("expected preview tab");
        };
        preview.clone()
    };
    // Clicking the link activates it through the app-installed handler.
    preview.borrow().activate_link("../target.txt");
    // The internal file opens as an editor tab in the app.
    let opened = app.borrow().tabs.values().any(|tab| match &tab.kind {
        TabKind::Editor(editor) => editor.borrow().path.as_deref() == Some(target.as_path()),
        _ => false,
    });
    assert!(
        opened,
        "internal preview link did not open {target:?} in the app"
    );
    // The same classification keeps web URLs external.
    assert_eq!(
        initialxy_text::preview_view::classify_preview_link("https://google.com", &source),
        PreviewLinkTarget::External("https://google.com".to_string())
    );
    let _ = std::fs::remove_dir_all(&dir);
}

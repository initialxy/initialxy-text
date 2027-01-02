use gtk::prelude::*;
use gtk4 as gtk;
use initialxy_text::config::Config;
use initialxy_text::editor::EditorTab;
use initialxy_text::features::spellcheck::SpellcheckController;
use initialxy_text::spellcheck::SpellRange;
use initialxy_text::tab::TabId;
use initialxy_text::worker::WorkerResult;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

fn editor() -> EditorTab {
    let mut editor = EditorTab::new(&Config::default(), None);
    editor.set_text("good mispeling");
    editor
}

fn result(
    generation: u64,
    document_revision: u64,
    tab_uid: TabId,
    outcome: Result<Vec<SpellRange>, String>,
) -> WorkerResult {
    WorkerResult::Spellcheck {
        generation,
        document_revision,
        tab_uid,
        outcome,
    }
}

fn has_spellcheck_tag(editor: &EditorTab, offset: i32) -> bool {
    editor
        .buffer
        .iter_at_offset(offset)
        .tags()
        .iter()
        .any(|tag| tag.name().as_deref() == Some("spellcheck"))
}

#[gtk::test]
fn results_are_checked_by_tab_generation_and_document_revision() {
    let controller = SpellcheckController::new();
    let tab = TabId(1);
    let generation = controller.invalidate(tab);
    let mut editor = editor();
    let revision = editor.document_revision();
    let range = SpellRange { start: 5, end: 14 };

    assert!(!controller.apply(
        result(generation + 1, revision, tab, Ok(vec![range])),
        &mut editor,
        tab,
    ));
    assert!(!has_spellcheck_tag(&editor, 5));
    assert!(!controller.apply(
        result(generation, revision + 1, tab, Ok(vec![range])),
        &mut editor,
        tab,
    ));
    assert!(!controller.apply(
        result(generation, revision, TabId(2), Ok(vec![range])),
        &mut editor,
        tab,
    ));
    assert!(controller.apply(
        result(generation, revision, tab, Ok(vec![range])),
        &mut editor,
        tab,
    ));
    assert!(has_spellcheck_tag(&editor, 5));

    assert!(controller.apply(
        result(
            generation,
            revision,
            tab,
            Err("dictionary unavailable".into())
        ),
        &mut editor,
        tab,
    ));
    assert!(!has_spellcheck_tag(&editor, 5));
}

#[gtk::test]
fn tabs_have_independent_generations_and_close_forgets_state() {
    let controller = SpellcheckController::new();
    let first = TabId(1);
    let second = TabId(2);
    controller.invalidate(first);
    let second_generation = controller.invalidate(second);
    controller.invalidate(first);
    let mut editor = editor();
    let revision = editor.document_revision();
    assert!(controller.apply(
        result(second_generation, revision, second, Ok(Vec::new())),
        &mut editor,
        second,
    ));

    let closed_generation = second_generation;
    controller.forget(second);
    assert!(!controller.apply(
        result(closed_generation, revision, second, Ok(Vec::new())),
        &mut editor,
        second,
    ));
}

#[gtk::test]
fn debounce_is_latest_wins_and_independent_per_tab() {
    let controller = SpellcheckController::new();
    let first = TabId(1);
    let second = TabId(2);
    let old = Rc::new(Cell::new(0));
    let latest = Rc::new(Cell::new(0));
    let other = Rc::new(Cell::new(0));
    for (tab, counter) in [
        (first, old.clone()),
        (first, latest.clone()),
        (second, other.clone()),
    ] {
        controller.schedule(tab, move || counter.set(counter.get() + 1));
    }
    std::thread::sleep(Duration::from_millis(350));
    let context = glib::MainContext::default();
    for _ in 0..20 {
        context.iteration(false);
    }
    assert_eq!(old.get(), 0, "superseded timer ran");
    assert_eq!(latest.get(), 1);
    assert_eq!(other.get(), 1, "one tab invalidated another tab");
}

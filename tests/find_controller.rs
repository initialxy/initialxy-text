use gtk::prelude::*;
use gtk4 as gtk;
use initialxy_text::features::find::{
    enter_action, tab_to_replace, FindAction, FindController, FIND_BAR_MARGIN,
};
use initialxy_text::workspace::LeafId;

#[test]
fn enter_in_find_entry_finds_next_and_shift_finds_prev() {
    assert_eq!(
        enter_action(true, false, false, false),
        Some(FindAction::Next)
    );
    assert_eq!(
        enter_action(true, false, false, true),
        Some(FindAction::Prev)
    );
    // Ctrl+Enter on the find entry keeps the old Next behaviour.
    assert_eq!(
        enter_action(true, true, false, false),
        Some(FindAction::Next)
    );
}

#[test]
fn enter_in_replace_entry_replaces_current_match() {
    assert_eq!(
        enter_action(false, false, false, false),
        Some(FindAction::ReplaceOne)
    );
    // Shift+Enter (and other modified Enters) stay unhandled there.
    assert_eq!(enter_action(false, false, false, true), None);
    assert_eq!(enter_action(false, true, false, false), None);
}

#[test]
fn enter_chords_work_from_either_entry() {
    for is_find in [true, false] {
        assert_eq!(
            enter_action(is_find, true, true, false),
            Some(FindAction::ReplaceOne)
        );
        assert_eq!(
            enter_action(is_find, true, false, true),
            Some(FindAction::ReplaceAll)
        );
    }
}

#[test]
fn tab_from_find_entry_jumps_to_replace_only_when_shown() {
    assert!(tab_to_replace(false, true));
    assert!(!tab_to_replace(true, true)); // Shift+Tab goes backwards
    assert!(!tab_to_replace(false, false)); // preview: no replace row
}

#[gtk::test]
fn find_bar_margins_are_uniform() {
    let controller = FindController::new(LeafId(1));
    let container = controller.container();
    assert_eq!(container.property::<i32>("margin-top"), FIND_BAR_MARGIN);
    assert_eq!(container.property::<i32>("margin-bottom"), FIND_BAR_MARGIN);
    assert_eq!(container.property::<i32>("margin-start"), FIND_BAR_MARGIN);
    assert_eq!(container.property::<i32>("margin-end"), FIND_BAR_MARGIN);
}

#[gtk::test]
fn error_label_is_left_aligned() {
    let controller = FindController::new(LeafId(1));
    let error_label = controller.error_label();
    assert_eq!(error_label.halign(), gtk::Align::Start);
    assert_eq!(error_label.xalign(), 0.0);
}

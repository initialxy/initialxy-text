use gtk::prelude::*;
use gtk4 as gtk;
use initialxy_text::features::find::{
    enter_action, tab_to_replace, FindAction, FindController, FIND_BAR_MARGIN,
};
use initialxy_text::workspace::LeafId;

#[test]
fn enter_actions() {
    // (is_find_entry, ctrl, alt, shift, expected)
    for (is_find, ctrl, alt, shift, expected) in [
        (true, false, false, false, Some(FindAction::Next)),
        (true, false, false, true, Some(FindAction::Prev)),
        // Ctrl+Enter on the find entry keeps the old Next behaviour.
        (true, true, false, false, Some(FindAction::Next)),
        (false, false, false, false, Some(FindAction::ReplaceOne)),
        // Shift+Enter (and other modified Enters) stay unhandled there.
        (false, false, false, true, None),
        (false, true, false, false, None),
        // Ctrl+Alt chords work from either entry.
        (true, true, true, false, Some(FindAction::ReplaceOne)),
        (false, true, true, false, Some(FindAction::ReplaceOne)),
        (true, true, false, true, Some(FindAction::ReplaceAll)),
        (false, true, false, true, Some(FindAction::ReplaceAll)),
    ] {
        assert_eq!(
            enter_action(is_find, ctrl, alt, shift),
            expected,
            "is_find={is_find} ctrl={ctrl} alt={alt} shift={shift}"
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
fn find_bar_layout() {
    let controller = FindController::new(LeafId(1));
    let container = controller.container();
    for property in ["margin-top", "margin-bottom", "margin-start", "margin-end"] {
        assert_eq!(
            container.property::<i32>(property),
            FIND_BAR_MARGIN,
            "{property}"
        );
    }
    let error_label = controller.error_label();
    assert_eq!(error_label.halign(), gtk::Align::Start);
    assert_eq!(error_label.xalign(), 0.0);
}

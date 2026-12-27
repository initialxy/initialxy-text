use gtk4 as gtk;
use initialxy_text::keys::{digit, letter};

#[test]
fn letter_matches_keyval_not_produced_character() {
    // Layout independence: the keyval for the Latin 'n' key is the
    // same on every layout, even when the produced character is not.
    assert_eq!(letter(gtk::gdk::Key::n), Some('n'));
    assert_eq!(letter(gtk::gdk::Key::N), Some('n'));
    assert_eq!(letter(gtk::gdk::Key::k), Some('k'));
    assert_eq!(letter(gtk::gdk::Key::K), Some('k'));
    assert_eq!(letter(gtk::gdk::Key::z), Some('z'));
    assert_eq!(letter(gtk::gdk::Key::Return), None);
    assert_eq!(letter(gtk::gdk::Key::Tab), None);
    assert_eq!(letter(gtk::gdk::Key::slash), None);
    assert_eq!(letter(gtk::gdk::Key::_1), None);
}

#[test]
fn digit_matches_top_row_keyvals() {
    assert_eq!(digit(gtk::gdk::Key::_0), Some(0));
    assert_eq!(digit(gtk::gdk::Key::_1), Some(1));
    assert_eq!(digit(gtk::gdk::Key::_9), Some(9));
    assert_eq!(digit(gtk::gdk::Key::n), None);
    assert_eq!(digit(gtk::gdk::Key::minus), None);
}

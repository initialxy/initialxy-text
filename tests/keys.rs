use gtk4 as gtk;
use initialxy_text::keys::{digit, letter};

#[test]
fn keyval_helpers_are_layout_independent() {
    // Letter/digit matching uses the raw keyval, not the produced
    // character: Latin letters and digits have keysyms equal to their
    // ASCII codes on every layout.
    for (keyval, expected) in [
        (gtk::gdk::Key::n, Some('n')),
        (gtk::gdk::Key::N, Some('n')),
        (gtk::gdk::Key::k, Some('k')),
        (gtk::gdk::Key::K, Some('k')),
        (gtk::gdk::Key::z, Some('z')),
        (gtk::gdk::Key::Return, None),
        (gtk::gdk::Key::Tab, None),
        (gtk::gdk::Key::slash, None),
        (gtk::gdk::Key::_1, None),
    ] {
        assert_eq!(letter(keyval), expected, "{keyval:?}");
    }
    for (keyval, expected) in [
        (gtk::gdk::Key::_0, Some(0)),
        (gtk::gdk::Key::_1, Some(1)),
        (gtk::gdk::Key::_9, Some(9)),
        (gtk::gdk::Key::n, None),
        (gtk::gdk::Key::minus, None),
    ] {
        assert_eq!(digit(keyval), expected, "{keyval:?}");
    }
}

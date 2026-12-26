//! Shared native find-highlight tags for editor and preview buffers.
//!
//! Keeping construction here preserves the existing tag names and colors
//! while giving both document types one owner. Theme/color changes are
//! intentionally separate from this ownership refactor.

use gtk::prelude::*;
use gtk4 as gtk;

/// Create the match and current-match tags on a text buffer.
pub fn create(buffer: &gtk::TextBuffer) -> (gtk::TextTag, gtk::TextTag) {
    let find = buffer
        .create_tag(Some("find-match"), &[("background", &"dodgerblue")])
        .unwrap_or_else(|| gtk::TextTag::new(Some("find-match")));
    let current = buffer
        .create_tag(Some("find-current"), &[("background", &"orange")])
        .unwrap_or_else(|| gtk::TextTag::new(Some("find-current")));
    (find, current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gtk::test]
    fn shared_tags_keep_names_and_backgrounds() {
        let buffer = gtk::TextBuffer::new(None);
        let (find, current) = create(&buffer);
        assert_eq!(find.name().as_deref(), Some("find-match"));
        assert_eq!(current.name().as_deref(), Some("find-current"));
        let find_background = find.property::<gtk::gdk::RGBA>("background-rgba");
        let current_background = current.property::<gtk::gdk::RGBA>("background-rgba");
        let expected_find = gtk::gdk::RGBA::parse("dodgerblue").unwrap();
        let expected_current = gtk::gdk::RGBA::parse("orange").unwrap();
        assert!((find_background.red() - expected_find.red()).abs() < 0.001);
        assert!((find_background.green() - expected_find.green()).abs() < 0.001);
        assert!((find_background.blue() - expected_find.blue()).abs() < 0.001);
        assert!((current_background.red() - expected_current.red()).abs() < 0.001);
        assert!((current_background.green() - expected_current.green()).abs() < 0.001);
        assert!((current_background.blue() - expected_current.blue()).abs() < 0.001);
    }
}

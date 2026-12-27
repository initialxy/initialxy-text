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

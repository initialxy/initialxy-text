//! Shared system-appearance selection for editors and previews.
//!
//! The application follows the system GTK color scheme and uses only the
//! built-in GtkSourceView schemes; no generated or application theme is
//! introduced here.

use glib::prelude::*;
use gtk4 as gtk;

/// Requires GTK >= 4.20 for the `gtk-interface-color-scheme` setting
/// (the `v4_20` feature is enabled in Cargo.toml; the target Arch
/// ships GTK 4.24). Return `Adwaita-dark` for the system dark preference and `Adwaita`
/// otherwise. Both editor and preview rendering use this same owner.
pub(crate) fn system_scheme() -> Option<sourceview5::StyleScheme> {
    let dark = gtk::Settings::default().is_some_and(|settings| {
        settings.property::<gtk::InterfaceColorScheme>("gtk-interface-color-scheme")
            == gtk::InterfaceColorScheme::Dark
    });
    sourceview5::StyleSchemeManager::default().scheme(if dark { "Adwaita-dark" } else { "Adwaita" })
}

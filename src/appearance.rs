//! Shared system-appearance selection for editors and previews.
//!
//! The application follows the system GTK color scheme and uses only the
//! built-in GtkSourceView schemes, unless the config names a drop-in
//! editor theme: `[editor] theme = "my_theme"` selects
//! `~/.config/initialxy-text/themes/my_theme-dark.xml` /
//! `my_theme-light.xml` from the `StyleSchemeManager` search path, with
//! the built-in `Adwaita-dark` / `Adwaita` scheme as fallback. Theme
//! files are plain GtkSourceView style schemes; use
//! `parent-scheme="Adwaita"` / `parent-scheme="Adwaita-dark"` for
//! partial overrides. No generated or application theme is introduced
//! here, and app chrome still follows the system GTK theme.

use glib::prelude::*;
use gtk4 as gtk;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

/// Config-derived theme name, set by `apply_theme`.
/// Preview rendering resolves the scheme without `App` access, so the
/// selection state lives here, next to the lookup itself.
static THEME_NAME: OnceLock<Mutex<Option<String>>> = OnceLock::new();

fn set_theme_name(name: Option<String>) {
    *THEME_NAME
        .get_or_init(|| Mutex::new(None))
        .lock()
        .expect("theme name mutex poisoned") = name;
}

fn theme_name() -> Option<String> {
    THEME_NAME
        .get()
        .and_then(|mutex| mutex.lock().ok().and_then(|guard| guard.clone()))
}

/// Add `dir` (usually `config::themes_dir()`) to the default
/// `StyleSchemeManager` search path so drop-in `<name>-light.xml` /
/// `<name>-dark.xml` schemes are discoverable. Call before the first
/// scheme lookup; idempotent. Use `apply_theme` after edits.
pub fn install_theme_search_path(dir: &Path) {
    let manager = sourceview5::StyleSchemeManager::default();
    let dir = dir.to_string_lossy().into_owned();
    if !manager
        .search_path()
        .iter()
        .any(|path| path.as_str() == dir)
    {
        manager.append_search_path(&dir);
    }
    manager.force_rescan();
}

/// Make `name` the active drop-in theme and rescan the scheme search
/// path, picking up added/edited theme files. Single entry point for
/// both startup and config reload.
pub(crate) fn apply_theme(name: Option<String>) {
    set_theme_name(name);
    sourceview5::StyleSchemeManager::default().force_rescan();
    // Rescanning can change a scheme's contents under the same id
    // (edited drop-in file), so the derived palette must be
    // re-resolved on the next render.
    crate::preview_style::PreviewPalette::invalidate_cache();
}

/// Resolve the editor scheme for a dark preference and an optional
/// drop-in theme name: `<theme>-dark` / `<theme>-light` when the file
/// is installed, else the built-in `Adwaita-dark` / `Adwaita`.
pub fn scheme_for(dark: bool, theme: Option<&str>) -> Option<sourceview5::StyleScheme> {
    let manager = sourceview5::StyleSchemeManager::default();
    if let Some(name) = theme.filter(|name| !name.is_empty()) {
        let id = format!("{}-{}", name, if dark { "dark" } else { "light" });
        if let Some(scheme) = manager.scheme(&id) {
            return Some(scheme);
        }
    }
    manager.scheme(if dark { "Adwaita-dark" } else { "Adwaita" })
}

/// Requires GTK >= 4.20 for the `gtk-interface-color-scheme` setting
/// (the `v4_20` feature is enabled in Cargo.toml; the target Arch
/// ships GTK 4.24). Return the configured drop-in scheme, or
/// `Adwaita-dark` for the system dark preference and `Adwaita`
/// otherwise. Both editor and preview rendering use this same owner.
pub(crate) fn system_scheme() -> Option<sourceview5::StyleScheme> {
    let dark = gtk::Settings::default().is_some_and(|settings| {
        settings.property::<gtk::InterfaceColorScheme>("gtk-interface-color-scheme")
            == gtk::InterfaceColorScheme::Dark
    });
    scheme_for(dark, theme_name().as_deref())
}

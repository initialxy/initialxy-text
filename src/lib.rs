//! Library crate for initialxy-text.
//!
//! The binary in `src/main.rs` is only the GTK composition root; all
//! application code lives here so integration tests in `tests/` can
//! exercise it through the public API. Items that are only used
//! internally stay private — tests must go through a public entry
//! point (see `AGENTS.md`, "Testing conventions").

pub mod app;
pub mod app_css;
pub mod appearance;
pub mod commands;
pub mod config;
pub mod document;
pub mod editor;
pub mod features;
pub mod files;
pub mod find;
pub mod find_tags;
pub mod font;
pub mod indent;
pub mod keys;
pub mod lang_keywords;
pub mod lang_specs;
pub mod language;
pub mod palette;
pub mod pane_view;
pub mod preview;
pub mod preview_style;
pub mod preview_view;
pub mod quick_start;
pub mod spellcheck;
mod spellcheck_native;
pub mod tab;
pub mod text;
pub mod worker;
pub mod workspace;

/// Extract bundled GtkSourceView language specs to the cache dir and
/// point the default LanguageManager at them. Arch's gtksourceview5
/// package ships no .lang files, so without this syntax highlighting
/// never engages. Runs once per process, before any language lookup.
pub fn install_language_specs() {
    // Once only: set_search_path asserts if any lookup already ran.
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(install_language_specs_once);
}

fn install_language_specs_once() {
    let Some(cache) = dirs::cache_dir() else {
        eprintln!("initialxy-text: no cache dir; syntax highlighting unavailable");
        return;
    };
    let dir = cache.join("initialxy-text").join("language-specs");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("initialxy-text: cannot create language-spec cache: {e}");
        return;
    }
    for (name, contents) in lang_specs::SPECS {
        let path = dir.join(name);
        let needs_write = std::fs::read_to_string(&path)
            .map(|c| c != *contents)
            .unwrap_or(true);
        if needs_write {
            if let Err(e) = std::fs::write(&path, contents) {
                eprintln!("initialxy-text: cannot write language spec {name}: {e}");
            }
        }
    }
    // Upgrades may have extracted specs from an older, larger bundle.
    // Remove only stale files in this one directory; never walk recursively.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let file_name = file_name.to_string_lossy();
            if file_name.ends_with(".lang")
                && !lang_specs::SPECS.iter().any(|(name, _)| *name == file_name)
            {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let dir_str = dir.to_string_lossy().into_owned();
    let mgr = sourceview5::LanguageManager::default();
    // set_search_path replaces the whole search path: the bundled
    // specs are the only source (Arch ships none of its own).
    mgr.set_search_path(&[&dir_str]);
    // No eager load: LanguageManager loads a spec on first lookup,
    // so startup parses only the languages actually used.
}

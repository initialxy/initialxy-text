mod app;
mod commands;
mod config;
mod editor;
mod features;
mod files;
mod find;
mod lang_specs;
mod language;
mod palette;
mod pane_view;
mod preview;
mod preview_view;
mod tab;
mod text;
mod worker;
mod workspace;

use gtk::prelude::*;
use gtk4 as gtk;
use std::cell::RefCell;
use std::rc::Rc;

/// Extract bundled GtkSourceView language specs to the cache dir and
/// point the default LanguageManager at them. Arch's gtksourceview5
/// package ships no .lang files, so without this syntax highlighting
/// never engages. Runs once per process, before any language lookup.
pub(crate) fn install_language_specs() {
    // Once only: set_search_path asserts if any lookup already ran.
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(install_language_specs_once);
}

fn install_language_specs_once() {
    let Some(cache) = dirs::cache_dir() else {
        return;
    };
    let dir = cache.join("initialxy-text").join("language-specs");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    for (name, contents) in lang_specs::SPECS {
        let path = dir.join(name);
        let needs_write = std::fs::read_to_string(&path)
            .map(|c| c != *contents)
            .unwrap_or(true);
        if needs_write {
            let _ = std::fs::write(&path, contents);
        }
    }
    let dir_str = dir.to_string_lossy().into_owned();
    let mgr = sourceview5::LanguageManager::default();
    mgr.set_search_path(&[&dir_str]);
    // No eager load: LanguageManager loads a spec on first lookup,
    // so startup parses only the languages actually used.
}

/// Explicit application composition root. GTK callbacks share this value;
/// there is no process-global app or feature registry.
#[derive(Clone, Default)]
struct Composition {
    editor_app: Rc<RefCell<Option<Rc<RefCell<app::App>>>>>,
}

impl Composition {
    fn ensure_window(&self, app: &gtk::Application) -> Rc<RefCell<app::App>> {
        let existing = self.editor_app.borrow().clone();
        if let Some(existing) = existing {
            return existing;
        }
        let window = gtk::Window::builder()
            .application(app)
            .title("initialxy-text")
            .default_width(960)
            .default_height(640)
            .build();
        let editor_app = app::App::new(window);
        editor_app.borrow_mut().wire_ui();
        *self.editor_app.borrow_mut() = Some(editor_app.clone());
        editor_app.borrow().window.present();
        editor_app
    }
}

fn main() {
    let app = gtk::Application::builder()
        .application_id("org.initialxy.Text")
        .flags(gtk::gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    let composition = Composition::default();
    let activate_composition = composition.clone();
    app.connect_activate(move |app| {
        let editor_app = activate_composition.ensure_window(app);
        editor_app.borrow_mut().new_tab();
    });
    let open_composition = composition.clone();
    app.connect_open(move |app, files, _hint| {
        let editor_app = open_composition.ensure_window(app);
        for file in files {
            if let Some(path) = file.path() {
                if path.is_file() {
                    editor_app.borrow_mut().open_path(path);
                }
            }
        }
    });
    app.run();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generated_specs_are_unique_and_complete() {
        // build.rs generates SPECS from data/language-specs/: no
        // duplicates, and every bundled file is present.
        let mut names: Vec<&str> = lang_specs::SPECS.iter().map(|(n, _)| *n).collect();
        assert_eq!(names.len(), 169, "one entry per bundled .lang file");
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 169, "spec names must be unique");
        assert!(lang_specs::SPECS
            .iter()
            .all(|(_, contents)| !contents.is_empty()));
    }
    #[gtk::test]
    fn language_specs_load() {
        super::install_language_specs();
        let m = sourceview5::LanguageManager::default();
        // Lazy loading: first lookup of each id must resolve,
        // including cross-referenced ones (python3, markdown).
        for id in [
            "markdown", "rust", "python3", "js", "sh", "html", "cpp", "c", "java", "go", "kotlin",
            "sql", "xml", "c-sharp", "json", "yaml", "toml",
        ] {
            assert!(
                m.language(id).is_some(),
                "language {id} must resolve lazily"
            );
        }
    }
}

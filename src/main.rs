//! Explicit GTK composition root. All application code lives in the
//! `initialxy_text` library crate; this binary only builds the
//! application, creates the one window, and wires activation/open.

use gtk::prelude::*;
use gtk4 as gtk;
use initialxy_text::app::App;
use std::cell::RefCell;
use std::rc::Rc;

const APP_ID: &str = "org.initialxy.Text";

/// Explicit application composition root. GTK callbacks share this value;
/// there is no process-global app or feature registry.
#[derive(Clone, Default)]
struct Composition {
    editor_app: Rc<RefCell<Option<Rc<RefCell<App>>>>>,
}

impl Composition {
    fn ensure_window(&self, app: &gtk::Application) -> Rc<RefCell<App>> {
        let existing = self.editor_app.borrow().clone();
        if let Some(existing) = existing {
            return existing;
        }
        let window = gtk::Window::builder()
            .application(app)
            .icon_name(APP_ID)
            .title("initialxy-text")
            // Leave room for the default 120-column ruler at the default
            // font size; the guide would otherwise start just off-screen.
            .default_width(1200)
            .default_height(640)
            .build();
        let editor_app = App::new(window);
        editor_app.borrow_mut().wire_ui();
        *self.editor_app.borrow_mut() = Some(editor_app.clone());
        editor_app.borrow().window.present();
        editor_app
    }
}

fn main() {
    // Language specs are installed by App::new, after GTK is initialized
    // by Application::run — LanguageManager must not be touched before
    // that, or GtkSourceView panics.
    let app = gtk::Application::builder()
        .application_id(APP_ID)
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

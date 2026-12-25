mod app;
mod config;
mod editor;
mod find;
mod language;
mod preview;


use gtk4 as gtk;
use gtk::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

thread_local! {
    static EDITOR_APP: RefCell<Option<Rc<RefCell<app::App>>>> = RefCell::new(None);
}

fn ensure_window(app: &gtk::Application) -> Rc<RefCell<app::App>> {
    if let Some(existing) = EDITOR_APP.with(|w| w.borrow().clone()) {
        return existing;
    }
    let window = gtk::Window::builder()
        .application(app)
        .title("initialxy-text")
        .default_width(960)
        .default_height(640)
        .build();
    let editor_app = app::App::new(window);
    app::set_self(&editor_app);
    editor_app.borrow().wire_ui();
    EDITOR_APP.with(|w| *w.borrow_mut() = Some(editor_app.clone()));
    editor_app.borrow().window.present();
    editor_app
}

fn main() {
    let app = gtk::Application::builder()
        .application_id("org.initialxy.Text")
        .flags(gtk::gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    app.connect_activate(|app| {
        let editor_app = ensure_window(app);
        editor_app.borrow_mut().new_tab();
    });
    app.connect_open(move |app, files, _hint| {
        let editor_app = ensure_window(app);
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

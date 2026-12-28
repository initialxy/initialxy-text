use gtk::gio::prelude::SettingsExt;
use gtk::prelude::*;
use gtk4 as gtk;
use initialxy_text::app::App;
use initialxy_text::config::Config;
use initialxy_text::font::effective_font_size;
use std::cell::RefCell;
use std::rc::Rc;

fn test_app() -> Rc<RefCell<App>> {
    App::new(gtk::Window::new())
}

fn pump() {
    let context = glib::MainContext::default();
    for _ in 0..20 {
        context.iteration(false);
    }
}

#[test]
fn configured_font_size_is_converted_from_points() {
    let mut config = Config::default();
    config.editor.font_size = Some(18.0);
    assert!((effective_font_size(&config) - 24.0).abs() < 1e-9);
}

#[gtk::test]
fn editor_prefers_gtk_monospace_font() {
    let app = test_app();
    app.borrow_mut().new_tab();
    app.borrow().window.present();
    pump();

    let editor = app.borrow().focused_editor().unwrap();
    let description = editor
        .borrow()
        .view
        .pango_context()
        .font_description()
        .expect("editor should have a font description");
    let family = description
        .family()
        .expect("editor should have a font family")
        .to_string();

    let expected = gtk::gio::SettingsSchemaSource::default().and_then(|source| {
        let schema = source.lookup("org.gnome.desktop.interface", true)?;
        if !schema.has_key("monospace-font-name") {
            return None;
        }
        let settings = gtk::gio::Settings::new("org.gnome.desktop.interface");
        let font_name = settings.string("monospace-font-name");
        if font_name.is_empty() {
            return None;
        }
        let description = pango::FontDescription::from_string(&font_name);
        let family = description.family().and_then(|family| {
            if family.is_empty() {
                None
            } else {
                Some(family.to_string())
            }
        });
        let size = description.size();
        let size_px = (size > 0).then(|| {
            let size = size as f64 / pango::SCALE as f64;
            let pixels = if description.is_size_absolute() {
                size
            } else {
                size * 96.0 / 72.0
            };
            pixels.clamp(8.0, 32.0)
        });
        if family.is_none() && size_px.is_none() {
            return None;
        }
        Some((family, size_px))
    });

    if let Some((expected_family, expected_size)) = expected {
        if let Some(expected_family) = expected_family {
            assert!(
                family.starts_with(&expected_family),
                "editor family {family:?} should prefer GTK monospace family {expected_family:?}"
            );
        }
        if let Some(expected_size) = expected_size {
            assert!((effective_font_size(&Config::default()) - expected_size).abs() < 1e-9);
        }
    } else {
        assert!(
            family.contains("JetBrains Mono"),
            "editor should use the fallback stack when GTK has no monospace font: {family:?}"
        );
    }
}

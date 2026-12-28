use gtk::gio::prelude::SettingsExt;
use gtk::prelude::*;
use gtk4 as gtk;
use initialxy_text::app::App;
use initialxy_text::config::Config;
use initialxy_text::font::effective_font_size;
use initialxy_text::tab::TabKind;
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

#[gtk::test]
fn preview_uses_system_font_families_and_shared_size() {
    let app = test_app();
    app.borrow().window.present();
    pump();
    let path =
        std::env::temp_dir().join(format!("initialxy-preview-font-{}.md", std::process::id()));
    std::fs::write(&path, "Hello preview\n").unwrap();
    app.borrow_mut().open_path(path.clone());
    app.borrow_mut().open_preview(true);
    pump();

    let preview = app.borrow().tabs.values().find_map(|tab| match &tab.kind {
        TabKind::Preview(preview) => Some(preview.borrow().view.clone()),
        _ => None,
    });
    let preview = preview.expect("preview tab should exist");
    let description = preview
        .pango_context()
        .font_description()
        .expect("preview should have a font description");

    let font_family = |key: &str| -> Option<String> {
        gtk::gio::SettingsSchemaSource::default().and_then(|source| {
            let schema = source.lookup("org.gnome.desktop.interface", true)?;
            if !schema.has_key(key) {
                return None;
            }
            let font_name = gtk::gio::Settings::new("org.gnome.desktop.interface").string(key);
            pango::FontDescription::from_string(&font_name)
                .family()
                .map(|family| family.to_string())
        })
    };
    let expected_family = font_family("font-name");
    let expected_monospace =
        font_family("monospace-font-name").unwrap_or_else(|| "monospace".to_string());
    if let Some(expected_family) = &expected_family {
        let family = description
            .family()
            .expect("preview should have a font family");
        assert!(
            family.starts_with(expected_family),
            "preview family {family:?} should follow GTK font-name {expected_family:?}"
        );
    }

    let body = preview
        .buffer()
        .tag_table()
        .lookup("body")
        .expect("body tag");
    let expected_body = expected_family.as_deref().unwrap_or("system-ui");
    assert_eq!(
        body.property::<String>("family"),
        expected_body,
        "preview prose should follow GNOME font-name"
    );

    for tag_name in ["code", "codeblock"] {
        let tag = preview
            .buffer()
            .tag_table()
            .lookup(tag_name)
            .unwrap_or_else(|| panic!("missing {tag_name} tag"));
        let family = tag.property::<String>("family");
        assert_eq!(
            family, expected_monospace,
            "{tag_name} should follow GNOME monospace-font-name"
        );
    }

    let zoom = app.borrow().zoom;
    assert!(
        description.is_size_absolute(),
        "preview CSS size should be absolute pixels"
    );
    let actual_size = description.size() as f64 / pango::SCALE as f64;
    assert!(
        (actual_size - zoom).abs() < 0.01,
        "preview size {actual_size}px should match editor zoom {zoom}px"
    );
    let _ = std::fs::remove_file(path);
}

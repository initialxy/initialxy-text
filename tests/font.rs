use gtk::prelude::*;
use gtk4 as gtk;
use initialxy_text::app::App;
use initialxy_text::config::Config;
use initialxy_text::editor::EditorTab;
use initialxy_text::font::{FontInputs, FontModel, FontProvider, FontRole, PREVIEW_SIZED_TAGS};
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

fn assert_pango_size_close(actual: i32, expected: i32) {
    assert!(
        (actual - expected).abs() <= 1,
        "Pango size {actual} should match {expected} within one unit"
    );
}

fn assert_size_close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-9,
        "font size {actual} should match {expected}"
    );
}

#[test]
fn configured_fonts_are_independent_by_role() {
    let mut config = Config::default();
    config.editor.font = Some("IBM Plex Sans 12".into());
    config.editor.monospace_font = Some("JetBrains Mono 18".into());
    let inputs = FontInputs {
        font_name: Some("System Sans 11".into()),
        monospace_font_name: Some("System Mono 10".into()),
        gtk_font_name: Some("Gtk Sans 9".into()),
    };
    let model = FontModel::resolve(&config, &inputs, None);

    assert_eq!(
        model.family(FontRole::Preview).pango_family(),
        "IBM Plex Sans"
    );
    assert_eq!(
        model.family(FontRole::Editor).pango_family(),
        "JetBrains Mono"
    );
    assert_eq!(
        model.family(FontRole::Code).pango_family(),
        "JetBrains Mono"
    );
    assert_size_close(model.default_base_px(FontRole::Preview), 16.0);
    assert_size_close(model.default_base_px(FontRole::Editor), 24.0);
    assert_size_close(model.default_base_px(FontRole::Code), 24.0);
    assert_size_close(model.base_px(FontRole::Preview), 16.0);
    assert_size_close(model.base_px(FontRole::Editor), 24.0);
    assert!(model.css().contains("font-size: 16px"));
    assert!(model.css().contains("font-size: 24px"));

    // Configuring only preview prose must not change editor/code sizing.
    config.editor.monospace_font = None;
    let model = FontModel::resolve(&config, &inputs, None);
    assert_size_close(model.base_px(FontRole::Preview), 16.0);
    assert_size_close(model.base_px(FontRole::Editor), 40.0 / 3.0);
    assert_eq!(model.family(FontRole::Editor).pango_family(), "System Mono");

    // Configuring only monospace must not change preview prose sizing.
    config.editor.font = None;
    config.editor.monospace_font = Some("JetBrains Mono 18".into());
    let model = FontModel::resolve(&config, &inputs, None);
    assert_size_close(model.base_px(FontRole::Preview), 44.0 / 3.0);
    assert_size_close(model.base_px(FontRole::Editor), 24.0);
    assert_eq!(
        model.family(FontRole::Preview).pango_family(),
        "System Sans"
    );
}

#[test]
fn resolution_clamps_default_and_zoomed_sizes() {
    let mut config = Config::default();
    config.editor.font = Some("Sans 1".into());
    config.editor.monospace_font = Some("Mono 100".into());
    let model = FontModel::resolve(&config, &FontInputs::default(), None);
    assert_eq!(model.default_base_px(FontRole::Preview), 8.0);
    assert_eq!(model.default_base_px(FontRole::Editor), 32.0);
    assert_eq!(model.base_px(FontRole::Preview), 8.0);
    assert_eq!(model.base_px(FontRole::Editor), 32.0);
    assert_eq!(model.with_base_px(1.0).base_px(FontRole::Editor), 8.0);
    assert_eq!(model.with_base_px(100.0).base_px(FontRole::Editor), 32.0);

    config.editor.font = Some("Sans 100".into());
    config.editor.monospace_font = Some("Mono 1".into());
    let model = FontModel::resolve(&config, &FontInputs::default(), None);
    assert_eq!(model.default_base_px(FontRole::Preview), 32.0);
    assert_eq!(model.default_base_px(FontRole::Editor), 8.0);
    assert_eq!(model.with_base_px(100.0).base_px(FontRole::Preview), 32.0);
    assert_eq!(model.with_base_px(100.0).base_px(FontRole::Editor), 32.0);
}

#[test]
fn resolution_uses_one_snapshot_for_all_font_roles() {
    let inputs = FontInputs {
        font_name: Some("Cantarell 11".into()),
        monospace_font_name: Some("DejaVu Sans Mono 10".into()),
        gtk_font_name: Some("Sans 9".into()),
    };
    let model = FontModel::resolve(&Config::default(), &inputs, None);

    // Each system font retains its own point-to-pixel size.
    assert_size_close(model.default_base_px(FontRole::Editor), 40.0 / 3.0);
    assert_size_close(model.default_base_px(FontRole::Preview), 44.0 / 3.0);
    assert_eq!(
        model.family(FontRole::Editor).pango_family(),
        "DejaVu Sans Mono"
    );
    assert_eq!(model.family(FontRole::Preview).pango_family(), "Cantarell");
    assert_eq!(
        model.family(FontRole::Code).pango_family(),
        "DejaVu Sans Mono"
    );

    let css = model.css();
    assert!(css.contains("\"DejaVu Sans Mono\""));
    assert!(css.contains("Cantarell"));
    assert!(css.contains(&format!("font-size: {}px", model.base_px(FontRole::Editor))));
    assert!(css.contains(&format!(
        "font-size: {}px",
        model.base_px(FontRole::Preview)
    )));
}

#[test]
fn resolution_falls_back_to_gtk_size_and_default_families() {
    let inputs = FontInputs {
        gtk_font_name: Some("Sans 9".into()),
        ..FontInputs::default()
    };
    let model = FontModel::resolve(&Config::default(), &inputs, None);

    assert_size_close(model.default_base_px(FontRole::Editor), 12.0);
    assert_size_close(model.default_base_px(FontRole::Preview), 12.0);
    assert_eq!(
        model.family(FontRole::Editor).pango_family(),
        "JetBrains Mono"
    );
    assert_eq!(model.family(FontRole::Preview).pango_family(), "system-ui");
    assert_eq!(model.family(FontRole::Code).pango_family(), "monospace");
    assert!(model.css().contains("system-ui, sans-serif"));
}

#[gtk::test]
fn provider_preserves_independent_defaults_during_zoom_and_reload() {
    let mut config = Config::default();
    config.editor.font = Some("DejaVu Sans 12".into());
    config.editor.monospace_font = Some("DejaVu Sans Mono 18".into());
    let mut provider = FontProvider::new(&config);
    assert_size_close(provider.model().default_base_px(FontRole::Editor), 24.0);
    assert_size_close(provider.model().default_base_px(FontRole::Preview), 16.0);

    provider.set_zoom(30.0);
    assert_size_close(provider.model().base_px(FontRole::Editor), 30.0);
    assert_size_close(provider.model().base_px(FontRole::Preview), 20.0);

    provider.config_changed(&config);
    assert_size_close(provider.model().base_px(FontRole::Editor), 30.0);
    assert_size_close(provider.model().base_px(FontRole::Preview), 20.0);

    provider.reset_zoom(&config);
    assert_size_close(provider.model().base_px(FontRole::Editor), 24.0);
    assert_size_close(provider.model().base_px(FontRole::Preview), 16.0);

    provider.set_zoom(30.0);
    provider.system_changed(&config);
    assert_size_close(provider.model().base_px(FontRole::Editor), 30.0);
    assert_size_close(provider.model().base_px(FontRole::Preview), 20.0);
}

#[gtk::test]
fn fallback_editor_model_is_applied_explicitly() {
    let editor = EditorTab::new(&Config::default(), None);
    let model = FontModel::resolve(&Config::default(), &FontInputs::default(), None);
    model.apply_editor(&editor.view);

    let description = editor
        .view
        .pango_context()
        .font_description()
        .expect("editor should have a font description");
    assert_eq!(
        description.family().as_deref(),
        Some("JetBrains Mono"),
        "the resolved fallback family must not be replaced by GTK monospace mode"
    );
    assert!(description.is_size_absolute());
    assert_pango_size_close(
        description.size(),
        model.description(FontRole::Editor, 1.0).size(),
    );
}

#[gtk::test]
fn app_applies_one_font_model_to_editor_and_preview() {
    let app = test_app();
    app.borrow_mut().new_tab();
    app.borrow().window.present();
    pump();

    let path =
        std::env::temp_dir().join(format!("initialxy-preview-font-{}.md", std::process::id()));
    std::fs::write(&path, "Hello preview\n").unwrap();
    app.borrow_mut().open_path(path.clone());
    app.borrow_mut().open_preview(true);
    pump();

    let model = app.borrow().font_model();
    let editor = app
        .borrow()
        .tabs
        .values()
        .find_map(|tab| tab.editor())
        .expect("editor tab should exist");
    let editor_description = editor
        .borrow()
        .view
        .pango_context()
        .font_description()
        .expect("editor should have a font description");
    let editor_family = editor_description
        .family()
        .expect("editor should have a font family");
    assert!(
        editor_family.starts_with(model.family(FontRole::Editor).pango_family()),
        "editor family {editor_family:?} should match the resolved model"
    );
    assert_pango_size_close(
        editor_description.size(),
        model.description(FontRole::Editor, 1.0).size(),
    );

    let preview = app.borrow().tabs.values().find_map(|tab| match &tab.kind {
        TabKind::Preview(preview) => Some(preview.borrow().view.clone()),
        _ => None,
    });
    let preview = preview.expect("preview tab should exist");
    let preview_description = preview
        .pango_context()
        .font_description()
        .expect("preview should have a font description");
    assert!(preview_description.is_size_absolute());
    assert_pango_size_close(
        preview_description.size(),
        model.description(FontRole::Preview, 1.0).size(),
    );

    let table = preview.buffer().tag_table();
    let body = table.lookup("body").expect("body tag");
    assert_eq!(
        body.property::<String>("family"),
        model.family(FontRole::Preview).pango_family()
    );
    for tag_name in ["code", "codeblock"] {
        let tag = table
            .lookup(tag_name)
            .unwrap_or_else(|| panic!("missing {tag_name} tag"));
        assert_eq!(
            tag.property::<String>("family"),
            model.family(FontRole::Code).pango_family()
        );
    }
    for &(name, role, factor) in PREVIEW_SIZED_TAGS {
        let tag = table
            .lookup(name)
            .unwrap_or_else(|| panic!("missing {name} tag"));
        assert_eq!(tag.property::<i32>("size"), model.size_units(role, factor));
    }

    let _ = std::fs::remove_file(path);
}

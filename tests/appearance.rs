use gtk4 as gtk;
use initialxy_text::appearance::{install_theme_search_path, scheme_for};
use std::path::Path;

fn write_scheme(dir: &Path, id: &str, parent: &str, keyword: &str) {
    std::fs::write(
        dir.join(format!("{id}.xml")),
        format!(
            r##"<?xml version="1.0" encoding="UTF-8"?>
<style-scheme id="{id}" _name="{id}" parent-scheme="{parent}" version="1.0">
  <style name="text" background="#010203" foreground="#040506"/>
  <style name="def:keyword" foreground="{keyword}"/>
</style-scheme>
"##
        ),
    )
    .unwrap();
}

#[gtk::test]
fn drop_in_theme_overrides_and_inherits() {
    let dir = std::env::temp_dir().join(format!("appearance-themes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_scheme(&dir, "appearance-probe-dark", "Adwaita-dark", "#ff0000");
    write_scheme(&dir, "appearance-probe-light", "Adwaita", "#00ff00");
    install_theme_search_path(&dir);

    let dark = scheme_for(true, Some("appearance-probe")).expect("dark probe scheme");
    assert_eq!(dark.id().as_str(), "appearance-probe-dark");
    assert_eq!(
        dark.style("text").and_then(|s| s.foreground()).as_deref(),
        Some("#040506"),
        "overridden text foreground"
    );
    assert_eq!(
        dark.style("def:keyword")
            .and_then(|s| s.foreground())
            .as_deref(),
        Some("#ff0000"),
        "overridden keyword foreground"
    );
    assert!(
        dark.style("def:string")
            .and_then(|s| s.foreground())
            .is_some(),
        "def:string inherits from Adwaita-dark"
    );

    let light = scheme_for(false, Some("appearance-probe")).expect("light probe scheme");
    assert_eq!(light.id().as_str(), "appearance-probe-light");
    assert_eq!(
        light
            .style("def:keyword")
            .and_then(|s| s.foreground())
            .as_deref(),
        Some("#00ff00"),
        "overridden keyword foreground (light)"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[gtk::test]
fn shipped_sample_themes_load_and_override() {
    // The templates in examples/ must load as-is: ids match file names,
    // overrides apply, and unlisted styles inherit from the parent.
    let dir = std::env::temp_dir().join(format!("appearance-examples-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("sample_theme-dark.xml"),
        include_str!("../examples/sample_theme-dark.xml"),
    )
    .unwrap();
    std::fs::write(
        dir.join("sample_theme-light.xml"),
        include_str!("../examples/sample_theme-light.xml"),
    )
    .unwrap();
    install_theme_search_path(&dir);

    let dark = scheme_for(true, Some("sample_theme")).expect("sample_theme-dark");
    assert_eq!(dark.id().as_str(), "sample_theme-dark");
    assert_eq!(
        dark.style("def:keyword")
            .and_then(|s| s.foreground())
            .as_deref(),
        Some("#ff7b72")
    );
    assert!(
        dark.style("def:special-char")
            .and_then(|s| s.foreground())
            .is_some(),
        "def:special-char inherits from Adwaita-dark when not listed"
    );
    let light = scheme_for(false, Some("sample_theme")).expect("sample_theme-light");
    assert_eq!(light.id().as_str(), "sample_theme-light");
    assert_eq!(
        light
            .style("def:string")
            .and_then(|s| s.foreground())
            .as_deref(),
        Some("#0a3069")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[gtk::test]
fn missing_theme_falls_back_to_builtin() {
    assert_eq!(
        scheme_for(true, Some("no-such-theme"))
            .map(|s| s.id().to_string())
            .as_deref(),
        Some("Adwaita-dark")
    );
    assert_eq!(
        scheme_for(false, Some("no-such-theme"))
            .map(|s| s.id().to_string())
            .as_deref(),
        Some("Adwaita")
    );
    assert_eq!(
        scheme_for(true, None)
            .map(|s| s.id().to_string())
            .as_deref(),
        Some("Adwaita-dark")
    );
    assert_eq!(
        scheme_for(false, None)
            .map(|s| s.id().to_string())
            .as_deref(),
        Some("Adwaita")
    );
}

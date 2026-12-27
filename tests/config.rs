use initialxy_text::config::{
    default_config_text, is_valid_theme_name, parse_config, themes_dir, Config,
};

#[test]
fn editor_defaults() {
    let cfg = Config::default();
    assert_eq!(cfg.editor.ruler, 120);
    assert_eq!(cfg.editor.completion_min_length, 3);
    assert!(cfg.editor.wrap, "line wrap defaults on");
    assert_eq!(cfg.editor.font_size, None, "GTK font size is the default");
}
#[test]
fn default_config_text_round_trips() {
    let text = default_config_text();
    assert_eq!(parse_config(&text).unwrap(), Config::default());
    let val: toml::Value = toml::from_str(&text).unwrap();
    assert!(
        val.get("theme").is_none(),
        "theme example stays commented out in the bundled config"
    );
}
#[test]
fn theme_name_parses_and_validates() {
    let cfg = parse_config("theme = \"my_theme\"\n").unwrap();
    assert_eq!(cfg.theme.as_deref(), Some("my_theme"));
    assert_eq!(
        parse_config("theme = \"a-b_c1\"\n")
            .unwrap()
            .theme
            .as_deref(),
        Some("a-b_c1")
    );
    for bad in ["../evil", "a/b", "", "my theme", "my.theme"] {
        assert!(
            !is_valid_theme_name(bad),
            "{bad:?} must be rejected as a theme name"
        );
        let cfg = parse_config(&format!("theme = \"{bad}\"\n")).unwrap();
        assert_eq!(cfg.theme, None, "{bad:?} must not select a theme");
    }
    assert_eq!(
        parse_config("theme = 42\n").unwrap().theme,
        None,
        "non-string theme values are ignored"
    );
    assert_eq!(
        themes_dir().file_name().and_then(|n| n.to_str()),
        Some("themes")
    );
    assert_eq!(
        themes_dir()
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str()),
        Some("initialxy-text")
    );
}

#[test]
fn parse_partial_and_clamps() {
    let cfg = parse_config("[editor]\nruler = -5\nwrap = false\nfont_size = 16\n").unwrap();
    assert_eq!(cfg.editor.font_size, Some(16.0));
    assert_eq!(cfg.editor.ruler, 0, "negative ruler clamps to 0");
    let large_cfg = parse_config("[editor]\nruler = 4294967296\n").unwrap();
    assert_eq!(
        large_cfg.editor.ruler,
        u32::MAX,
        "large positive values saturate"
    );
    assert!(!cfg.editor.wrap);
    assert_eq!(cfg.editor.completion_min_length, 3, "missing key defaults");
    assert_eq!(cfg.editor.font_size, Some(16.0));
    let cfg = parse_config("[editor]\nfont_size = 15.5\n").unwrap();
    assert_eq!(cfg.editor.font_size, Some(15.5));
    let cfg = parse_config("[editor]\nfont_size = -2\n").unwrap();
    assert_eq!(cfg.editor.font_size, None, "invalid sizes follow GTK");
    let cfg = parse_config("[other]\nx = 1\n").unwrap();
    assert_eq!(cfg, Config::default(), "unknown sections are ignored");
    assert!(parse_config("not [valid toml").is_err());
}

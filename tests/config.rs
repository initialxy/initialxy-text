use initialxy_text::config::{
    default_config_text, is_valid_theme_name, parse_config, themes_dir, Config,
};

#[test]
fn defaults_from_all_sources() {
    let cfg = Config::default();
    assert_eq!(cfg.editor.ruler, 120);
    assert_eq!(cfg.editor.completion_min_length, 3);
    assert!(cfg.editor.wrap, "line wrap defaults on");
    assert!(cfg.editor.use_spell_check);
    assert!(!cfg.editor.default_indent_with_space);
    assert_eq!(cfg.editor.default_tab_size, 2);
    assert_eq!(
        cfg.editor.font, None,
        "the system proportional font is the default"
    );
    assert_eq!(
        cfg.editor.monospace_font, None,
        "the system monospace font is the default"
    );
    assert_eq!(cfg.editor.theme, None, "built-in scheme is the default");
    // The bundled default text round-trips to the same defaults, with
    // the theme example commented out.
    let text = default_config_text();
    assert_eq!(parse_config(&text).unwrap(), Config::default());
    let val: toml::Value = toml::from_str(&text).unwrap();
    assert!(
        val.get("editor").and_then(|ed| ed.get("theme")).is_none(),
        "theme example stays commented out in the bundled config"
    );
    // The commented sample in examples/ must stay a valid config
    // whose optional fields are all commented out, so it parses to
    // exactly the built-in defaults.
    let text = include_str!("../examples/initialxy-text.toml");
    assert_eq!(parse_config(text).unwrap(), Config::default());
}

#[test]
fn font_overrides_parse() {
    let cfg =
        parse_config("[editor]\nfont = \"  Noto Sans 10  \"\nmonospace_font = 'Fira Code 11'\n")
            .unwrap();
    assert_eq!(cfg.editor.font.as_deref(), Some("Noto Sans 10"));
    assert_eq!(cfg.editor.monospace_font.as_deref(), Some("Fira Code 11"));

    for text in [
        "[editor]\nfont = \"\"\n",
        "[editor]\nfont = \"   \"\n",
        "[editor]\nfont = 42\n",
        "[editor]\nmonospace_font = \"\"\n",
        "[editor]\nmonospace_font = \"   \"\n",
        "[editor]\nmonospace_font = 42\n",
    ] {
        assert_eq!(
            parse_config(text).unwrap(),
            Config::default(),
            "empty and non-string font overrides are ignored: {text}"
        );
    }
}

#[test]
fn config_parsing() {
    let cfg = parse_config("[editor]\ntheme = \"my_theme\"\n").unwrap();
    assert_eq!(cfg.editor.theme.as_deref(), Some("my_theme"));
    assert_eq!(
        parse_config("[editor]\ntheme = \"a-b_c1\"\n")
            .unwrap()
            .editor
            .theme
            .as_deref(),
        Some("a-b_c1")
    );
    assert_eq!(
        parse_config("theme = \"my_theme\"\n").unwrap().editor.theme,
        None,
        "theme is an [editor] setting; a top-level theme is ignored"
    );
    for bad in ["../evil", "a/b", "", "my theme", "my.theme"] {
        assert!(
            !is_valid_theme_name(bad),
            "{bad:?} must be rejected as a theme name"
        );
        let cfg = parse_config(&format!("[editor]\ntheme = \"{bad}\"\n")).unwrap();
        assert_eq!(cfg.editor.theme, None, "{bad:?} must not select a theme");
    }
    assert_eq!(
        parse_config("[editor]\ntheme = 42\n").unwrap().editor.theme,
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

    let cfg = parse_config("[editor]\nruler = -5\nwrap = false\n").unwrap();
    assert_eq!(cfg.editor.ruler, 0, "negative ruler clamps to 0");
    let large_cfg = parse_config("[editor]\nruler = 4294967296\n").unwrap();
    assert_eq!(
        large_cfg.editor.ruler,
        u32::MAX,
        "large positive values saturate"
    );
    assert!(!cfg.editor.wrap);
    assert_eq!(cfg.editor.completion_min_length, 3, "missing key defaults");
    let spellcheck = parse_config("[editor]\nuse_spell_check = false\n").unwrap();
    assert!(!spellcheck.editor.use_spell_check);
    let indentation =
        parse_config("[editor]\ndefault_indent_with_space = true\ndefault_tab_size = 4\n").unwrap();
    assert!(indentation.editor.default_indent_with_space);
    assert_eq!(indentation.editor.default_tab_size, 4);
    for text in [
        "[editor]\ndefault_tab_size = \"4\"\n",
        "[editor]\ndefault_indent_with_space = 1\n",
        "[editor]\nuse_spell_check = 1\n",
    ] {
        assert_eq!(
            parse_config(text).unwrap(),
            Config::default(),
            "invalid indentation values keep defaults: {text}"
        );
    }
    for text in [
        "[editor]\ndefault_tab_size = 0\n",
        "[editor]\ndefault_tab_size = -4\n",
    ] {
        assert_eq!(
            parse_config(text).unwrap().editor.default_tab_size,
            1,
            "non-positive sizes clamp to one: {text}"
        );
    }
    assert_eq!(
        parse_config("[editor]\ndefault_tab_size = 999999\n")
            .unwrap()
            .editor
            .default_tab_size,
        initialxy_text::indent::MAX_TAB_SIZE
    );
    let cfg = parse_config("[other]\nx = 1\n").unwrap();
    assert_eq!(cfg, Config::default(), "unknown sections are ignored");
    assert!(parse_config("not [valid toml").is_err());
}

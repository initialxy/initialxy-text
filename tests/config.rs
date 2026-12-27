use initialxy_text::config::{default_config_text, parse_config, Config};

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
        "no theme keys in the bundled config"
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

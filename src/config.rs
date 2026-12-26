use std::path::PathBuf;

/// Editor settings only. The app follows the system GTK theme (see
/// docs/REQUIREMENTS.md §3): no TOML themes, no generated style schemes.
#[derive(Debug, Clone, PartialEq)]
pub struct EditorSettings {
    pub ruler: u32,
    pub completion_min_length: usize,
    pub wrap: bool,
}
impl Default for EditorSettings {
    fn default() -> Self {
        Self {
            ruler: 120,
            completion_min_length: 3,
            wrap: true,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Config {
    pub editor: EditorSettings,
}

pub fn config_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("~/.config"))
        .join("initialxy-text")
        .join("initialxy-text.toml")
}

/// Parse config TOML. Pure (no file I/O) so it is unit-testable.
/// Unknown keys are ignored; missing keys fall back to defaults;
/// negative integers clamp to 0.
pub fn parse_config(text: &str) -> Result<Config, toml::de::Error> {
    let val: toml::Value = toml::from_str(text)?;
    let mut cfg = Config::default();
    if let Some(ed) = val.get("editor") {
        if let Some(r) = ed.get("ruler").and_then(|x| x.as_integer()) {
            cfg.editor.ruler = r.max(0) as u32;
        }
        if let Some(m) = ed.get("completion_min_length").and_then(|x| x.as_integer()) {
            cfg.editor.completion_min_length = m.max(0) as usize;
        }
        if let Some(w) = ed.get("wrap").and_then(|x| x.as_bool()) {
            cfg.editor.wrap = w;
        }
    }
    Ok(cfg)
}

pub fn load() -> Config {
    let path = config_path();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Config::default();
    };
    match parse_config(&text) {
        Ok(cfg) => cfg,
        Err(_) => {
            eprintln!(
                "initialxy-text: invalid config {}, using defaults",
                path.display()
            );
            Config::default()
        }
    }
}

/// Bundled default config text, written when the user opens the config
/// for the first time. Generated from `Config::default()` so the
/// written file and the in-memory defaults can never drift.
pub fn default_config_text() -> String {
    let cfg = Config::default();
    format!(
        "# initialxy-text configuration — hand-edit, then save the file to apply.\n\
         # The editor follows the system GTK theme; only editor settings live here.\n\n\
         [editor]\nruler = {}\ncompletion_min_length = {}\nwrap = {}\n",
        cfg.editor.ruler, cfg.editor.completion_min_length, cfg.editor.wrap
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editor_defaults() {
        let cfg = Config::default();
        assert_eq!(cfg.editor.ruler, 120);
        assert_eq!(cfg.editor.completion_min_length, 3);
        assert!(cfg.editor.wrap, "line wrap defaults on");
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
        let cfg = parse_config("[editor]\nruler = -5\nwrap = false\n").unwrap();
        assert_eq!(cfg.editor.ruler, 0, "negative ruler clamps to 0");
        assert!(!cfg.editor.wrap);
        assert_eq!(cfg.editor.completion_min_length, 3, "missing key defaults");
        let cfg = parse_config("[other]\nx = 1\n").unwrap();
        assert_eq!(cfg, Config::default(), "unknown sections are ignored");
        assert!(parse_config("not [valid toml").is_err());
    }
}

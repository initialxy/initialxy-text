use std::path::PathBuf;

/// Editor settings only. The app follows the system GTK theme (see
/// REQUIREMENTS.md §3): no TOML themes, no generated style schemes.
#[derive(Debug, Clone)]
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

#[derive(Debug, Clone, Default)]
pub struct Config {
    pub editor: EditorSettings,
}

pub fn config_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("~/.config"))
        .join("initialxy-text")
        .join("initialxy-text.toml")
}

pub fn load() -> Config {
    let path = config_path();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Config::default();
    };
    let Ok(val) = toml::from_str::<toml::Value>(&text) else {
        eprintln!(
            "initialxy-text: invalid config {}, using defaults",
            path.display()
        );
        return Config::default();
    };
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
    cfg
}

/// Bundled default config text, written when the user opens the config for the first time.
pub fn default_config_text() -> String {
    r##"# initialxy-text configuration — hand-edit, then save the file to apply.
# The editor follows the system GTK theme; only editor settings live here.

[editor]
ruler = 120
completion_min_length = 3
wrap = true
"##
    .to_string()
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
    fn default_config_text_is_valid_toml() {
        let val: toml::Value =
            toml::from_str(&default_config_text()).expect("bundled config must parse");
        assert!(val.get("editor").is_some());
        assert!(
            val.get("theme").is_none(),
            "no theme keys in the bundled config"
        );
    }
    #[test]
    fn load_never_panics() {
        // Reads the real config path if present, else defaults. Either way: sane Config.
        let cfg = load();
        let _ = (
            cfg.editor.ruler,
            cfg.editor.completion_min_length,
            cfg.editor.wrap,
        );
    }
}

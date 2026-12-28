use std::path::PathBuf;

/// Editor settings. The app follows the system GTK theme (see
/// docs/REQUIREMENTS.md §3): no app-level themes, no generated style
/// schemes. An optional `theme` name selects drop-in GtkSourceView
/// style-scheme files in `themes_dir()`; see `appearance::scheme_for`.
#[derive(Debug, Clone, PartialEq)]
pub struct EditorSettings {
    pub ruler: u32,
    pub completion_min_length: usize,
    pub wrap: bool,
    /// Base font size in points (pt). `None` follows GTK's monospace font,
    /// then `gtk-font-name`.
    pub font_size: Option<f64>,
    /// Drop-in editor scheme name (`[editor] theme = "my_theme"`
    /// selects `themes/my_theme-light.xml` /
    /// `themes/my_theme-dark.xml`). `None` uses the built-in
    /// Adwaita/Adwaita-dark schemes.
    pub theme: Option<String>,
}
impl Default for EditorSettings {
    fn default() -> Self {
        Self {
            ruler: 120,
            completion_min_length: 3,
            wrap: true,
            font_size: None,
            theme: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Config {
    pub editor: EditorSettings,
}

/// A theme name is used verbatim in a file name, so it must be a
/// single safe path component: non-empty, `[A-Za-z0-9_-]` only.
/// Anything else (including `../` traversal) is rejected.
pub fn is_valid_theme_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn initialxy_dir() -> PathBuf {
    // A literal "~" would never be expanded; fall back to the home
    // directory explicitly, then to a relative .config.
    dirs::config_dir()
        .or_else(|| dirs::home_dir().map(|home| home.join(".config")))
        .unwrap_or_else(|| PathBuf::from(".config"))
        .join("initialxy-text")
}

pub fn config_path() -> PathBuf {
    initialxy_dir().join("initialxy-text.toml")
}

/// Directory holding drop-in editor style-scheme files:
/// `<theme>-light.xml` / `<theme>-dark.xml`.
pub fn themes_dir() -> PathBuf {
    initialxy_dir().join("themes")
}

/// Parse config TOML. Pure (no file I/O) so it is unit-testable.
/// Unknown keys are ignored; missing keys fall back to defaults;
/// negative integers clamp to 0. Large positive ruler values saturate
/// before the editor applies GtkSourceView's upper bound.
pub fn parse_config(text: &str) -> Result<Config, toml::de::Error> {
    let val: toml::Value = toml::from_str(text)?;
    let mut cfg = Config::default();
    if let Some(ed) = val.get("editor") {
        if let Some(r) = ed.get("ruler").and_then(|x| x.as_integer()) {
            // Saturate rather than truncate large TOML integers; the editor
            // applies GtkSourceView's smaller upper bound when rendering.
            cfg.editor.ruler = u32::try_from(r.max(0)).unwrap_or(u32::MAX);
        }
        if let Some(m) = ed.get("completion_min_length").and_then(|x| x.as_integer()) {
            cfg.editor.completion_min_length = m.max(0) as usize;
        }
        if let Some(w) = ed.get("wrap").and_then(|x| x.as_bool()) {
            cfg.editor.wrap = w;
        }
        if let Some(size) = ed
            .get("font_size")
            .and_then(|x| x.as_float().or_else(|| x.as_integer().map(|v| v as f64)))
            .filter(|size| size.is_finite() && *size > 0.0)
        {
            cfg.editor.font_size = Some(size);
        }
        if let Some(theme) = ed
            .get("theme")
            .and_then(|x| x.as_str())
            .filter(|name| is_valid_theme_name(name))
        {
            cfg.editor.theme = Some(theme.to_string());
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
         # The editor follows the system GTK theme; only editor settings live here.\n\
         [editor]\n\
         # Optional base font size in points (pt); omit to follow GTK's\n\
         # monospace font.\n\
         # font_size = 10\n\
         # Optional editor syntax-highlighting theme: drop-in GtkSourceView\n\
         # style-scheme files in ~/.config/initialxy-text/themes/, named\n\
         # <theme>-light.xml and/or <theme>-dark.xml. Use\n\
         # parent-scheme=\"Adwaita\" / \"Adwaita-dark\" for partial overrides;\n\
         # a missing file falls back to the built-in scheme.\n\
         # theme = \"my_theme\"\n\
         ruler = {}\ncompletion_min_length = {}\nwrap = {}\n",
        cfg.editor.ruler, cfg.editor.completion_min_length, cfg.editor.wrap
    )
}

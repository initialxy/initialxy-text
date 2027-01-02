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
    /// Enable en_US spell checking for Markdown source editors.
    pub use_spell_check: bool,
    /// Default indentation unit: `false` means tabs, `true` means spaces.
    pub default_indent_with_space: bool,
    /// Default rendered tab width / Spaces-mode indentation width.
    pub default_tab_size: u32,
    /// Optional proportional font description used by Markdown Preview
    /// prose, for example `"Noto Sans 10"`. Any size is in points (pt).
    /// `None` follows GNOME's `font-name`, then the system fallback stack.
    pub font: Option<String>,
    /// Optional monospace font description used by the editor and preview
    /// code, for example `"JetBrains Mono 10"`. Any size is in points (pt).
    /// `None` follows GNOME's `monospace-font-name`, then the system
    /// fallback stack.
    pub monospace_font: Option<String>,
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
            use_spell_check: true,
            default_indent_with_space: false,
            default_tab_size: 2,
            font: None,
            monospace_font: None,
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
        if let Some(enabled) = ed.get("use_spell_check").and_then(|x| x.as_bool()) {
            cfg.editor.use_spell_check = enabled;
        }
        if let Some(spaces) = ed
            .get("default_indent_with_space")
            .and_then(|x| x.as_bool())
        {
            cfg.editor.default_indent_with_space = spaces;
        }
        if let Some(size) = ed.get("default_tab_size").and_then(|x| x.as_integer()) {
            cfg.editor.default_tab_size = size.clamp(1, crate::indent::MAX_TAB_SIZE as i64) as u32;
        }
        if let Some(font) = ed
            .get("font")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|font| !font.is_empty())
        {
            cfg.editor.font = Some(font.to_string());
        }
        if let Some(font) = ed
            .get("monospace_font")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|font| !font.is_empty())
        {
            cfg.editor.monospace_font = Some(font.to_string());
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
         # Optional proportional font for Markdown Preview, including its\n\
         # size in points (pt); omit to follow GNOME's font-name.\n\
         # font = \"Noto Sans 10\"\n\
         # Optional monospace font for the editor and preview code, including\n\
         # its size in points (pt); omit to follow GNOME's monospace-font-name.\n\
         # monospace_font = \"JetBrains Mono 10\"\n\
         # Optional editor syntax-highlighting theme: drop-in GtkSourceView\n\
         # style-scheme files in ~/.config/initialxy-text/themes/, named\n\
         # <theme>-light.xml and/or <theme>-dark.xml. Use\n\
         # parent-scheme=\"Adwaita\" / \"Adwaita-dark\" for partial overrides;\n\
         # a missing file falls back to the built-in scheme.\n\
         # theme = \"my_theme\"\n\
         # Enable en_US spell checking in Markdown source editors.\n\
         use_spell_check = {}\n\
         # Default indentation: tabs, with a rendered width of two columns.\n\
         default_indent_with_space = {}\n\
         default_tab_size = {}\n\
         ruler = {}\ncompletion_min_length = {}\nwrap = {}\n",
        cfg.editor.use_spell_check,
        cfg.editor.default_indent_with_space,
        cfg.editor.default_tab_size,
        cfg.editor.ruler,
        cfg.editor.completion_min_length,
        cfg.editor.wrap
    )
}

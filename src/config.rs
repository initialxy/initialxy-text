use serde::Deserialize;
use std::path::PathBuf;

#[derive(Debug, Clone, Deserialize)]
pub struct Theme {
    #[serde(default = "def_light_bg")] pub background: String,
    #[serde(default = "def_light_fg")] pub foreground: String,
    #[serde(default = "def_caret")] pub caret: String,
    #[serde(default = "def_selection")] pub selection: String,
    #[serde(default = "def_current_line")] pub current_line: String,
    #[serde(default = "def_gutter_bg")] pub gutter_background: String,
    #[serde(default = "def_gutter_fg")] pub gutter_foreground: String,
    #[serde(default = "def_muted")] pub muted: String,
    #[serde(default = "def_tab_bar")] pub tab_bar: String,
    #[serde(default = "def_keyword")] pub keyword: String,
    #[serde(default = "def_string")] pub string: String,
    #[serde(default = "def_comment")] pub comment: String,
    #[serde(default = "def_number")] pub number: String,
    #[serde(default = "def_type")] pub type_: String,
    #[serde(default = "def_function")] pub function: String,
    #[serde(default = "def_operator")] pub operator: String,
    #[serde(default = "def_preprocessor")] pub preprocessor: String,
    #[serde(default = "def_error")] pub error: String,
    #[serde(default = "def_tag")] pub tag: String,
    #[serde(default = "def_attribute")] pub attribute: String,
    #[serde(default = "def_markup_heading")] pub markup_heading: String,
    #[serde(default = "def_markup_bold")] pub markup_bold: String,
    #[serde(default = "def_markup_italic")] pub markup_italic: String,
}
// serde renames below: fields above use `type_` -> "type" via alias handling in load()
// We handle via custom deserialize? Simpler: use #[serde(rename)] on each field below.
// (This struct is rebuilt in load() from a raw map to avoid rename noise.)

fn def_light_bg() -> String { "#ffffff".into() }
fn def_light_fg() -> String { "#1f2328".into() }
fn def_caret() -> String { "#1f2328".into() }
fn def_selection() -> String { "rgba(47,129,247,0.25)".into() }
fn def_current_line() -> String { "rgba(31,35,40,0.05)".into() }
fn def_gutter_bg() -> String { "#ffffff".into() }
fn def_gutter_fg() -> String { "#9aa4b2".into() }
fn def_muted() -> String { "#656d76".into() }
fn def_tab_bar() -> String { "#f6f8fa".into() }
fn def_keyword() -> String { "#d73a49".into() }
fn def_string() -> String { "#032f62".into() }
fn def_comment() -> String { "#6a737d".into() }
fn def_number() -> String { "#005cc5".into() }
fn def_type() -> String { "#6f42c1".into() }
fn def_function() -> String { "#8250df".into() }
fn def_operator() -> String { "#d73a49".into() }
fn def_preprocessor() -> String { "#d73a49".into() }
fn def_error() -> String { "#d73a49".into() }
fn def_tag() -> String { "#22863a".into() }
fn def_attribute() -> String { "#005cc5".into() }
fn def_markup_heading() -> String { "#6f42c1".into() }
fn def_markup_bold() -> String { "#1f2328".into() }
fn def_markup_italic() -> String { "#1f2328".into() }

impl Theme {
    pub fn light() -> Self {
        Self {
            background: "#ffffff".into(), foreground: "#1f2328".into(),
            caret: "#1f2328".into(), selection: "rgba(47,129,247,0.25)".into(),
            current_line: "rgba(31,35,40,0.05)".into(),
            gutter_background: "#ffffff".into(), gutter_foreground: "#9aa4b2".into(),
            muted: "#656d76".into(), tab_bar: "#f6f8fa".into(),
            keyword: "#d73a49".into(), string: "#032f62".into(), comment: "#6a737d".into(),
            number: "#005cc5".into(), type_: "#6f42c1".into(), function: "#8250df".into(),
            operator: "#d73a49".into(), preprocessor: "#d73a49".into(), error: "#d73a49".into(),
            tag: "#22863a".into(), attribute: "#005cc5".into(),
            markup_heading: "#6f42c1".into(), markup_bold: "#1f2328".into(), markup_italic: "#1f2328".into(),
        }
    }
    pub fn dark() -> Self {
        Self {
            background: "#0d1117".into(), foreground: "#e6edf3".into(),
            caret: "#e6edf3".into(), selection: "rgba(56,139,253,0.35)".into(),
            current_line: "rgba(110,118,129,0.12)".into(),
            gutter_background: "#0d1117".into(), gutter_foreground: "#6e7681".into(),
            muted: "#8b949e".into(), tab_bar: "#010409".into(),
            keyword: "#ff7b72".into(), string: "#a5d6ff".into(), comment: "#8b949e".into(),
            number: "#79c0ff".into(), type_: "#ffa657".into(), function: "#d2a8ff".into(),
            operator: "#79c0ff".into(), preprocessor: "#ff7b72".into(), error: "#ff7b72".into(),
            tag: "#7ee787".into(), attribute: "#79c0ff".into(),
            markup_heading: "#ffa657".into(), markup_bold: "#e6edf3".into(), markup_italic: "#e6edf3".into(),
        }
    }
    /// Parse a TOML table (as `toml::Value`) into a theme, falling back per-key to `base`.
    pub fn from_table(v: &toml::Value, base: Theme) -> Theme {
        let mut t = base;
        let Some(map) = v.as_table() else { return t };
        let get = |k: &str| map.get(k).and_then(|x| x.as_str()).map(|s| s.to_string());
        if let Some(x) = get("background") { t.background = x; }
        if let Some(x) = get("foreground") { t.foreground = x; }
        if let Some(x) = get("caret") { t.caret = x; }
        if let Some(x) = get("selection") { t.selection = x; }
        if let Some(x) = get("current_line") { t.current_line = x; }
        if let Some(x) = get("gutter_background") { t.gutter_background = x; }
        if let Some(x) = get("gutter_foreground") { t.gutter_foreground = x; }
        if let Some(x) = get("muted") { t.muted = x; }
        if let Some(x) = get("tab_bar") { t.tab_bar = x; }
        if let Some(x) = get("keyword") { t.keyword = x; }
        if let Some(x) = get("string") { t.string = x; }
        if let Some(x) = get("comment") { t.comment = x; }
        if let Some(x) = get("number") { t.number = x; }
        if let Some(x) = get("type") { t.type_ = x; }
        if let Some(x) = get("function") { t.function = x; }
        if let Some(x) = get("operator") { t.operator = x; }
        if let Some(x) = get("preprocessor") { t.preprocessor = x; }
        if let Some(x) = get("error") { t.error = x; }
        if let Some(x) = get("tag") { t.tag = x; }
        if let Some(x) = get("attribute") { t.attribute = x; }
        if let Some(x) = get("markup_heading") { t.markup_heading = x; }
        if let Some(x) = get("markup_bold") { t.markup_bold = x; }
        if let Some(x) = get("markup_italic") { t.markup_italic = x; }
        t
    }
}

#[derive(Debug, Clone)]
pub struct EditorSettings {
    pub ruler: u32,
    pub completion_min_length: usize,
}
impl Default for EditorSettings {
    fn default() -> Self { Self { ruler: 120, completion_min_length: 3 } }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub light: Theme,
    pub dark: Theme,
    pub editor: EditorSettings,
}
impl Default for Config {
    fn default() -> Self { Self { light: Theme::light(), dark: Theme::dark(), editor: EditorSettings::default() } }
}

pub fn config_path() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from("~/.config"))
        .join("initialxy-text").join("initialxy-text.toml")
}

pub fn load() -> Config {
    let path = config_path();
    let Ok(text) = std::fs::read_to_string(&path) else { return Config::default() };
    let Ok(val) = toml::from_str::<toml::Value>(&text) else {
        eprintln!("initialxy-text: invalid config {}, using defaults", path.display());
        return Config::default();
    };
    let mut cfg = Config::default();
    if let Some(theme) = val.get("theme") {
        if let Some(l) = theme.get("light") { cfg.light = Theme::from_table(l, Theme::light()); }
        if let Some(d) = theme.get("dark") { cfg.dark = Theme::from_table(d, Theme::dark()); }
    }
    if let Some(ed) = val.get("editor") {
        if let Some(r) = ed.get("ruler").and_then(|x| x.as_integer()) { cfg.editor.ruler = r.max(0) as u32; }
        if let Some(m) = ed.get("completion_min_length").and_then(|x| x.as_integer()) {
            cfg.editor.completion_min_length = m.max(0) as usize;
        }
    }
    cfg
}

/// Bundled default config text, written when the user opens the config for the first time.
pub fn default_config_text() -> String {
    r##"# initialxy-text configuration — hand-edit, then save the file to apply.
# [theme.light] / [theme.dark] colors; [editor] settings.
# Ctrl+K Ctrl+T toggles light/dark at runtime.

[theme.light]
background = "#ffffff"
foreground = "#1f2328"
caret = "#1f2328"
selection = "rgba(47,129,247,0.25)"
current_line = "rgba(31,35,40,0.05)"
gutter_background = "#ffffff"
gutter_foreground = "#9aa4b2"
muted = "#656d76"
tab_bar = "#f6f8fa"
keyword = "#d73a49"
string = "#032f62"
comment = "#6a737d"
number = "#005cc5"
type = "#6f42c1"
function = "#8250df"
operator = "#d73a49"
preprocessor = "#d73a49"
error = "#d73a49"
tag = "#22863a"
attribute = "#005cc5"
markup_heading = "#6f42c1"
markup_bold = "#1f2328"
markup_italic = "#1f2328"

[theme.dark]
background = "#0d1117"
foreground = "#e6edf3"
caret = "#e6edf3"
selection = "rgba(56,139,253,0.35)"
current_line = "rgba(110,118,129,0.12)"
gutter_background = "#0d1117"
gutter_foreground = "#6e7681"
muted = "#8b949e"
tab_bar = "#010409"
keyword = "#ff7b72"
string = "#a5d6ff"
comment = "#8b949e"
number = "#79c0ff"
type = "#ffa657"
function = "#d2a8ff"
operator = "#79c0ff"
preprocessor = "#ff7b72"
error = "#ff7b72"
tag = "#7ee787"
attribute = "#79c0ff"
markup_heading = "#ffa657"
markup_bold = "#e6edf3"
markup_italic = "#e6edf3"

[editor]
ruler = 120
completion_min_length = 3
"##.to_string()
}

/// GtkSourceView style-scheme XML for a theme. Colors must be plain hex for
/// scheme attributes (rgba() values are stripped to hex where possible).
fn hex_or_fallback(v: &str, fallback: &str) -> String {
    if v.starts_with('#') && v.len() >= 7 { v[..7].to_string() } else { fallback.to_string() }
}
fn rgba_to_hex(v: &str, fallback: &str) -> String {
    // rgba(r,g,b,a) -> #rrggbb (alpha ignored; GtkSourceView handles bg separately)
    if let Some(inner) = v.strip_prefix("rgba(").and_then(|s| s.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split(',').collect();
        if parts.len() >= 3 {
            if let (Ok(r), Ok(g), Ok(b)) = (parts[0].trim().parse::<u32>(), parts[1].trim().parse::<u32>(), parts[2].trim().parse::<u32>()) {
                return format!("#{:02x}{:02x}{:02x}", r & 0xff, g & 0xff, b & 0xff);
            }
        }
    }
    hex_or_fallback(v, fallback)
}

pub fn scheme_xml(id: &str, name: &str, t: &Theme) -> String {
    let s = |id: &str, fg: &str, extra: &str| format!(r#"    <style name="{id}" foreground="{fg}"{extra}/>"#, fg = hex_or_fallback(fg, "#000000"));
    format!(r#"<?xml version="1.0" encoding="UTF-8"?>
<style-scheme id="{id}" _name="{name}" version="1.0">
  <author>initialxy-text</author>
  <description>Generated from initialxy-text.toml</description>
{s}
    <style name="text" background="{bg}" line-background="{bg}" foreground="{fg}"/>
    <style name="selection" background="{sel}"/>
    <style name="current-line" background="{cl}"/>
    <style name="cursor" foreground="{caret}"/>
    <style name="line-number" background="{gutter_bg}" foreground="{gutter_fg}"/>
    <style name="right-margin" foreground="{muted}"/>
    <style name="def" foreground="{fg}"/>
    <style name="comment" foreground="{comment}" italic="true"/>
    <style name="keyword" foreground="{keyword}" bold="true"/>
    <style name="string" foreground="{string}"/>
    <style name="character" foreground="{string}"/>
    <style name="number" foreground="{number}"/>
    <style name="type" foreground="{type_}"/>
    <style name="function" foreground="{function}"/>
    <style name="operator" foreground="{operator}"/>
    <style name="preprocessor" foreground="{preprocessor}"/>
    <style name="error" foreground="{error}" underline="error"/>
    <style name="tag" foreground="{tag}"/>
    <style name="attribute" foreground="{attribute}"/>
    <style name="identifier" foreground="{fg}"/>
    <style name="base" foreground="{fg}"/>
    <style name="preproc" foreground="{preprocessor}"/>
    <style name="symbol" foreground="{number}"/>
    <style name="annotation" foreground="{muted}" italic="true"/>
    <style name="escape" foreground="{number}"/>
    <style name="header" foreground="{markup_heading}" bold="true"/>
    <style name="markup-heading" foreground="{markup_heading}" bold="true"/>
    <style name="markup-bold" foreground="{markup_bold}" bold="true"/>
    <style name="markup-italic" foreground="{markup_italic}" italic="true"/>
    <style name="markup-list" foreground="{fg}"/>
    <style name="markup-link" foreground="{tag}" underline="single"/>
    <style name="bracket-match" background="{sel}"/>
    <style name="search-match" background="{sel}"/>
    <style name="spellcheck-error" underline="error"/>
    <style name="diff-line" foreground="{muted}"/>
</style-scheme>
"#,
        id = id, name = name, s = "",
        bg = hex_or_fallback(&t.background, "#ffffff"), fg = hex_or_fallback(&t.foreground, "#000000"),
        sel = rgba_to_hex(&t.selection, "#cce5ff"), cl = rgba_to_hex(&t.current_line, "#f0f0f0"),
        caret = hex_or_fallback(&t.caret, "#000000"),
        gutter_bg = hex_or_fallback(&t.gutter_background, "#ffffff"),
        gutter_fg = hex_or_fallback(&t.gutter_foreground, "#888888"),
        muted = hex_or_fallback(&t.muted, "#888888"),
        comment = hex_or_fallback(&t.comment, "#888888"), keyword = hex_or_fallback(&t.keyword, "#0000ff"),
        string = hex_or_fallback(&t.string, "#008000"), number = hex_or_fallback(&t.number, "#0000ff"),
        type_ = hex_or_fallback(&t.type_, "#800080"), function = hex_or_fallback(&t.function, "#000080"),
        operator = hex_or_fallback(&t.operator, "#000000"), preprocessor = hex_or_fallback(&t.preprocessor, "#000000"),
        error = hex_or_fallback(&t.error, "#ff0000"), tag = hex_or_fallback(&t.tag, "#008000"),
        attribute = hex_or_fallback(&t.attribute, "#0000ff"),
        markup_heading = hex_or_fallback(&t.markup_heading, "#800080"),
        markup_bold = hex_or_fallback(&t.markup_bold, "#000000"),
        markup_italic = hex_or_fallback(&t.markup_italic, "#000000"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn builtin_theme_defaults() {
        assert_eq!(Theme::light().background, "#ffffff");
        assert_eq!(Theme::dark().background, "#0d1117");
        assert_eq!(Theme::dark().foreground, "#e6edf3");
        assert_eq!(Theme::light().markup_heading, "#6f42c1");
        let cfg = Config::default();
        assert_eq!(cfg.editor.ruler, 120);
        assert_eq!(cfg.editor.completion_min_length, 3);
    }
    #[test]
    fn from_table_partial_override() {
        let v: toml::Value = toml::from_str("background = \"#123456\"").unwrap();
        let t = Theme::from_table(&v, Theme::dark());
        assert_eq!(t.background, "#123456", "override applied");
        assert_eq!(t.foreground, Theme::dark().foreground, "other fields keep base");
        // Unknown keys and non-string values are ignored, not fatal.
        let v: toml::Value = toml::from_str("nope = \"x\"\nbackground = 42").unwrap();
        let t = Theme::from_table(&v, Theme::light());
        assert_eq!(t.background, Theme::light().background);
        // Non-table input returns the base unchanged.
        let v = toml::Value::String("not a table".into());
        assert_eq!(Theme::from_table(&v, Theme::dark()).background, "#0d1117");
    }
    #[test]
    fn default_config_text_is_valid_toml() {
        let val: toml::Value = toml::from_str(&default_config_text()).expect("bundled config must parse");
        assert!(val.get("theme").and_then(|t| t.get("light")).is_some());
        assert!(val.get("theme").and_then(|t| t.get("dark")).is_some());
        assert!(val.get("editor").is_some());
    }
    #[test]
    fn load_never_panics() {
        // Reads the real config path if present, else defaults. Either way: sane Config.
        let cfg = load();
        assert!(!cfg.dark.background.is_empty());
        assert!(!cfg.light.foreground.is_empty());
    }
}

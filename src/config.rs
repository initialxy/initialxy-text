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
    #[serde(default = "def_border")] pub border: String,
    #[serde(default = "def_accent")] pub accent: String,
    #[serde(default = "def_dirty")] pub dirty: String,
    #[serde(default = "def_card")] pub card: String,
    #[serde(default = "def_input")] pub input: String,
    #[serde(default = "def_hover")] pub hover: String,
    #[serde(default = "def_link")] pub link: String,
    #[serde(default = "def_tab_bar")] pub tab_bar: String,
    #[serde(default = "def_tab_active")] pub tab_active: String,
    #[serde(default = "def_tab_inactive")] pub tab_inactive: String,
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
fn def_border() -> String { "#d1d9e0".into() }
fn def_accent() -> String { "#0969da".into() }
fn def_dirty() -> String { "#9a6700".into() }
fn def_card() -> String { "#ffffff".into() }
fn def_input() -> String { "#ffffff".into() }
fn def_hover() -> String { "rgba(31,35,40,0.06)".into() }
fn def_link() -> String { "#0969da".into() }
fn def_tab_bar() -> String { "#f6f8fa".into() }
fn def_tab_active() -> String { "#ffffff".into() }
fn def_tab_inactive() -> String { "#f6f8fa".into() }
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
            muted: "#656d76".into(), border: "#d1d9e0".into(), accent: "#0969da".into(),
            dirty: "#9a6700".into(), card: "#ffffff".into(), input: "#ffffff".into(),
            hover: "rgba(31,35,40,0.06)".into(), link: "#0969da".into(),
            tab_bar: "#f6f8fa".into(), tab_active: "#ffffff".into(), tab_inactive: "#f6f8fa".into(),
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
            muted: "#8b949e".into(), border: "#30363d".into(), accent: "#1f6feb".into(),
            dirty: "#d29922".into(), card: "#161b22".into(), input: "#0d1117".into(),
            hover: "rgba(110,118,129,0.15)".into(), link: "#58a6ff".into(),
            tab_bar: "#010409".into(), tab_active: "#0d1117".into(), tab_inactive: "#010409".into(),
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
        if let Some(x) = get("border") { t.border = x; }
        if let Some(x) = get("accent") { t.accent = x; }
        if let Some(x) = get("dirty") { t.dirty = x; }
        if let Some(x) = get("card") { t.card = x; }
        if let Some(x) = get("input") { t.input = x; }
        if let Some(x) = get("hover") { t.hover = x; }
        if let Some(x) = get("link") { t.link = x; }
        if let Some(x) = get("tab_bar") { t.tab_bar = x; }
        if let Some(x) = get("tab_active") { t.tab_active = x; }
        if let Some(x) = get("tab_inactive") { t.tab_inactive = x; }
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
    pub wrap: bool,
}
impl Default for EditorSettings {
    fn default() -> Self { Self { ruler: 120, completion_min_length: 3, wrap: true } }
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
        if let Some(w) = ed.get("wrap").and_then(|x| x.as_bool()) { cfg.editor.wrap = w; }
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
border = "#d1d9e0"
accent = "#0969da"
dirty = "#9a6700"
card = "#ffffff"
input = "#ffffff"
hover = "rgba(31,35,40,0.06)"
link = "#0969da"
tab_bar = "#f6f8fa"
tab_active = "#ffffff"
tab_inactive = "#f6f8fa"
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
border = "#30363d"
accent = "#1f6feb"
dirty = "#d29922"
card = "#161b22"
input = "#0d1117"
hover = "rgba(110,118,129,0.15)"
link = "#58a6ff"
tab_bar = "#010409"
tab_active = "#0d1117"
tab_inactive = "#010409"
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
wrap = true
"##.to_string()
}

/// GtkSourceView style-scheme XML for a theme. Style ids must use the
/// hierarchical `def:*` form — bare names never match a language
/// definition. Colors pass through as hex or rgba() (GtkSourceView
/// parses both via GdkRGBA), so selection/current-line keep alpha.
/// Scheme colors accept hex only (GtkSourceView rejects rgba()); convert
/// rgba(r,g,b,a) to 8-digit #rrggbbaa so alpha survives.
fn color(v: &str, fallback: &str) -> String {
    if let Some(inner) = v.strip_prefix("rgba(").and_then(|s| s.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split(',').collect();
        if parts.len() == 4 {
            if let (Ok(r), Ok(g), Ok(b), Ok(a)) = (
                parts[0].trim().parse::<u32>(), parts[1].trim().parse::<u32>(),
                parts[2].trim().parse::<u32>(), parts[3].trim().parse::<f64>()) {
                return format!("#{:02x}{:02x}{:02x}{:02x}", r & 0xff, g & 0xff, b & 0xff, (a.clamp(0.0, 1.0) * 255.0).round() as u32);
            }
        }
    }
    hex(v, fallback)
}
fn hex(v: &str, fallback: &str) -> String {
    if v.starts_with('#') && v.len() >= 7 { v[..7].to_string() } else { fallback.to_string() }
}

pub fn scheme_xml(id: &str, name: &str, t: &Theme) -> String {
    format!(r#"<?xml version="1.0" encoding="UTF-8"?>
<style-scheme id="{id}" _name="{name}" version="1.0">
  <author>initialxy-text</author>
  <description>Generated from initialxy-text.toml</description>
    <style name="text" background="{bg}" line-background="{bg}" foreground="{fg}"/>
    <style name="selection" background="{sel}"/>
    <style name="current-line" background="{cl}"/>
    <style name="cursor" foreground="{caret}"/>
    <style name="line-number" background="{gutter_bg}" foreground="{gutter_fg}"/>
    <style name="right-margin" foreground="{muted}"/>
    <style name="def" foreground="{fg}"/>
    <style name="def:comment" foreground="{comment}" italic="true"/>
    <style name="def:keyword" foreground="{keyword}" bold="true"/>
    <style name="def:statement" foreground="{keyword}" bold="true"/>
    <style name="def:string" foreground="{string}"/>
    <style name="def:character" foreground="{string}"/>
    <style name="def:number" foreground="{number}"/>
    <style name="def:constant" foreground="{number}"/>
    <style name="def:type" foreground="{type_}"/>
    <style name="def:function" foreground="{function}"/>
    <style name="def:operator" foreground="{operator}"/>
    <style name="def:preprocessor" foreground="{preprocessor}"/>
    <style name="def:preproc" foreground="{preprocessor}"/>
    <style name="def:error" foreground="{error}" underline="error"/>
    <style name="def:tag" foreground="{tag}"/>
    <style name="def:attribute" foreground="{attribute}"/>
    <style name="def:identifier" foreground="{fg}"/>
    <style name="def:base" foreground="{fg}"/>
    <style name="def:symbol" foreground="{number}"/>
    <style name="def:annotation" foreground="{muted}" italic="true"/>
    <style name="def:escape" foreground="{number}"/>
    <style name="def:header" foreground="{markup_heading}" bold="true"/>
    <style name="def:markup-heading" foreground="{markup_heading}" bold="true"/>
    <style name="def:markup-bold" foreground="{markup_bold}" bold="true"/>
    <style name="def:markup-italic" foreground="{markup_italic}" italic="true"/>
    <style name="def:markup-list" foreground="{fg}"/>
    <style name="def:markup-link" foreground="{link}" underline="single"/>
    <style name="def:heading" foreground="{markup_heading}" bold="true"/>
    <style name="def:strong-emphasis" foreground="{markup_bold}" bold="true"/>
    <style name="def:emphasis" foreground="{markup_italic}" italic="true"/>
    <style name="def:inline-code" foreground="{string}"/>
    <style name="def:preformatted-section" foreground="{string}"/>
    <style name="def:list-marker" foreground="{muted}"/>
    <style name="def:thematic-break" foreground="{muted}"/>
    <style name="def:shebang" foreground="{muted}"/>
    <style name="def:link-destination" foreground="{link}"/>
    <style name="def:link-text" foreground="{link}" underline="single"/>
    <style name="def:link-symbol" foreground="{tag}"/>
    <style name="def:special-char" foreground="{number}"/>
    <style name="def:note" foreground="{muted}"/>
    <style name="def:bracket-match" background="{sel}"/>
    <style name="def:search-match" background="{sel}"/>
    <style name="def:spellcheck-error" underline="error"/>
    <style name="def:diff-line" foreground="{muted}"/>
</style-scheme>
"#,
        id = id, name = name,
        bg = hex(&t.background, "#ffffff"), fg = hex(&t.foreground, "#000000"),
        sel = color(&t.selection, "rgba(47,129,247,0.25)"), cl = color(&t.current_line, "rgba(31,35,40,0.05)"),
        caret = hex(&t.caret, "#000000"),
        gutter_bg = hex(&t.gutter_background, "#ffffff"),
        gutter_fg = hex(&t.gutter_foreground, "#888888"),
        muted = hex(&t.muted, "#888888"),
        link = hex(&t.link, "#0969da"),
        comment = hex(&t.comment, "#888888"), keyword = hex(&t.keyword, "#0000ff"),
        string = hex(&t.string, "#008000"), number = hex(&t.number, "#0000ff"),
        type_ = hex(&t.type_, "#800080"), function = hex(&t.function, "#000080"),
        operator = hex(&t.operator, "#000000"), preprocessor = hex(&t.preprocessor, "#000000"),
        error = hex(&t.error, "#ff0000"), tag = hex(&t.tag, "#008000"),
        attribute = hex(&t.attribute, "#0000ff"),
        markup_heading = hex(&t.markup_heading, "#800080"),
        markup_bold = hex(&t.markup_bold, "#000000"),
        markup_italic = hex(&t.markup_italic, "#000000"),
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
        assert!(cfg.editor.wrap, "line wrap defaults on");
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

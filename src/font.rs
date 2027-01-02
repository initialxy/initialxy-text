//! Central font resolution, typography policy, and GTK/Pango application.
//!
//! This is the only module that reads live font settings. `FontProvider`
//! owns the settings handles and produces immutable `FontModel` snapshots;
//! editor and preview code consume those snapshots instead of resolving
//! fonts independently.

use crate::config::Config;
use gtk4 as gtk;
use gtk4::gio::prelude::SettingsExt;
use gtk4::prelude::*;
use std::rc::Rc;

const PX_PER_PT: f64 = 96.0 / 72.0;
const DEFAULT_FONT_SIZE_PX: f64 = 13.0;
const MIN_FONT_SIZE_PX: f64 = 8.0;
const MAX_FONT_SIZE_PX: f64 = 32.0;
const ZOOM_STEP_PX: f64 = 1.0;
const GNOME_INTERFACE_SCHEMA: &str = "org.gnome.desktop.interface";
const FONT_NAME_KEY: &str = "font-name";
const MONOSPACE_FONT_KEY: &str = "monospace-font-name";
const EDITOR_FALLBACKS: &[&str] = &["ui-monospace", "Menlo", "Consolas", "monospace"];
const PREVIEW_FALLBACKS: &[&str] = &["sans-serif"];

/// Editor line padding as a fraction of the base font size, split evenly
/// above and below each line.
pub const EDITOR_LINE_PADDING_FACTOR: f64 = 0.275;
/// Preview body and code line-height ratio.
pub const PREVIEW_LINE_HEIGHT: f64 = 1.65;
const RULE_SPACING_RATIO: f64 = 0.60;
const TABLE_VERTICAL_PADDING_RATIO: f64 = 0.45;
const TABLE_HORIZONTAL_PADDING_RATIO: f64 = 0.60;
const QUOTE_INDENT_RATIO: f64 = 1.25;
const QUOTE_BAR_WIDTH_RATIO: f64 = 0.22;

/// Size-bearing preview tags, their font role, and scale relative to that
/// role's base size.
pub const PREVIEW_SIZED_TAGS: &[(&str, FontRole, f64)] = &[
    ("body", FontRole::Preview, 1.0),
    ("rule", FontRole::Preview, 1.0),
    ("h1", FontRole::Preview, 1.9),
    ("h2", FontRole::Preview, 1.5),
    ("h3", FontRole::Preview, 1.3),
    ("h4", FontRole::Preview, 1.1),
    ("code", FontRole::Code, 1.0),
    ("codeblock", FontRole::Code, 1.0),
];

/// Font roles understood by the shared model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontRole {
    Editor,
    Preview,
    Code,
}

/// A canonical family and its CSS fallback fragments.
///
/// Pango tags use the primary family. CSS uses the same primary family plus
/// the fallback fragments, so the two representations cannot drift apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontFamily {
    primary: String,
    fallbacks: Vec<String>,
}

impl FontFamily {
    fn new(primary: String, fallbacks: &[&str]) -> Self {
        Self {
            primary,
            fallbacks: fallbacks
                .iter()
                .map(|fallback| (*fallback).to_string())
                .collect(),
        }
    }

    pub fn pango_family(&self) -> &str {
        &self.primary
    }

    pub fn css_stack(&self) -> String {
        let primary = if is_generic_family(&self.primary) {
            self.primary.clone()
        } else {
            quote_css_family(&self.primary)
        };
        std::iter::once(primary)
            .chain(self.fallbacks.iter().cloned())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn is_generic_family(family: &str) -> bool {
    matches!(
        family,
        "monospace" | "sans-serif" | "serif" | "system-ui" | "ui-monospace"
    )
}

fn quote_css_family(family: &str) -> String {
    let escaped = family
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace(['\n', '\r'], " ");
    format!("\"{escaped}\"")
}

fn font_description(family: &FontFamily, size_px: f64) -> pango::FontDescription {
    let mut description = pango::FontDescription::new();
    description.set_family(family.pango_family());
    description.set_absolute_size(size_px * pango::SCALE as f64);
    description
}

/// Raw font names read from the system. This is public so resolution can be
/// tested deterministically without changing the host's GNOME settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FontInputs {
    pub font_name: Option<String>,
    pub monospace_font_name: Option<String>,
    pub gtk_font_name: Option<String>,
}

/// An immutable, complete typography snapshot.
#[derive(Clone, Debug, PartialEq)]
pub struct FontModel {
    // Editor and preview code share the monospace role, but its size is
    // completely independent of the preview prose size.
    monospace_default_px: f64,
    prose_default_px: f64,
    zoom_factor: f64,
    editor: FontFamily,
    preview: FontFamily,
    code: FontFamily,
}

impl FontModel {
    /// Resolve a snapshot from raw system font names and configuration.
    /// `zoom_factor` optionally preserves the current proportional zoom;
    /// `None` selects both configured/system defaults.
    pub fn resolve(config: &Config, inputs: &FontInputs, zoom_factor: Option<f64>) -> Self {
        let system_monospace = parse_optional_font(inputs.monospace_font_name.as_deref());
        let system_prose = parse_optional_font(inputs.font_name.as_deref());
        let gtk_font = parse_optional_font(inputs.gtk_font_name.as_deref());
        let configured_monospace = parse_optional_font(config.editor.monospace_font.as_deref());
        let configured_prose = parse_optional_font(config.editor.font.as_deref());

        // Each role has its own family and size fallback chain. In
        // particular, preview prose never participates in editor sizing.
        let monospace_default_px = configured_monospace
            .as_ref()
            .and_then(|font| font.size_px)
            .or_else(|| system_monospace.as_ref().and_then(|font| font.size_px))
            .or_else(|| gtk_font.as_ref().and_then(|font| font.size_px))
            .unwrap_or(DEFAULT_FONT_SIZE_PX);
        let prose_default_px = configured_prose
            .as_ref()
            .and_then(|font| font.size_px)
            .or_else(|| system_prose.as_ref().and_then(|font| font.size_px))
            .or_else(|| gtk_font.as_ref().and_then(|font| font.size_px))
            .unwrap_or(DEFAULT_FONT_SIZE_PX);
        let zoom_factor = zoom_factor
            .filter(|factor| factor.is_finite() && *factor > 0.0)
            .unwrap_or(1.0);

        let monospace_family = configured_monospace
            .as_ref()
            .and_then(|font| font.family.clone())
            .or_else(|| {
                system_monospace
                    .as_ref()
                    .and_then(|font| font.family.clone())
            })
            .unwrap_or_else(|| "JetBrains Mono".to_string());
        let prose_family = configured_prose
            .as_ref()
            .and_then(|font| font.family.clone())
            .or_else(|| system_prose.as_ref().and_then(|font| font.family.clone()))
            .unwrap_or_else(|| "system-ui".to_string());
        let code_family = configured_monospace
            .as_ref()
            .and_then(|font| font.family.clone())
            .or_else(|| {
                system_monospace
                    .as_ref()
                    .and_then(|font| font.family.clone())
            })
            .unwrap_or_else(|| "monospace".to_string());

        Self {
            monospace_default_px: clamp_font_size(monospace_default_px),
            prose_default_px: clamp_font_size(prose_default_px),
            zoom_factor,
            editor: FontFamily::new(monospace_family, EDITOR_FALLBACKS),
            preview: FontFamily::new(prose_family, PREVIEW_FALLBACKS),
            code: FontFamily::new(code_family, &[]),
        }
    }

    pub fn default_base_px(&self, role: FontRole) -> f64 {
        match role {
            FontRole::Editor | FontRole::Code => self.monospace_default_px,
            FontRole::Preview => self.prose_default_px,
        }
    }

    pub fn base_px(&self, role: FontRole) -> f64 {
        clamp_font_size(self.default_base_px(role) * self.zoom_factor)
    }

    /// Set the editor/code size, applying the same proportional zoom to
    /// preview prose without making either configured default depend on the
    /// other role.
    pub fn with_base_px(&self, base_px: f64) -> Self {
        let base_px = clamp_font_size(base_px);
        let mut model = self.clone();
        model.zoom_factor = base_px / model.monospace_default_px;
        model
    }

    pub fn family(&self, role: FontRole) -> &FontFamily {
        match role {
            FontRole::Editor => &self.editor,
            FontRole::Preview => &self.preview,
            FontRole::Code => &self.code,
        }
    }

    /// Create an absolute-pixel Pango description for a role and scale.
    pub fn description(&self, role: FontRole, scale: f64) -> pango::FontDescription {
        let family = match role {
            FontRole::Editor => &self.editor,
            FontRole::Preview => &self.preview,
            FontRole::Code => &self.code,
        };
        font_description(family, self.base_px(role) * scale)
    }

    /// Convert a scaled pixel size to the `size` property used by GtkTextTag.
    /// GTK text tags express this property in Pango points, unlike the
    /// absolute-pixel descriptions used for metrics and table labels.
    pub fn size_units(&self, role: FontRole, scale: f64) -> i32 {
        (pango::SCALE as f64 * self.base_px(role) * scale * 0.75) as i32
    }

    pub fn editor_line_padding(&self) -> (i32, i32) {
        let padding = (self.base_px(FontRole::Editor) * EDITOR_LINE_PADDING_FACTOR).round() as i32;
        (padding, padding)
    }

    /// Calculate preview line padding from the resolved role's actual Pango
    /// metrics, targeting that role's line height.
    pub fn line_padding(&self, context: &pango::Context, role: FontRole, scale: f64) -> (i32, i32) {
        let description = self.description(role, scale);
        let metrics = context.metrics(Some(&description), None);
        let natural = ((metrics.ascent() + metrics.descent()) as f64 / pango::SCALE as f64).round();
        let target = (self.base_px(role) * scale * PREVIEW_LINE_HEIGHT).round();
        let extra = (target - natural).max(0.0) as i32;
        (extra / 2, extra - extra / 2)
    }

    pub fn rule_padding(&self) -> (i32, i32) {
        let spacing = (self.base_px(FontRole::Preview) * RULE_SPACING_RATIO).round() as i32;
        (spacing, spacing)
    }

    /// Horizontal gutter for one blockquote level. Nested quotes use
    /// multiples of this value; the view adds the text view's base margin.
    pub fn quote_indent_unit(&self) -> i32 {
        (self.base_px(FontRole::Preview) * QUOTE_INDENT_RATIO)
            .round()
            .max(1.0) as i32
    }

    /// Width of the painted quote bar, derived from the preview font size.
    pub fn quote_bar_width(&self) -> i32 {
        (self.base_px(FontRole::Preview) * QUOTE_BAR_WIDTH_RATIO)
            .round()
            .max(2.0) as i32
    }

    /// Quote lines use the same resolved prose metrics as body text, but
    /// are applied by the quote-depth tag rather than by a separate font.
    pub fn quote_line_padding(&self, context: &pango::Context) -> (i32, i32) {
        self.line_padding(context, FontRole::Preview, 1.0)
    }

    /// Table cell padding derived from the preview prose size.
    pub fn table_padding(&self) -> (i32, i32) {
        let base_px = self.base_px(FontRole::Preview);
        (
            (base_px * TABLE_VERTICAL_PADDING_RATIO).round() as i32,
            (base_px * TABLE_HORIZONTAL_PADDING_RATIO).round() as i32,
        )
    }

    pub fn table_padding_css(&self) -> String {
        let (vertical, horizontal) = self.table_padding();
        format!(
            ".preview-table-cell, .preview-table-header {{ padding: {vertical}px {horizontal}px; }}"
        )
    }

    /// Apply the resolved editor description, monospace layout behavior, and
    /// font-derived line metrics. The matching CSS declaration is generated by
    /// `css()` for GTK's style context.
    pub fn apply_editor(&self, view: &sourceview5::View) {
        // Retain GTK's monospace layout behavior for fallback systems; the
        // explicit description below supplies the resolved family and size.
        view.set_monospace(true);
        view.pango_context()
            .set_font_description(&self.description(FontRole::Editor, 1.0));
        let (above, below) = self.editor_line_padding();
        view.set_pixels_above_lines(above);
        view.set_pixels_below_lines(below);
    }

    /// Apply resolved preview family/size properties and line metrics.
    pub fn apply_preview(&self, view: &gtk::TextView, table: &gtk::TextTagTable) {
        view.pango_context()
            .set_font_description(&self.description(FontRole::Preview, 1.0));
        for &(name, role, factor) in PREVIEW_SIZED_TAGS {
            if let Some(tag) = table.lookup(name) {
                tag.set_property("size", self.size_units(role, factor));
            }
        }
        if let Some(tag) = table.lookup("body") {
            tag.set_property("family", self.preview.pango_family());
        }
        for name in ["code", "codeblock"] {
            if let Some(tag) = table.lookup(name) {
                tag.set_property("family", self.code.pango_family());
            }
        }

        let context = view.create_pango_context();
        let body_padding = self.line_padding(&context, FontRole::Preview, 1.0);
        let code_padding = self.line_padding(&context, FontRole::Code, 1.0);
        if let Some(tag) = table.lookup("body") {
            set_line_spacing(&tag, body_padding);
        }
        if let Some(tag) = table.lookup("codeblock") {
            set_line_spacing(&tag, code_padding);
        }
        if let Some(tag) = table.lookup("rule") {
            let extra = self.rule_padding();
            set_line_spacing(&tag, (body_padding.0 + extra.0, body_padding.1 + extra.1));
        }
    }

    /// Apply the preview family and absolute size to a native table label.
    pub fn apply_table_label(&self, label: &gtk::Label) {
        let attributes = pango::AttrList::new();
        attributes.insert(pango::AttrFontDesc::new(
            &self.description(FontRole::Preview, 1.0),
        ));
        label.set_attributes(Some(&attributes));
    }

    /// Generate all application font-family/font-size declarations. App
    /// retains layout and color CSS; semantic preview styles stay in the view.
    pub fn css(&self) -> String {
        format!(
            r#"
.tabbar .tab button {{ font-size: 13px; }}
.findbar .count {{ font-size: 12px; }}
.findbar .toggle {{ font-size: 11px; }}
.error {{ font-size: 12px; }}
.palette entry {{ font-size: 15px; }}
.palette-row {{ font-size: 13px; }}
.palette-row .kbd {{ font-size: 11px; }}
.palette-group {{ font-size: 11px; }}
.quick-start-label {{ font-size: 15px; }}
.quick-start-key {{ font-size: 12px; }}
.quick-start-plus {{ font-size: 11px; }}
.editor-view {{ font-family: {editor}; font-size: {editor_size}px; }}
.preview-view {{ font-family: {preview}; font-size: {preview_size}px; }}
"#,
            editor = self.editor.css_stack(),
            preview = self.preview.css_stack(),
            editor_size = self.base_px(FontRole::Editor),
            preview_size = self.base_px(FontRole::Preview),
        )
    }
}

fn set_line_spacing(tag: &gtk::TextTag, padding: (i32, i32)) {
    tag.set_property("pixels-above-lines", padding.0);
    tag.set_property("pixels-below-lines", padding.1);
}

fn clamp_font_size(size: f64) -> f64 {
    if size.is_finite() {
        size.clamp(MIN_FONT_SIZE_PX, MAX_FONT_SIZE_PX)
    } else {
        DEFAULT_FONT_SIZE_PX
    }
}

fn points_to_px(points: f64) -> f64 {
    points * PX_PER_PT
}

#[derive(Debug)]
struct ParsedFont {
    family: Option<String>,
    size_px: Option<f64>,
}

fn parse_optional_font(font_name: Option<&str>) -> Option<ParsedFont> {
    let font_name = font_name?;
    if font_name.is_empty() {
        return None;
    }
    let description = pango::FontDescription::from_string(font_name);
    let family = description.family().and_then(|family| {
        if family.is_empty() {
            None
        } else {
            Some(family.to_string())
        }
    });
    let size_px = font_description_size_px(&description);
    (family.is_some() || size_px.is_some()).then_some(ParsedFont { family, size_px })
}

fn font_description_size_px(description: &pango::FontDescription) -> Option<f64> {
    let size = description.size();
    if size <= 0 {
        return None;
    }
    let size = size as f64 / pango::SCALE as f64;
    let pixels = if description.is_size_absolute() {
        size
    } else {
        points_to_px(size)
    };
    (pixels.is_finite() && pixels > 0.0).then_some(pixels)
}

/// Owns live system settings and the current resolved font model.
pub struct FontProvider {
    system: Option<SystemFontSettings>,
    gtk: Option<gtk::Settings>,
    model: FontModel,
}

impl FontProvider {
    pub fn new(config: &Config) -> Self {
        let system = SystemFontSettings::new();
        let gtk = gtk::Settings::default();
        let inputs = read_font_inputs(&system, &gtk);
        let model = FontModel::resolve(config, &inputs, None);
        Self { system, gtk, model }
    }

    pub fn model(&self) -> &FontModel {
        &self.model
    }

    pub fn snapshot(&self) -> FontModel {
        self.model.clone()
    }

    /// Current editor/code size in pixels; preview zoom is proportional to
    /// its own independent default.
    pub fn zoom(&self) -> f64 {
        self.model.base_px(FontRole::Editor)
    }

    pub fn set_zoom(&mut self, size: f64) {
        self.model = self.model.with_base_px(size);
    }

    pub fn zoom_in(&mut self) {
        self.adjust_zoom(ZOOM_STEP_PX);
    }

    pub fn zoom_out(&mut self) {
        self.adjust_zoom(-ZOOM_STEP_PX);
    }

    fn adjust_zoom(&mut self, delta: f64) {
        self.set_zoom(self.zoom() + delta);
    }

    /// Re-resolve after a config change while preserving proportional zoom.
    /// Each role's new default is resolved independently.
    pub fn config_changed(&mut self, config: &Config) {
        let zoom_factor = self.model.zoom_factor;
        self.model = self.resolve(config, Some(zoom_factor));
    }

    /// Reset both roles to their own configured/system defaults.
    pub fn reset_zoom(&mut self, config: &Config) {
        self.model = self.resolve(config, None);
    }

    /// Preserve the existing policy: without a config override, a system font
    /// change establishes new defaults; with an override, preserve the zoom.
    pub fn system_changed(&mut self, config: &Config) {
        let reset_zoom = config.editor.font.is_none() && config.editor.monospace_font.is_none();
        let zoom_factor = (!reset_zoom).then_some(self.model.zoom_factor);
        self.model = self.resolve(config, zoom_factor);
    }

    /// Subscribe to both GNOME font keys and GTK's font fallback.
    pub fn connect_changed(&self, callback: impl Fn() + 'static) {
        let callback = Rc::new(callback);
        if let Some(system) = &self.system {
            let callback = callback.clone();
            system.connect_changed(move || callback());
        }
        if let Some(gtk) = &self.gtk {
            gtk.connect_gtk_font_name_notify(move |_| callback());
        }
    }

    fn resolve(&self, config: &Config, zoom_factor: Option<f64>) -> FontModel {
        let inputs = read_font_inputs(&self.system, &self.gtk);
        FontModel::resolve(config, &inputs, zoom_factor)
    }
}

fn read_font_inputs(
    system: &Option<SystemFontSettings>,
    gtk: &Option<gtk::Settings>,
) -> FontInputs {
    FontInputs {
        font_name: system
            .as_ref()
            .and_then(|settings| settings.raw_font(FONT_NAME_KEY)),
        monospace_font_name: system
            .as_ref()
            .and_then(|settings| settings.raw_font(MONOSPACE_FONT_KEY)),
        gtk_font_name: gtk
            .as_ref()
            .and_then(|settings| settings.gtk_font_name().map(|name| name.to_string())),
    }
}

/// Owns the GNOME settings object used for font-change notifications.
struct SystemFontSettings {
    settings: gtk::gio::Settings,
    has_monospace_font: bool,
    has_font_name: bool,
}

impl SystemFontSettings {
    fn new() -> Option<Self> {
        let source = gtk::gio::SettingsSchemaSource::default()?;
        let schema = source.lookup(GNOME_INTERFACE_SCHEMA, true)?;
        let has_monospace_font = schema.has_key(MONOSPACE_FONT_KEY);
        let has_font_name = schema.has_key(FONT_NAME_KEY);
        if !has_monospace_font && !has_font_name {
            return None;
        }
        Some(Self {
            settings: gtk::gio::Settings::new(GNOME_INTERFACE_SCHEMA),
            has_monospace_font,
            has_font_name,
        })
    }

    fn raw_font(&self, key: &str) -> Option<String> {
        let enabled = match key {
            FONT_NAME_KEY => self.has_font_name,
            MONOSPACE_FONT_KEY => self.has_monospace_font,
            _ => false,
        };
        if !enabled {
            return None;
        }
        let value = self.settings.string(key);
        (!value.is_empty()).then_some(value.to_string())
    }

    fn connect_changed(&self, callback: impl Fn() + 'static) {
        let _ = gtk4::gio::prelude::SettingsExt::connect_changed(
            &self.settings,
            None,
            move |_, key| {
                if matches!(key, MONOSPACE_FONT_KEY | FONT_NAME_KEY) {
                    callback();
                }
            },
        );
    }
}

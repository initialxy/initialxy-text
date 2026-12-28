//! System font resolution and font-unit conversion.
//!
//! GTK4 exposes `gtk-font-name` through `GtkSettings`, but GNOME's
//! `monospace-font-name` is a GSettings key rather than a GtkSettings
//! property. This module keeps that platform boundary out of `App`.
//! Configuration and Pango font names use points; CSS and zoom use pixels.
//! The editor and preview code follow `monospace-font-name`; preview prose
//! follows `font-name`.

use crate::config::Config;
use gtk4 as gtk;
use gtk4::gio::prelude::SettingsExt;

const PX_PER_PT: f64 = 96.0 / 72.0;
const DEFAULT_FONT_SIZE_PX: f64 = 13.0;
const GNOME_INTERFACE_SCHEMA: &str = "org.gnome.desktop.interface";
const FONT_NAME_KEY: &str = "font-name";
const MONOSPACE_FONT_KEY: &str = "monospace-font-name";
const DEFAULT_EDITOR_FONT_FAMILY: &str =
    "\"JetBrains Mono\", ui-monospace, Menlo, Consolas, monospace";
const DEFAULT_PREVIEW_FONT_FAMILY: &str = "system-ui, sans-serif";

#[derive(Debug)]
struct FontSpec {
    family: Option<String>,
    size_px: Option<f64>,
}

impl FontSpec {
    fn from_description(description: &pango::FontDescription) -> Self {
        let family = description.family().and_then(|family| {
            if family.is_empty() {
                None
            } else {
                Some(family.to_string())
            }
        });
        Self {
            family,
            size_px: font_description_size_px(description),
        }
    }
}

/// Owns the GNOME settings object used for font-change notifications.
///
/// The schema and key checks make this a no-op on systems without GNOME's
/// desktop-interface schema, allowing the normal GTK/CSS fallbacks to apply.
#[derive(Clone)]
pub(crate) struct SystemFontSettings {
    settings: gtk::gio::Settings,
    has_monospace_font: bool,
    has_font_name: bool,
}

impl SystemFontSettings {
    pub(crate) fn new() -> Option<Self> {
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

    fn font(&self, key: &str) -> Option<FontSpec> {
        let font_name = self.settings.string(key);
        if font_name.is_empty() {
            return None;
        }
        let description = pango::FontDescription::from_string(&font_name);
        let spec = FontSpec::from_description(&description);
        (spec.family.is_some() || spec.size_px.is_some()).then_some(spec)
    }

    fn monospace_font(&self) -> Option<FontSpec> {
        self.has_monospace_font
            .then(|| self.font(MONOSPACE_FONT_KEY))
            .flatten()
    }

    fn font_name(&self) -> Option<FontSpec> {
        self.has_font_name
            .then(|| self.font(FONT_NAME_KEY))
            .flatten()
    }

    /// Subscribe to GNOME font changes without exposing GSettings to `App`.
    pub(crate) fn connect_changed(&self, callback: impl Fn() + 'static) {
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

fn points_to_px(points: f64) -> f64 {
    points * PX_PER_PT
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

fn system_font_size_px() -> f64 {
    if let Some(size) = SystemFontSettings::new()
        .and_then(|settings| settings.monospace_font())
        .and_then(|font| font.size_px)
    {
        return size;
    }

    let Some(settings) = gtk::Settings::default() else {
        return DEFAULT_FONT_SIZE_PX;
    };
    let Some(font_name) = settings.gtk_font_name() else {
        return DEFAULT_FONT_SIZE_PX;
    };
    let description = pango::FontDescription::from_string(&font_name);
    font_description_size_px(&description).unwrap_or(DEFAULT_FONT_SIZE_PX)
}

fn font_family_css(family: Option<String>, fallback: &str) -> String {
    let Some(family) = family else {
        return fallback.to_string();
    };
    let escaped = family
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace(['\n', '\r'], " ");
    format!("\"{escaped}\", {fallback}")
}

fn monospace_font_family_name() -> Option<String> {
    SystemFontSettings::new()
        .and_then(|settings| settings.monospace_font())
        .and_then(|font| font.family)
}

/// Return the Pango family for GNOME's monospace font, with a generic
/// fallback for systems without the GNOME interface schema.
pub(crate) fn monospace_font_family() -> String {
    monospace_font_family_name().unwrap_or_else(|| "monospace".to_string())
}

/// Return the editor CSS font stack, preferring GNOME's monospace font.
pub(crate) fn editor_font_family_css() -> String {
    font_family_css(monospace_font_family_name(), DEFAULT_EDITOR_FONT_FAMILY)
}

fn preview_font_family_name() -> Option<String> {
    SystemFontSettings::new()
        .and_then(|settings| settings.font_name())
        .and_then(|font| font.family)
}

/// Return the Pango family for GNOME's proportional font.
pub(crate) fn preview_font_family() -> String {
    preview_font_family_name().unwrap_or_else(|| "system-ui".to_string())
}

/// Return the preview CSS font stack, preferring GNOME's proportional font.
/// When `font-name` and `monospace-font-name` are set to the same family,
/// editor and preview therefore use the same font as well as the same size.
pub(crate) fn preview_font_family_css() -> String {
    font_family_css(preview_font_family_name(), DEFAULT_PREVIEW_FONT_FAMILY)
}

/// Return the effective base size in pixels for CSS and zoom.
///
/// `Config::editor.font_size` is expressed in points. If it is omitted, the
/// GNOME monospace font size is preferred, followed by GTK's `gtk-font-name`.
pub fn effective_font_size(config: &Config) -> f64 {
    let size = config
        .editor
        .font_size
        .map(points_to_px)
        .unwrap_or_else(system_font_size_px);
    size.clamp(8.0, 32.0)
}

//! Shared color and semantic-style resolution for the native Markdown preview.
//!
//! The application chrome follows the system GTK theme. Preview surfaces and
//! syntax colors instead come from the same built-in GtkSourceView scheme as
//! the editor. This module owns that derivation so CSS, text tags, and the
//! decoration painter cannot drift into separate color decisions.

use crate::appearance::system_scheme;
use gtk4 as gtk;
use sourceview5::StyleScheme;

#[derive(Clone, Debug)]
pub(crate) struct RuleColor {
    pub color: gtk::gdk::RGBA,
    pub alpha: f32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SyntaxStyle {
    pub foreground: Option<gtk::gdk::RGBA>,
    pub bold: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct PreviewPalette {
    pub background: Option<gtk::gdk::RGBA>,
    pub foreground: Option<gtk::gdk::RGBA>,
    pub panel_background: Option<gtk::gdk::RGBA>,
    pub rule: Option<RuleColor>,
    pub inline_code_foreground: Option<gtk::gdk::RGBA>,
    pub link_foreground: Option<gtk::gdk::RGBA>,
    pub muted_foreground: Option<gtk::gdk::RGBA>,
    pub keyword: SyntaxStyle,
    pub string: SyntaxStyle,
    pub comment: SyntaxStyle,
    pub number: SyntaxStyle,
}

fn foreground(scheme: &StyleScheme, style_id: &str) -> Option<gtk::gdk::RGBA> {
    let value = scheme.style(style_id)?.foreground()?;
    gtk::gdk::RGBA::parse(&value).ok()
}

fn background(scheme: &StyleScheme, style_id: &str) -> Option<gtk::gdk::RGBA> {
    let value = scheme.style(style_id)?.background()?;
    gtk::gdk::RGBA::parse(&value).ok()
}

fn syntax_style(scheme: &StyleScheme, style_ids: &[&str]) -> SyntaxStyle {
    let Some(first) = style_ids.first() else {
        return SyntaxStyle::default();
    };
    let selected = style_ids
        .iter()
        .find(|id| foreground(scheme, id).is_some())
        .copied()
        .unwrap_or(*first);
    let bold = scheme.style(selected).is_some_and(|style| style.is_bold());
    SyntaxStyle {
        foreground: foreground(scheme, selected),
        bold,
    }
}

fn mixed_panel_background(
    background: &gtk::gdk::RGBA,
    foreground: &gtk::gdk::RGBA,
) -> gtk::gdk::RGBA {
    // Keep the existing subtle 20% foreground tint without introducing a
    // second palette or hard-coded theme color.
    let mix = |a: f32, b: f32| a + (b - a) * 0.20;
    gtk::gdk::RGBA::new(
        mix(background.red(), foreground.red()),
        mix(background.green(), foreground.green()),
        mix(background.blue(), foreground.blue()),
        1.0,
    )
}

pub(crate) fn hex_color(color: &gtk::gdk::RGBA) -> String {
    format!(
        "#{:02x}{:02x}{:02x}",
        (color.red() * 255.0).round() as u32,
        (color.green() * 255.0).round() as u32,
        (color.blue() * 255.0).round() as u32
    )
}

impl PreviewPalette {
    pub(crate) fn current() -> Self {
        let scheme = system_scheme();
        Self::from_scheme(scheme.as_ref())
    }

    pub(crate) fn from_scheme(scheme: Option<&StyleScheme>) -> Self {
        let mut palette = Self::default();
        let Some(scheme) = scheme else {
            return palette;
        };
        palette.background = background(scheme, "text");
        palette.foreground = foreground(scheme, "text");
        palette.panel_background = match (&palette.background, &palette.foreground) {
            (Some(background), Some(foreground)) => {
                Some(mixed_panel_background(background, foreground))
            }
            _ => None,
        };
        palette.inline_code_foreground = foreground(scheme, "def:preprocessor");
        palette.link_foreground = foreground(scheme, "def:link");
        palette.muted_foreground = foreground(scheme, "def:comment");
        palette.keyword = syntax_style(scheme, &["def:keyword", "def:statement", "def:function"]);
        palette.string = syntax_style(scheme, &["def:string"]);
        palette.comment = syntax_style(scheme, &["def:comment"]);
        palette.number = syntax_style(scheme, &["def:constant", "def:number"]);
        palette.rule = match (&palette.comment.foreground, &palette.foreground) {
            (Some(color), _) => Some(RuleColor {
                color: *color,
                alpha: 1.0,
            }),
            (None, Some(color)) => Some(RuleColor {
                color: *color,
                alpha: 0.35,
            }),
            (None, None) => None,
        };
        palette
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gtk::test]
    fn hex_color_uses_rgb_bytes() {
        let color = gtk::gdk::RGBA::new(0.2, 0.4, 0.6, 1.0);
        assert_eq!(hex_color(&color), "#336699");
    }

    #[gtk::test]
    fn palette_reads_the_same_scheme_surface_colors() {
        for name in ["Adwaita", "Adwaita-dark"] {
            let scheme = sourceview5::StyleSchemeManager::default()
                .scheme(name)
                .unwrap_or_else(|| panic!("missing built-in scheme {name}"));
            let palette = PreviewPalette::from_scheme(Some(&scheme));
            assert_eq!(
                palette.background.as_ref().map(hex_color),
                background(&scheme, "text").as_ref().map(hex_color),
                "{name}"
            );
            assert_eq!(
                palette.foreground.as_ref().map(hex_color),
                foreground(&scheme, "text").as_ref().map(hex_color),
                "{name}"
            );
            assert!(palette.panel_background.is_some(), "{name}");
            assert!(palette.rule.is_some(), "{name}");
        }
    }

    #[gtk::test]
    fn keyword_style_uses_the_existing_statement_fallback() {
        let scheme = sourceview5::StyleSchemeManager::default()
            .scheme("Adwaita-dark")
            .expect("Adwaita-dark");
        let palette = PreviewPalette::from_scheme(Some(&scheme));
        let keyword = foreground(&scheme, "def:keyword");
        let statement = foreground(&scheme, "def:statement");
        if keyword.is_none() && statement.is_some() {
            assert_eq!(
                palette.keyword.foreground.as_ref().map(hex_color),
                statement.as_ref().map(hex_color)
            );
        }
    }
}

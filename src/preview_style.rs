//! Shared color and semantic-style resolution for the native Markdown preview.
//!
//! The application chrome follows the system GTK theme. Preview surfaces and
//! syntax colors instead come from the same editor GtkSourceView scheme as
//! the editor (built-in Adwaita/Adwaita-dark or a drop-in theme). This
//! module owns that derivation so CSS, text tags, and the
//! decoration painter cannot drift into separate color decisions.

use crate::appearance::system_scheme;
use gtk4 as gtk;
use sourceview5::StyleScheme;
use std::cell::RefCell;

// One cache, shared by `PreviewPalette::cached` and its
// invalidation: a second `thread_local!` block would create a
// distinct static and invalidation would clear the wrong one.
thread_local! {
    static PALETTE_CACHE: RefCell<Option<(String, PreviewPalette)>> = const { RefCell::new(None) };
}

#[derive(Clone, Debug)]
pub struct RuleColor {
    pub color: gtk::gdk::RGBA,
    pub alpha: f32,
}

#[derive(Clone, Debug, Default)]
pub struct SyntaxStyle {
    pub foreground: Option<gtk::gdk::RGBA>,
    pub bold: bool,
}

#[derive(Clone, Debug, Default)]
pub struct PreviewPalette {
    pub background: Option<gtk::gdk::RGBA>,
    pub foreground: Option<gtk::gdk::RGBA>,
    pub panel_background: Option<gtk::gdk::RGBA>,
    pub rule: Option<RuleColor>,
    /// Vertical blockquote bar, using the same painted-decoration color
    /// representation as horizontal rules.
    pub quote_bar: Option<RuleColor>,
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
    // Use a subtle 10% foreground tint without introducing a second
    // palette or hard-coded theme color.
    let mix = |a: f32, b: f32| a + (b - a) * 0.10;
    gtk::gdk::RGBA::new(
        mix(background.red(), foreground.red()),
        mix(background.green(), foreground.green()),
        mix(background.blue(), foreground.blue()),
        1.0,
    )
}

pub fn hex_color(color: &gtk::gdk::RGBA) -> String {
    format!(
        "#{:02x}{:02x}{:02x}",
        (color.red() * 255.0).round() as u32,
        (color.green() * 255.0).round() as u32,
        (color.blue() * 255.0).round() as u32
    )
}

/// The visual decision for one semantic role (a parser tag name),
/// derived from the scheme palette. This is the single owner of
/// "which style does this role get": prose `GtkTextTag`s and
/// table-cell Pango attributes both render from it, so adding a
/// semantic style edits one place (the representation differs
/// because a `GtkTextTag` cannot style a `GtkLabel`). Sizes stay
/// with `FontModel` / `PREVIEW_SIZED_TAGS`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SemanticStyle {
    pub foreground: Option<gtk::gdk::RGBA>,
    pub background: Option<gtk::gdk::RGBA>,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub underline: bool,
}

/// Resolve a parser tag name (`code`, `link`, `h1`…, `hl-keyword`, …)
/// to its style. Unknown / layout-only roles (`body`, `quote`,
/// `codeblock`, `rule`) resolve to the default (unstyled).
pub fn semantic_style(role: &str, palette: &PreviewPalette) -> SemanticStyle {
    let mut style = SemanticStyle::default();
    match role {
        "code" => {
            style.background = palette.panel_background;
            style.foreground = palette.inline_code_foreground;
        }
        "link" => {
            style.foreground = palette.link_foreground;
            style.underline = true;
        }
        "muted" => style.foreground = palette.muted_foreground,
        "bold" | "h1" | "h2" | "h3" | "h4" => style.bold = true,
        "italic" => style.italic = true,
        "strike" => style.strike = true,
        "hl-keyword" => apply_syntax(&mut style, &palette.keyword),
        "hl-string" => apply_syntax(&mut style, &palette.string),
        "hl-comment" => apply_syntax(&mut style, &palette.comment),
        "hl-number" => apply_syntax(&mut style, &palette.number),
        _ => {}
    }
    style
}

fn apply_syntax(style: &mut SemanticStyle, syntax: &SyntaxStyle) {
    style.foreground = syntax.foreground;
    style.bold = syntax.bold;
}

impl PreviewPalette {
    pub fn current() -> Self {
        let scheme = system_scheme();
        Self::from_scheme(scheme.as_ref())
    }

    /// Cached `current()`: the palette is re-derived only when the
    /// active scheme identity changes (light/dark and drop-in name
    /// are encoded in the scheme id). Backing redraws and per-cell
    /// table styling read this instead of re-resolving the scheme
    /// every frame. `appearance::apply_theme` invalidates the cache
    /// so an edited drop-in scheme is picked up on the next render.
    pub fn cached() -> Self {
        let scheme = system_scheme();
        let key = scheme
            .as_ref()
            .map_or_else(String::new, |s| s.id().to_string());
        PALETTE_CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            if cache
                .as_ref()
                .is_some_and(|(cached_key, _)| *cached_key == key)
            {
                return cache.as_ref().unwrap().1.clone();
            }
            let palette = Self::from_scheme(scheme.as_ref());
            *cache = Some((key, palette.clone()));
            palette
        })
    }

    /// Drop the cached palette (scheme files were rescanned).
    pub(crate) fn invalidate_cache() {
        PALETTE_CACHE.with(|cache| *cache.borrow_mut() = None);
    }

    pub fn from_scheme(scheme: Option<&StyleScheme>) -> Self {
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
        palette.inline_code_foreground = foreground(scheme, "def:statement");
        palette.link_foreground = foreground(scheme, "def:link");
        palette.muted_foreground = foreground(scheme, "def:comment");
        palette.keyword = syntax_style(scheme, &["def:keyword", "def:statement", "def:function"]);
        palette.string = syntax_style(scheme, &["def:string"]);
        palette.comment = syntax_style(scheme, &["def:comment"]);
        palette.number = syntax_style(scheme, &["def:constant", "def:number"]);
        // A horizontal rule is a thematic break: prefer the scheme's
        // dedicated `def:thematic-break` so it can be recolored without
        // changing comment text, falling back to `def:comment` (as
        // before) and then to a translucent `text` foreground.
        palette.rule = match (
            foreground(scheme, "def:thematic-break"),
            palette.comment.foreground,
            palette.foreground,
        ) {
            (Some(color), _, _) | (None, Some(color), _) => Some(RuleColor { color, alpha: 1.0 }),
            (None, None, Some(color)) => Some(RuleColor { color, alpha: 0.35 }),
            (None, None, None) => None,
        };
        // Quotes prefer a dedicated scheme style, then the statement color
        // used by the reference editor, then comment/text fallbacks. No
        // application chrome palette is consulted here.
        let quote = foreground(scheme, "def:quote").or_else(|| foreground(scheme, "def:statement"));
        palette.quote_bar = match (quote, palette.comment.foreground, palette.foreground) {
            (Some(color), _, _) | (None, Some(color), _) => Some(RuleColor { color, alpha: 1.0 }),
            (None, None, Some(color)) => Some(RuleColor { color, alpha: 0.45 }),
            (None, None, None) => None,
        };
        palette
    }
}

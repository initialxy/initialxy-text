use gtk4 as gtk;
use initialxy_text::preview_style::{hex_color, semantic_style, PreviewPalette};

/// Read a scheme style's color through GtkSourceView's public API,
/// independently of the palette's own resolution helpers.
fn scheme_color(
    scheme: &sourceview5::StyleScheme,
    style_id: &str,
    background: bool,
) -> Option<gtk::gdk::RGBA> {
    let style = scheme.style(style_id)?;
    let value = if background {
        style.background()?
    } else {
        style.foreground()?
    };
    gtk::gdk::RGBA::parse(&value).ok()
}

#[gtk::test]
fn palette_uses_scheme_surface_and_statement_colors() {
    assert_eq!(
        hex_color(&gtk::gdk::RGBA::new(0.2, 0.4, 0.6, 1.0)),
        "#336699"
    );
    for name in ["Adwaita", "Adwaita-dark"] {
        let scheme = sourceview5::StyleSchemeManager::default()
            .scheme(name)
            .unwrap_or_else(|| panic!("missing built-in scheme {name}"));
        let palette = PreviewPalette::from_scheme(Some(&scheme));
        assert_eq!(
            palette.background.as_ref().map(hex_color),
            scheme_color(&scheme, "text", true).as_ref().map(hex_color),
            "{name}"
        );
        assert_eq!(
            palette.foreground.as_ref().map(hex_color),
            scheme_color(&scheme, "text", false).as_ref().map(hex_color),
            "{name}"
        );
        let expected_panel = match name {
            "Adwaita" => "#eeedee",
            "Adwaita-dark" => "#2d2d30",
            _ => unreachable!(),
        };
        assert_eq!(
            palette.panel_background.as_ref().map(hex_color).as_deref(),
            Some(expected_panel),
            "{name} panel must use a 10% foreground tint"
        );
        let statement = scheme_color(&scheme, "def:statement", false);
        assert_eq!(
            palette.inline_code_foreground.as_ref().map(hex_color),
            statement.as_ref().map(hex_color),
            "{name} inline code must use def:statement"
        );
        assert!(palette.rule.is_some(), "{name}");
        assert!(palette.quote_bar.is_some(), "{name} quote bar");
    }
}

#[gtk::test]
fn semantic_style_resolves_roles_from_palette() {
    let scheme = sourceview5::StyleSchemeManager::default()
        .scheme("Adwaita")
        .expect("Adwaita");
    let palette = PreviewPalette::from_scheme(Some(&scheme));
    // Code carries the panel tint and statement foreground.
    let code = semantic_style("code", &palette);
    assert_eq!(code.background, palette.panel_background);
    assert_eq!(code.foreground, palette.inline_code_foreground);
    // Links underline and use the link color; muted only recolors.
    let link = semantic_style("link", &palette);
    assert!(link.underline);
    assert_eq!(link.foreground, palette.link_foreground);
    assert_eq!(
        semantic_style("muted", &palette).foreground,
        palette.muted_foreground
    );
    // Headings and bold share the weight decision; italic/strike
    // are independent flags; layout-only roles stay unstyled.
    assert!(semantic_style("h2", &palette).bold);
    assert!(semantic_style("bold", &palette).bold);
    assert!(semantic_style("italic", &palette).italic);
    assert!(semantic_style("strike", &palette).strike);
    assert_eq!(semantic_style("quote", &palette), Default::default());
    assert_eq!(semantic_style("unknown", &palette), Default::default());
    // Syntax roles mirror the palette's resolved syntax styles.
    let keyword = semantic_style("hl-keyword", &palette);
    assert_eq!(keyword.foreground, palette.keyword.foreground);
    assert_eq!(keyword.bold, palette.keyword.bold);
}

#[gtk::test]
fn rule_prefers_thematic_break_over_comment() {
    // `classic` defines both, with different colors: the rule must
    // follow `def:thematic-break`, not `def:comment`.
    let scheme = sourceview5::StyleSchemeManager::default()
        .scheme("classic")
        .expect("classic");
    let palette = PreviewPalette::from_scheme(Some(&scheme));
    let thematic_break = scheme_color(&scheme, "def:thematic-break", false);
    let comment = scheme_color(&scheme, "def:comment", false);
    assert_ne!(thematic_break, comment);
    assert_eq!(
        palette.rule.as_ref().map(|rule| hex_color(&rule.color)),
        thematic_break.as_ref().map(hex_color)
    );
    assert_eq!(palette.rule.as_ref().map(|rule| rule.alpha), Some(1.0));

    // `Adwaita` has no `def:thematic-break`: fall back to `def:comment`.
    let scheme = sourceview5::StyleSchemeManager::default()
        .scheme("Adwaita")
        .expect("Adwaita");
    let palette = PreviewPalette::from_scheme(Some(&scheme));
    assert_eq!(
        palette.rule.as_ref().map(|rule| hex_color(&rule.color)),
        scheme_color(&scheme, "def:comment", false)
            .as_ref()
            .map(hex_color)
    );
    // A missing keyword style falls back to def:statement.
    let scheme = sourceview5::StyleSchemeManager::default()
        .scheme("Adwaita-dark")
        .expect("Adwaita-dark");
    let palette = PreviewPalette::from_scheme(Some(&scheme));
    let keyword = scheme_color(&scheme, "def:keyword", false);
    let statement = scheme_color(&scheme, "def:statement", false);
    if keyword.is_none() && statement.is_some() {
        assert_eq!(
            palette.keyword.foreground.as_ref().map(hex_color),
            statement.as_ref().map(hex_color)
        );
    }
}

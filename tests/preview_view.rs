use gtk::prelude::*;
use gtk4 as gtk;
use initialxy_text::config::Config;
use initialxy_text::font::{
    FontInputs, FontModel, FontRole, PREVIEW_LINE_HEIGHT, PREVIEW_SIZED_TAGS,
};
use initialxy_text::preview::{RenderBatch, RenderOp};
use initialxy_text::preview_view::{
    allocated_text_width, apply, link_at_offset, preview_offset_at_location, render,
    sync_table_widths, table_width, PreviewDecorationLayout, PreviewTab,
    CODE_PANEL_VERTICAL_PADDING, IMAGE_MAX_WIDTH_PX,
};
use std::path::PathBuf;
use std::time::Duration;

fn test_model(size: f64) -> FontModel {
    FontModel::resolve(&Config::default(), &FontInputs::default(), None).with_base_px(size)
}

#[allow(deprecated)]
fn table_padding_top(label: &gtk::Label) -> i32 {
    label.style_context().padding().top() as i32
}

#[gtk::test]
fn preview_typography() {
    let model = test_model(13.0);
    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &model);
    let table = tab.buffer.tag_table();
    let body = table.lookup("body").expect("body tag");
    assert_eq!(
        body.property::<i32>("size"),
        model.size_units(FontRole::Preview, 1.0)
    );
    let code = table.lookup("code").expect("code tag");
    assert!(
        code.is_background_set(),
        "inline code needs a tint background"
    );
    let codeblock = table.lookup("codeblock").expect("codeblock tag");
    assert_eq!(
        codeblock.property::<i32>("size"),
        model.size_units(FontRole::Code, 1.0),
        "codeblock must use the monospace size"
    );
    assert_eq!(
        code.property::<i32>("size"),
        model.size_units(FontRole::Code, 1.0),
        "inline code must use the monospace size"
    );
    assert_eq!(codeblock.property::<i32>("left-margin"), 48);
    assert!(
        !codeblock.is_background_set(),
        "codeblock background belongs to the backing painter"
    );

    let context = tab.view.create_pango_context();
    let body_padding = model.line_padding(&context, FontRole::Preview, 1.0);
    let code_padding = model.line_padding(&context, FontRole::Code, 1.0);
    assert_eq!(body.property::<i32>("pixels-above-lines"), body_padding.0);
    assert_eq!(body.property::<i32>("pixels-below-lines"), body_padding.1);
    assert_eq!(
        codeblock.property::<i32>("pixels-above-lines"),
        code_padding.0
    );
    assert_eq!(
        codeblock.property::<i32>("pixels-below-lines"),
        code_padding.1
    );

    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &model);
    for body_size in [13.0, 18.0] {
        let model = test_model(body_size);
        tab.set_typography(&model);
        let table = tab.buffer.tag_table();
        for &(name, role, factor) in PREVIEW_SIZED_TAGS {
            let tag = table
                .lookup(name)
                .unwrap_or_else(|| panic!("missing {name} tag"));
            assert_eq!(
                tag.property::<i32>("size"),
                model.size_units(role, factor),
                "wrong size for {name} at {body_size}"
            );
        }

        let context = tab.view.create_pango_context();
        let body_padding = model.line_padding(&context, FontRole::Preview, 1.0);
        let code_padding = model.line_padding(&context, FontRole::Code, 1.0);
        let extra = model.rule_padding();
        let spacing = |name: &str| -> (i32, i32) {
            let tag = table.lookup(name).expect("typography tag");
            (
                tag.property::<i32>("pixels-above-lines"),
                tag.property::<i32>("pixels-below-lines"),
            )
        };
        assert_eq!(spacing("body"), body_padding);
        assert_eq!(spacing("codeblock"), code_padding);
        assert_eq!(
            spacing("rule"),
            (body_padding.0 + extra.0, body_padding.1 + extra.1)
        );
    }
}

#[gtk::test]
fn preview_prose_and_code_sizes_are_independent() {
    let mut config = Config::default();
    config.editor.font = Some("IBM Plex Sans 12".into());
    config.editor.monospace_font = Some("JetBrains Mono 18".into());
    let model = FontModel::resolve(&config, &FontInputs::default(), None);
    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &model);
    let table = tab.buffer.tag_table();
    let body = table.lookup("body").expect("body tag");
    let code = table.lookup("code").expect("code tag");
    let codeblock = table.lookup("codeblock").expect("codeblock tag");

    assert_eq!(
        body.property::<i32>("size"),
        model.size_units(FontRole::Preview, 1.0)
    );
    assert_eq!(
        code.property::<i32>("size"),
        model.size_units(FontRole::Code, 1.0)
    );
    assert_eq!(
        codeblock.property::<i32>("size"),
        model.size_units(FontRole::Code, 1.0)
    );
    assert_ne!(body.property::<i32>("size"), code.property::<i32>("size"));
}

#[gtk::test]
fn rule_spacing_is_layout_owned_and_zoom_aware() {
    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    let window = gtk::Window::new();
    window.set_default_size(480, 240);
    window.set_child(Some(&tab.container));
    window.present();
    render(&tab, "Before.\n\n---\n\nAfter.\n");
    let context = glib::MainContext::default();
    for _ in 0..50 {
        context.iteration(false);
    }

    let rules = tab.rule_offsets.borrow().clone();
    assert_eq!(rules.len(), 1);
    let rule_iter = tab.buffer.iter_at_offset(rules[0]);
    assert!(rule_iter.ends_line(), "rule must own a newline");
    let body = tab.buffer.tag_table().lookup("body").expect("body tag");
    let rule = tab.buffer.tag_table().lookup("rule").expect("rule tag");
    let extra = test_model(13.0).rule_padding();
    assert_eq!(
        rule.property::<i32>("pixels-above-lines"),
        body.property::<i32>("pixels-above-lines") + extra.0
    );
    assert_eq!(
        rule.property::<i32>("pixels-below-lines"),
        body.property::<i32>("pixels-below-lines") + extra.1
    );
    let rule_height = tab.view.line_yrange(&rule_iter).1;
    let next_height = tab
        .view
        .line_yrange(&tab.buffer.iter_at_offset(rules[0] + 1))
        .1;
    assert!(
            rule_height >= next_height + extra.0 + extra.1 - 1,
            "rule newline did not reserve layout space: rule={rule_height}, next={next_height}, extra={extra:?}"
        );

    let text = rendered_text(&tab);
    let before_y = tab
        .view
        .iter_location(
            &tab.buffer
                .iter_at_offset(text.find("Before.").unwrap() as i32),
        )
        .y();
    let rule_y = tab.view.iter_location(&rule_iter).y();
    let after_y = tab
        .view
        .iter_location(
            &tab.buffer
                .iter_at_offset(text.find("After.").unwrap() as i32),
        )
        .y();
    assert!(
        (rule_y - before_y - (after_y - rule_y)).abs() <= 1,
        "rule spacing should be symmetric: before={before_y}, rule={rule_y}, after={after_y}"
    );

    let old_above = rule.property::<i32>("pixels-above-lines");
    tab.set_typography(&test_model(18.0));
    assert!(rule.property::<i32>("pixels-above-lines") > old_above);
}

#[gtk::test]
fn preview_line_height() {
    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    let window = gtk::Window::new();
    window.set_default_size(800, 600);
    window.set_child(Some(&tab.container));
    window.present();
    render(
        &tab,
        "prose one\nprose two\n\n```text\ncode one\ncode two\n```\n",
    );
    let context = glib::MainContext::default();
    for _ in 0..20 {
        context.iteration(false);
    }
    let text = rendered_text(&tab);
    let line_height = |needle: &str| {
        let offset = text.find(needle).unwrap() as i32;
        tab.view.line_yrange(&tab.buffer.iter_at_offset(offset)).1
    };
    let prose = line_height("prose one");
    let code = line_height("code one");
    assert!(
        (prose - code).abs() <= 1,
        "prose line height {prose} should match code line height {code}"
    );

    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    let window = gtk::Window::new();
    window.set_default_size(300, 600);
    window.set_child(Some(&tab.container));
    window.present();
    render(
        &tab,
        "one two three four five six seven eight nine ten eleven twelve\n",
    );
    let context = glib::MainContext::default();
    for _ in 0..20 {
        context.iteration(false);
    }
    let text = rendered_text(&tab);
    let mut previous = None;
    let mut wrapped_delta = None;
    for (index, _) in text.chars().enumerate() {
        let location = tab
            .view
            .iter_location(&tab.buffer.iter_at_offset(index as i32));
        if let Some(previous_y) = previous {
            if location.y() != previous_y {
                wrapped_delta = Some(location.y() - previous_y);
            }
        }
        previous = Some(location.y());
    }
    let wrapped = wrapped_delta.expect("narrow preview should wrap the paragraph");
    let expected = 13.0 * PREVIEW_LINE_HEIGHT;
    assert!(
        (wrapped as f64 - expected).abs() <= 3.0,
        "wrapped line delta {wrapped} should be near the {expected}px preview line height"
    );
}

#[test]
fn padding_scales_with_base_size() {
    assert_eq!(test_model(13.0).rule_padding(), (8, 8));
    assert_eq!(test_model(20.0).rule_padding(), (12, 12));
    assert!(test_model(20.0).rule_padding().0 > test_model(13.0).rule_padding().0);

    assert_eq!(test_model(13.0).table_padding(), (6, 8));
    assert!(test_model(20.0).table_padding().0 > test_model(13.0).table_padding().0);
    assert!(test_model(20.0).table_padding().1 > test_model(13.0).table_padding().1);
    assert!(test_model(20.0).table_padding_css().contains("9px 12px"));
}

#[gtk::test]
fn rendered_content() {
    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    render(&tab, "# Title\n\nHello **bold** world.\n\n- one\n- two\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n![alt](https://example.com/x.png)\n");
    let start = tab.buffer.start_iter();
    let end = tab.buffer.end_iter();
    let text = tab.buffer.text(&start, &end, false).to_string();
    assert!(text.contains("Title"), "heading missing: {text}");
    assert!(
        text.contains("Hello bold world."),
        "paragraph missing: {text}"
    );
    let grids = tab.table_grids.borrow().clone();
    assert_eq!(grids.len(), 1, "table should use one native grid");
    let labels = grid_labels(&grids[0]);
    let cell_text = labels
        .iter()
        .map(|label| label.text().to_string())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        cell_text.contains("a") && cell_text.contains("b") && cell_text.contains("1"),
        "table cells missing: {cell_text}"
    );
    assert!(
        text.contains("[image: alt]"),
        "remote image placeholder should use alt text: {text}"
    );

    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    render(
        &tab,
        "1. first\n2. second\n\n| name | val |\n|------|-----|\n| alpha | 9 |\n",
    );
    let t = rendered_text(&tab);
    assert!(
        t.contains("1. first") && t.contains("2. second"),
        "ordered list markers missing: {t}"
    );
    let grids = tab.table_grids.borrow().clone();
    assert_eq!(grids.len(), 1);
    let cell_text = grid_labels(&grids[0])
        .iter()
        .map(|label| label.text().to_string())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        cell_text.contains("alpha") && cell_text.contains("9"),
        "table cells missing: {cell_text}"
    );

    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    render(&tab, "");
    assert_eq!(rendered_text(&tab), "", "empty input should render empty");
    render(&tab, "![alt](missing-image-xyz.png)\n");
    let t = rendered_text(&tab);
    assert!(
        t.contains("[image: alt]"),
        "missing local image should fall back to alt text: {t}"
    );
    let offset = t.find("image:").unwrap() as i32 + 1;
    let tags = tag_names_at(&tab, offset);
    assert!(tags.contains(&"body".to_string()));
    assert!(tags.contains(&"muted".to_string()));
}

fn grid_labels(grid: &gtk::Grid) -> Vec<gtk::Label> {
    let mut labels = Vec::new();
    let mut child = grid.first_child();
    while let Some(widget) = child {
        if let Some(label) = widget.downcast_ref::<gtk::Label>() {
            labels.push(label.clone());
        }
        child = widget.next_sibling();
    }
    labels
}
fn table_label_size(label: &gtk::Label) -> i32 {
    let attributes = label.attributes().expect("table label attributes");
    let iterator = attributes.iterator();
    iterator
        .get(pango::AttrType::FontDesc)
        .and_then(|attr| {
            attr.downcast_ref::<pango::AttrFontDesc>()
                .map(|font| font.desc().size())
        })
        .expect("table label font description")
}
fn rendered_text(tab: &PreviewTab) -> String {
    let s = tab.buffer.start_iter();
    let e = tab.buffer.end_iter();
    tab.buffer.text(&s, &e, false).to_string()
}
fn emit_pointer(widget: &gtk::Widget, signal: &str, x: f64, y: f64) {
    let controllers = widget.observe_controllers();
    for index in 0..controllers.n_items() {
        if let Some(motion) = controllers
            .item(index)
            .and_then(|object| object.downcast::<gtk::EventControllerMotion>().ok())
        {
            motion.emit_by_name::<()>(signal, &[&x, &y]);
        }
    }
}

fn emit_motion(widget: &gtk::Widget, x: f64, y: f64) {
    emit_pointer(widget, "motion", x, y);
}

fn emit_enter(widget: &gtk::Widget, x: f64, y: f64) {
    emit_pointer(widget, "enter", x, y);
}

fn preview_point_for_offset(tab: &PreviewTab, offset: i32) -> gtk::graphene::Point {
    let iter = tab.buffer.iter_at_offset(offset);
    let location = tab.view.iter_location(&iter);
    let (x, y) = tab.view.buffer_to_window_coords(
        gtk::TextWindowType::Widget,
        // Sample inside the glyph, not on GTK's cursor midpoint: the
        // nearest-cursor hit test may return the following offset there.
        location.x() + location.width().saturating_sub(1) / 2,
        location.y() + location.height() / 2,
    );
    let point = gtk::graphene::Point::new(x as f32, y as f32);
    tab.view
        .compute_point(&tab.container, &point)
        .expect("preview point in container")
}
fn tag_names_at(tab: &PreviewTab, offset: i32) -> Vec<String> {
    tab.buffer
        .iter_at_offset(offset)
        .tags()
        .iter()
        .filter_map(|t| t.name().map(|n| n.to_string()))
        .collect()
}
#[gtk::test]
fn rendered_block_and_inline_tags() {
    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    render(&tab, "# H1\n\n## H2\n\n### H3\n");
    assert!(
        tag_names_at(&tab, 0).contains(&"h1".to_string()),
        "h1 tag missing: {:?}",
        tag_names_at(&tab, 0)
    );
    let t = rendered_text(&tab);
    let h2_off = t.find("H2").unwrap() as i32;
    assert!(
        tag_names_at(&tab, h2_off).contains(&"h2".to_string()),
        "h2 tag missing: {:?}",
        tag_names_at(&tab, h2_off)
    );
    let h3_off = t.find("H3").unwrap() as i32;
    assert!(
        tag_names_at(&tab, h3_off).contains(&"h3".to_string()),
        "h3 tag missing"
    );

    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    render(&tab, "```rust\nfn main() {}\n```\n\nUse `let` here.\n");
    // The block is tracked as one contiguous range for the
    // backing panel painter.
    assert_eq!(tab.codeblock_ranges.borrow().len(), 1);
    let t = rendered_text(&tab);
    assert!(t.contains("fn main() {}"), "fenced code missing: {t}");
    assert!(t.contains("let"), "inline code missing: {t}");
    let off = t.find("fn main").unwrap() as i32;
    assert!(
        tag_names_at(&tab, off).contains(&"codeblock".to_string()),
        "codeblock tag missing: {:?}",
        tag_names_at(&tab, off)
    );
    let ioff = t.find("let").unwrap() as i32;
    assert!(
        tag_names_at(&tab, ioff).contains(&"code".to_string()),
        "inline code tag missing: {:?}",
        tag_names_at(&tab, ioff)
    );

    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    render(
        &tab,
        "> quoted words\n\n[Example](https://example.com) and *italic* text.\n",
    );
    let t = rendered_text(&tab);
    assert!(t.contains("quoted words"), "quote missing: {t}");
    assert!(t.contains("Example"), "link text missing: {t}");
    assert!(t.contains("italic"), "emphasis missing: {t}");
    let off = t.find("quoted").unwrap() as i32;
    assert!(
        tag_names_at(&tab, off).contains(&"quote".to_string()),
        "quote tag missing: {:?}",
        tag_names_at(&tab, off)
    );
    let loff = t.find("Example").unwrap() as i32;
    assert!(
        tag_names_at(&tab, loff).contains(&"link".to_string()),
        "link tag missing: {:?}",
        tag_names_at(&tab, loff)
    );
    let ranges = tab.link_ranges.borrow();
    assert_eq!(ranges.len(), 1);
    assert_eq!(ranges[0].2, "https://example.com");
    assert_eq!(
        link_at_offset(&ranges, loff),
        Some("https://example.com".to_string())
    );
    assert_eq!(link_at_offset(&ranges, ranges[0].0 - 1), None);
}

#[gtk::test]
fn quote_containers_have_depth_tags_and_geometry() {
    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    tab.container
        .size_allocate(&gtk::gdk::Rectangle::new(0, 0, 480, 300), -1);
    render(
        &tab,
        "> [outer](https://example.com)\n>\n> > inner\n>\n> outer again\n",
    );
    let context = glib::MainContext::default();
    for _ in 0..60 {
        context.iteration(false);
    }
    let ranges = tab.quote_ranges.borrow().clone();
    assert_eq!(ranges.len(), 2, "quote ranges: {ranges:?}");
    assert!(ranges.iter().any(|range| range.depth == 1));
    assert!(ranges.iter().any(|range| range.depth == 2));

    let text = rendered_text(&tab);
    let outer_offset = text.find("outer").unwrap() as i32;
    let inner_offset = text.find("inner").unwrap() as i32;
    assert!(tag_names_at(&tab, outer_offset).contains(&"quote-1".to_string()));
    assert!(tag_names_at(&tab, outer_offset).contains(&"link".to_string()));
    assert!(tag_names_at(&tab, inner_offset).contains(&"quote-2".to_string()));
    assert_eq!(tab.link_ranges.borrow().len(), 1);
    assert_eq!(
        tab.link_ranges.borrow()[0].2,
        "https://example.com".to_string()
    );
    let quote_tag = tab.buffer.tag_table().lookup("quote").unwrap();
    assert_ne!(
        quote_tag.property::<pango::Style>("style"),
        pango::Style::Italic
    );

    let range = ranges.iter().find(|range| range.depth == 1).unwrap();
    let rect = PreviewDecorationLayout::quote_bar(
        &tab.view,
        &tab.backing,
        range,
        test_model(13.0).quote_indent_unit(),
        test_model(13.0).quote_bar_width(),
    )
    .expect("quote bar geometry");
    assert!(rect.height > 0.0 && rect.width > 0.0);
    let old_margin = tab
        .buffer
        .tag_table()
        .lookup("quote-1")
        .unwrap()
        .property::<i32>("left-margin");
    let old_width = rect.width;

    tab.set_typography(&test_model(20.0));
    for _ in 0..20 {
        context.iteration(false);
    }
    let new_margin = tab
        .buffer
        .tag_table()
        .lookup("quote-1")
        .unwrap()
        .property::<i32>("left-margin");
    assert!(new_margin > old_margin);
    let new_rect = PreviewDecorationLayout::quote_bar(
        &tab.view,
        &tab.backing,
        range,
        test_model(20.0).quote_indent_unit(),
        test_model(20.0).quote_bar_width(),
    )
    .expect("zoomed quote bar geometry");
    assert!(new_rect.width > old_width);
}

#[gtk::test]
fn code_panel_geometry() {
    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    // No window: allocate explicitly and wait for the geometry
    // instead of relying on a fixed iteration count under load.
    tab.container
        .size_allocate(&gtk::gdk::Rectangle::new(0, 0, 480, 240), -1);
    render(&tab, "```rust\n```\n");
    let context = glib::MainContext::default();
    let ranges = tab.codeblock_ranges.borrow().clone();
    assert_eq!(ranges.len(), 1);
    let (start, end) = ranges[0];
    assert_eq!(start, end, "empty fence should have a zero-width range");
    let mut panel = None;
    for _ in 0..100 {
        context.iteration(false);
        panel = PreviewDecorationLayout::code_panel(
            &tab.view,
            &tab.backing,
            start,
            end,
            CODE_PANEL_VERTICAL_PADDING,
        );
        if panel.is_some() {
            break;
        }
    }
    let panel = panel.expect("empty code panel geometry");
    assert!(panel.height > 0.0);

    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    // No window: `set_size_request` is a floor, not a cap, and a
    // presented window takes the long line's natural size. Allocate
    // the container explicitly so the wrap is deterministic.
    tab.container
        .size_allocate(&gtk::gdk::Rectangle::new(0, 0, 320, 240), -1);
    render(
            &tab,
            "```text\nthis is a deliberately long code line that must wrap across several display lines in a narrow preview\n```\n",
        );
    let context = glib::MainContext::default();
    for _ in 0..100 {
        context.iteration(false);
    }

    let ranges = tab.codeblock_ranges.borrow().clone();
    assert_eq!(ranges.len(), 1);
    let (start, end) = ranges[0];
    let buffer = tab.buffer.clone();
    let first = buffer.iter_at_offset(start);
    let mut last = buffer.iter_at_offset(end - 1);
    if last.ends_line() && last.offset() > start {
        last.backward_char();
    }
    let (first_y, _) = PreviewDecorationLayout::display_line_y_range(&tab.view, &first);
    let (last_y, last_height) = PreviewDecorationLayout::display_line_y_range(&tab.view, &last);
    assert!(
        last_y > first_y,
        "long code line did not wrap: width={} first_y={first_y} last_y={last_y} text={:?}",
        tab.view.width(),
        rendered_text(&tab)
    );
    let panel = PreviewDecorationLayout::code_panel(
        &tab.view,
        &tab.backing,
        start,
        end,
        CODE_PANEL_VERTICAL_PADDING,
    )
    .expect("wrapped code panel geometry");
    let expected_height =
        (last_y + last_height - first_y) as f64 + 2.0 * CODE_PANEL_VERTICAL_PADDING;
    assert!(
        (panel.height - expected_height).abs() <= 2.0,
        "wrapped panel height={} expected={expected_height}",
        panel.height
    );

    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    tab.container
        .size_allocate(&gtk::gdk::Rectangle::new(0, 0, 800, 640), -1);
    render(
            &tab,
            "```text\nthis is a deliberately long code line that should wrap across several display lines when the preview pane is narrow\n```\n",
        );
    tab.container
        .size_allocate(&gtk::gdk::Rectangle::new(0, 0, 508, 640), -1);
    let context = glib::MainContext::default();
    for _ in 0..100 {
        context.iteration(false);
    }
    let ranges = tab.codeblock_ranges.borrow().clone();
    let (start, end) = ranges[0];
    let first = tab.buffer.iter_at_offset(start);
    let mut last = tab.buffer.iter_at_offset(end - 1);
    if last.ends_line() && last.offset() > start {
        last.backward_char();
    }
    let (first_y, _) = PreviewDecorationLayout::display_line_y_range(&tab.view, &first);
    let (last_y, _) = PreviewDecorationLayout::display_line_y_range(&tab.view, &last);
    assert!(
        tab.view.width() <= tab.container.width(),
        "code view exceeded its container: view={} container={}",
        tab.view.width(),
        tab.container.width()
    );
    assert!(
        last_y > first_y,
        "long code line did not wrap: view={} scrolled={} first_y={first_y} last_y={last_y}",
        tab.view.width(),
        tab.scrolled.width()
    );
}

#[gtk::test]
fn table_layout() {
    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    tab.container
        .size_allocate(&gtk::gdk::Rectangle::new(0, 0, 800, 640), -1);
    render(
            &tab,
            "| Language | Choice | Why |\n|---|---|---|\n| Rust | Native | Fast and small |\n| GTK | Native | System theme |\n",
        );

    // Simulate the stale child allocation caused by an anchored table:
    // the outer container is narrow, but the view and scrolled parent
    // still report the old wide allocation.
    tab.container
        .size_allocate(&gtk::gdk::Rectangle::new(0, 0, 508, 640), -1);
    tab.scrolled
        .size_allocate(&gtk::gdk::Rectangle::new(0, 0, 800, 640), -1);
    tab.view
        .size_allocate(&gtk::gdk::Rectangle::new(0, 0, 800, 640), -1);
    tab.backing
        .size_allocate(&gtk::gdk::Rectangle::new(0, 0, 508, 640), -1);
    sync_table_widths(&tab.view, &tab.table_grids);

    let grids = tab.table_grids.borrow().clone();
    let grid = &grids[0];
    let available = table_width(&tab.view);
    assert_eq!(allocated_text_width(&tab.view), tab.container.width());
    assert_eq!(available, 436);
    assert!(
        grid.width_request() <= available,
        "table request exceeds outer allocation: request={} available={available}",
        grid.width_request()
    );
    assert_eq!(tab.scrolled.min_content_width(), 1);
    assert!(!tab.scrolled.propagates_natural_width());
    assert!(grid_labels(grid)
        .iter()
        .all(|label| label.width_chars() == 1));

    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    let window = gtk::Window::new();
    window.set_child(Some(&tab.container));
    window.present();
    let context = glib::MainContext::default();
    for _ in 0..20 {
        context.iteration(false);
    }
    render(
            &tab,
            "| Layer | Choice | Why |\n|---|---|---|\n| Language | Rust (stable, 1.100) | Single fast binary, no runtime, good regex ecosystem. |\n| GUI toolkit | GTK4 via gtk4 (gtk4-rs) | Native on Arch, Wayland+X11. No Electron/CEF. |\n",
        );
    for _ in 0..20 {
        context.iteration(false);
    }
    let grids = tab.table_grids.borrow().clone();
    assert_eq!(grids.len(), 1);
    let grid = grids[0].clone();
    let expected_width = table_width(&tab.view);
    assert_eq!(grid.width_request(), expected_width);
    let labels = grid_labels(&grid);
    assert_eq!(labels.len(), 9);
    assert!(labels.iter().all(|label| label.wraps()));
    assert!(labels.iter().all(|label| label.is_selectable()));
    assert!(labels[0].has_css_class("preview-table-header"));
    assert!(labels[0].has_css_class("preview-table-top-left"));
    assert!(labels[2].has_css_class("preview-table-top-right"));
    assert!(labels[6].has_css_class("preview-table-bottom-left"));
    assert!(labels[8].has_css_class("preview-table-bottom-right"));
    let old_size = table_label_size(&labels[0]);
    assert_eq!(
        old_size,
        test_model(13.0).description(FontRole::Preview, 1.0).size()
    );
    assert!(labels
        .iter()
        .all(|label| table_padding_top(label) == test_model(13.0).table_padding().0));
    tab.set_typography(&test_model(18.0));
    assert!(table_label_size(&labels[0]) > old_size);
    for _ in 0..20 {
        context.iteration(false);
    }
    assert!(labels
        .iter()
        .all(|label| table_padding_top(label) == test_model(18.0).table_padding().0));
    tab.sync_table_widths();
    assert!(
        grid.width_request() < 0,
        "reparent reset should clear the old minimum"
    );
    std::thread::sleep(std::time::Duration::from_millis(60));
    for _ in 0..20 {
        context.iteration(false);
    }
    assert!(
        grid.width_request() > 0,
        "reparent sync should restore a width"
    );
    render(&tab, "No table now.\n");
    assert!(tab.table_grids.borrow().is_empty());
    assert!(grid.parent().is_none(), "old grid should be detached");
}

#[gtk::test]
fn long_preview_scrolls_with_backing_in_place() {
    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    let markdown = (0..120)
        .map(|i| format!("Paragraph {i} with enough text to lay out several lines.\n\n"))
        .collect::<String>();
    render(&tab, &markdown);
    let window = gtk::Window::new();
    window.set_default_size(480, 240);
    window.set_child(Some(&tab.container));
    window.present();
    let context = glib::MainContext::default();
    for _ in 0..20 {
        context.iteration(false);
    }

    // A GtkOverlay is not GtkScrollable. Keeping the TextView as
    // the direct child is what gives ScrolledWindow a real range.
    assert!(tab.scrolled.child().is_some_and(|child| {
        child.as_ptr() == tab.view.clone().upcast::<gtk::Widget>().as_ptr()
    }));
    let adjustment = tab.scrolled.vadjustment();
    assert!(adjustment.page_size() > 0.0);
    assert!(
        adjustment.upper() > adjustment.page_size(),
        "long preview has no scrollable range: upper={}, page={}",
        adjustment.upper(),
        adjustment.page_size()
    );
    adjustment.set_value(0.0);
    let before = adjustment.value();
    adjustment.set_value(adjustment.upper());
    assert!(
        adjustment.value() > before,
        "vertical adjustment did not move"
    );
}

#[gtk::test]
fn link_click_hit_testing() {
    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    render(&tab, "[Example](https://example.com)\n");
    let window = gtk::Window::new();
    window.set_child(Some(&tab.container));
    window.present();
    let context = glib::MainContext::default();
    for _ in 0..20 {
        context.iteration(false);
    }

    let controllers = tab.container.observe_controllers();
    let gesture = (0..controllers.n_items()).find_map(|index| {
        controllers
            .item(index)
            .and_then(|object| object.downcast::<gtk::GestureClick>().ok())
    });
    let gesture = gesture.expect("link click controller");
    assert_eq!(gesture.propagation_phase(), gtk::PropagationPhase::Capture);

    let point = preview_point_for_offset(&tab, 2);
    let offset = preview_offset_at_location(
        &tab.view,
        &tab.container,
        point.x() as f64,
        point.y() as f64,
    );
    assert_eq!(offset, Some(2));
    assert_eq!(
        link_at_offset(&tab.link_ranges.borrow(), offset.unwrap()),
        Some("https://example.com".to_string())
    );

    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    let markdown = format!(
        "{}\n[Example](https://example.com)\n",
        (0..80)
            .map(|i| format!("Paragraph {i} with enough text to lay out several lines.\n\n"))
            .collect::<String>()
    );
    render(&tab, &markdown);
    let window = gtk::Window::new();
    window.set_default_size(480, 240);
    window.set_child(Some(&tab.container));
    window.present();
    let context = glib::MainContext::default();
    let drain = || {
        for _ in 0..40 {
            context.iteration(false);
        }
    };
    drain();
    let link_offset = tab.link_ranges.borrow()[0].0 + 2;
    let iter = tab.buffer.iter_at_offset(link_offset);
    let location = tab.view.iter_location(&iter);
    let adjustment = tab.scrolled.vadjustment();
    let lower = adjustment.lower();
    let upper = (adjustment.upper() - adjustment.page_size()).max(lower);
    adjustment.set_value((location.y() as f64).clamp(lower, upper));
    drain();
    assert!(adjustment.value() > 0.0);
    let point = preview_point_for_offset(&tab, link_offset);
    let offset = preview_offset_at_location(
        &tab.view,
        &tab.container,
        point.x() as f64,
        point.y() as f64,
    );
    assert_eq!(offset, Some(link_offset));
    assert_eq!(
        link_at_offset(&tab.link_ranges.borrow(), offset.unwrap()),
        Some("https://example.com".to_string())
    );
}

#[gtk::test]
fn decoration_layout() {
    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    let markdown = format!(
        "```rust\nlet x = 1;\nlet y = 2;\n```\n\n---\n\n{}",
        (0..120)
            .map(|i| format!("Paragraph {i} with enough text to lay out several lines.\n\n"))
            .collect::<String>()
    );
    render(&tab, &markdown);
    let window = gtk::Window::new();
    window.set_default_size(480, 240);
    window.set_child(Some(&tab.container));
    window.present();
    let context = glib::MainContext::default();
    let drain = || {
        for _ in 0..30 {
            context.iteration(false);
        }
    };
    drain();

    let adjustment = tab.scrolled.vadjustment();
    assert!(adjustment.upper() > adjustment.page_size());
    adjustment.set_value(0.0);
    drain();
    let ranges = tab.codeblock_ranges.borrow().clone();
    let rules = tab.rule_offsets.borrow().clone();
    assert_eq!(ranges.len(), 1);
    assert_eq!(rules.len(), 1);
    let (start, end) = ranges[0];
    let before_value = adjustment.value();
    let before_panel = PreviewDecorationLayout::code_panel(
        &tab.view,
        &tab.backing,
        start,
        end,
        CODE_PANEL_VERTICAL_PADDING,
    )
    .expect("code panel geometry");
    let before_rule = PreviewDecorationLayout::rule_center(&tab.view, &tab.backing, rules[0])
        .expect("rule geometry");
    let first = tab.buffer.iter_at_offset(start);
    let mut last = tab.buffer.iter_at_offset(end - 1);
    if last.ends_line() && last.offset() > start {
        last.backward_char();
    }
    let (first_y, _) = PreviewDecorationLayout::display_line_y_range(&tab.view, &first);
    let (last_y, last_height) = PreviewDecorationLayout::display_line_y_range(&tab.view, &last);
    let expected_height =
        (last_y + last_height - first_y) as f64 + 2.0 * CODE_PANEL_VERTICAL_PADDING;
    assert!(
            (before_panel.height - expected_height).abs() <= 2.0,
            "multi-line panel does not cover both display lines: {:?}, expected height {expected_height}",
            before_panel
        );

    let target = ((adjustment.upper() - adjustment.page_size()) / 2.0).max(0.0);
    adjustment.set_value(target);
    drain();
    let after_value = adjustment.value();
    assert!(after_value > before_value);
    let after_panel = PreviewDecorationLayout::code_panel(
        &tab.view,
        &tab.backing,
        start,
        end,
        CODE_PANEL_VERTICAL_PADDING,
    )
    .expect("scrolled code panel geometry");
    let after_rule = PreviewDecorationLayout::rule_center(&tab.view, &tab.backing, rules[0])
        .expect("scrolled rule geometry");

    // Buffer/document coordinates stay fixed; only the backing
    // widget coordinates change by the scroll delta.
    assert!(
            ((before_panel.y + before_value) - (after_panel.y + after_value)).abs() <= 2.0,
            "panel drifted: before={before_panel:?}, after={after_panel:?}, scroll={before_value}->{after_value}"
        );
    assert!(
            ((before_rule + before_value) - (after_rule + after_value)).abs() <= 2.0,
            "rule drifted: before={before_rule}, after={after_rule}, scroll={before_value}->{after_value}"
        );

    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    let window = gtk::Window::new();
    window.set_default_size(320, 240);
    window.set_child(Some(&tab.container));
    window.present();
    render(&tab, "```text\ncode\n```\n\n---\n");
    let context = glib::MainContext::default();
    let drain = || {
        for _ in 0..40 {
            context.iteration(false);
        }
    };
    drain();

    // Simulate the stale child allocation that can occur while a
    // split is being reparented. The parent remains the authority.
    // Allocate the parent explicitly too: relying on the harness
    // window's allocation made this test fail whenever the
    // environment allocated wider than 600 px.
    tab.scrolled
        .size_allocate(&gtk::gdk::Rectangle::new(0, 0, 300, 240), -1);
    tab.view
        .size_allocate(&gtk::gdk::Rectangle::new(0, 0, 600, 240), -1);
    let backing_width = tab.backing.width();
    assert!(backing_width > 0);
    assert!(
        tab.view.width() > tab.scrolled.width(),
        "test setup did not create a stale child allocation: view={} parent={}",
        tab.view.width(),
        tab.scrolled.width()
    );
    let (_, right) =
        PreviewDecorationLayout::text_column(&tab.view, &tab.backing).expect("decoration column");
    assert!(
        right <= backing_width as f64 + 1.0,
        "column exceeds allocation: view={} parent={} backing={backing_width} right={right}",
        tab.view.width(),
        tab.scrolled.width()
    );
}

#[gtk::test]
fn images_keep_aspect_ratio_and_hide_alt_text() {
    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    let window = gtk::Window::new();
    window.set_default_size(800, 900);
    window.set_child(Some(&tab.container));
    window.present();
    let image = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("demo.png");
    render(
        &tab,
        &format!("Before\n\n![Demo]({})\n\nAfter\n", image.display()),
    );
    let context = glib::MainContext::default();
    for _ in 0..100 {
        context.iteration(false);
    }

    assert!(!rendered_text(&tab).contains("Demo"));
    let picture = tab
        .view
        .first_child()
        .and_then(|child| child.downcast::<gtk::Picture>().ok())
        .expect("anchored image should be a GtkPicture");
    let paintable = picture.paintable().expect("image paintable");
    let expected_width = paintable.intrinsic_width().min(IMAGE_MAX_WIDTH_PX);
    let expected_height = (paintable.intrinsic_height() as f64 * expected_width as f64
        / paintable.intrinsic_width() as f64)
        .round() as i32;
    assert_eq!(picture.width(), expected_width);
    assert_eq!(picture.height(), expected_height);
    assert_eq!(picture.alternative_text().as_deref(), Some("Demo"));

    let anchor_offset = (0..tab.buffer.char_count())
        .find(|offset| tab.buffer.iter_at_offset(*offset).child_anchor().is_some())
        .expect("image child anchor");
    let line_height = tab
        .view
        .line_yrange(&tab.buffer.iter_at_offset(anchor_offset))
        .1;
    assert!(
        (line_height - expected_height).abs() <= 2,
        "image line should not add letterbox space: line={line_height}, picture={expected_height}"
    );

    // `rendered_text` omits the child anchor, so account for it when
    // translating the text offsets back to buffer offsets.
    let text = rendered_text(&tab);
    let buffer_offset = |needle: &str| {
        let offset = text.find(needle).unwrap() as i32;
        if offset >= anchor_offset {
            offset + 1
        } else {
            offset
        }
    };
    let top_line = tab
        .view
        .line_yrange(&tab.buffer.iter_at_offset(buffer_offset("Before")));
    let image_line = tab
        .view
        .line_yrange(&tab.buffer.iter_at_offset(anchor_offset));
    let bottom_line = tab
        .view
        .line_yrange(&tab.buffer.iter_at_offset(buffer_offset("After")));
    let top_gap = image_line.0 - (top_line.0 + top_line.1);
    let bottom_gap = bottom_line.0 - (image_line.0 + image_line.1);
    assert!(
        (top_gap - bottom_gap).abs() <= 2,
        "image should have symmetric paragraph spacing: top={top_gap}, bottom={bottom_gap}"
    );
}

#[gtk::test]
fn hand_built_image_batch_keeps_line_break() {
    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    let image = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("demo.png");
    let batch = RenderBatch::from_ops(vec![
        RenderOp::Image {
            url: image.display().to_string(),
            alt: "Demo".into(),
        },
        RenderOp::Text {
            text: "After".into(),
            tags: vec!["body".into()],
        },
    ]);
    apply(&tab, &batch);
    assert!(
        rendered_text(&tab).ends_with("\nAfter"),
        "hand-built image batch should retain its line break"
    );
}

#[test]
fn image_cache_is_capped() {
    let mut cache = initialxy_text::preview_view::ImageCache::new();
    for i in 0..(initialxy_text::preview_view::IMAGE_CACHE_CAP + 5) {
        initialxy_text::preview_view::insert_image_cache(
            &mut cache,
            PathBuf::from(format!("/tmp/img-{i}.png")),
            None,
            None,
        );
    }
    assert_eq!(cache.len(), initialxy_text::preview_view::IMAGE_CACHE_CAP);
    // Re-inserting an existing entry does not evict others.
    let existing = cache.keys().next().unwrap().clone();
    initialxy_text::preview_view::insert_image_cache(&mut cache, existing, None, None);
    assert_eq!(cache.len(), initialxy_text::preview_view::IMAGE_CACHE_CAP);
}

#[gtk::test]
fn reparent_preserves_preview_links_tables_and_selection() {
    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    render(
        &tab,
        "| A | B |\n|---|---|\n| one | two |\n\n[Example](https://example.com)\n",
    );
    let first = gtk::Window::new();
    first.set_default_size(480, 240);
    first.set_child(Some(&tab.container));
    first.present();
    let context = glib::MainContext::default();
    let drain = || {
        for _ in 0..60 {
            context.iteration(false);
        }
    };
    drain();

    let original_text = rendered_text(&tab);
    let link = tab.link_ranges.borrow()[0].clone();
    let link_offset = link.0 + 2;
    let expected_url = link.2.clone();
    let grid = tab.table_grids.borrow()[0].clone();

    // Move the complete preview widget, as PaneView does during a
    // split/reparent, and let the table's generation-checked sync run.
    tab.container.unparent();
    let second = gtk::Window::new();
    second.set_default_size(320, 240);
    second.set_child(Some(&tab.container));
    second.present();
    // Force the narrow allocation: the window otherwise takes its
    // natural size, so the shrink the test exercises would not
    // happen.
    tab.container
        .size_allocate(&gtk::gdk::Rectangle::new(0, 0, 320, 240), -1);
    // The sync applies the new allocation via a 50 ms timeout, and
    // the view's allocation may still be settling when it fires.
    // Wait for the two to converge instead of asserting after a
    // fixed sleep; re-sync only if a stale width was applied.
    tab.sync_table_widths();
    let mut converged = false;
    let mut stale_applications = 0;
    for _ in 0..300 {
        for _ in 0..5 {
            context.iteration(false);
        }
        std::thread::sleep(Duration::from_millis(10));
        if grid.width_request() > 0 && grid.width_request() == table_width(&tab.view) {
            converged = true;
            break;
        }
        if grid.width_request() > 0 {
            stale_applications += 1;
            if stale_applications == 2 {
                tab.sync_table_widths();
                stale_applications = 0;
            }
        }
    }
    assert!(
        converged,
        "table width never converged: grid={}, table={}",
        grid.width_request(),
        table_width(&tab.view)
    );

    assert_eq!(rendered_text(&tab), original_text);
    assert!(grid.parent().is_some(), "table anchor was lost");

    let point = preview_point_for_offset(&tab, link_offset);
    let offset = preview_offset_at_location(
        &tab.view,
        &tab.container,
        point.x() as f64,
        point.y() as f64,
    );
    assert_eq!(offset, Some(link_offset));
    assert_eq!(
        link_at_offset(&tab.link_ranges.borrow(), offset.unwrap()),
        Some(expected_url)
    );

    // Native selection still operates on the unchanged text buffer.
    let start = tab.buffer.iter_at_offset(link.0);
    let end = tab.buffer.iter_at_offset(link.0 + 5);
    tab.buffer.select_range(&start, &end);
    let (start, end) = tab.buffer.selection_bounds().expect("selection");
    assert_eq!(tab.buffer.text(&start, &end, false), "Examp");
}

#[gtk::test]
fn refresh_preserves_scroll() {
    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    let paragraphs = |start: i32, end: i32| {
        (start..end)
            .map(|i| format!("Paragraph {i} with enough text to lay out several lines.\n\n"))
            .collect::<String>()
    };
    let markdown = format!(
        "{}\n```rust\nlet target = 42;\nlet other = 43;\n```\n\n{}",
        paragraphs(0, 80),
        paragraphs(100, 180)
    );
    // No window: a presented window takes its natural size, which
    // can change between capture and restore and re-wrap the lines
    // between the anchor and the target. Allocate the container
    // explicitly instead, which is deterministic.
    let pin = || {
        tab.container
            .size_allocate(&gtk::gdk::Rectangle::new(0, 0, 480, 240), -1)
    };
    render(&tab, &markdown);
    pin();
    let context = glib::MainContext::default();
    let drain = || {
        for _ in 0..60 {
            context.iteration(false);
        }
    };
    drain();
    let adjustment = tab.scrolled.vadjustment();
    assert!(adjustment.upper() > adjustment.page_size());
    let target_delta = |tab: &PreviewTab| {
        let text = rendered_text(tab);
        let offset = text.find("let target").unwrap() as i32;
        let iter = tab.buffer.iter_at_offset(offset);
        tab.view.iter_location(&iter).y() - tab.view.visible_rect().y()
    };
    // Measure only once the layout/scroll has stopped moving:
    // `set_value` animates and restores settle over several
    // dispatches, so a fixed-count drain can still catch the
    // viewport mid-flight.
    let stable_delta = |tab: &PreviewTab| -> i32 {
        let mut last = target_delta(tab);
        for _ in 0..300 {
            for _ in 0..5 {
                context.iteration(false);
            }
            std::thread::sleep(Duration::from_millis(10));
            let sample = target_delta(tab);
            if sample == last {
                return sample;
            }
            last = sample;
        }
        last
    };
    let target_offset = rendered_text(&tab).find("let target").unwrap() as i32;
    let target_y = tab
        .view
        .iter_location(&tab.buffer.iter_at_offset(target_offset))
        .y();
    let lower = adjustment.lower();
    let upper = (adjustment.upper() - adjustment.page_size()).max(lower);
    adjustment.set_value((target_y as f64).clamp(lower, upper));
    drain();
    let before = adjustment.value();
    let before_delta = stable_delta(&tab);
    assert!(before > 0.0);

    let edited = format!(
        "{}{}",
        "Inserted above the viewport.\n\n".repeat(8),
        markdown
    );
    render(&tab, &edited);
    pin();
    drain();
    let after_delta = stable_delta(&tab);
    assert!(
        (after_delta - before_delta).abs() <= 4,
        "insertion above viewport moved anchor: before={before_delta}, after={after_delta}"
    );
    assert!(
        adjustment.value() > before,
        "anchored refresh should advance scroll for inserted content: before={before}, after={}",
        adjustment.value()
    );

    let before_zoom_delta = stable_delta(&tab);
    tab.set_typography(&test_model(18.0));
    pin();
    drain();
    let after_zoom_delta = stable_delta(&tab);
    assert!(
        (after_zoom_delta - before_zoom_delta).abs() <= 4,
        "zoom moved preview anchor: before={before_zoom_delta}, after={after_zoom_delta}"
    );

    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    let markdown = (0..120)
        .map(|i| format!("Paragraph {i} with enough text to lay out several lines.\n\n"))
        .collect::<String>();
    render(&tab, &markdown);
    // No window: see phase 1 — explicit allocation keeps the
    // geometry deterministic.
    let pin = || {
        tab.container
            .size_allocate(&gtk::gdk::Rectangle::new(0, 0, 480, 240), -1)
    };
    pin();
    let context = glib::MainContext::default();
    let drain = || {
        for _ in 0..40 {
            context.iteration(false);
        }
    };
    drain();
    let adjustment = tab.scrolled.vadjustment();
    assert!(adjustment.upper() > adjustment.page_size());
    // `set_value` animates; measure only once the value stops
    // moving, or the assertions catch the scroll mid-flight.
    let stable_value = || -> f64 {
        let mut last = adjustment.value();
        for _ in 0..300 {
            for _ in 0..5 {
                context.iteration(false);
            }
            std::thread::sleep(Duration::from_millis(10));
            let sample = adjustment.value();
            if sample == last {
                return sample;
            }
            last = sample;
        }
        last
    };
    adjustment.set_value((adjustment.upper() - adjustment.page_size()) / 2.0);
    drain();
    let before = stable_value();
    let visible_before = tab.view.visible_rect().y();
    assert!(before > 0.0);

    render(&tab, &markdown);
    pin();
    drain();
    let after = stable_value();
    assert!(
        (after - before).abs() <= 3.0,
        "refresh reset scroll: before={before}, after={after}"
    );
    assert!(
        (tab.view.visible_rect().y() - visible_before).abs() <= 3,
        "refresh moved visible buffer anchor: before={visible_before}, after={}",
        tab.view.visible_rect().y()
    );

    // Appending after the viewport must not move the anchor.
    let appended = format!("{markdown}Appended paragraph after the viewport.\n\n");
    render(&tab, &appended);
    pin();
    drain();
    let appended_value = stable_value();
    assert!(
        (appended_value - after).abs() <= 3.0,
        "later edit moved scroll: before={after}, after={appended_value}"
    );

    // Simulate a scroll arriving while a parse is pending: no main
    // context iteration occurs between setting the adjustment and
    // applying the next snapshot.
    let target = ((adjustment.upper() - adjustment.page_size()) / 3.0).max(0.0);
    adjustment.set_value(target);
    let expected = adjustment.value();
    render(&tab, &appended);
    drain();
    assert!(
        (adjustment.value() - expected).abs() <= 3.0,
        "pending-parse scroll was overwritten: expected={expected}, after={}",
        adjustment.value()
    );

    // A user scroll after the snapshot is applied must win over the
    // deferred restore for that snapshot. Emit GTK's native keybinding
    // notification, then set the resulting nonzero test position.
    render(&tab, &appended);
    tab.scrolled
        .emit_scroll_child(gtk::ScrollType::PageForward, false);
    let user_target = ((adjustment.upper() - adjustment.page_size()) / 4.0).max(0.0);
    adjustment.set_value(user_target);
    let user_expected = adjustment.value();
    drain();
    assert!(
        (adjustment.value() - user_expected).abs() <= 3.0,
        "newer user scroll was overwritten: expected={user_expected}, after={}",
        adjustment.value()
    );

    render(&tab, &appended);
    tab.scrolled
        .emit_scroll_child(gtk::ScrollType::Start, false);
    adjustment.set_value(0.0);
    drain();
    assert!(
        adjustment.value().abs() <= 0.5,
        "newer keyboard scroll to top was overwritten: after={}",
        adjustment.value()
    );
    // Every render blanks the view until its restore lands; the
    // epoch-bail paths must unblank too.
    assert_eq!(tab.view.opacity(), 1.0);
    assert_eq!(tab.backing.opacity(), 1.0);
}

#[gtk::test]
fn refresh_preserves_native_anchors_and_unicode_offsets() {
    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    let image = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("demo.png");
    let markdown = format!(
        "| A | B |\n|---|---|\n| one | two |\n\n![pixel]({})\n\n[Example](https://example.com)\n",
        image.display()
    );
    render(&tab, &markdown);
    let anchors = |tab: &PreviewTab| {
        (0..tab.buffer.char_count())
            .filter(|offset| tab.buffer.iter_at_offset(*offset).child_anchor().is_some())
            .count()
    };
    assert_eq!(anchors(&tab), 2);
    assert_eq!(tab.table_grids.borrow().len(), 1);

    render(&tab, &format!("É🙂 inserted above.\n\n{markdown}"));
    assert_eq!(anchors(&tab), 2, "native anchors were duplicated or lost");
    assert_eq!(tab.table_grids.borrow().len(), 1, "old table leaked");
    let start = tab.buffer.start_iter();
    let end = tab.buffer.end_iter();
    let text = tab.buffer.text(&start, &end, false);
    assert!(text.starts_with("É🙂 inserted above."));
    let offset = text.find("Example").unwrap() as i32;
    assert_eq!(
        link_at_offset(&tab.link_ranges.borrow(), offset),
        Some("https://example.com".to_string())
    );
}

#[gtk::test]
fn refresh_does_not_blank_during_restore() {
    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    let markdown = (0..120)
        .map(|i| format!("Paragraph {i} with enough text to lay out several lines.\n\n"))
        .collect::<String>();
    let pin = || {
        tab.container
            .size_allocate(&gtk::gdk::Rectangle::new(0, 0, 480, 240), -1)
    };
    pin();
    render(&tab, &markdown);
    let context = glib::MainContext::default();
    let drain = || {
        for _ in 0..60 {
            context.iteration(false);
        }
    };
    drain();

    let adjustment = tab.scrolled.vadjustment();
    assert!(adjustment.upper() > adjustment.page_size());
    let target = ((adjustment.upper() - adjustment.page_size()) / 2.0).max(0.0);
    adjustment.set_value(target);
    drain();
    assert!(adjustment.value() > 0.0);

    let edited = format!(
        "{}{}",
        "Inserted above the viewport.\n\n".repeat(8),
        markdown
    );
    render(&tab, &edited);
    pin();
    assert_eq!(tab.view.opacity(), 1.0, "refresh blanked the text view");
    assert_eq!(tab.backing.opacity(), 1.0, "refresh blanked the backing");

    // The previous implementation kept both layers at opacity zero
    // throughout the deferred layout/restore sequence.
    for _ in 0..60 {
        context.iteration(false);
        assert_eq!(tab.view.opacity(), 1.0);
        assert_eq!(tab.backing.opacity(), 1.0);
    }
}

#[test]
fn classify_preview_link() {
    use initialxy_text::preview_view::{classify_preview_link, PreviewLinkTarget};
    let source = PathBuf::from("/repo/docs/guide.md");
    for (dest, expected) in [
        // Web / protocol destinations stay external.
        (
            "https://google.com",
            PreviewLinkTarget::External("https://google.com".into()),
        ),
        (
            "http://example.com/a?b=1#frag",
            PreviewLinkTarget::External("http://example.com/a?b=1#frag".into()),
        ),
        (
            "mailto:someone@example.com",
            PreviewLinkTarget::External("mailto:someone@example.com".into()),
        ),
        (
            "//cdn.example.com/lib.js",
            PreviewLinkTarget::External("//cdn.example.com/lib.js".into()),
        ),
        // Relative paths resolve against the source directory, with
        // fragments, queries, dot segments, and percent-escapes handled.
        (
            "../AGENTS.md",
            PreviewLinkTarget::Internal(PathBuf::from("/repo/AGENTS.md")),
        ),
        (
            "./sibling.md",
            PreviewLinkTarget::Internal(PathBuf::from("/repo/docs/sibling.md")),
        ),
        (
            "sub/page.md#section",
            PreviewLinkTarget::Internal(PathBuf::from("/repo/docs/sub/page.md")),
        ),
        (
            "/abs/path.md?x=1#y",
            PreviewLinkTarget::Internal(PathBuf::from("/abs/path.md")),
        ),
        (
            "a/b/../../c.md",
            PreviewLinkTarget::Internal(PathBuf::from("/repo/docs/c.md")),
        ),
        (
            "my%20file.md",
            PreviewLinkTarget::Internal(PathBuf::from("/repo/docs/my file.md")),
        ),
        (
            "file:///abs/x.md",
            PreviewLinkTarget::Internal(PathBuf::from("/abs/x.md")),
        ),
        // Bare fragments and empty destinations are same-document anchors.
        ("#heading", PreviewLinkTarget::Anchor("heading".into())),
        ("", PreviewLinkTarget::Anchor(String::new())),
    ] {
        assert_eq!(
            classify_preview_link(dest, &source),
            expected,
            "dest {dest}"
        );
    }
}

#[gtk::test]
fn link_interactions() {
    use initialxy_text::preview_view::PreviewLinkTarget;
    use std::cell::RefCell;
    use std::rc::Rc;
    let tab = PreviewTab::new(PathBuf::from("/repo/docs/guide.md"), &test_model(13.0));
    let seen = Rc::new(RefCell::new(Vec::new()));
    let seen_handler = seen.clone();
    tab.set_link_handler(Rc::new(move |target| {
        seen_handler.borrow_mut().push(target);
    }));
    tab.activate_link("../AGENTS.md");
    tab.activate_link("https://google.com");
    tab.activate_link("#heading");
    assert_eq!(
        *seen.borrow(),
        vec![
            PreviewLinkTarget::Internal(PathBuf::from("/repo/AGENTS.md")),
            PreviewLinkTarget::External("https://google.com".to_string()),
        ],
        "same-document anchors must stay local instead of reaching the host handler"
    );

    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    render(&tab, "[Example](https://example.com) plain text\n");
    let window = gtk::Window::new();
    window.set_child(Some(&tab.container));
    window.present();
    let context = glib::MainContext::default();
    for _ in 0..20 {
        context.iteration(false);
    }
    let controllers = tab.container.observe_controllers();
    let motion = (0..controllers.n_items())
        .filter_map(|index| controllers.item(index))
        .find_map(|controller| controller.downcast::<gtk::EventControllerMotion>().ok())
        .expect("prose links must install the shared hover controller");
    let ranges = tab.link_ranges.borrow().clone();
    assert!(!ranges.is_empty(), "link ranges missing");

    let point = preview_point_for_offset(&tab, ranges[0].0 + 1);
    let x = point.x() as f64;
    let y = point.y() as f64;
    emit_enter(tab.container.upcast_ref(), x, y);
    let cursor_name = tab.view.cursor().and_then(|cursor| cursor.name());
    assert!(
        cursor_name
            .as_deref()
            .is_some_and(|name| name == "pointer" || name == "hand2"),
        "hand cursor expected over a prose link, got {cursor_name:?}"
    );

    let plain_point = preview_point_for_offset(&tab, ranges[0].1 + 2);
    let plain_x = plain_point.x() as f64;
    let plain_y = plain_point.y() as f64;
    emit_motion(tab.container.upcast_ref(), plain_x, plain_y);
    assert!(
        tab.view.cursor().is_none(),
        "default cursor expected off a prose link"
    );

    emit_motion(tab.container.upcast_ref(), x, y);
    motion.emit_by_name::<()>("leave", &[]);
    assert!(
        tab.view.cursor().is_none(),
        "default cursor expected after leaving the preview"
    );
}

#[gtk::test]
fn table_links_have_pango_spans_and_hit_testing() {
    use glib::translate::IntoGlib;
    use initialxy_text::preview_view::{table_link_at, TableLinkRange};

    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    render(&tab, "| H |\n|---|\n| [target](#target-heading) tail |\n");
    let grids = tab.table_grids.borrow().clone();
    let labels = grid_labels(&grids[0]);
    let label = labels
        .iter()
        .find(|label| label.text().contains("target"))
        .expect("linked table cell");
    let attributes = label.attributes().expect("cell attributes");
    let underline = attributes
        .iterator()
        .get(pango::AttrType::Underline)
        .and_then(|attr| {
            attr.downcast_ref::<pango::AttrInt>()
                .map(|attr| attr.value())
        });
    assert_eq!(underline, Some(pango::Underline::Single.into_glib()));

    let window = gtk::Window::new();
    window.set_child(Some(&tab.container));
    window.present();
    let context = glib::MainContext::default();
    for _ in 0..20 {
        context.iteration(false);
    }
    let ranges = vec![TableLinkRange {
        start: 0,
        end: "target".len(),
        url: "#target-heading".into(),
    }];
    let position = label.layout().index_to_pos(2);
    assert_eq!(
        table_link_at(label, &ranges, position.x(), position.y()),
        Some("#target-heading".into())
    );

    let controllers = label.observe_controllers();
    let motion = (0..controllers.n_items())
        .filter_map(|index| controllers.item(index))
        .find_map(|controller| controller.downcast::<gtk::EventControllerMotion>().ok())
        .expect("table links must install the shared hover controller");
    let x = position.x() as f64;
    let y = position.y() as f64;
    emit_enter(label.upcast_ref(), x, y);
    let cursor_name = label.cursor().and_then(|cursor| cursor.name());
    assert!(
        cursor_name
            .as_deref()
            .is_some_and(|name| name == "pointer" || name == "hand2"),
        "hand cursor expected over a table link, got {cursor_name:?}"
    );
    let plain_position = label.layout().index_to_pos((label.text().len() - 1) as i32);
    let plain_x = plain_position.x() as f64;
    let plain_y = plain_position.y() as f64;
    emit_motion(label.upcast_ref(), plain_x, plain_y);
    assert!(
        label.cursor().is_none(),
        "default cursor expected over plain table text"
    );

    emit_motion(label.upcast_ref(), x, y);
    motion.emit_by_name::<()>("leave", &[]);
    assert!(
        label.cursor().is_none(),
        "default cursor expected after leaving a table link"
    );
}

#[gtk::test]
fn same_document_anchor_scrolls_to_heading() {
    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    tab.set_link_handler(std::rc::Rc::new(
        |_: initialxy_text::preview_view::PreviewLinkTarget| {
            panic!("same-document anchors must not be routed through the host handler")
        },
    ));
    let markdown = format!(
        "# First\n\n{}\n# Target Heading\n\nTail\n",
        "paragraph\n\n".repeat(40)
    );
    render(&tab, &markdown);
    tab.container
        .size_allocate(&gtk::gdk::Rectangle::new(0, 0, 500, 300), -1);
    let context = glib::MainContext::default();
    for _ in 0..40 {
        context.iteration(false);
    }
    tab.activate_link("#target-heading");
    for _ in 0..40 {
        context.iteration(false);
    }
    assert!(
        tab.scrolled.vadjustment().value() > 0.0,
        "anchor did not scroll the preview"
    );
}

#[gtk::test]
fn quoted_heading_anchor_navigates() {
    let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), &test_model(13.0));
    let markdown = format!("{}> # Quoted Heading\n", "> paragraph\n>\n".repeat(40));
    render(&tab, &markdown);
    tab.container
        .size_allocate(&gtk::gdk::Rectangle::new(0, 0, 500, 300), -1);
    let context = glib::MainContext::default();
    for _ in 0..40 {
        context.iteration(false);
    }
    tab.activate_link("#quoted-heading");
    for _ in 0..60 {
        context.iteration(false);
    }
    assert!(
        tab.scrolled.vadjustment().value() > 0.0,
        "quoted heading anchor did not scroll"
    );
}

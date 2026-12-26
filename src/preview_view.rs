//! Native Markdown preview: typed Markdown -> GtkTextBuffer with tags.
//! No WebKit. Proportional prose, monospace code, native decorations, and
//! native table grids.

use crate::appearance::system_scheme as active_scheme;
use crate::document::BlockId;
use crate::preview::{RenderBatch, RenderOp};
use gtk::prelude::*;
use gtk4 as gtk;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

pub type ImageCache = HashMap<PathBuf, (Option<SystemTime>, Option<gtk::gdk::Texture>)>;
pub type LinkRange = (i32, i32, String);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RenderedBlockOffset {
    id: BlockId,
    start: i32,
    end: i32,
}

pub struct PreviewTab {
    pub view: gtk::TextView,
    pub scrolled: gtk::ScrolledWindow,
    /// Outer widget attached to the tab stack. It keeps the backing
    /// painter and the scrolled text view together when tabs move.
    pub container: gtk::Overlay,
    pub buffer: gtk::TextBuffer,
    pub find_tag: gtk::TextTag,
    pub current_tag: gtk::TextTag,
    pub source_path: PathBuf,
    /// True until the initial worker parse has been applied.
    pub loading: Cell<bool>,
    body_size: Cell<f64>,
    tags: PreviewTags,
    /// Decoded local images by path, keyed with their mtime so an
    /// unchanged image is never re-decoded on re-render.
    pub image_cache: RefCell<ImageCache>,
    /// Contiguous (start, end) buffer offsets of fenced code blocks.
    /// The backing drawing area paints a boxed panel behind each one;
    /// a `GtkTextTag` background only covers the text runs, so it
    /// cannot produce a real container.
    pub codeblock_ranges: Rc<RefCell<Vec<(i32, i32)>>>,
    /// Buffer offsets of the rule-owned newlines. A dedicated `rule`
    /// tag reserves layout spacing; the backing drawing area paints
    /// the line at the same display-line position.
    pub rule_offsets: Rc<RefCell<Vec<i32>>>,
    /// Backing layer under the (transparent) view: paints the scheme
    /// background plus the code-block boxes. Kept for redraws on
    /// buffer/zoom changes; scroll redraws are wired in `new`.
    pub backing: gtk::DrawingArea,
    /// Native table grids anchored in the text buffer. They are removed
    /// explicitly before each refresh so old cells cannot leak into the
    /// next document snapshot.
    pub table_grids: Rc<RefCell<Vec<gtk::Grid>>>,
    /// Shared preview stylesheet provider, retained for the tab's lifetime.
    _preview_css_provider: gtk::CssProvider,
    /// Shared table-padding provider; controller-created tabs use one
    /// provider because editor zoom is global. Standalone test tabs own theirs.
    table_css_provider: gtk::CssProvider,
    /// Rendered link text ranges and destinations, used for click
    /// hit-testing without changing the read-only text buffer.
    pub link_ranges: Rc<RefCell<Vec<LinkRange>>>,
    /// Buffer ranges for the most recently applied typed blocks. These
    /// are derived render state, replaced together on every refresh.
    rendered_block_offsets: Rc<RefCell<Vec<RenderedBlockOffset>>>,
    table_sync_generation: Rc<Cell<u64>>,
    /// Invalidates deferred scroll restoration when a newer render arrives.
    render_generation: Rc<Cell<u64>>,
    /// Native input notifications invalidate deferred scroll restoration.
    user_scroll_epoch: Rc<Cell<u64>>,
}

fn bump_user_scroll_epoch(epoch: &Rc<Cell<u64>>) {
    epoch.set(epoch.get().wrapping_add(1));
}

impl PreviewTab {
    /// `body_size` is the editor zoom (points); the preview body text
    /// uses exactly that size and the editor's style-scheme colors, so
    /// the two panes read as one document.
    #[cfg(test)]
    pub fn new(source_path: PathBuf, body_size: f64) -> Self {
        let provider = new_preview_css_provider();
        let table_provider = gtk::CssProvider::new();
        Self::new_with_css_provider(source_path, body_size, provider, table_provider)
    }

    /// Construct a preview with an already-installed shared CSS provider.
    /// The controller retains the same provider for all of its previews.
    pub(crate) fn new_with_css_provider(
        source_path: PathBuf,
        body_size: f64,
        preview_css_provider: gtk::CssProvider,
        table_css_provider: gtk::CssProvider,
    ) -> Self {
        let buffer = gtk::TextBuffer::new(None);
        let (find_tag, current_tag) = crate::find_tags::create(&buffer);
        let view = gtk::TextView::builder()
            .buffer(&buffer)
            .editable(false)
            .cursor_visible(false)
            .wrap_mode(gtk::WrapMode::WordChar)
            .left_margin(36)
            .right_margin(36)
            .top_margin(28)
            .bottom_margin(28)
            .vexpand(true)
            .hexpand(true)
            .build();
        // Create the tag table in the buffer (apply inserts by name).
        // Font metrics need the view's Pango context so body and code can
        // share a target line height despite using different families.
        let tags = make_tags(&buffer, body_size, &view);
        table_css_provider.load_from_string(&table_padding_css(body_size));
        let codeblock_ranges = Rc::new(RefCell::new(Vec::new()));
        let rule_offsets = Rc::new(RefCell::new(Vec::new()));
        view.add_css_class("preview-view");
        // Match the editor: foreground from the active GtkSourceView
        // style scheme (Adwaita / Adwaita-dark), not the plain GTK
        // theme colors a TextView would otherwise use. The background
        // is painted by the backing drawing area below so code blocks
        // can get a boxed panel behind the text.
        let backing = gtk::DrawingArea::builder()
            .hexpand(true)
            .vexpand(true)
            .can_target(false)
            .build();
        let draw_ranges = codeblock_ranges.clone();
        let draw_rules = rule_offsets.clone();
        let draw_view = view.downgrade();
        backing.set_draw_func(move |area, cr, width, height| {
            let Some(view) = draw_view.upgrade() else {
                return;
            };
            draw_backing(
                cr,
                &view,
                area,
                &draw_ranges.borrow(),
                &draw_rules.borrow(),
                width,
                height,
            );
        });
        // Redraw when the text moves under the boxes. Layout
        // settling is handled by the idle-deferred redraw in
        // `apply` (the first draw can run before the view has
        // positioned its lines). Weak references avoid keeping a
        // closed preview alive through the buffer/drawing callbacks.
        let redraw = backing.downgrade();
        buffer.connect_changed(move |_| {
            if let Some(backing) = redraw.upgrade() {
                backing.queue_draw();
            }
        });
        // The TextView must remain the direct child of the scrolled
        // window: GtkOverlay does not implement GtkScrollable, so
        // wrapping the view in one would prevent vertical scrolling.
        let scrolled = gtk::ScrolledWindow::builder()
            .child(&view)
            .vexpand(true)
            .hexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .max_content_width(640)
            .build();
        // Let the viewport shrink to its outer allocation even when an
        // anchored table or a long child requests a wider minimum. The
        // text view still owns wrapping and native vertical scrolling.
        scrolled.set_min_content_width(1);
        scrolled.set_propagate_natural_width(false);
        scrolled.add_css_class("preview-scroll");
        let user_scroll_epoch = Rc::new(Cell::<u64>::new(0));
        let scroll_controller =
            gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        scroll_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        let epoch = user_scroll_epoch.clone();
        scroll_controller.connect_scroll(move |_, _, _| {
            bump_user_scroll_epoch(&epoch);
            glib::Propagation::Proceed
        });
        scrolled.add_controller(scroll_controller);
        // Observe scrollbar presses without adding another gesture to the
        // text view, where it could compete with selection or link clicks.
        let scrollbar_epoch = user_scroll_epoch.clone();
        let scrollbar_handler_installed = Rc::new(Cell::new(false));
        scrolled.connect_realize(move |scrolled| {
            if scrollbar_handler_installed.get() {
                return;
            }
            let mut child = scrolled.first_child();
            while let Some(widget) = child {
                if let Ok(scrollbar) = widget.clone().downcast::<gtk::Scrollbar>() {
                    if scrollbar.orientation() == gtk::Orientation::Vertical {
                        let click = gtk::GestureClick::new();
                        click.set_propagation_phase(gtk::PropagationPhase::Capture);
                        let epoch = scrollbar_epoch.clone();
                        click.connect_pressed(move |_, _, _, _| {
                            bump_user_scroll_epoch(&epoch);
                        });
                        scrollbar.add_controller(click);
                        scrollbar_handler_installed.set(true);
                        return;
                    }
                }
                child = widget.next_sibling();
            }
        });
        let epoch = user_scroll_epoch.clone();
        scrolled.connect_scroll_child(move |_, _, _| {
            bump_user_scroll_epoch(&epoch);
            false
        });
        // Put the scrolled window above the backing painter. Both
        // occupy the same viewport, while the text view keeps its
        // native scrolling and the painter remains behind the text.
        let container = gtk::Overlay::builder()
            .child(&backing)
            .vexpand(true)
            .hexpand(true)
            .build();
        container.add_css_class("preview-container");
        container.add_overlay(&scrolled);
        let adj = scrolled.vadjustment();
        let redraw = backing.downgrade();
        adj.connect_value_changed(move |_| {
            if let Some(backing) = redraw.upgrade() {
                backing.queue_draw();
            }
        });
        let redraw = backing.downgrade();
        adj.connect_changed(move |_| {
            if let Some(backing) = redraw.upgrade() {
                backing.queue_draw();
            }
        });
        let tab = Self {
            view,
            scrolled,
            container,
            buffer,
            tags,
            find_tag,
            current_tag,
            source_path,
            _preview_css_provider: preview_css_provider,
            loading: Cell::new(true),
            body_size: Cell::new(body_size),
            image_cache: RefCell::new(HashMap::new()),
            codeblock_ranges,
            rule_offsets,
            backing,
            table_grids: Rc::new(RefCell::new(Vec::new())),
            table_css_provider,
            link_ranges: Rc::new(RefCell::new(Vec::new())),
            rendered_block_offsets: Rc::new(RefCell::new(Vec::new())),
            table_sync_generation: Rc::new(Cell::new(0)),
            render_generation: Rc::new(Cell::new(0)),
            user_scroll_epoch,
        };
        tab.install_table_resize_handler();
        tab.install_link_handler();
        tab
    }

    fn install_table_resize_handler(&self) {
        let view = self.view.downgrade();
        let grids = Rc::downgrade(&self.table_grids);
        self.container.add_tick_callback(move |_, _| {
            let Some(view) = view.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let Some(grids) = grids.upgrade() else {
                return glib::ControlFlow::Break;
            };
            sync_table_widths(&view, &grids);
            glib::ControlFlow::Continue
        });
        let view = self.view.downgrade();
        let grids = Rc::downgrade(&self.table_grids);
        self.scrolled.hadjustment().connect_changed(move |_| {
            if let (Some(view), Some(grids)) = (view.upgrade(), grids.upgrade()) {
                sync_table_widths(&view, &grids);
            }
        });
        let view = self.view.downgrade();
        let grids = Rc::downgrade(&self.table_grids);
        self.scrolled.vadjustment().connect_changed(move |_| {
            if let (Some(view), Some(grids)) = (view.upgrade(), grids.upgrade()) {
                sync_table_widths(&view, &grids);
            }
        });
    }

    /// Resynchronize anchored tables after a tab is reparented. Clear
    /// the old minimum first so the new pane can actually shrink; the
    /// generation-checked timeout then applies the new allocation.
    pub fn sync_table_widths(&self) {
        let generation = self.table_sync_generation.clone();
        let next = generation.get().wrapping_add(1);
        generation.set(next);
        let grids = self.table_grids.borrow().clone();
        for grid in grids {
            grid.set_width_request(-1);
        }
        self.view.queue_resize();
        let view = self.view.downgrade();
        let grids = Rc::downgrade(&self.table_grids);
        glib::timeout_add_local_once(Duration::from_millis(50), move || {
            if generation.get() != next {
                return;
            }
            if let (Some(view), Some(grids)) = (view.upgrade(), grids.upgrade()) {
                force_table_widths(&view, &grids);
            }
        });
    }

    fn install_link_handler(&self) {
        let gesture = gtk::GestureClick::new();
        gesture.set_button(1);
        // GtkTextView has its own click gesture for selection. Claim the
        // press during capture so that gesture cannot hide link activation
        // from this handler; propagation still continues for normal selection.
        gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
        let view = self.view.downgrade();
        let container = self.container.downgrade();
        let ranges = self.link_ranges.clone();
        gesture.connect_pressed(move |_, n_press, x, y| {
            if n_press != 1 {
                return;
            }
            let (Some(view), Some(container)) = (view.upgrade(), container.upgrade()) else {
                return;
            };
            let Some(offset) = preview_offset_at_location(&view, &container, x, y) else {
                return;
            };
            if let Some(url) = link_at_offset(&ranges.borrow(), offset) {
                open_preview_link(&url);
            }
        });
        // Capture at the outer container: GtkTextView installs its own
        // selection gesture, which can otherwise claim a press before a
        // bubble-phase handler on the view itself.
        self.container.add_controller(gesture);
    }

    /// Re-apply the shared base size to tags, line spacing, and tables.
    pub fn set_body_size(&self, body_size: f64) {
        self.body_size.set(body_size);
        self.tags.apply_size(body_size);
        let context = self.view.create_pango_context();
        self.tags.apply_line_spacing(&context, body_size);
        self.table_css_provider
            .load_from_string(&table_padding_css(body_size));
        let grids = self.table_grids.borrow().clone();
        for grid in grids {
            let mut child = grid.first_child();
            while let Some(widget) = child {
                if let Some(label) = widget.downcast_ref::<gtk::Label>() {
                    set_table_label_size(label, body_size);
                    label.queue_resize();
                }
                child = widget.next_sibling();
            }
            grid.queue_resize();
        }
        self.backing.queue_draw();
        self.scrolled.queue_resize();
    }

    pub fn title(&self) -> String {
        let name = self
            .source_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        format!("{name} — Preview")
    }
}

/// Convert a click in the outer preview container to a text-buffer
/// offset. GtkTextView's hit-testing uses text-area Y coordinates, so
/// remove the top margin and add the current scroll offset.
fn preview_offset_at_location(
    view: &gtk::TextView,
    container: &gtk::Overlay,
    x: f64,
    y: f64,
) -> Option<i32> {
    let point = gtk::graphene::Point::new(x as f32, y as f32);
    let point = container.compute_point(view, &point)?;
    let (buffer_x, buffer_y) = view.window_to_buffer_coords(
        gtk::TextWindowType::Widget,
        point.x() as i32,
        point.y() as i32,
    );
    view.iter_at_location(buffer_x, buffer_y)
        .map(|iter| iter.offset())
}

fn link_at_offset(ranges: &[LinkRange], offset: i32) -> Option<String> {
    ranges
        .iter()
        .find(|(start, end, _)| offset >= *start && offset < *end)
        .map(|(_, _, url)| url.clone())
}

fn open_preview_link(url: &str) {
    let launcher = gtk::UriLauncher::new(url);
    let callback_url = url.to_string();
    // The parent window is optional. Avoid depending on the view's root,
    // which can be temporarily absent while tabs are being reparented.
    launcher.launch(
        None::<&gtk::Window>,
        None::<&gtk::gio::Cancellable>,
        move |result| {
            if let Err(error) = result {
                eprintln!("initialxy-text: cannot open link {callback_url}: {error}");
            }
        },
    );
}

/// TextTag `size` is in points; the editor zoom is in pixels, so
/// convert (1pt = 96/72 px) or the preview renders ~33% larger.
fn size_units(body_size: f64, factor: f64) -> i32 {
    (pango::SCALE as f64 * body_size * 0.75 * factor) as i32
}

/// A single preview line-height ratio for proportional prose and fenced code.
/// Editor line height is intentionally independent; this is internal to preview.
const PREVIEW_LINE_HEIGHT: f64 = 1.5;
const RULE_LINE_WIDTH: f64 = 1.0;
const RULE_SPACING_RATIO: f64 = 0.60;

/// Calculate above/below padding from actual font metrics. Pango's natural
/// line box differs between proportional and monospace families; adding the
/// same extra total height makes both use the same target line height.
fn line_padding(context: &pango::Context, body_size: f64, factor: f64, family: &str) -> (i32, i32) {
    let mut description = pango::FontDescription::new();
    description.set_family(family);
    description.set_absolute_size(body_size * factor * pango::SCALE as f64);
    let metrics = context.metrics(Some(&description), None);
    let natural = ((metrics.ascent() + metrics.descent()) as f64 / pango::SCALE as f64).round();
    let target = (body_size * PREVIEW_LINE_HEIGHT).round();
    let extra = (target - natural).max(0.0) as i32;
    (extra / 2, extra - extra / 2)
}

/// Extra layout space on each side of a rule's own newline. Keeping
/// this in the tag lets GTK reserve the space during layout instead of
/// relying on draw-time guesses about neighboring glyphs.
fn rule_padding(body_size: f64) -> (i32, i32) {
    let spacing = (body_size * RULE_SPACING_RATIO).round() as i32;
    (spacing, spacing)
}

fn set_line_spacing(tag: &gtk::TextTag, padding: (i32, i32)) {
    tag.set_property("pixels-above-lines", padding.0);
    tag.set_property("pixels-below-lines", padding.1);
}

/// Table padding scales with the same base size as the text and headings.
fn table_padding(body_size: f64) -> (i32, i32) {
    (
        (body_size * 0.45).round() as i32,
        (body_size * 0.60).round() as i32,
    )
}

fn table_padding_css(body_size: f64) -> String {
    let (vertical, horizontal) = table_padding(body_size);
    format!(
        ".preview-table-cell, .preview-table-header {{ padding: {vertical}px {horizontal}px; }}"
    )
}

/// Size-bearing tags and their factor relative to the body size.
const SIZED_TAGS: &[(&str, f64)] = &[
    ("body", 1.0),
    ("rule", 1.0),
    ("h1", 1.9),
    ("h2", 1.5),
    ("h3", 1.3),
    ("h4", 1.1),
    ("codeblock", 0.92),
];

fn scheme_color(
    scheme: &sourceview5::StyleScheme,
    style_id: &str,
    prop: &str,
) -> Option<gtk::gdk::RGBA> {
    let style = scheme.style(style_id)?;
    let value = match prop {
        "background" => style.background()?,
        _ => style.foreground()?,
    };
    gtk::gdk::RGBA::parse(&value).ok()
}

fn hex_color(color: &gtk::gdk::RGBA) -> String {
    format!(
        "#{:02x}{:02x}{:02x}",
        (color.red() * 255.0).round() as u32,
        (color.green() * 255.0).round() as u32,
        (color.blue() * 255.0).round() as u32
    )
}

/// Paint the preview surface with the editor scheme's text
/// background/foreground via a display CSS provider (gtk4-rs has no
/// `override_*` helpers). Colors come from the scheme, never hardcoded.
pub(crate) fn new_preview_css_provider() -> gtk::CssProvider {
    let provider = gtk::CssProvider::new();
    install_preview_css(&provider);
    provider
}

fn install_preview_css(provider: &gtk::CssProvider) {
    let Some(scheme) = active_scheme() else {
        return;
    };
    let Some(bg) = scheme_color(&scheme, "text", "background") else {
        return;
    };
    let fg = scheme_color(&scheme, "text", "foreground");
    // The view itself stays transparent: the backing drawing area
    // paints the scheme background (and the code-block boxes).
    let mut css = ".preview-view { background: transparent; }".to_string();
    if let Some(fg) = &fg {
        css.push_str(&format!(".preview-view {{ color: {}; }}", hex_color(fg)));
    }
    // The scrolled window and its viewport sit above the backing
    // painter, so they must not paint an opaque background over it.
    css.push_str(".preview-scroll, .preview-scroll viewport { background: transparent; }");
    css.push_str(&format!(
        ".preview-container {{ background: {}; }}",
        hex_color(&bg)
    ));
    css.push_str(
        r#"
.preview-table { border: 1px solid @borders; }
.preview-table .preview-table-cell,
.preview-table .preview-table-header {
    border-right: 1px solid @borders;
    border-bottom: 1px solid @borders;
}
.preview-table .preview-table-header {
    background: @theme_selected_bg_color;
    color: @theme_selected_fg_color;
    font-weight: 700;
}
"#,
    );
    provider.load_from_string(&css);
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

/// Shade the scheme background slightly toward the foreground so code
/// blocks read as a distinct panel without introducing a new palette.
fn panel_background(scheme: &sourceview5::StyleScheme) -> Option<gtk::gdk::RGBA> {
    let bg = scheme_color(scheme, "text", "background")?;
    let fg = scheme_color(scheme, "text", "foreground")?;
    let mix = |a: f32, b: f32| a + (b - a) * 0.20;
    Some(gtk::gdk::RGBA::new(
        mix(bg.red(), fg.red()),
        mix(bg.green(), fg.green()),
        mix(bg.blue(), fg.blue()),
        1.0,
    ))
}

/// Geometry shared by code panels, rules, and link hit-testing. All
/// conversions go through GTK's widget-window coordinates; no parallel
/// scroll/margin arithmetic is needed.
struct PreviewDecorationLayout;

#[derive(Clone, Copy, Debug, PartialEq)]
struct CanvasRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl PreviewDecorationLayout {
    fn display_line_y_range(view: &gtk::TextView, iter: &gtk::TextIter) -> (i32, i32) {
        let location = view.iter_location(iter);
        (location.y(), location.height())
    }

    fn text_column(view: &gtk::TextView, backing: &gtk::DrawingArea) -> Option<(f64, f64)> {
        let view_width = allocated_text_width(view);
        if view_width <= 0 {
            return None;
        }
        let left = view.left_margin();
        let right = (view_width - view.right_margin()).max(left);
        let left = view.compute_point(backing, &gtk::graphene::Point::new(left as f32, 0.0))?;
        let right = view.compute_point(backing, &gtk::graphene::Point::new(right as f32, 0.0))?;
        Some((left.x() as f64, right.x() as f64))
    }

    fn buffer_y_to_backing(
        view: &gtk::TextView,
        backing: &gtk::DrawingArea,
        y: i32,
    ) -> Option<f64> {
        let (_, window_y) = view.buffer_to_window_coords(gtk::TextWindowType::Widget, 0, y);
        let point =
            view.compute_point(backing, &gtk::graphene::Point::new(0.0, window_y as f32))?;
        Some(point.y() as f64)
    }

    fn code_panel(
        view: &gtk::TextView,
        backing: &gtk::DrawingArea,
        start: i32,
        end: i32,
        padding: f64,
    ) -> Option<CanvasRect> {
        if end < start || view.buffer().char_count() == 0 {
            return None;
        }
        let (left, right) = Self::text_column(view, backing)?;
        let buffer = view.buffer();
        let char_count = buffer.char_count();
        let first = buffer.iter_at_offset(start.min(char_count));
        let mut last = if end == start {
            first
        } else {
            buffer.iter_at_offset((end - 1).min(char_count))
        };
        // The range includes the code's trailing line terminator. Use
        // the preceding character for the last visible line when needed.
        if end > start && last.ends_line() && last.offset() > start {
            last.backward_char();
        }
        let (first_y, _) = Self::display_line_y_range(view, &first);
        let (last_y, last_height) = Self::display_line_y_range(view, &last);
        let top = Self::buffer_y_to_backing(view, backing, first_y)? - padding;
        let bottom = Self::buffer_y_to_backing(view, backing, last_y + last_height)? + padding;
        Some(CanvasRect {
            x: left,
            y: top,
            width: (right - left).max(0.0),
            height: (bottom - top).max(0.0),
        })
    }

    fn rule_center(view: &gtk::TextView, backing: &gtk::DrawingArea, offset: i32) -> Option<f64> {
        let iter = view.buffer().iter_at_offset(offset);
        let (y, height) = Self::display_line_y_range(view, &iter);
        Self::buffer_y_to_backing(view, backing, y + height / 2)
    }
}

const CODE_PANEL_VERTICAL_PADDING: f64 = 10.0;
const CODE_PANEL_RADIUS: f64 = 6.0;

/// Paint the scheme background, continuous rounded code panels, and
/// horizontal rules on the stationary backing layer. GTK performs all
/// buffer-to-widget and widget-to-backing coordinate conversions.
fn draw_backing(
    cr: &cairo::Context,
    view: &gtk::TextView,
    backing: &gtk::DrawingArea,
    ranges: &[(i32, i32)],
    rules: &[i32],
    width: i32,
    height: i32,
) {
    let Some(scheme) = active_scheme() else {
        return;
    };
    let Some(bg) = scheme_color(&scheme, "text", "background") else {
        return;
    };
    cr.set_source_rgba(bg.red() as f64, bg.green() as f64, bg.blue() as f64, 1.0);
    cr.rectangle(0.0, 0.0, width as f64, height as f64);
    let _ = cr.fill();
    let Some(panel) = panel_background(&scheme) else {
        return;
    };
    cr.set_source_rgba(
        panel.red() as f64,
        panel.green() as f64,
        panel.blue() as f64,
        1.0,
    );
    for &(start, end) in ranges {
        let Some(rect) = PreviewDecorationLayout::code_panel(
            view,
            backing,
            start,
            end,
            CODE_PANEL_VERTICAL_PADDING,
        ) else {
            continue;
        };
        if rect.height <= 0.0
            || rect.width <= 0.0
            || rect.y + rect.height < 0.0
            || rect.y > height as f64
        {
            continue;
        }
        rounded_rect(
            cr,
            rect.x,
            rect.y,
            rect.width,
            rect.height,
            CODE_PANEL_RADIUS,
        );
        let _ = cr.fill();
    }

    let rule_color = scheme_color(&scheme, "def:comment", "foreground")
        .or_else(|| scheme_color(&scheme, "text", "foreground"));
    if let Some(color) = rule_color {
        let alpha = if scheme_color(&scheme, "def:comment", "foreground").is_some() {
            1.0
        } else {
            0.35
        };
        cr.set_source_rgba(
            color.red() as f64,
            color.green() as f64,
            color.blue() as f64,
            alpha,
        );
        let Some((left, right)) = PreviewDecorationLayout::text_column(view, backing) else {
            return;
        };
        for &offset in rules {
            let Some(cy) = PreviewDecorationLayout::rule_center(view, backing, offset) else {
                continue;
            };
            cr.move_to(left, cy);
            cr.line_to(right, cy);
            cr.set_line_width(RULE_LINE_WIDTH);
            let _ = cr.stroke();
        }
    }
}

/// Rounded-rectangle path (cairo-rs has no `round_rectangle`).
fn rounded_rect(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    use std::f64::consts::{FRAC_PI_2, PI};
    let r = r.min(w / 2.0).min(h / 2.0);
    cr.move_to(x + r, y);
    cr.line_to(x + w - r, y);
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.line_to(x + w, y + h - r);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.line_to(x + r, y + h);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.line_to(x, y + r);
    cr.arc(x + r, y + r, r, PI, PI + FRAC_PI_2);
    cr.close_path();
}

/// The preview's tag registry owns the typography shared by construction
/// and zoom. Tags remain in the buffer's tag table for name-based rendering.
struct PreviewTags {
    tags: HashMap<String, gtk::TextTag>,
}

impl PreviewTags {
    fn apply_size(&self, body_size: f64) {
        for &(name, factor) in SIZED_TAGS {
            if let Some(tag) = self.tags.get(name) {
                tag.set_property("size", size_units(body_size, factor));
            }
        }
    }

    fn apply_line_spacing(&self, context: &pango::Context, body_size: f64) {
        let body_padding = line_padding(context, body_size, 1.0, "system-ui");
        let code_padding = line_padding(context, body_size, 0.92, "monospace");
        if let Some(tag) = self.tags.get("body") {
            set_line_spacing(tag, body_padding);
        }
        if let Some(tag) = self.tags.get("codeblock") {
            set_line_spacing(tag, code_padding);
        }
        if let Some(tag) = self.tags.get("rule") {
            let extra = rule_padding(body_size);
            set_line_spacing(tag, (body_padding.0 + extra.0, body_padding.1 + extra.1));
        }
    }
}

// Tags carry weight/size/family/underline, plus foreground/background
// colors taken from the editor's style scheme (never hardcoded).
// `body` first: tags added later have higher priority, so headings and
// inline styles must come after it. Inline `code` sets no size on
// purpose: it inherits the enclosing heading/body size.
fn make_tags(buffer: &gtk::TextBuffer, body_size: f64, view: &gtk::TextView) -> PreviewTags {
    let mk = |name: &str, props: &[(&str, &dyn glib::value::ToValue)]| {
        buffer
            .create_tag(Some(name), props)
            .unwrap_or_else(|| gtk::TextTag::new(Some(name)))
    };
    let scheme = active_scheme();
    let fg = |style_id: &str| {
        scheme
            .as_ref()
            .and_then(|s| scheme_color(s, style_id, "foreground"))
    };
    let mut m = HashMap::new();
    m.insert("body".into(), mk("body", &[]));
    // The parser places a generated newline before each Rule op. Tag
    // that newline when it is inserted so GTK gives the rule its own
    // deliberate layout height while retaining the flat text stream.
    m.insert("rule".into(), mk("rule", &[]));
    let mono = "monospace";
    m.insert("h1".into(), mk("h1", &[("weight", &700)]));
    m.insert("h2".into(), mk("h2", &[("weight", &700)]));
    m.insert("h3".into(), mk("h3", &[("weight", &700)]));
    m.insert("h4".into(), mk("h4", &[("weight", &700)]));
    m.insert("bold".into(), mk("bold", &[("weight", &700)]));
    m.insert(
        "italic".into(),
        mk("italic", &[("style", &pango::Style::Italic)]),
    );
    m.insert("strike".into(), mk("strike", &[("strikethrough", &true)]));
    let panel_hex = scheme
        .as_ref()
        .and_then(panel_background)
        .map(|c| hex_color(&c));
    // Inline code: monospace, warm accent foreground (the scheme's
    // preprocessor color, VS Code's yellowish code tone) on the
    // code-panel tint; no size, so it inherits the enclosing
    // heading/body size.
    let code_fg = fg("def:preprocessor").map(|c| hex_color(&c));
    let code = match (&panel_hex, &code_fg) {
        (Some(bg), Some(fg)) => mk(
            "code",
            &[
                ("family", &mono),
                ("background", &bg.as_str()),
                ("foreground", &fg.as_str()),
            ],
        ),
        (Some(bg), None) => mk("code", &[("family", &mono), ("background", &bg.as_str())]),
        (None, Some(fg)) => mk("code", &[("family", &mono), ("foreground", &fg.as_str())]),
        (None, None) => mk("code", &[("family", &mono)]),
    };
    m.insert("code".into(), code);
    // Code blocks carry no background or foreground: the panel box is
    // painted by the backing drawing area (a tag background only
    // covers the text runs), and plain code text uses the view's
    // default foreground so the `hl-*` token colors stand alone.
    // Tag margins replace (not add to) the view's 36px margins, so
    // 48 indents 12px past the body text; the box spans the view
    // margins, leaving that inset as padding inside it.
    m.insert(
        "codeblock".into(),
        mk(
            "codeblock",
            &[
                ("family", &mono),
                ("left_margin", &48),
                ("right_margin", &48),
            ],
        ),
    );
    let link_hex = fg("def:link").map(|c| hex_color(&c));
    let link = match &link_hex {
        Some(hex) => mk(
            "link",
            &[
                ("underline", &pango::Underline::Single),
                ("foreground", &hex.as_str()),
            ],
        ),
        None => mk("link", &[("underline", &pango::Underline::Single)]),
    };
    m.insert("link".into(), link);
    m.insert(
        "quote".into(),
        mk(
            "quote",
            &[("style", &pango::Style::Italic), ("left_margin", &16)],
        ),
    );
    let muted_hex = fg("def:comment").map(|c| hex_color(&c));
    let muted = match &muted_hex {
        Some(hex) => mk("muted", &[("foreground", &hex.as_str())]),
        None => mk("muted", &[]),
    };
    m.insert("muted".into(), muted);
    // Keywords fall back through `def:statement` (the Adwaita
    // schemes leave `def:keyword` unstyled, so the editor itself
    // renders keywords with the statement color).
    let entries: [(&str, &[&str]); 4] = [
        (
            "hl-keyword",
            &["def:keyword", "def:statement", "def:function"],
        ),
        ("hl-string", &["def:string"]),
        ("hl-comment", &["def:comment"]),
        ("hl-number", &["def:constant", "def:number"]),
    ];
    for (name, style_ids) in entries {
        let style_id = style_ids
            .iter()
            .find(|id| fg(id).is_some())
            .copied()
            .unwrap_or(style_ids[0]);
        let color = fg(style_id).map(|c| hex_color(&c));
        let bold = scheme
            .as_ref()
            .and_then(|s| s.style(style_id))
            .is_some_and(|style| style.is_bold());
        let tag = match &color {
            Some(hex) if bold => mk(name, &[("foreground", &hex.as_str()), ("weight", &700)]),
            Some(hex) => mk(name, &[("foreground", &hex.as_str())]),
            None if bold => mk(name, &[("weight", &700)]),
            None => mk(name, &[]),
        };
        m.insert(name.into(), tag);
    }
    let tags = PreviewTags { tags: m };
    tags.apply_size(body_size);
    let context = view.create_pango_context();
    tags.apply_line_spacing(&context, body_size);
    tags
}

#[derive(Clone, Copy, Debug)]
struct BlockScrollAnchor {
    id: BlockId,
    relative: i32,
}

#[derive(Clone, Copy, Debug)]
struct ScrollSnapshot {
    value: f64,
    anchor: Option<(i32, i32)>,
    block_anchor: Option<BlockScrollAnchor>,
}

fn capture_scroll(tab: &PreviewTab) -> ScrollSnapshot {
    let view = &tab.view;
    let visible = view.visible_rect();
    let (anchor, block_anchor) = view
        .iter_at_location(view.left_margin(), visible.y().max(0))
        .map(|iter| {
            let offset = iter.offset();
            let block_anchor = {
                let offsets = tab.rendered_block_offsets.borrow();
                offsets
                    .iter()
                    .rev()
                    .find(|block| {
                        offset >= block.start
                            && (offset < block.end
                                || (block.start == block.end && offset == block.start))
                    })
                    .map(|block| BlockScrollAnchor {
                        id: block.id,
                        relative: offset - block.start,
                    })
            };
            let (line_y, _) = PreviewDecorationLayout::display_line_y_range(view, &iter);
            ((offset, visible.y() - line_y), block_anchor)
        })
        .unzip();
    let block_anchor = block_anchor.flatten();
    ScrollSnapshot {
        value: tab.scrolled.vadjustment().value(),
        anchor,
        block_anchor,
    }
}

fn restore_scroll(
    view: &gtk::TextView,
    scrolled: &gtk::ScrolledWindow,
    snapshot: ScrollSnapshot,
    block_offsets: &RefCell<Vec<RenderedBlockOffset>>,
    allow_retry: bool,
) -> bool {
    let adjustment = scrolled.vadjustment();
    let lower = adjustment.lower();
    let upper = (adjustment.upper() - adjustment.page_size()).max(lower);
    // Clearing a TextBuffer can temporarily leave the adjustment with
    // no range. Do not clamp a previously scrolled document to that
    // transient value; the caller retries after GTK lays out the lines.
    if allow_retry
        && snapshot.value > lower
        && adjustment.upper() <= adjustment.page_size()
        && view.buffer().char_count() > 0
    {
        return false;
    }
    let anchored_offset = {
        let offsets = block_offsets.borrow();
        snapshot.block_anchor.and_then(|anchor| {
            offsets
                .iter()
                .find(|block| block.id == anchor.id)
                .map(|block| {
                    let length = (block.end - block.start).max(0);
                    block.start + anchor.relative.clamp(0, length)
                })
        })
    };
    let anchor = match (snapshot.anchor, anchored_offset) {
        (Some((_, delta)), Some(offset)) => Some((offset, delta)),
        (anchor, _) => anchor,
    };
    let mut value = snapshot.value;
    if let Some((offset, delta)) = anchor {
        let char_count = view.buffer().char_count();
        if char_count > 0 {
            let iter = view.buffer().iter_at_offset(offset.min(char_count - 1));
            let (line_y, _) = PreviewDecorationLayout::display_line_y_range(view, &iter);
            let target_visible_y = line_y + delta;
            value = adjustment.value() + (target_visible_y - view.visible_rect().y()) as f64;
        }
    }
    adjustment.set_value(value.clamp(lower, upper));
    true
}

struct ScrollRestore {
    view: glib::WeakRef<gtk::TextView>,
    scrolled: glib::WeakRef<gtk::ScrolledWindow>,
    backing: glib::WeakRef<gtk::DrawingArea>,
    render_generation: Rc<Cell<u64>>,
    user_scroll_epoch: Rc<Cell<u64>>,
    generation: u64,
    expected_user_scroll_epoch: u64,
    scroll: ScrollSnapshot,
    block_offsets: Rc<RefCell<Vec<RenderedBlockOffset>>>,
    attempt: u8,
}

fn schedule_scroll_restore(state: ScrollRestore) {
    glib::idle_add_local_once(move || {
        if state.render_generation.get() != state.generation
            || state.user_scroll_epoch.get() != state.expected_user_scroll_epoch
        {
            return;
        }
        let (Some(view), Some(scrolled)) = (state.view.upgrade(), state.scrolled.upgrade()) else {
            return;
        };
        let scroll = state.scroll;
        if !restore_scroll(
            &view,
            &scrolled,
            scroll,
            &state.block_offsets,
            state.attempt < 2,
        ) {
            let mut retry = state;
            retry.attempt += 1;
            schedule_scroll_restore(retry);
            return;
        }
        if let Some(backing) = state.backing.upgrade() {
            backing.queue_draw();
        }
    });
}

/// Apply a typed render batch to the preview buffer (main thread only).
pub fn apply(tab: &PreviewTab, batch: &RenderBatch) {
    let had_content = tab.buffer.char_count() > 0;
    let scroll = capture_scroll(tab);
    let expected_user_scroll_epoch = tab.user_scroll_epoch.get();
    let generation = tab.render_generation.get().wrapping_add(1);
    tab.render_generation.set(generation);
    let buf = tab.buffer.clone();
    let old_grids = std::mem::take(&mut *tab.table_grids.borrow_mut());
    for grid in old_grids {
        tab.view.remove(&grid);
    }
    tab.codeblock_ranges.borrow_mut().clear();
    tab.rule_offsets.borrow_mut().clear();
    tab.link_ranges.borrow_mut().clear();
    tab.rendered_block_offsets.borrow_mut().clear();
    buf.set_text("");
    let base_dir = tab
        .source_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_default();
    let mut rendered_block_offsets = Vec::new();
    for block in &batch.blocks {
        let block_start = buf.end_iter().offset();
        for op in &batch.ops[block.op_start..block.op_end] {
            match op {
                RenderOp::Text { text, tags } => {
                    let start = buf.end_iter().offset();
                    let names: Vec<&str> = tags.iter().map(|s| s.as_str()).collect();
                    buf.insert_with_tags_by_name(&mut buf.end_iter(), text, &names);
                    if tags.iter().any(|t| t == "codeblock") {
                        let end = buf.end_iter().offset();
                        let mut ranges = tab.codeblock_ranges.borrow_mut();
                        if let Some(last) = ranges.last_mut() {
                            if last.1 == start {
                                last.1 = end;
                                continue;
                            }
                        }
                        ranges.push((start, end));
                    }
                }
                RenderOp::Link { url, text, tags } => {
                    let start = buf.end_iter().offset();
                    let names: Vec<&str> = tags.iter().map(|s| s.as_str()).collect();
                    buf.insert_with_tags_by_name(&mut buf.end_iter(), text, &names);
                    let end = buf.end_iter().offset();
                    tab.link_ranges.borrow_mut().push((start, end, url.clone()));
                }
                RenderOp::Image { url } => {
                    insert_image_or_placeholder(&buf, tab, &base_dir, url);
                }
                RenderOp::Table { rows } => insert_table(&buf, tab, rows),
                RenderOp::Rule => insert_rule(&buf, tab),
            }
        }
        rendered_block_offsets.push(RenderedBlockOffset {
            id: block.id,
            start: block_start,
            end: buf.end_iter().offset(),
        });
    }
    *tab.rendered_block_offsets.borrow_mut() = rendered_block_offsets;
    tab.backing.queue_draw();
    tab.scrolled.queue_resize();
    if had_content {
        // Restore after GTK has had a chance to lay out the replacement
        // buffer. A newer render invalidates this callback. Initial
        // loads do not need restoration and must not overwrite a scroll
        // position established while the window is being laid out.
        schedule_scroll_restore(ScrollRestore {
            view: tab.view.downgrade(),
            scrolled: tab.scrolled.downgrade(),
            backing: tab.backing.downgrade(),
            render_generation: tab.render_generation.clone(),
            user_scroll_epoch: tab.user_scroll_epoch.clone(),
            generation,
            expected_user_scroll_epoch,
            scroll,
            block_offsets: tab.rendered_block_offsets.clone(),
            attempt: 0,
        });
    } else {
        let backing = tab.backing.clone();
        glib::idle_add_local_once(move || backing.queue_draw());
    }
    tab.loading.set(false);
}

/// Render markdown text into the preview buffer (parse + apply).
/// Kept for tests; the app path parses on the worker and applies here.
#[cfg(test)]
pub fn render(tab: &PreviewTab, markdown: &str) {
    let document = crate::preview::parse_document(markdown);
    let batch = crate::preview::render_batch(&document);
    apply(tab, &batch);
}

/// Apply the preview's current zoom to a native table label.
fn set_table_label_size(label: &gtk::Label, body_size: f64) {
    let attributes = pango::AttrList::new();
    attributes.insert(pango::AttrSize::new(size_units(body_size, 1.0)));
    label.set_attributes(Some(&attributes));
}

#[allow(deprecated)]
fn install_table_padding(label: &gtk::Label, provider: &gtk::CssProvider) {
    // GTK style providers are not inherited from a grid ancestor for label
    // padding. Install the shared provider on each label, as required by GTK.
    label
        .style_context()
        .add_provider(provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
}

fn allocated_text_width(view: &gtk::TextView) -> i32 {
    // During a split/reparent, the viewport can be allocated before the
    // text view. A wide table can also inflate both the view and its direct
    // scrolled parent, so use the smallest non-zero ancestor allocation:
    // the outer preview container remains the authority in that case too.
    let mut width = view.width();
    let mut ancestor = view.parent();
    while let Some(widget) = ancestor {
        let ancestor_width = widget.width();
        if ancestor_width > 0 {
            width = width.min(ancestor_width);
        }
        ancestor = widget.parent();
    }
    width
}

fn table_width(view: &gtk::TextView) -> i32 {
    let width = allocated_text_width(view);
    (width - view.left_margin() - view.right_margin()).max(1)
}

fn sync_table_widths(view: &gtk::TextView, grids: &Rc<RefCell<Vec<gtk::Grid>>>) {
    sync_table_widths_impl(view, grids, false);
}

fn force_table_widths(view: &gtk::TextView, grids: &Rc<RefCell<Vec<gtk::Grid>>>) {
    sync_table_widths_impl(view, grids, true);
}

fn sync_table_widths_impl(view: &gtk::TextView, grids: &Rc<RefCell<Vec<gtk::Grid>>>, force: bool) {
    let width = table_width(view);
    if width <= 1 {
        return;
    }
    let grids = grids.borrow().clone();
    // A negative request marks a reparent reset in progress. Automatic
    // adjustment/tick callbacks must not immediately restore the old size.
    if !force && grids.iter().any(|grid| grid.width_request() < 0) {
        return;
    }
    let mut changed = false;
    for grid in grids {
        if grid.width_request() != width {
            grid.set_width_request(width);
            changed = true;
        }
    }
    if changed {
        view.queue_resize();
        if let Some(parent) = view.parent() {
            parent.queue_resize();
        }
    }
}

/// Insert a native grid for a complete Markdown table. The grid is a
/// child of the text view at a buffer anchor, so it scrolls with the
/// document while the surrounding prose keeps its existing tags and
/// selection behavior.
fn insert_table(buf: &gtk::TextBuffer, tab: &PreviewTab, rows: &[Vec<String>]) {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    if columns == 0 {
        return;
    }
    let grid = gtk::Grid::new();
    grid.add_css_class("preview-table");
    grid.set_hexpand(true);
    let initial_width = table_width(&tab.view);
    grid.set_width_request(if initial_width > 1 {
        initial_width
    } else {
        560
    });
    grid.set_column_spacing(0);
    grid.set_row_spacing(0);
    for (row_index, row) in rows.iter().enumerate() {
        for column_index in 0..columns {
            let text = row.get(column_index).map(String::as_str).unwrap_or("");
            let label = gtk::Label::new(Some(text));
            label.set_xalign(0.0);
            label.set_halign(gtk::Align::Fill);
            label.set_hexpand(true);
            label.set_wrap(true);
            label.set_wrap_mode(pango::WrapMode::WordChar);
            label.set_selectable(true);
            set_table_label_size(&label, tab.body_size.get());
            // Keep the minimum small so a multi-column table does not
            // inflate the text view beyond a narrow pane. The grid still
            // receives the full allocated width and labels wrap.
            label.set_width_chars(1);
            label.set_max_width_chars(40);
            label.add_css_class(if row_index == 0 {
                "preview-table-header"
            } else {
                "preview-table-cell"
            });
            install_table_padding(&label, &tab.table_css_provider);
            grid.attach(&label, column_index as i32, row_index as i32, 1, 1);
        }
    }
    let mut iter = buf.end_iter();
    let anchor = buf.create_child_anchor(&mut iter);
    tab.view.add_child_at_anchor(&grid, &anchor);
    tab.view.queue_resize();
    buf.insert(&mut buf.end_iter(), "\n\n");
    let view = tab.view.downgrade();
    let grid_ref = grid.downgrade();
    glib::idle_add_local_once(move || {
        if let (Some(view), Some(grid)) = (view.upgrade(), grid_ref.upgrade()) {
            let width = table_width(&view);
            if width > 1 {
                grid.set_width_request(width);
                view.queue_resize();
            }
        }
    });
    tab.table_grids.borrow_mut().push(grid);
}

/// Record a horizontal rule's own newline and give that newline the
/// `rule` tag. The parser has already emitted the preceding generated
/// newline; tagging it reserves real layout space without adding an
/// anchor or changing the text-buffer/find/selection contract.
fn insert_rule(buf: &gtk::TextBuffer, tab: &PreviewTab) {
    let end = buf.end_iter().offset();
    let rule_offset = if end > 0 && buf.iter_at_offset(end - 1).ends_line() {
        end - 1
    } else {
        // Compatibility for hand-built render batches: ensure a rule
        // still has its own layout-spaced line when no newline precedes it.
        let mut iter = buf.end_iter();
        buf.insert_with_tags_by_name(&mut iter, "\n", &["rule"]);
        end
    };
    if rule_offset < end {
        let start = buf.iter_at_offset(rule_offset);
        let after = buf.iter_at_offset(rule_offset + 1);
        buf.apply_tag_by_name("rule", &start, &after);
    }
    tab.rule_offsets.borrow_mut().push(rule_offset);
}

fn insert_muted_text(buf: &gtk::TextBuffer, text: &str) {
    buf.insert_with_tags_by_name(&mut buf.end_iter(), text, &["body", "muted"]);
}

fn insert_image_or_placeholder(
    buf: &gtk::TextBuffer,
    tab: &PreviewTab,
    base_dir: &Path,
    url: &str,
) {
    if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("data:") {
        insert_muted_text(buf, &format!(" [image: {url}]"));
        return;
    }
    let path: PathBuf = if Path::new(url).is_absolute() {
        PathBuf::from(url)
    } else {
        base_dir.join(url)
    };
    // Cache by path + mtime: an unchanged image is never re-decoded.
    let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    let cached = tab
        .image_cache
        .borrow()
        .get(&path)
        .filter(|(cached_mtime, _)| *cached_mtime == mtime)
        .and_then(|(_, texture)| texture.clone());
    let texture = match cached {
        Some(texture) => Some(texture),
        None => {
            let decoded = gtk::gdk::Texture::from_filename(&path).ok();
            tab.image_cache
                .borrow_mut()
                .insert(path.clone(), (mtime, decoded.clone()));
            decoded
        }
    };
    match texture {
        Some(texture) => {
            let mut iter = buf.end_iter();
            let anchor = buf.create_child_anchor(&mut iter);
            let image = gtk::Image::from_paintable(Some(&texture));
            // Size to the texture's natural width, capped at 560 px.
            image.set_pixel_size(texture.width().min(560));
            tab.view.add_child_at_anchor(&image, &anchor);
            buf.insert(&mut buf.end_iter(), "\n");
        }
        None => {
            insert_muted_text(
                buf,
                &format!(
                    " [image: {}]",
                    path.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| url.into())
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(deprecated)]
    fn table_padding_top(label: &gtk::Label) -> i32 {
        label.style_context().padding().top() as i32
    }
    #[gtk::test]
    fn body_tag_uses_editor_zoom_size() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
        let table = tab.buffer.tag_table();
        let body = table.lookup("body").expect("body tag");
        let size: i32 = body.property("size");
        assert_eq!(
            size,
            (pango::SCALE as f64 * 13.0 * 0.75) as i32,
            "body must match editor zoom (13px converted to points)"
        );
        let code = table.lookup("code").expect("code tag");
        assert!(
            code.is_background_set(),
            "inline code needs a tint background"
        );
        let codeblock = table.lookup("codeblock").expect("codeblock tag");
        assert_eq!(codeblock.property::<i32>("left-margin"), 48);
        // The panel is painted by the backing drawing area, not the
        // tag: a tag background would only cover the text runs.
        assert!(
            !codeblock.is_background_set(),
            "codeblock background belongs to the backing painter"
        );
        let context = tab.view.create_pango_context();
        let body_padding = line_padding(&context, 13.0, 1.0, "system-ui");
        let code_padding = line_padding(&context, 13.0, 0.92, "monospace");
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
    }
    #[gtk::test]
    fn typography_registry_applies_sizes_and_line_spacing() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
        for body_size in [13.0, 18.0] {
            tab.set_body_size(body_size);
            let table = tab.buffer.tag_table();
            for &(name, factor) in SIZED_TAGS {
                let tag = table
                    .lookup(name)
                    .unwrap_or_else(|| panic!("missing {name} tag"));
                assert_eq!(
                    tag.property::<i32>("size"),
                    size_units(body_size, factor),
                    "wrong size for {name} at {body_size}"
                );
            }

            let context = tab.view.create_pango_context();
            let body_padding = line_padding(&context, body_size, 1.0, "system-ui");
            let code_padding = line_padding(&context, body_size, 0.92, "monospace");
            let extra = rule_padding(body_size);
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
    fn rule_spacing_is_layout_owned_and_zoom_aware() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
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
        let extra = rule_padding(13.0);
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

        let old_above = rule.property::<i32>("pixels-above-lines");
        tab.set_body_size(18.0);
        assert!(rule.property::<i32>("pixels-above-lines") > old_above);
    }

    #[gtk::test]
    fn prose_and_code_lines_share_preview_line_height() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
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
    }
    #[gtk::test]
    fn wrapped_prose_uses_preview_line_height() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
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
    fn rule_spacing_scales_with_base_size() {
        assert_eq!(rule_padding(13.0), (8, 8));
        assert_eq!(rule_padding(20.0), (12, 12));
        assert!(rule_padding(20.0).0 > rule_padding(13.0).0);
    }
    #[test]
    fn table_padding_scales_with_base_size() {
        assert_eq!(table_padding(13.0), (6, 8));
        assert!(table_padding(20.0).0 > table_padding(13.0).0);
        assert!(table_padding(20.0).1 > table_padding(13.0).1);
        assert!(table_padding_css(20.0).contains("9px 12px"));
    }
    #[gtk::test]
    fn render_basic() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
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
            text.contains("image:"),
            "remote image placeholder missing: {text}"
        );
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
        let size = iterator
            .get(pango::AttrType::Size)
            .and_then(|attr| {
                attr.downcast_ref::<pango::AttrSize>()
                    .map(|size| size.size())
            })
            .expect("table label size attribute");
        size
    }
    fn rendered_text(tab: &PreviewTab) -> String {
        let s = tab.buffer.start_iter();
        let e = tab.buffer.end_iter();
        tab.buffer.text(&s, &e, false).to_string()
    }
    fn preview_point_for_offset(tab: &PreviewTab, offset: i32) -> gtk::graphene::Point {
        let iter = tab.buffer.iter_at_offset(offset);
        let location = tab.view.iter_location(&iter);
        let (x, y) = tab.view.buffer_to_window_coords(
            gtk::TextWindowType::Widget,
            location.x() + location.width() / 2,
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
    fn heading_levels_get_tags() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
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
    }
    #[gtk::test]
    fn code_blocks_and_inline() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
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
    }
    #[gtk::test]
    fn empty_code_block_gets_panel_geometry() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
        let window = gtk::Window::new();
        window.set_default_size(480, 240);
        window.set_child(Some(&tab.container));
        window.present();
        render(&tab, "```rust\n```\n");
        let context = glib::MainContext::default();
        for _ in 0..30 {
            context.iteration(false);
        }

        let ranges = tab.codeblock_ranges.borrow().clone();
        assert_eq!(ranges.len(), 1);
        let (start, end) = ranges[0];
        assert_eq!(start, end, "empty fence should have a zero-width range");
        let panel = PreviewDecorationLayout::code_panel(
            &tab.view,
            &tab.backing,
            start,
            end,
            CODE_PANEL_VERTICAL_PADDING,
        )
        .expect("empty code panel geometry");
        assert!(panel.height > 0.0);
    }

    #[gtk::test]
    fn wrapped_code_panel_covers_display_lines() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
        let window = gtk::Window::new();
        window.set_default_size(320, 240);
        window.set_size_request(320, 240);
        window.set_child(Some(&tab.container));
        window.present();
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
    }

    #[gtk::test]
    fn narrow_preview_wraps_long_code() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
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
    fn narrow_preview_table_stays_within_allocation() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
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
    }

    #[gtk::test]
    fn quote_link_and_emphasis() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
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
    fn empty_and_missing_image() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
        render(&tab, "");
        assert_eq!(rendered_text(&tab), "", "empty input should render empty");
        render(&tab, "![alt](missing-image-xyz.png)\n");
        let t = rendered_text(&tab);
        assert!(
            t.contains("image:"),
            "missing local image should fall back to placeholder: {t}"
        );
        let offset = t.find("image:").unwrap() as i32 + 1;
        let tags = tag_names_at(&tab, offset);
        assert!(tags.contains(&"body".to_string()));
        assert!(tags.contains(&"muted".to_string()));
    }
    #[gtk::test]
    fn ordered_list_and_table_cells() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
        render(
            &tab,
            "1. first\n2. second\n\n| name | val |\n|------|-----|\n| alpha | 9 |\n",
        );
        let t = rendered_text(&tab);
        assert!(
            t.contains("first") && t.contains("second"),
            "ordered list missing: {t}"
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
    }
    #[gtk::test]
    fn table_grid_layout_zoom_and_refresh() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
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
        let old_size = table_label_size(&labels[0]);
        assert_eq!(old_size, size_units(13.0, 1.0));
        assert!(labels
            .iter()
            .all(|label| table_padding_top(label) == table_padding(13.0).0));
        tab.set_body_size(18.0);
        assert!(table_label_size(&labels[0]) > old_size);
        for _ in 0..20 {
            context.iteration(false);
        }
        assert!(labels
            .iter()
            .all(|label| table_padding_top(label) == table_padding(18.0).0));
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
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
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
    fn link_click_hit_testing_uses_preview_coordinates() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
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
    }

    #[gtk::test]
    fn decoration_geometry_tracks_scroll() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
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
    }

    #[gtk::test]
    fn decoration_column_respects_parent_allocation() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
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
        let (_, right) = PreviewDecorationLayout::text_column(&tab.view, &tab.backing)
            .expect("decoration column");
        assert!(
            right <= backing_width as f64 + 1.0,
            "column exceeds allocation: view={} parent={} backing={backing_width} right={right}",
            tab.view.width(),
            tab.scrolled.width()
        );
    }

    #[gtk::test]
    fn reparent_preserves_preview_links_tables_and_selection() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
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
        tab.sync_table_widths();
        std::thread::sleep(Duration::from_millis(60));
        drain();

        assert_eq!(rendered_text(&tab), original_text);
        assert!(grid.parent().is_some(), "table anchor was lost");
        assert_eq!(grid.width_request(), table_width(&tab.view));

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
    fn link_click_hit_testing_after_scrolling() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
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
    fn refresh_preserves_anchor_after_insertion_above_viewport() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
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
        let window = gtk::Window::new();
        window.set_default_size(480, 240);
        window.set_child(Some(&tab.container));
        window.present();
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
        let target_delta = |tab: &PreviewTab| {
            let text = rendered_text(tab);
            let offset = text.find("let target").unwrap() as i32;
            let iter = tab.buffer.iter_at_offset(offset);
            tab.view.iter_location(&iter).y() - tab.view.visible_rect().y()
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
        let before_delta = target_delta(&tab);
        assert!(before > 0.0);

        let edited = format!(
            "{}{}",
            "Inserted above the viewport.\n\n".repeat(8),
            markdown
        );
        render(&tab, &edited);
        drain();
        let after_delta = target_delta(&tab);
        assert!(
            (after_delta - before_delta).abs() <= 4,
            "insertion above viewport moved anchor: before={before_delta}, after={after_delta}"
        );
        assert!(
            adjustment.value() > before,
            "anchored refresh should advance scroll for inserted content: before={before}, after={}",
            adjustment.value()
        );

        let before_zoom_delta = target_delta(&tab);
        tab.set_body_size(18.0);
        drain();
        let after_zoom_delta = target_delta(&tab);
        assert!(
            (after_zoom_delta - before_zoom_delta).abs() <= 4,
            "zoom moved preview anchor: before={before_zoom_delta}, after={after_zoom_delta}"
        );
    }

    #[gtk::test]
    fn refresh_preserves_scroll_position() {
        let tab = PreviewTab::new(PathBuf::from("/tmp/test.md"), 13.0);
        let markdown = (0..120)
            .map(|i| format!("Paragraph {i} with enough text to lay out several lines.\n\n"))
            .collect::<String>();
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
        let adjustment = tab.scrolled.vadjustment();
        assert!(adjustment.upper() > adjustment.page_size());
        adjustment.set_value((adjustment.upper() - adjustment.page_size()) / 2.0);
        drain();
        let before = adjustment.value();
        let visible_before = tab.view.visible_rect().y();
        assert!(before > 0.0);

        render(&tab, &markdown);
        drain();
        let after = adjustment.value();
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
        drain();
        assert!(
            (adjustment.value() - after).abs() <= 3.0,
            "later edit moved scroll: before={after}, after={}",
            adjustment.value()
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
    }
}

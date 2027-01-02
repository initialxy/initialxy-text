//! Native Markdown preview: typed Markdown -> GtkTextBuffer with tags.
//! No WebKit. Proportional prose, monospace code, native decorations, and
//! native table grids.

use crate::document::{BlockId, Inline, TableCell};
use crate::font::{FontModel, FontRole, PREVIEW_SIZED_TAGS};
use crate::preview::{RenderBatch, RenderOp};
use crate::preview_style::{hex_color, PreviewPalette};
use gtk::prelude::*;

const PREVIEW_TEXT_MARGIN: i32 = 36;
use gtk4 as gtk;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

pub type ImageCache = HashMap<PathBuf, (Option<SystemTime>, Option<gtk::gdk::Texture>)>;

/// Bound on decoded images kept per preview tab; beyond this the
/// cache evicts an arbitrary entry instead of growing forever.
pub const IMAGE_CACHE_CAP: usize = 32;

/// Maximum prose content width in the preview.
pub const PREVIEW_MAX_WIDTH_PX: i32 = 640;

/// Cap on decoded image display width.
pub const IMAGE_MAX_WIDTH_PX: i32 = 560;

/// Insert one decoded image into the cache, evicting an arbitrary
/// entry first when the cache is at capacity.
pub fn insert_image_cache(
    cache: &mut ImageCache,
    path: PathBuf,
    mtime: Option<SystemTime>,
    texture: Option<gtk::gdk::Texture>,
) {
    if !cache.contains_key(&path) && cache.len() >= IMAGE_CACHE_CAP {
        if let Some(evict) = cache.keys().next().cloned() {
            cache.remove(&evict);
        }
    }
    cache.insert(path, (mtime, texture));
}
pub type LinkRange = (i32, i32, String);

type PreviewLinkHitTest = Rc<dyn Fn(f64, f64) -> Option<String>>;

/// One destination dispatcher for prose and native table links. Keeping
/// the source path, host handler, and local anchor handler together prevents
/// either rendering path from acquiring a divergent routing policy.
struct PreviewLinkDispatcher {
    source_path: PathBuf,
    handler: RefCell<Option<PreviewLinkHandler>>,
    anchor_handler: Rc<dyn Fn(&str)>,
}

impl PreviewLinkDispatcher {
    fn activate(&self, dest: &str) {
        let target = classify_preview_link(dest, &self.source_path);
        if let PreviewLinkTarget::Anchor(fragment) = &target {
            (self.anchor_handler)(fragment);
            return;
        }

        // Clone the handler before calling it: the handler may re-enter the
        // preview (for example, by opening a tab) while dispatch is underway.
        let installed = self.handler.borrow().clone();
        if let Some(handler) = installed {
            handler(target);
        } else if let PreviewLinkTarget::External(url) = target {
            open_preview_link(&url);
        }
    }

    fn navigate_anchor(&self, fragment: &str) {
        (self.anchor_handler)(fragment);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RenderedBlockOffset {
    id: BlockId,
    start: i32,
    end: i32,
    heading_slug: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuoteRange {
    pub id: BlockId,
    pub start: i32,
    pub end: i32,
    pub depth: usize,
}

#[derive(Clone)]
struct TableCellLabel {
    label: gtk::Label,
    cell: TableCell,
}

/// Shared navigation state for prose and native table links. Deferred
/// retries use weak view/scrolled references so they cannot keep a closed
/// preview's widgets alive.
struct PreviewAnchorState {
    view: glib::WeakRef<gtk::TextView>,
    scrolled: glib::WeakRef<gtk::ScrolledWindow>,
    buffer: gtk::TextBuffer,
    offsets: Rc<RefCell<Vec<RenderedBlockOffset>>>,
    scroll_guard: Rc<ScrollGuard>,
    render_generation: Rc<Cell<u64>>,
    user_scroll_epoch: Rc<Cell<u64>>,
}

impl PreviewAnchorState {
    fn navigate(self: &Rc<Self>, fragment: &str) {
        let fragment = fragment.strip_prefix('#').unwrap_or(fragment);
        let offset = self
            .offsets
            .borrow()
            .iter()
            .find(|block| block.heading_slug.as_deref() == Some(fragment))
            .map(|block| block.start);
        let Some(offset) = offset else {
            return;
        };
        self.scroll_guard.cancel();
        if let (Some(view), Some(scrolled)) = (self.view.upgrade(), self.scrolled.upgrade()) {
            scroll_preview_to_offset(&view, &scrolled, &self.buffer, offset);
        }

        // A click can arrive before GTK has finished the latest layout.
        // Retry once without allowing an old render or a newer user scroll
        // to be overridden.
        let generation = self.render_generation.get();
        let user_epoch = self.user_scroll_epoch.get();
        schedule_anchor_scroll_retry(self.clone(), generation, user_epoch, offset, 0);
    }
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
    typography: RefCell<FontModel>,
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
    /// Quote container ranges and nesting depths, recorded from explicit
    /// render operations and painted by the stationary backing layer.
    pub quote_ranges: Rc<RefCell<Vec<QuoteRange>>>,
    /// (indent unit, bar width), refreshed with the shared FontModel.
    quote_metrics: Rc<Cell<(i32, i32)>>,
    /// Backing layer under the (transparent) view: paints the scheme
    /// background plus the code-block boxes. Kept for redraws on
    /// buffer/zoom changes; scroll redraws are wired in `new`.
    pub backing: gtk::DrawingArea,
    /// Native table grids anchored in the text buffer. They are removed
    /// explicitly before each refresh so old cells cannot leak into the
    /// next document snapshot.
    pub table_grids: Rc<RefCell<Vec<gtk::Grid>>>,
    /// Typed cells retained with their native labels so typography updates
    /// can rebuild semantic spans without losing links or inline styles.
    table_cell_labels: Rc<RefCell<Vec<TableCellLabel>>>,
    /// Shared preview stylesheet provider, retained for the tab's lifetime.
    _preview_css_provider: gtk::CssProvider,
    /// Shared table-padding provider; controller-created tabs use one
    /// provider because editor zoom is global. Standalone test tabs own theirs.
    table_css_provider: gtk::CssProvider,
    /// Rendered link text ranges and destinations, used for click and
    /// hover hit-testing without changing the read-only text buffer.
    pub link_ranges: Rc<RefCell<Vec<LinkRange>>>,
    /// Shared destination classification and dispatch for prose and table
    /// links. When no host handler is installed, external links still open
    /// via the system launcher and internal links are ignored.
    link_dispatcher: Rc<PreviewLinkDispatcher>,
    /// Buffer ranges for the most recently applied typed blocks. These
    /// are derived render state, replaced together on every refresh.
    rendered_block_offsets: Rc<RefCell<Vec<RenderedBlockOffset>>>,
    table_sync_generation: Rc<Cell<u64>>,
    /// Invalidates deferred scroll restoration when a newer render arrives.
    render_generation: Rc<Cell<u64>>,
    /// Native input notifications invalidate deferred scroll restoration.
    user_scroll_epoch: Rc<Cell<u64>>,
    /// Holds and then follows the old anchor during buffer validation.
    scroll_guard: Rc<ScrollGuard>,
}

fn bump_user_scroll_epoch(epoch: &Rc<Cell<u64>>) {
    epoch.set(epoch.get().wrapping_add(1));
}

impl PreviewTab {
    /// Standalone construction (tests and ad-hoc use): builds and
    /// installs its own CSS providers. Production previews go through
    /// `PreviewController`, which shares one provider pair across
    /// tabs via `new_with_css_provider`.
    pub fn new(source_path: PathBuf, model: &FontModel) -> Self {
        let provider = new_preview_css_provider();
        let table_provider = gtk::CssProvider::new();
        Self::new_with_css_provider(source_path, model, provider, table_provider)
    }

    /// Construct a preview with an already-installed shared CSS provider.
    /// The controller retains the same provider for all of its previews.
    pub fn new_with_css_provider(
        source_path: PathBuf,
        model: &FontModel,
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
            .left_margin(PREVIEW_TEXT_MARGIN)
            .right_margin(36)
            .top_margin(28)
            .bottom_margin(28)
            .vexpand(true)
            .hexpand(true)
            .build();
        // Create semantic tags in the buffer. The shared model applies
        // resolved family/size properties and metrics to GTK's tag table.
        make_tags(&buffer);
        model.apply_preview(&view, &buffer.tag_table());
        table_css_provider.load_from_string(&model.table_padding_css());
        let codeblock_ranges = Rc::new(RefCell::new(Vec::new()));
        let rule_offsets = Rc::new(RefCell::new(Vec::new()));
        let quote_ranges = Rc::new(RefCell::new(Vec::new()));
        let quote_metrics = Rc::new(Cell::new((
            model.quote_indent_unit(),
            model.quote_bar_width(),
        )));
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
        let draw_quotes = quote_ranges.clone();
        let draw_quote_metrics = quote_metrics.clone();
        let draw_view = view.downgrade();
        backing.set_draw_func(move |area, cr, width, height| {
            let Some(view) = draw_view.upgrade() else {
                return;
            };
            let codeblocks = draw_ranges.borrow();
            let rules = draw_rules.borrow();
            let quotes = draw_quotes.borrow();
            let decorations = BackingDecorations {
                codeblocks: &codeblocks,
                rules: &rules,
                quotes: &quotes,
                quote_metrics: draw_quote_metrics.get(),
            };
            draw_backing(cr, &view, area, &decorations, width, height);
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
            .max_content_width(PREVIEW_MAX_WIDTH_PX)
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
        let rendered_block_offsets = Rc::new(RefCell::new(Vec::new()));
        let render_generation = Rc::new(Cell::new(0));
        let scroll_guard = Rc::new(ScrollGuard::new(
            view.downgrade(),
            scrolled.downgrade(),
            backing.downgrade(),
            render_generation.clone(),
            user_scroll_epoch.clone(),
            rendered_block_offsets.clone(),
        ));
        let guard = scroll_guard.clone();
        adj.connect_value_changed(move |adjustment| {
            guard_scroll(adjustment, &guard);
        });
        let guard = scroll_guard.clone();
        adj.connect_changed(move |adjustment| {
            guard_scroll(adjustment, &guard);
        });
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
        let anchor_state = Rc::new(PreviewAnchorState {
            view: view.downgrade(),
            scrolled: scrolled.downgrade(),
            buffer: buffer.clone(),
            offsets: rendered_block_offsets.clone(),
            scroll_guard: scroll_guard.clone(),
            render_generation: render_generation.clone(),
            user_scroll_epoch: user_scroll_epoch.clone(),
        });
        let anchor_handler: Rc<dyn Fn(&str)> = {
            let state = anchor_state.clone();
            Rc::new(move |fragment| state.navigate(fragment))
        };
        let link_dispatcher = Rc::new(PreviewLinkDispatcher {
            source_path: source_path.clone(),
            handler: RefCell::new(None),
            anchor_handler,
        });
        let tab = Self {
            view,
            scrolled,
            container,
            buffer,
            find_tag,
            current_tag,
            source_path,
            typography: RefCell::new(model.clone()),
            _preview_css_provider: preview_css_provider,
            loading: Cell::new(true),
            image_cache: RefCell::new(HashMap::new()),
            codeblock_ranges,
            rule_offsets,
            quote_ranges,
            quote_metrics,
            backing,
            table_grids: Rc::new(RefCell::new(Vec::new())),
            table_cell_labels: Rc::new(RefCell::new(Vec::new())),
            table_css_provider,
            link_dispatcher,
            link_ranges: Rc::new(RefCell::new(Vec::new())),
            rendered_block_offsets,
            table_sync_generation: Rc::new(Cell::new(0)),
            render_generation,
            user_scroll_epoch,
            scroll_guard,
        };
        tab.install_table_resize_handler();
        tab.install_prose_link_interaction();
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

    /// Install the host's handler for classified link clicks. The app
    /// uses this to open internal file links as editor tabs; external
    /// links keep going to the default browser.
    pub fn set_link_handler(&self, handler: PreviewLinkHandler) {
        *self.link_dispatcher.handler.borrow_mut() = Some(handler);
    }

    /// Classify `dest` against this preview's source and dispatch it
    /// through the installed link handler (or the default external-only
    /// fallback). Programmatic callers and both event adapters use this
    /// same dispatcher.
    pub fn activate_link(&self, dest: &str) {
        self.link_dispatcher.activate(dest);
    }

    /// Scroll to a same-document heading fragment. The rendered block
    /// offsets are view state, so anchor navigation stays out of `App`.
    pub fn navigate_anchor(&self, fragment: &str) {
        self.link_dispatcher.navigate_anchor(fragment);
    }

    /// Install the prose adapter for the shared link interaction. The
    /// outer container is the event surface so it captures clicks before
    /// GtkTextView's selection gesture; the text view receives the cursor.
    fn install_prose_link_interaction(&self) {
        let ranges = self.link_ranges.clone();
        let view = self.view.downgrade();
        let container = self.container.downgrade();
        let hit_test = move |x: f64, y: f64| {
            let offset = offset_at(&view, &container, x, y)?;
            link_at_offset(&ranges.borrow(), offset)
        };
        install_link_interaction(
            self.container.upcast_ref(),
            self.view.upcast_ref(),
            &self.link_dispatcher,
            hit_test,
        );
    }

    /// Apply one resolved typography snapshot to tags, metrics, and tables.
    pub fn set_typography(&self, model: &FontModel) {
        *self.typography.borrow_mut() = model.clone();
        model.apply_preview(&self.view, &self.buffer.tag_table());
        self.quote_metrics
            .set((model.quote_indent_unit(), model.quote_bar_width()));
        let quote_depths: Vec<usize> = self
            .quote_ranges
            .borrow()
            .iter()
            .map(|range| range.depth)
            .collect();
        for depth in quote_depths {
            ensure_quote_tag(self, depth, model);
        }
        self.table_css_provider
            .load_from_string(&model.table_padding_css());
        let cell_labels = self.table_cell_labels.borrow().clone();
        for cell_label in cell_labels {
            let (_, attributes, _) = table_cell_attributes(&cell_label.cell, model);
            cell_label.label.set_attributes(Some(&attributes));
            cell_label.label.queue_resize();
        }
        let grids = self.table_grids.borrow().clone();
        for grid in grids {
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

/// Hit-test a container-coordinate point against the view's buffer
/// through weak references, so handlers installed before the tab is
/// attached (or after it is dropped) simply miss instead of panicking.
fn offset_at(
    view: &gtk::glib::WeakRef<gtk::TextView>,
    container: &gtk::glib::WeakRef<gtk::Overlay>,
    x: f64,
    y: f64,
) -> Option<i32> {
    let view = view.upgrade()?;
    let container = container.upgrade()?;
    preview_offset_at_location(&view, &container, x, y)
}

/// Convert a click in the outer preview container to a text-buffer
/// offset. GtkTextView's hit-testing uses text-area Y coordinates, so
/// remove the top margin and add the current scroll offset.
pub fn preview_offset_at_location(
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

pub fn link_at_offset(ranges: &[LinkRange], offset: i32) -> Option<String> {
    ranges
        .iter()
        .find(|(start, end, _)| offset >= *start && offset < *end)
        .map(|(_, _, url)| url.clone())
}

/// The hand cursor used over links: the freedesktop "pointer" name,
/// with the legacy X11 "hand2" as a fallback for themes without it.
fn hand_cursor() -> Option<gtk::gdk::Cursor> {
    gtk::gdk::Cursor::from_name("pointer", None)
        .or_else(|| gtk::gdk::Cursor::from_name("hand2", None))
}

/// Compatibility adapter for callers that already have buffer offsets.
/// It delegates to the same cursor-state function used by the shared
/// prose/table interaction installer; `hovering` suppresses repeated updates.
pub fn update_link_hover_cursor(
    view: &gtk::TextView,
    ranges: &[LinkRange],
    hovering: &Cell<bool>,
    offset: Option<i32>,
) {
    let link = offset.and_then(|offset| link_at_offset(ranges, offset));
    apply_link_hover_cursor(view.upcast_ref(), link, hovering);
}

/// Apply the shared cursor state machine to either a text view or a native
/// table label. Hit-testing stays in the rendering adapter, but cursor
/// selection and leave/reset behavior have one implementation.
fn apply_link_hover_cursor(widget: &gtk::Widget, link: Option<String>, hovering: &Cell<bool>) {
    let over_link = link.is_some();
    if over_link == hovering.get() {
        return;
    }
    hovering.set(over_link);
    if over_link {
        if let Some(cursor) = hand_cursor() {
            widget.set_cursor(Some(&cursor));
        }
    } else {
        widget.set_cursor(None);
    }
}

fn update_link_hover_from_hit_test(
    cursor_widget: &glib::WeakRef<gtk::Widget>,
    hovering: &Cell<bool>,
    hit_test: &PreviewLinkHitTest,
    x: f64,
    y: f64,
) {
    let Some(cursor_widget) = cursor_widget.upgrade() else {
        return;
    };
    let link = hit_test(x, y);
    apply_link_hover_cursor(&cursor_widget, link, hovering);
}

/// Install the same click and hover interaction for prose and table links.
/// `controller_widget` receives events in its own coordinates; `cursor_widget`
/// is the widget whose cursor should change. The hit-test adapter is the only
/// rendering-specific part: buffer offsets for prose, Pango indices for tables.
fn install_link_interaction<F>(
    controller_widget: &gtk::Widget,
    cursor_widget: &gtk::Widget,
    dispatcher: &Rc<PreviewLinkDispatcher>,
    hit_test: F,
) where
    F: Fn(f64, f64) -> Option<String> + 'static,
{
    let hit_test: PreviewLinkHitTest = Rc::new(hit_test);
    let gesture = gtk::GestureClick::new();
    gesture.set_button(1);
    gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
    let click_hit_test = hit_test.clone();
    let click_dispatcher = dispatcher.clone();
    gesture.connect_pressed(move |_, n_press, x, y| {
        if n_press != 1 {
            return;
        }
        if let Some(url) = click_hit_test(x, y) {
            click_dispatcher.activate(&url);
        }
    });
    controller_widget.add_controller(gesture);

    let motion = gtk::EventControllerMotion::new();
    motion.set_propagation_phase(gtk::PropagationPhase::Capture);
    let hovering = Rc::new(Cell::new(false));
    let cursor_widget_ref = cursor_widget.downgrade();
    let enter_cursor = cursor_widget_ref.clone();
    let enter_hovering = hovering.clone();
    let enter_hit_test = hit_test.clone();
    motion.connect_enter(move |_, x, y| {
        update_link_hover_from_hit_test(&enter_cursor, &enter_hovering, &enter_hit_test, x, y);
    });
    let motion_cursor = cursor_widget_ref.clone();
    let motion_hovering = hovering.clone();
    motion.connect_motion(move |_, x, y| {
        update_link_hover_from_hit_test(&motion_cursor, &motion_hovering, &hit_test, x, y);
    });
    motion.connect_leave(move |_| {
        if let Some(cursor_widget) = cursor_widget_ref.upgrade() {
            apply_link_hover_cursor(&cursor_widget, None, &hovering);
        }
    });
    controller_widget.add_controller(motion);
}

/// Where a Markdown link destination leads, relative to the preview's
/// source file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewLinkTarget {
    /// A URI with a scheme (`https://…`, `mailto:…`) or a
    /// protocol-relative `//…` destination: open with the system
    /// launcher (the default browser for web URLs).
    External(String),
    /// A file path resolved against the source file's directory,
    /// with any `#fragment`/`?query` stripped and `.`/`..`
    /// normalized lexically. Open inside the app.
    Internal(PathBuf),
    /// A bare `#fragment`/`?query` (or empty) destination referring to
    /// the current document. The payload is the decoded fragment without
    /// the leading `#`.
    Anchor(String),
}

/// Handler invoked for external/internal destinations. Same-document
/// anchors are consumed locally before this handler is called.
pub type PreviewLinkHandler = Rc<dyn Fn(PreviewLinkTarget)>;

/// Classify a Markdown link destination against the preview's source
/// path. Any destination carrying a URI scheme is external, except
/// `file:` URLs, which name a local path; everything else is a path
/// relative to the source file's directory (or absolute).
pub fn classify_preview_link(dest: &str, source_path: &Path) -> PreviewLinkTarget {
    let dest = dest.trim();
    if dest.is_empty() {
        return PreviewLinkTarget::Anchor(String::new());
    }
    if dest.starts_with('?') {
        let fragment = dest
            .split_once('#')
            .map(|(_, fragment)| fragment)
            .unwrap_or("");
        return PreviewLinkTarget::Anchor(percent_decode(fragment));
    }
    if let Some(fragment) = dest.strip_prefix('#') {
        return PreviewLinkTarget::Anchor(percent_decode(fragment));
    }
    if dest.starts_with("//") {
        return PreviewLinkTarget::External(dest.to_string());
    }
    if let Some(scheme) = uri_scheme(dest) {
        if scheme.eq_ignore_ascii_case("file") {
            let rest = &dest[scheme.len() + 1..];
            let rest = rest.strip_prefix("//").unwrap_or(rest);
            let rest = rest
                .strip_prefix("localhost/")
                .map(|tail| format!("/{tail}"))
                .unwrap_or_else(|| rest.to_string());
            let decoded = percent_decode(&rest);
            return if decoded.is_empty() {
                PreviewLinkTarget::Anchor(String::new())
            } else {
                PreviewLinkTarget::Internal(resolve_internal(&decoded, source_path))
            };
        }
        return PreviewLinkTarget::External(dest.to_string());
    }
    let path_part = dest.split(['#', '?']).next().unwrap_or("");
    if path_part.is_empty() {
        let fragment = dest
            .split_once('#')
            .map(|(_, fragment)| fragment)
            .unwrap_or("");
        return PreviewLinkTarget::Anchor(percent_decode(fragment));
    }
    PreviewLinkTarget::Internal(resolve_internal(&percent_decode(path_part), source_path))
}

/// The URI scheme of `dest`, if the text before the first `:` is a
/// valid scheme (`ALPHA *( ALPHA / DIGIT / "+" / "-" / "." )`).
fn uri_scheme(dest: &str) -> Option<&str> {
    let colon = dest.find(':')?;
    let scheme = &dest[..colon];
    if scheme.is_empty() || !scheme.as_bytes()[0].is_ascii_alphabetic() {
        return None;
    }
    scheme
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        .then_some(scheme)
}

fn resolve_internal(decoded: &str, source_path: &Path) -> PathBuf {
    let joined = if Path::new(decoded).is_absolute() {
        PathBuf::from(decoded)
    } else {
        source_path
            .parent()
            .map_or_else(|| PathBuf::from(decoded), |parent| parent.join(decoded))
    };
    normalize_path(&joined)
}

/// Collapse `.` and `..` components without touching the filesystem.
fn normalize_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir => out.push("/"),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            Component::Normal(part) => out.push(part),
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
        }
    }
    out
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let decoded = if bytes[i] == b'%' && i + 2 < bytes.len() {
            match (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                (Some(hi), Some(lo)) => Some((hi * 16 + lo) as u8),
                _ => None,
            }
        } else {
            None
        };
        match decoded {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn schedule_anchor_scroll_retry(
    state: Rc<PreviewAnchorState>,
    generation: u64,
    user_epoch: u64,
    offset: i32,
    attempt: u8,
) {
    const MAX_ATTEMPTS: u8 = 12;
    glib::idle_add_local_once(move || {
        if state.render_generation.get() != generation
            || state.user_scroll_epoch.get() != user_epoch
        {
            return;
        }
        if let (Some(view), Some(scrolled)) = (state.view.upgrade(), state.scrolled.upgrade()) {
            scroll_preview_to_offset(&view, &scrolled, &state.buffer, offset);
        }
        if attempt + 1 < MAX_ATTEMPTS {
            schedule_anchor_scroll_retry(state, generation, user_epoch, offset, attempt + 1);
        }
    });
}

fn scroll_preview_to_offset(
    view: &gtk::TextView,
    scrolled: &gtk::ScrolledWindow,
    buffer: &gtk::TextBuffer,
    offset: i32,
) {
    let iter = buffer.iter_at_offset(offset);
    // `iter_location` is in buffer coordinates, unlike `visible_rect`.
    // Setting the adjustment directly is deterministic even before GTK's
    // asynchronous `scroll_to_iter` layout pass has settled.
    let target_y = view.iter_location(&iter).y();
    let adjustment = scrolled.vadjustment();
    let upper = (adjustment.upper() - adjustment.page_size()).max(adjustment.lower());
    adjustment.set_value((target_y as f64).clamp(adjustment.lower(), upper));
}

/// Open an external link with the system launcher (the default
/// browser for web URLs). The parent window is optional, so this
/// does not depend on the view's root being realized.
pub fn open_preview_link(url: &str) {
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

const RULE_LINE_WIDTH: f64 = 1.0;

/// Paint the preview surface with the editor scheme's text
/// background/foreground via a display CSS provider (gtk4-rs has no
/// `override_*` helpers). Colors come from the scheme, never hardcoded.
pub fn new_preview_css_provider() -> gtk::CssProvider {
    let provider = gtk::CssProvider::new();
    install_preview_css(&provider);
    provider
}

fn install_preview_css(provider: &gtk::CssProvider) {
    let palette = PreviewPalette::current();
    let Some(bg) = &palette.background else {
        return;
    };
    let foreground = palette.foreground.as_ref().map(hex_color);
    // The view itself stays transparent: the backing drawing area
    // paints the scheme background (and the code-block boxes).
    let mut css = ".preview-view { background: transparent; }".to_string();
    if let Some(fg) = &foreground {
        css.push_str(&format!(".preview-view {{ color: {fg}; }}"));
    }
    // The scrolled window and its viewport sit above the backing
    // painter, so they must not paint an opaque background over it.
    css.push_str(".preview-scroll, .preview-scroll viewport { background: transparent; }");
    css.push_str(&format!(
        ".preview-container {{ background: {}; }}",
        hex_color(bg)
    ));
    let panel = palette.panel_background.as_ref().map(hex_color);
    let table_border = panel.as_deref().unwrap_or("@borders");
    // Table headers and borders share the code-panel tint. Use the scheme
    // foreground for contrast, with the old GTK colors as a fallback if
    // derivation is incomplete.
    let table_header_css = match (&panel, &foreground) {
        (Some(panel), Some(fg)) => format!(
            ".preview-table .preview-table-header {{ background: {panel}; color: {fg}; font-weight: 700; }}"
        ),
        _ => ".preview-table .preview-table-header { background: @theme_selected_bg_color; color: @theme_selected_fg_color; font-weight: 700; }".to_string(),
    };
    css.push_str(&format!(
        r#"
.preview-table {{
    border: 1px solid {table_border};
    border-radius: {CODE_PANEL_RADIUS}px;
}}
.preview-table .preview-table-top-left {{
    border-top-left-radius: {CODE_PANEL_RADIUS}px;
}}
.preview-table .preview-table-top-right {{
    border-top-right-radius: {CODE_PANEL_RADIUS}px;
}}
.preview-table .preview-table-bottom-left {{
    border-bottom-left-radius: {CODE_PANEL_RADIUS}px;
}}
.preview-table .preview-table-bottom-right {{
    border-bottom-right-radius: {CODE_PANEL_RADIUS}px;
}}
.preview-table .preview-table-cell,
.preview-table .preview-table-header {{
    border-right: 1px solid {table_border};
    border-bottom: 1px solid {table_border};
}}
"#
    ));
    css.push_str(&table_header_css);
    provider.load_from_string(&css);
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

/// Geometry shared by code panels, rules, and link hit-testing. All
/// conversions go through GTK's widget-window coordinates; no parallel
/// scroll/margin arithmetic is needed.
pub struct PreviewDecorationLayout;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CanvasRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl PreviewDecorationLayout {
    pub fn display_line_y_range(view: &gtk::TextView, iter: &gtk::TextIter) -> (i32, i32) {
        let location = view.iter_location(iter);
        (location.y(), location.height())
    }

    pub fn text_column(view: &gtk::TextView, backing: &gtk::DrawingArea) -> Option<(f64, f64)> {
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

    pub fn buffer_y_to_backing(
        view: &gtk::TextView,
        backing: &gtk::DrawingArea,
        y: i32,
    ) -> Option<f64> {
        let (_, window_y) = view.buffer_to_window_coords(gtk::TextWindowType::Widget, 0, y);
        let point =
            view.compute_point(backing, &gtk::graphene::Point::new(0.0, window_y as f32))?;
        Some(point.y() as f64)
    }

    pub fn code_panel(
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

    /// Rectangle for one quote's vertical bar. Trailing generated
    /// paragraph separators are excluded from the painted height, while
    /// separators between quote paragraphs remain inside the container.
    pub fn quote_bar(
        view: &gtk::TextView,
        backing: &gtk::DrawingArea,
        range: &QuoteRange,
        indent: i32,
        bar_width: i32,
    ) -> Option<CanvasRect> {
        let buffer = view.buffer();
        let char_count = buffer.char_count();
        let mut start = range.start.clamp(0, char_count);
        let mut end = range.end.clamp(start, char_count);
        while start < end && buffer.iter_at_offset(start).char() == '\n' {
            start += 1;
        }
        while end > start && buffer.iter_at_offset(end - 1).char() == '\n' {
            end -= 1;
        }
        if end <= start {
            return None;
        }
        let first = buffer.iter_at_offset(start);
        let last = buffer.iter_at_offset(end - 1);
        let (first_y, _) = Self::display_line_y_range(view, &first);
        let (last_y, last_height) = Self::display_line_y_range(view, &last);
        let top = Self::buffer_y_to_backing(view, backing, first_y)?;
        let bottom = Self::buffer_y_to_backing(view, backing, last_y + last_height)?;
        let (left, _) = Self::text_column(view, backing)?;
        let indent = indent.max(1);
        let bar_width = bar_width.max(1);
        let depth = range.depth.max(1) as i32;
        let gutter = ((depth - 1).saturating_mul(indent) + (indent - bar_width).max(0) / 2) as f64;
        Some(CanvasRect {
            x: left + gutter,
            y: top,
            width: bar_width as f64,
            height: (bottom - top).max(0.0),
        })
    }

    pub fn rule_center(
        view: &gtk::TextView,
        backing: &gtk::DrawingArea,
        offset: i32,
    ) -> Option<f64> {
        let iter = view.buffer().iter_at_offset(offset);
        let (y, height) = Self::display_line_y_range(view, &iter);
        Self::buffer_y_to_backing(view, backing, y + height / 2)
    }
}

pub const CODE_PANEL_VERTICAL_PADDING: f64 = 10.0;
const CODE_PANEL_RADIUS: f64 = 6.0;

struct BackingDecorations<'a> {
    codeblocks: &'a [(i32, i32)],
    rules: &'a [i32],
    quotes: &'a [QuoteRange],
    quote_metrics: (i32, i32),
}

/// Paint the scheme background and native decorations on the stationary
/// backing layer. GTK performs all buffer/widget coordinate conversions.
fn draw_backing(
    cr: &cairo::Context,
    view: &gtk::TextView,
    backing: &gtk::DrawingArea,
    decorations: &BackingDecorations<'_>,
    width: i32,
    height: i32,
) {
    let palette = PreviewPalette::cached();
    let Some(bg) = &palette.background else {
        return;
    };
    cr.set_source_rgba(bg.red() as f64, bg.green() as f64, bg.blue() as f64, 1.0);
    cr.rectangle(0.0, 0.0, width as f64, height as f64);
    let _ = cr.fill();
    if let Some(quote) = &palette.quote_bar {
        cr.set_source_rgba(
            quote.color.red() as f64,
            quote.color.green() as f64,
            quote.color.blue() as f64,
            quote.alpha as f64,
        );
        for range in decorations.quotes {
            let Some(rect) = PreviewDecorationLayout::quote_bar(
                view,
                backing,
                range,
                decorations.quote_metrics.0,
                decorations.quote_metrics.1,
            ) else {
                continue;
            };
            if rect.height <= 0.0 || rect.y + rect.height < 0.0 || rect.y > height as f64 {
                continue;
            }
            cr.rectangle(rect.x, rect.y, rect.width, rect.height);
            let _ = cr.fill();
        }
    }
    let Some(panel) = &palette.panel_background else {
        return;
    };
    cr.set_source_rgba(
        panel.red() as f64,
        panel.green() as f64,
        panel.blue() as f64,
        1.0,
    );
    for &(start, end) in decorations.codeblocks {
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

    if let Some(rule) = &palette.rule {
        cr.set_source_rgba(
            rule.color.red() as f64,
            rule.color.green() as f64,
            rule.color.blue() as f64,
            rule.alpha as f64,
        );
        let Some((left, right)) = PreviewDecorationLayout::text_column(view, backing) else {
            return;
        };
        for &offset in decorations.rules {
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

fn ensure_quote_tag(tab: &PreviewTab, depth: usize, model: &FontModel) {
    let name = format!("quote-{depth}");
    let table = tab.buffer.tag_table();
    let tag = table.lookup(&name).unwrap_or_else(|| {
        let tag = gtk::TextTag::new(Some(&name));
        table.add(&tag);
        tag
    });
    let depth = i32::try_from(depth).unwrap_or(i32::MAX);
    let margin =
        PREVIEW_TEXT_MARGIN.saturating_add(model.quote_indent_unit().saturating_mul(depth.max(1)));
    tag.set_property("left-margin", margin);
    let padding = model.quote_line_padding(&tab.view.create_pango_context());
    tag.set_property("pixels-above-lines", padding.0);
    tag.set_property("pixels-below-lines", padding.1);
}

fn quote_tag_names(tags: &[String], depth: Option<usize>) -> Vec<String> {
    let mut names = tags.to_vec();
    if let Some(depth) = depth {
        if !names.iter().any(|tag| tag == "quote") {
            names.push("quote".into());
        }
        let depth_tag = format!("quote-{depth}");
        if !names.contains(&depth_tag) {
            names.push(depth_tag);
        }
    }
    names
}

// Tags carry weight/underline plus foreground/background colors taken
// from the editor's style scheme (never hardcoded). FontModel applies
// family, size, and line metrics separately to GTK's tag table.
// `body` first: tags added later have higher priority, so headings and
// inline styles must come after it. FontModel gives inline code its own
// monospace size instead of inheriting the surrounding prose size.
fn make_tags(buffer: &gtk::TextBuffer) {
    let mk = |name: &str, props: &[(&str, &dyn glib::value::ToValue)]| {
        buffer
            .create_tag(Some(name), props)
            .unwrap_or_else(|| gtk::TextTag::new(Some(name)))
    };
    let palette = PreviewPalette::current();
    let mut m: HashMap<String, gtk::TextTag> = HashMap::new();
    m.insert("body".into(), mk("body", &[]));
    // The parser places a generated newline before each Rule op. Tag
    // that newline when it is inserted so GTK gives the rule its own
    // deliberate layout height while retaining the flat text stream.
    m.insert("rule".into(), mk("rule", &[]));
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
    let panel_hex = palette.panel_background.as_ref().map(hex_color);
    // Inline code uses the code-panel tint and statement foreground;
    // FontModel supplies its monospace family and independent size.
    let code_fg = palette.inline_code_foreground.as_ref().map(hex_color);
    let code = match (&panel_hex, &code_fg) {
        (Some(bg), Some(fg)) => mk(
            "code",
            &[("background", &bg.as_str()), ("foreground", &fg.as_str())],
        ),
        (Some(bg), None) => mk("code", &[("background", &bg.as_str())]),
        (None, Some(fg)) => mk("code", &[("foreground", &fg.as_str())]),
        (None, None) => mk("code", &[]),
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
        mk("codeblock", &[("left_margin", &48), ("right_margin", &48)]),
    );
    let link_hex = palette.link_foreground.as_ref().map(hex_color);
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
    // Quote layout is depth-aware and installed by `ensure_quote_tag`;
    // the common tag deliberately has no italic or fixed-margin style.
    m.insert("quote".into(), mk("quote", &[]));
    let muted_hex = palette.muted_foreground.as_ref().map(hex_color);
    let muted = match &muted_hex {
        Some(hex) => mk("muted", &[("foreground", &hex.as_str())]),
        None => mk("muted", &[]),
    };
    m.insert("muted".into(), muted);
    // PreviewPalette owns the scheme fallback order, including the
    // Adwaita keyword-to-statement fallback and bold flag.
    let syntax_styles = [
        ("hl-keyword", &palette.keyword),
        ("hl-string", &palette.string),
        ("hl-comment", &palette.comment),
        ("hl-number", &palette.number),
    ];
    for (name, style) in syntax_styles {
        let color = style.foreground.as_ref().map(hex_color);
        let bold = style.bold;
        let tag = match &color {
            Some(hex) if bold => mk(name, &[("foreground", &hex.as_str()), ("weight", &700)]),
            Some(hex) => mk(name, &[("foreground", &hex.as_str())]),
            None if bold => mk(name, &[("weight", &700)]),
            None => mk(name, &[]),
        };
        m.insert(name.into(), tag);
    }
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

/// GtkTextView can reset its adjustment while a buffer is replaced and
/// validated. Hold the old pixel offset during that work, then follow
/// the saved content anchor as layout arrives. Never override a newer
/// user scroll or a newer render.
type GeometrySample = (i32, i32, f64, f64);

struct ScrollGuard {
    active: Cell<bool>,
    generation: Cell<u64>,
    expected_user_scroll_epoch: Cell<u64>,
    value: Cell<f64>,
    updating: Cell<bool>,
    attempt: Cell<u8>,
    last_sample: RefCell<Option<GeometrySample>>,
    render_generation: Rc<Cell<u64>>,
    user_scroll_epoch: Rc<Cell<u64>>,
    view: glib::WeakRef<gtk::TextView>,
    scrolled: glib::WeakRef<gtk::ScrolledWindow>,
    backing: glib::WeakRef<gtk::DrawingArea>,
    snapshot: RefCell<Option<ScrollSnapshot>>,
    block_offsets: Rc<RefCell<Vec<RenderedBlockOffset>>>,
}

impl ScrollGuard {
    fn new(
        view: glib::WeakRef<gtk::TextView>,
        scrolled: glib::WeakRef<gtk::ScrolledWindow>,
        backing: glib::WeakRef<gtk::DrawingArea>,
        render_generation: Rc<Cell<u64>>,
        user_scroll_epoch: Rc<Cell<u64>>,
        block_offsets: Rc<RefCell<Vec<RenderedBlockOffset>>>,
    ) -> Self {
        Self {
            active: Cell::new(false),
            generation: Cell::new(0),
            expected_user_scroll_epoch: Cell::new(0),
            value: Cell::new(0.0),
            updating: Cell::new(false),
            attempt: Cell::new(0),
            last_sample: RefCell::new(None),
            render_generation,
            user_scroll_epoch,
            view,
            scrolled,
            backing,
            snapshot: RefCell::new(None),
            block_offsets,
        }
    }

    fn start(&self, generation: u64, expected_user_scroll_epoch: u64, value: f64) {
        self.generation.set(generation);
        self.expected_user_scroll_epoch
            .set(expected_user_scroll_epoch);
        self.value.set(value);
        self.attempt.set(0);
        self.last_sample.borrow_mut().take();
        self.snapshot.borrow_mut().take();
        self.active.set(true);
    }

    fn set_snapshot(&self, snapshot: ScrollSnapshot) {
        *self.snapshot.borrow_mut() = Some(snapshot);
    }

    fn stop(&self, generation: u64) {
        if self.generation.get() == generation {
            self.active.set(false);
        }
    }

    fn cancel(&self) {
        self.active.set(false);
        self.snapshot.borrow_mut().take();
        self.last_sample.borrow_mut().take();
    }
}

fn guard_scroll(adjustment: &gtk::Adjustment, guard: &ScrollGuard) {
    if !guard.active.get() {
        return;
    }
    if guard.user_scroll_epoch.get() != guard.expected_user_scroll_epoch.get() {
        guard.active.set(false);
        return;
    }
    if guard.updating.get() {
        return;
    }
    let snapshot = guard.snapshot.borrow().as_ref().copied();
    let value = match (guard.view.upgrade(), guard.scrolled.upgrade(), snapshot) {
        (Some(view), Some(scrolled), Some(snapshot)) => {
            let Some(value) = scroll_target(
                &view,
                &scrolled,
                snapshot,
                guard.block_offsets.as_ref(),
                true,
            ) else {
                // GTK can briefly report an empty range while it
                // validates the buffer. Leave the adjustment alone;
                // the next layout notification will retry the anchor.
                return;
            };
            value
        }
        _ => guard.value.get(),
    };
    guard.updating.set(true);
    let upper = (adjustment.upper() - adjustment.page_size()).max(adjustment.lower());
    adjustment.set_value(value.clamp(adjustment.lower(), upper));
    guard.updating.set(false);
}

fn capture_scroll(tab: &PreviewTab) -> ScrollSnapshot {
    let view = &tab.view;
    let visible = view.visible_rect();
    // The viewport top can sit in a line's above-padding, where
    // `iter_at_location` returns `None` (and `visible.y()` can be
    // negative). Probe downward to the first real line instead of
    // giving up and losing the anchor entirely.
    let mut probe_y = visible.y().max(0);
    let probed = loop {
        if probe_y > visible.y() + visible.height() {
            break None;
        }
        if let Some(iter) = view.iter_at_location(view.left_margin(), probe_y) {
            break Some(iter);
        }
        probe_y += 1;
    };
    let (anchor, block_anchor) = probed
        .map(|iter| {
            let offset = iter.offset();
            let block_anchor = {
                let offsets = tab.rendered_block_offsets.borrow();
                // Source-ordered blocks put nested children after their
                // containers, so reverse lookup selects the innermost one.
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

fn scroll_target(
    view: &gtk::TextView,
    scrolled: &gtk::ScrolledWindow,
    snapshot: ScrollSnapshot,
    block_offsets: &RefCell<Vec<RenderedBlockOffset>>,
    allow_retry: bool,
) -> Option<f64> {
    let adjustment = scrolled.vadjustment();
    let lower = adjustment.lower();
    let upper = (adjustment.upper() - adjustment.page_size()).max(lower);
    if allow_retry
        && snapshot.value > lower
        && adjustment.upper() <= adjustment.page_size()
        && view.buffer().char_count() > 0
    {
        return None;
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
    Some(value.clamp(lower, upper))
}

impl ScrollGuard {
    fn restore(
        &self,
        view: &gtk::TextView,
        scrolled: &gtk::ScrolledWindow,
        generation: u64,
        allow_retry: bool,
    ) -> bool {
        let Some(snapshot) = self.snapshot.borrow().as_ref().copied() else {
            return false;
        };
        let Some(value) = scroll_target(
            view,
            scrolled,
            snapshot,
            self.block_offsets.as_ref(),
            allow_retry,
        ) else {
            return false;
        };
        self.stop(generation);
        scrolled.vadjustment().set_value(value);
        true
    }
}

fn schedule_scroll_restore(
    guard: Rc<ScrollGuard>,
    generation: u64,
    expected_user_scroll_epoch: u64,
) {
    // The dynamic guard follows layout notifications. This settled
    // idle pass performs the final restore and then releases it, so
    // later user input and ordinary scrolling are not intercepted.
    glib::idle_add_local_once(move || {
        if guard.render_generation.get() != generation || guard.generation.get() != generation {
            return;
        }
        if guard.user_scroll_epoch.get() != expected_user_scroll_epoch {
            guard.stop(generation);
            return;
        }
        if guard.snapshot.borrow().is_none() {
            guard.active.set(false);
            return;
        }
        let (Some(view), Some(scrolled)) = (guard.view.upgrade(), guard.scrolled.upgrade()) else {
            guard.stop(generation);
            return;
        };
        let sample = (
            view.visible_rect().y(),
            view.visible_rect().height(),
            scrolled.vadjustment().value(),
            scrolled.vadjustment().upper(),
        );
        let attempt = guard.attempt.get();
        let last_sample = *guard.last_sample.borrow();
        if attempt < 30 && last_sample.is_none_or(|last| last != sample) {
            *guard.last_sample.borrow_mut() = Some(sample);
            guard.attempt.set(attempt + 1);
            schedule_scroll_restore(guard, generation, expected_user_scroll_epoch);
            return;
        }
        *guard.last_sample.borrow_mut() = Some(sample);
        if !guard.restore(&view, &scrolled, generation, attempt < 30) {
            guard.attempt.set(attempt + 1);
            schedule_scroll_restore(guard, generation, expected_user_scroll_epoch);
            return;
        }
        if let Some(backing) = guard.backing.upgrade() {
            backing.queue_draw();
        }
    });
}

/// Apply a typed render batch to the preview buffer (main thread only).
pub fn apply(tab: &PreviewTab, batch: &RenderBatch) {
    let old_len = tab.buffer.char_count();
    let had_content = old_len > 0;
    let scroll = capture_scroll(tab);
    let expected_user_scroll_epoch = tab.user_scroll_epoch.get();
    let generation = tab.render_generation.get().wrapping_add(1);
    tab.render_generation.set(generation);
    tab.scroll_guard.cancel();
    if had_content {
        tab.scroll_guard
            .start(generation, expected_user_scroll_epoch, scroll.value);
    }
    let buf = tab.buffer.clone();
    let old_grids = std::mem::take(&mut *tab.table_grids.borrow_mut());
    for grid in old_grids {
        tab.view.remove(&grid);
    }
    tab.codeblock_ranges.borrow_mut().clear();
    tab.rule_offsets.borrow_mut().clear();
    tab.quote_ranges.borrow_mut().clear();
    tab.link_ranges.borrow_mut().clear();
    tab.table_cell_labels.borrow_mut().clear();
    tab.rendered_block_offsets.borrow_mut().clear();
    let base_dir = tab
        .source_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_default();
    let mut rendered_block_offsets = Vec::new();
    let mut op_offsets = vec![0; batch.ops.len() + 1];
    let mut active_quotes: Vec<(BlockId, usize, i32)> = Vec::new();
    for block in &batch.blocks {
        let block_start = buf.end_iter().offset();
        op_offsets[block.op_start] = block_start;
        for (op_index, op) in batch.ops[block.op_start..block.op_end].iter().enumerate() {
            let op_position = block.op_start + op_index;
            op_offsets[op_position] = buf.end_iter().offset();
            match op {
                RenderOp::Text { text, tags } => {
                    let start = buf.end_iter().offset();
                    let quote_depth = active_quotes.last().map(|(_, depth, _)| *depth);
                    let owned_names = quote_tag_names(tags, quote_depth);
                    let names: Vec<&str> = owned_names.iter().map(|s| s.as_str()).collect();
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
                    let quote_depth = active_quotes.last().map(|(_, depth, _)| *depth);
                    let owned_names = quote_tag_names(tags, quote_depth);
                    let names: Vec<&str> = owned_names.iter().map(|s| s.as_str()).collect();
                    buf.insert_with_tags_by_name(&mut buf.end_iter(), text, &names);
                    let end = buf.end_iter().offset();
                    tab.link_ranges.borrow_mut().push((start, end, url.clone()));
                }
                RenderOp::Image { url, alt } => {
                    let next_op = batch.ops.get(block.op_start + op_index + 1);
                    insert_image_or_placeholder(&buf, tab, &base_dir, url, alt, next_op);
                }
                RenderOp::Table { rows } => insert_table(&buf, tab, rows),
                RenderOp::Rule => insert_rule(&buf, tab, old_len),
                RenderOp::QuoteStart { id, depth } => {
                    let model = tab.typography.borrow().clone();
                    ensure_quote_tag(tab, *depth, &model);
                    active_quotes.push((*id, *depth, buf.end_iter().offset()));
                }
                RenderOp::QuoteEnd { id } => {
                    let matches = active_quotes
                        .last()
                        .is_some_and(|(active_id, _, _)| active_id == id);
                    if matches {
                        let (id, depth, start) = active_quotes.pop().unwrap();
                        tab.quote_ranges.borrow_mut().push(QuoteRange {
                            id,
                            start,
                            end: buf.end_iter().offset(),
                            depth,
                        });
                    }
                }
            }
            op_offsets[op_position + 1] = buf.end_iter().offset();
        }
        op_offsets[block.op_end] = buf.end_iter().offset();
    }
    for block in &batch.anchor_blocks {
        rendered_block_offsets.push(RenderedBlockOffset {
            id: block.id,
            start: op_offsets[block.op_start],
            end: op_offsets[block.op_end],
            heading_slug: block.heading_slug.clone(),
        });
    }
    let new_len = buf.char_count() - old_len;
    if had_content && new_len > 0 {
        // The appended ranges are absolute until the old prefix is
        // removed. Move into the appended copy first: deleting the
        // visible old prefix otherwise resets GtkTextView's adjustment.
        for (start, end) in tab.codeblock_ranges.borrow_mut().iter_mut() {
            *start -= old_len;
            *end -= old_len;
        }
        for offset in tab.rule_offsets.borrow_mut().iter_mut() {
            *offset -= old_len;
        }
        for range in tab.quote_ranges.borrow_mut().iter_mut() {
            range.start -= old_len;
            range.end -= old_len;
        }
        for (start, end, _) in tab.link_ranges.borrow_mut().iter_mut() {
            *start -= old_len;
            *end -= old_len;
        }
        for block in &mut rendered_block_offsets {
            block.start -= old_len;
            block.end -= old_len;
        }
        let adjustment = tab.scrolled.vadjustment();
        tab.scroll_guard.updating.set(true);
        let upper = (adjustment.upper() - adjustment.page_size()).max(adjustment.lower());
        adjustment.set_value(upper);
        let mut start = buf.start_iter();
        let mut old_end = buf.iter_at_offset(old_len);
        buf.delete(&mut start, &mut old_end);
        let upper = (adjustment.upper() - adjustment.page_size()).max(adjustment.lower());
        adjustment.set_value(scroll.value.clamp(adjustment.lower(), upper));
        tab.scroll_guard.updating.set(false);
    } else if had_content {
        buf.set_text("");
    }
    *tab.rendered_block_offsets.borrow_mut() = rendered_block_offsets;
    if had_content && new_len > 0 {
        tab.scroll_guard.set_snapshot(scroll);
    }
    tab.backing.queue_draw();
    tab.scrolled.queue_resize();
    if had_content && new_len > 0 {
        // Restore after GTK has had a chance to lay out the replacement
        // buffer. A newer render or real user scroll cancels this pass.
        schedule_scroll_restore(
            tab.scroll_guard.clone(),
            generation,
            expected_user_scroll_epoch,
        );
    } else {
        let backing = tab.backing.clone();
        glib::idle_add_local_once(move || backing.queue_draw());
    }
    tab.loading.set(false);
}

/// Render markdown text into the preview buffer (parse + apply).
/// The app path parses on the worker and applies with `apply`; this
/// convenience entry composes the two for direct rendering.
pub fn render(tab: &PreviewTab, markdown: &str) {
    let document = crate::preview::parse_document(markdown);
    let batch = crate::preview::render_batch(&document);
    apply(tab, &batch);
}

#[allow(deprecated)]
fn install_table_padding(label: &gtk::Label, provider: &gtk::CssProvider) {
    // GTK style providers are not inherited from a grid ancestor for label
    // padding. Install the shared provider on each label, as required by GTK.
    label
        .style_context()
        .add_provider(provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
}

pub fn allocated_text_width(view: &gtk::TextView) -> i32 {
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

pub fn table_width(view: &gtk::TextView) -> i32 {
    let width = allocated_text_width(view);
    (width - view.left_margin() - view.right_margin()).max(1)
}

pub fn sync_table_widths(view: &gtk::TextView, grids: &Rc<RefCell<Vec<gtk::Grid>>>) {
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
fn insert_table(buf: &gtk::TextBuffer, tab: &PreviewTab, rows: &[Vec<TableCell>]) {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    if columns == 0 {
        return;
    }
    let model = tab.typography.borrow().clone();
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
            let cell = row.get(column_index).cloned().unwrap_or_default();
            let (text, attributes, links) = table_cell_attributes(&cell, &model);
            let label = gtk::Label::new(Some(&text));
            label.set_attributes(Some(&attributes));
            label.set_xalign(0.0);
            label.set_halign(gtk::Align::Fill);
            label.set_hexpand(true);
            label.set_wrap(true);
            label.set_wrap_mode(pango::WrapMode::WordChar);
            label.set_selectable(true);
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
            if row_index == 0 && column_index == 0 {
                label.add_css_class("preview-table-top-left");
            }
            if row_index == 0 && column_index + 1 == columns {
                label.add_css_class("preview-table-top-right");
            }
            if row_index + 1 == rows.len() && column_index == 0 {
                label.add_css_class("preview-table-bottom-left");
            }
            if row_index + 1 == rows.len() && column_index + 1 == columns {
                label.add_css_class("preview-table-bottom-right");
            }
            install_table_padding(&label, &tab.table_css_provider);
            grid.attach(&label, column_index as i32, row_index as i32, 1, 1);
            tab.table_cell_labels.borrow_mut().push(TableCellLabel {
                label: label.clone(),
                cell,
            });
            install_table_link_interaction(&label, links, tab);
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableLinkRange {
    /// UTF-8 byte offsets in the cell label, matching Pango layout indices.
    pub start: usize,
    pub end: usize,
    pub url: String,
}

fn table_cell_attributes(
    cell: &TableCell,
    model: &FontModel,
) -> (String, pango::AttrList, Vec<TableLinkRange>) {
    let mut text = String::new();
    let mut attributes = pango::AttrList::new();
    attributes.insert(pango::AttrFontDesc::new(
        &model.description(FontRole::Preview, 1.0),
    ));
    let palette = PreviewPalette::cached();
    let mut links = Vec::new();
    for inline in &cell.inlines {
        let start = text.len();
        text.push_str(&inline.text);
        let end = text.len();
        add_table_inline_attributes(&mut attributes, inline, start, end, model, &palette);
        if let Some(url) = &inline.link {
            links.push(TableLinkRange {
                start,
                end,
                url: url.clone(),
            });
        }
    }
    (text, attributes, links)
}

fn add_table_inline_attributes(
    attributes: &mut pango::AttrList,
    inline: &Inline,
    start: usize,
    end: usize,
    model: &FontModel,
    palette: &PreviewPalette,
) {
    let has = |name: &str| inline.tags.iter().any(|tag| tag == name);
    macro_rules! span_attr {
        ($attr:expr) => {{
            let mut attr = $attr;
            attr.set_start_index(start as u32);
            attr.set_end_index(end as u32);
            attributes.insert(attr);
        }};
    }

    if has("code") {
        span_attr!(pango::AttrFontDesc::new(
            &model.description(FontRole::Code, 1.0)
        ));
        add_table_color(
            attributes,
            palette.panel_background.as_ref(),
            true,
            start,
            end,
        );
        add_table_color(
            attributes,
            palette.inline_code_foreground.as_ref(),
            false,
            start,
            end,
        );
    } else if let Some((_, role, scale)) = PREVIEW_SIZED_TAGS
        .iter()
        .find(|(name, _, _)| *name != "body" && *name != "rule" && has(name))
    {
        span_attr!(pango::AttrFontDesc::new(&model.description(*role, *scale)));
    }

    if has("bold") || ["h1", "h2", "h3", "h4"].iter().any(|name| has(name)) {
        span_attr!(pango::AttrInt::new_weight(pango::Weight::Bold));
    }
    if has("italic") {
        span_attr!(pango::AttrInt::new_style(pango::Style::Italic));
    }
    if has("strike") {
        span_attr!(pango::AttrInt::new_strikethrough(true));
    }
    if has("link") {
        span_attr!(pango::AttrInt::new_underline(pango::Underline::Single));
        add_table_color(
            attributes,
            palette.link_foreground.as_ref(),
            false,
            start,
            end,
        );
    }
    if has("muted") {
        add_table_color(
            attributes,
            palette.muted_foreground.as_ref(),
            false,
            start,
            end,
        );
    }
}

fn add_table_color(
    attributes: &mut pango::AttrList,
    color: Option<&gtk::gdk::RGBA>,
    background: bool,
    start: usize,
    end: usize,
) {
    let Some(color) = color else {
        return;
    };
    let component = |value: f32| (value.clamp(0.0, 1.0) * 65535.0).round() as u16;
    let (red, green, blue) = (
        component(color.red()),
        component(color.green()),
        component(color.blue()),
    );
    let mut attr = if background {
        pango::AttrColor::new_background(red, green, blue)
    } else {
        pango::AttrColor::new_foreground(red, green, blue)
    };
    attr.set_start_index(start as u32);
    attr.set_end_index(end as u32);
    attributes.insert(attr);
}

/// Resolve a pointer position in a table label to its link destination. Pango uses
/// UTF-8 byte indices, so the ranges produced by `table_cell_attributes`
/// can be used directly without character/byte conversions.
pub fn table_link_at(
    label: &gtk::Label,
    ranges: &[TableLinkRange],
    x: i32,
    y: i32,
) -> Option<String> {
    let (valid, index, _) = label.layout().xy_to_index(x, y);
    if !valid {
        return None;
    }
    let index = index.max(0) as usize;
    ranges
        .iter()
        .find(|range| index >= range.start && index < range.end)
        .map(|range| range.url.clone())
}

fn install_table_link_interaction(
    label: &gtk::Label,
    ranges: Vec<TableLinkRange>,
    tab: &PreviewTab,
) {
    if ranges.is_empty() {
        return;
    }
    let label_ref = label.downgrade();
    let hit_test = move |x: f64, y: f64| {
        let label = label_ref.upgrade()?;
        table_link_at(&label, &ranges, x as i32, y as i32)
    };
    install_link_interaction(
        label.upcast_ref(),
        label.upcast_ref(),
        &tab.link_dispatcher,
        hit_test,
    );
}

/// Record a horizontal rule's own newline and give that newline the
/// `rule` tag. The parser has already emitted the preceding generated
/// newline; tagging it reserves real layout space without adding an
/// anchor or changing the text-buffer/find/selection contract.
fn insert_rule(buf: &gtk::TextBuffer, tab: &PreviewTab, content_start: i32) {
    let end = buf.end_iter().offset();
    let rule_offset = if end > content_start && end > 0 && buf.iter_at_offset(end - 1).ends_line() {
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

fn op_starts_with_newline(op: Option<&RenderOp>) -> bool {
    match op {
        Some(RenderOp::Text { text, .. } | RenderOp::Link { text, .. }) => text.starts_with('\n'),
        _ => false,
    }
}

fn make_preview_image(texture: &gtk::gdk::Texture, alt: &str) -> gtk::Picture {
    let image = gtk::Picture::for_paintable(texture);
    // GtkImage's pixel-size is square: setting it to the image width also
    // makes the widget that tall, letterboxing the paintable and adding large
    // blank areas above and below. A Picture with an explicit
    // aspect-ratio-sized allocation keeps the layout tight.
    let width = texture.width().min(IMAGE_MAX_WIDTH_PX);
    let height =
        ((texture.height() as f64 * width as f64 / texture.width() as f64).round() as i32).max(1);
    image.set_size_request(width, height);
    image.set_can_shrink(true);
    image.set_content_fit(gtk::ContentFit::Contain);
    if !alt.is_empty() {
        image.set_alternative_text(Some(alt));
    }
    image
}

fn insert_image_or_placeholder(
    buf: &gtk::TextBuffer,
    tab: &PreviewTab,
    base_dir: &Path,
    url: &str,
    alt: &str,
    next_op: Option<&RenderOp>,
) {
    let placeholder_label = if alt.is_empty() { url } else { alt };
    if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("data:") {
        insert_muted_text(buf, &format!(" [image: {placeholder_label}]"));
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
            insert_image_cache(
                &mut tab.image_cache.borrow_mut(),
                path.clone(),
                mtime,
                decoded.clone(),
            );
            decoded
        }
    };
    match texture {
        Some(texture) => {
            let mut iter = buf.end_iter();
            let anchor = buf.create_child_anchor(&mut iter);
            let image = make_preview_image(&texture, alt);
            tab.view.add_child_at_anchor(&image, &anchor);
            // Parsed image paragraphs already supply their trailing newlines
            // in the next operation. Hand-built and inline operation streams
            // still need the renderer to terminate the image's line.
            if !op_starts_with_newline(next_op) {
                buf.insert(&mut buf.end_iter(), "\n");
            }
        }
        None => {
            insert_muted_text(buf, &format!(" [image: {}]", placeholder_label));
        }
    }
}

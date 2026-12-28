//! Native Markdown preview: typed Markdown -> GtkTextBuffer with tags.
//! No WebKit. Proportional prose, monospace code, native decorations, and
//! native table grids.

use crate::document::BlockId;
use crate::preview::{RenderBatch, RenderOp};
use crate::preview_style::{hex_color, PreviewPalette};
use gtk::prelude::*;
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
    /// Host-supplied handler for classified link clicks. When unset
    /// (standalone tabs), external links still open via the system
    /// launcher and internal links are ignored.
    link_handler: Rc<RefCell<Option<PreviewLinkHandler>>>,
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
    /// `body_size` is the editor zoom (pixels); the preview body text
    /// uses exactly that size and the editor's style-scheme colors, so
    /// the two panes read as one document.
    pub fn new(source_path: PathBuf, body_size: f64) -> Self {
        let provider = new_preview_css_provider();
        let table_provider = gtk::CssProvider::new();
        Self::new_with_css_provider(source_path, body_size, provider, table_provider)
    }

    /// Construct a preview with an already-installed shared CSS provider.
    /// The controller retains the same provider for all of its previews.
    pub fn new_with_css_provider(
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
            link_handler: Rc::new(RefCell::new(None)),
            link_ranges: Rc::new(RefCell::new(Vec::new())),
            rendered_block_offsets,
            table_sync_generation: Rc::new(Cell::new(0)),
            render_generation,
            user_scroll_epoch,
            scroll_guard,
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

    /// Install the host's handler for classified link clicks. The app
    /// uses this to open internal file links as editor tabs; external
    /// links keep going to the default browser.
    pub fn set_link_handler(&self, handler: PreviewLinkHandler) {
        *self.link_handler.borrow_mut() = Some(handler);
    }

    /// Classify `dest` against this preview's source and dispatch it
    /// through the installed link handler (or the default external-only
    /// fallback). This is the entry point the click gesture uses.
    pub fn activate_link(&self, dest: &str) {
        dispatch_preview_link(&self.link_handler, &self.source_path, dest);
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
        let handler = self.link_handler.clone();
        let source_path = self.source_path.clone();
        gesture.connect_pressed(move |_, n_press, x, y| {
            if n_press != 1 {
                return;
            }
            let Some(offset) = offset_at(&view, &container, x, y) else {
                return;
            };
            if let Some(url) = link_at_offset(&ranges.borrow(), offset) {
                dispatch_preview_link(&handler, &source_path, &url);
            }
        });
        // Capture at the outer container: GtkTextView installs its own
        // selection gesture, which can otherwise claim a press before a
        // bubble-phase handler on the view itself.
        self.container.add_controller(gesture);
        self.install_link_hover_handler();
    }

    /// Show the hand ("pointer") cursor while the pointer is over a
    /// link, like a web browser; restore the default cursor elsewhere.
    /// Uses the same hit-testing as link clicks.
    fn install_link_hover_handler(&self) {
        let motion = gtk::EventControllerMotion::new();
        let view = self.view.downgrade();
        let container = self.container.downgrade();
        let ranges = self.link_ranges.clone();
        let hovering = Rc::new(Cell::new(false));
        let hovering_motion = hovering.clone();
        motion.connect_motion(move |_, x, y| {
            let Some(offset) = offset_at(&view, &container, x, y) else {
                return;
            };
            let Some(view) = view.upgrade() else {
                return;
            };
            update_link_hover_cursor(&view, &ranges.borrow(), &hovering_motion, Some(offset));
        });
        let view = self.view.downgrade();
        motion.connect_leave(move |_| {
            if let Some(view) = view.upgrade() {
                update_link_hover_cursor(&view, &[], &hovering, None);
            }
        });
        self.container.add_controller(motion);
    }

    /// Re-apply the shared base size to tags, line spacing, and tables.
    pub fn set_body_size(&self, body_size: f64) {
        self.body_size.set(body_size);
        let body = crate::font::preview_font_family();
        let mono = crate::font::monospace_font_family();
        self.tags.apply_font(body_size, &body, &mono);
        let context = self.view.create_pango_context();
        self.tags
            .apply_line_spacing(&context, body_size, &body, &mono);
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

/// Switch the view's cursor to the hand while `offset` is over a link
/// and back to the default cursor otherwise. `hovering` tracks the
/// last applied state so repeated motion events over the same state
/// do not re-set the cursor.
pub fn update_link_hover_cursor(
    view: &gtk::TextView,
    ranges: &[LinkRange],
    hovering: &Cell<bool>,
    offset: Option<i32>,
) {
    let over_link = offset.is_some_and(|offset| link_at_offset(ranges, offset).is_some());
    if over_link == hovering.get() {
        return;
    }
    hovering.set(over_link);
    if over_link {
        if let Some(cursor) = hand_cursor() {
            view.set_cursor(Some(&cursor));
        }
    } else {
        view.set_cursor(None);
    }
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
    /// A bare `#fragment`/`?query` (or empty) destination: it only
    /// refers to the current document, so there is nothing to open.
    Anchor,
}

/// Handler invoked with a classified link destination.
pub type PreviewLinkHandler = Rc<dyn Fn(PreviewLinkTarget)>;

/// Classify a Markdown link destination against the preview's source
/// path. Any destination carrying a URI scheme is external, except
/// `file:` URLs, which name a local path; everything else is a path
/// relative to the source file's directory (or absolute).
pub fn classify_preview_link(dest: &str, source_path: &Path) -> PreviewLinkTarget {
    let dest = dest.trim();
    if dest.is_empty() || dest.starts_with('#') || dest.starts_with('?') {
        return PreviewLinkTarget::Anchor;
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
                PreviewLinkTarget::Anchor
            } else {
                PreviewLinkTarget::Internal(resolve_internal(&decoded, source_path))
            };
        }
        return PreviewLinkTarget::External(dest.to_string());
    }
    let path_part = dest.split(['#', '?']).next().unwrap_or("");
    if path_part.is_empty() {
        return PreviewLinkTarget::Anchor;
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

/// Classify `dest` and hand it to the installed handler. With no
/// handler installed, external links still go to the system launcher
/// and internal/anchor links are ignored.
fn dispatch_preview_link(
    handler: &RefCell<Option<PreviewLinkHandler>>,
    source_path: &Path,
    dest: &str,
) {
    let target = classify_preview_link(dest, source_path);
    // Clone the handler out before calling it: the handler may
    // re-enter the preview (e.g. opening a tab) while we dispatch.
    let installed = handler.borrow().clone();
    if let Some(handler) = installed {
        handler(target);
    } else if let PreviewLinkTarget::External(url) = target {
        open_preview_link(&url);
    }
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

/// TextTag `size` is in points; the editor zoom is in pixels, so
/// convert (1pt = 96/72 px) or the preview renders ~33% larger.
pub fn size_units(body_size: f64, factor: f64) -> i32 {
    (pango::SCALE as f64 * body_size * 0.75 * factor) as i32
}

/// A single preview line-height ratio for proportional prose and fenced code.
/// Editor line height is intentionally independent; this is internal to preview.
pub const PREVIEW_LINE_HEIGHT: f64 = 1.5;
const RULE_LINE_WIDTH: f64 = 1.0;
const RULE_SPACING_RATIO: f64 = 0.60;

/// Calculate above/below padding from actual font metrics. Pango's natural
/// line box differs between proportional and monospace families; adding the
/// same extra total height makes both use the same target line height.
pub fn line_padding(
    context: &pango::Context,
    body_size: f64,
    factor: f64,
    family: &str,
) -> (i32, i32) {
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
pub fn rule_padding(body_size: f64) -> (i32, i32) {
    let spacing = (body_size * RULE_SPACING_RATIO).round() as i32;
    (spacing, spacing)
}

fn set_line_spacing(tag: &gtk::TextTag, padding: (i32, i32)) {
    tag.set_property("pixels-above-lines", padding.0);
    tag.set_property("pixels-below-lines", padding.1);
}

/// Table padding scales with the same base size as the text and headings.
pub fn table_padding(body_size: f64) -> (i32, i32) {
    (
        (body_size * 0.45).round() as i32,
        (body_size * 0.60).round() as i32,
    )
}

pub fn table_padding_css(body_size: f64) -> String {
    let (vertical, horizontal) = table_padding(body_size);
    format!(
        ".preview-table-cell, .preview-table-header {{ padding: {vertical}px {horizontal}px; }}"
    )
}

/// Size-bearing tags and their factor relative to the body size.
pub const SIZED_TAGS: &[(&str, f64)] = &[
    ("body", 1.0),
    ("rule", 1.0),
    ("h1", 1.9),
    ("h2", 1.5),
    ("h3", 1.3),
    ("h4", 1.1),
    ("codeblock", 1.0),
];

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
    let palette = PreviewPalette::current();
    let Some(bg) = &palette.background else {
        return;
    };
    cr.set_source_rgba(bg.red() as f64, bg.green() as f64, bg.blue() as f64, 1.0);
    cr.rectangle(0.0, 0.0, width as f64, height as f64);
    let _ = cr.fill();
    let Some(panel) = &palette.panel_background else {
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
    fn apply_font(&self, body_size: f64, body: &str, mono: &str) {
        for &(name, factor) in SIZED_TAGS {
            if let Some(tag) = self.tags.get(name) {
                tag.set_property("size", size_units(body_size, factor));
            }
        }
        if let Some(tag) = self.tags.get("body") {
            tag.set_property("family", body);
        }
        for name in ["code", "codeblock"] {
            if let Some(tag) = self.tags.get(name) {
                tag.set_property("family", mono);
            }
        }
    }

    fn apply_line_spacing(
        &self,
        context: &pango::Context,
        body_size: f64,
        body_family: &str,
        code_family: &str,
    ) {
        let body_padding = line_padding(context, body_size, 1.0, body_family);
        let code_padding = line_padding(context, body_size, 1.0, code_family);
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
    let palette = PreviewPalette::current();
    let mut m = HashMap::new();
    m.insert("body".into(), mk("body", &[]));
    // The parser places a generated newline before each Rule op. Tag
    // that newline when it is inserted so GTK gives the rule its own
    // deliberate layout height while retaining the flat text stream.
    m.insert("rule".into(), mk("rule", &[]));
    let body = crate::font::preview_font_family();
    let body = body.as_str();
    let mono = crate::font::monospace_font_family();
    let mono = mono.as_str();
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
    // Inline code: monospace, statement foreground on the code-panel
    // tint; no size, so it inherits the enclosing heading/body size.
    let code_fg = palette.inline_code_foreground.as_ref().map(hex_color);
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
    m.insert(
        "quote".into(),
        mk(
            "quote",
            &[("style", &pango::Style::Italic), ("left_margin", &16)],
        ),
    );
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
    let tags = PreviewTags { tags: m };
    tags.apply_font(body_size, body, mono);
    let context = view.create_pango_context();
    tags.apply_line_spacing(&context, body_size, body, mono);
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
    tab.link_ranges.borrow_mut().clear();
    tab.rendered_block_offsets.borrow_mut().clear();
    let base_dir = tab
        .source_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_default();
    let mut rendered_block_offsets = Vec::new();
    for block in &batch.blocks {
        let block_start = buf.end_iter().offset();
        for (op_index, op) in batch.ops[block.op_start..block.op_end].iter().enumerate() {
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
                RenderOp::Image { url, alt } => {
                    let next_op = batch.ops.get(block.op_start + op_index + 1);
                    insert_image_or_placeholder(&buf, tab, &base_dir, url, alt, next_op);
                }
                RenderOp::Table { rows } => insert_table(&buf, tab, rows),
                RenderOp::Rule => insert_rule(&buf, tab, old_len),
            }
        }
        rendered_block_offsets.push(RenderedBlockOffset {
            id: block.id,
            start: block_start,
            end: buf.end_iter().offset(),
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

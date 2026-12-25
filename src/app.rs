use crate::config::{self, Config};
use crate::editor::{self, EditorTab};
use crate::find;
use crate::language;
use crate::preview::{self, PreviewTab};
use glib::prelude::*;
use gtk4 as gtk;
use sourceview5::prelude::*;
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

// ---------- Tabs & panes ----------

#[derive(Clone)]
pub enum TabKind {
    Editor(Rc<RefCell<EditorTab>>),
    Preview(Rc<RefCell<PreviewTab>>),
}
#[derive(Clone)]
pub struct TabEntry {
    pub kind: TabKind,
    pub uid: u64,
}

impl TabEntry {
    pub fn widget(&self) -> gtk::Widget {
        match &self.kind {
            TabKind::Editor(e) => e.borrow().scrolled.clone().upcast(),
            TabKind::Preview(p) => p.borrow().scrolled.clone().upcast(),
        }
    }
    pub fn title(&self) -> String {
        match &self.kind {
            TabKind::Editor(e) => e.borrow().title(),
            TabKind::Preview(p) => p.borrow().title(),
        }
    }
    pub fn is_dirty(&self) -> bool {
        matches!(&self.kind, TabKind::Editor(e) if e.borrow().dirty)
    }
    pub fn editor(&self) -> Option<Rc<RefCell<EditorTab>>> {
        if let TabKind::Editor(e) = &self.kind {
            Some(e.clone())
        } else {
            None
        }
    }
}

pub struct Leaf {
    pub id: u64,
    pub container: gtk::Box,
    pub tabbar: gtk::Box,
    pub stack: gtk::Stack,
    pub tabs: Vec<TabEntry>,
    pub active: usize,
    /// Last rendered tab-bar signature (active index + per-tab
    /// title/dirty). `refresh_leaf` skips the rebuild when it is
    /// unchanged — buffer `changed` fires per keystroke, but the
    /// tab bar only needs rebuilding when this actually changes.
    pub tab_sig: Option<(usize, Vec<(String, bool)>)>,
}
impl Leaf {
    fn new(id: u64) -> Self {
        let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let tabbar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        tabbar.add_css_class("tabbar");
        let stack = gtk::Stack::new();
        container.append(&tabbar);
        container.append(&stack);
        Self {
            id,
            container,
            tabbar,
            stack,
            tabs: Vec::new(),
            active: 0,
            tab_sig: None,
        }
    }
    pub fn active_tab(&self) -> Option<TabEntry> {
        self.tabs.get(self.active).cloned()
    }
}

pub enum Tree {
    Empty,
    Leaf(Rc<RefCell<Leaf>>),
    Split {
        horizontal: bool,
        first: Box<Tree>,
        second: Box<Tree>,
    },
}
type Rect = (f64, f64, f64, f64);

impl Tree {
    fn leaves(&self, out: &mut Vec<Rc<RefCell<Leaf>>>) {
        match self {
            Tree::Empty => {}
            Tree::Leaf(l) => out.push(l.clone()),
            Tree::Split { first, second, .. } => {
                first.leaves(out);
                second.leaves(out);
            }
        }
    }
    fn find_leaf(&self, id: u64) -> Option<Rc<RefCell<Leaf>>> {
        let mut v = Vec::new();
        self.leaves(&mut v);
        v.into_iter().find(|l| l.borrow().id == id)
    }
    fn split_leaf(
        &mut self,
        leaf_id: u64,
        new_leaf: Rc<RefCell<Leaf>>,
        horizontal: bool,
        new_first: bool,
    ) {
        match self {
            Tree::Leaf(l) if l.borrow().id == leaf_id => {
                let old = std::mem::replace(self, Tree::Empty);
                *self = if new_first {
                    Tree::Split {
                        horizontal,
                        first: Box::new(Tree::Leaf(new_leaf)),
                        second: Box::new(old),
                    }
                } else {
                    Tree::Split {
                        horizontal,
                        first: Box::new(old),
                        second: Box::new(Tree::Leaf(new_leaf)),
                    }
                };
            }
            Tree::Split { first, second, .. } => {
                first.split_leaf(leaf_id, new_leaf.clone(), horizontal, new_first);
                second.split_leaf(leaf_id, new_leaf, horizontal, new_first);
            }
            _ => {}
        }
    }
    fn remove_leaf(&mut self, leaf_id: u64) -> bool {
        match self {
            Tree::Leaf(l) if l.borrow().id == leaf_id => {
                *self = Tree::Empty;
                true
            }
            Tree::Split { first, second, .. } => {
                if first.remove_leaf(leaf_id) {
                    if matches!(**first, Tree::Empty) {
                        *self = std::mem::replace(second.as_mut(), Tree::Empty);
                    }
                    return true;
                }
                if second.remove_leaf(leaf_id) {
                    if matches!(**second, Tree::Empty) {
                        *self = std::mem::replace(first.as_mut(), Tree::Empty);
                    }
                    return true;
                }
                false
            }
            _ => false,
        }
    }
    /// Assign normalized rects (x, y, w, h) to each leaf.
    fn rects(&self, x: f64, y: f64, w: f64, h: f64, out: &mut Vec<(u64, Rect)>) {
        match self {
            Tree::Empty => {}
            Tree::Leaf(l) => out.push((l.borrow().id, (x, y, w, h))),
            Tree::Split {
                horizontal,
                first,
                second,
            } => {
                if *horizontal {
                    first.rects(x, y, w / 2.0, h, out);
                    second.rects(x + w / 2.0, y, w / 2.0, h, out);
                } else {
                    first.rects(x, y, w, h / 2.0, out);
                    second.rects(x, y + h / 2.0, w, h / 2.0, out);
                }
            }
        }
    }
}

// ---------- Pending actions (dirty prompts, quit, close-all) ----------

#[derive(Clone)]
pub(crate) enum PendingKind {
    CloseTab(TabEntry),
    AfterSaveAs, // plain Ctrl+S on untitled: nothing further
    QuitContinue,
    CloseTabThenCloseAll(TabEntry),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum PaletteMode {
    Commands,
    QuickOpen,
    GoToLine,
    SetLanguage,
}

#[derive(Clone, Copy)]
enum FindAction {
    Prev,
    Next,
    ReplaceOne,
    ReplaceAll,
    Close,
}

// ---------- App ----------

pub struct App {
    pub window: gtk::Window,
    pub root_holder: gtk::Box,
    pub tree: Tree,
    pub focused_leaf: u64,
    pub next_leaf_id: u64,
    pub next_uid: u64,
    pub config: Config,
    pub zoom: f64,
    pub css_provider: gtk::CssProvider,
    // find
    pub find_box: gtk::Box,
    pub find_entry: gtk::Entry,
    pub replace_entry: gtk::Entry,
    pub count_label: gtk::Label,
    pub error_label: gtk::Label,
    pub find_regex_btn: gtk::ToggleButton,
    pub find_case_btn: gtk::ToggleButton,
    pub find_word_btn: gtk::ToggleButton,
    pub find_prev_btn: gtk::Button,
    pub find_next_btn: gtk::Button,
    pub find_close_btn: gtk::Button,
    pub find_replace_btn: gtk::Button,
    pub find_replace_all_btn: gtk::Button,
    pub find_use_regex: bool,
    pub find_case: bool,
    pub find_word: bool,
    pub find_matches: Vec<(usize, usize)>,
    pub find_current: usize,
    pub find_last_valid: String,
    /// Single background worker (see `worker.rs`); find scans run
    /// off-thread over an `Arc<str>` snapshot of the buffer.
    pub worker: crate::worker::Worker,
    /// Generation counter for find jobs; shared with the worker so
    /// stale jobs are discarded before computing and on apply.
    pub find_gen: Arc<AtomicU64>,
    // palette
    pub palette_blocker: gtk::Box,
    pub palette_box: gtk::Box,
    pub palette_entry: gtk::Entry,
    pub palette_rows: gtk::Box,
    pub palette_scroll: gtk::ScrolledWindow,
    pub palette_mode: PaletteMode,
    pub palette_items: Vec<(String, String, String)>, // (name, kbd hint, id)
    pub palette_selected: usize,
    /// Directory shown by Quick Open: one level only, navigated by
    /// drilling into subdirectories (never a recursive walk).
    pub quick_open_dir: PathBuf,
    // state
    pub pending_k: bool,
    /// Generation counters for one-shot debounce timers. Each schedule
    /// bumps the counter and the timer only acts if its captured value is
    /// still current — no SourceId is ever stored or removed.
    pub pending_k_gen: u64,
    /// Worker generation counters (shared with the worker thread).
    pub autofill_gen: Arc<AtomicU64>,
    pub preview_gen: Arc<AtomicU64>,
    pub replace_gen: Arc<AtomicU64>,
    pub pending_after_save_as: Option<PendingKind>,
    pub quit_queue: Vec<TabEntry>,
    /// True while a quit is in progress: window.close() re-emits
    /// close-request, and the handler must not re-enter begin_quit.
    pub quitting: bool,
    pub close_all_queue: Vec<TabEntry>,
    pub external_prompted: HashSet<PathBuf>,
}

impl App {
    pub fn new(window: gtk::Window) -> Rc<RefCell<Self>> {
        let config = config::load();
        let root_holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&root_holder));
        // Find bar: floating top-right overlay child.
        let find_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
        find_box.set_halign(gtk::Align::End);
        find_box.set_valign(gtk::Align::Start);
        find_box.set_margin_start(12);
        find_box.set_margin_end(12);
        find_box.set_margin_top(12);
        find_box.add_css_class("findbar");
        let find_entry = gtk::Entry::builder().placeholder_text("Find").build();
        let replace_entry = gtk::Entry::builder().placeholder_text("Replace").build();
        let count_label = gtk::Label::new(Some(""));
        let error_label = gtk::Label::new(Some(""));
        error_label.add_css_class("error");
        error_label.set_visible(false); // only shown on invalid regex
                                        // Square toggle buttons (no checkbox indicator, VS Code style):
                                        // active state just highlights via the .on class.
        let mk_toggle = |label: &str, on: bool| {
            let b = gtk::ToggleButton::new();
            b.set_label(label);
            b.set_active(on);
            b.add_css_class("toggle");
            b.add_css_class("icon-btn");
            if on {
                b.add_css_class("on");
            }
            b
        };
        let find_regex_btn = mk_toggle(".*", true);
        let find_case_btn = mk_toggle("Aa", false);
        let find_word_btn = mk_toggle("ab", false);
        // Mockup 06: row 1 = find, count, ↑ ↓, toggles, ✕;
        // row 2 = replace, Replace, Replace All.
        find_entry.set_hexpand(true);
        replace_entry.set_hexpand(true);
        // Fixed width so the bar never resizes when the count text
        // changes (VS Code shows "No results" as a placeholder).
        count_label.set_valign(gtk::Align::Center);
        count_label.set_halign(gtk::Align::Center);
        count_label.set_width_request(78);
        count_label.set_text("No results");
        let find_prev_btn = gtk::Button::with_label("↑");
        find_prev_btn.add_css_class("icon-btn");
        let find_next_btn = gtk::Button::with_label("↓");
        find_next_btn.add_css_class("icon-btn");
        let find_close_btn = gtk::Button::with_label("✕");
        find_close_btn.add_css_class("icon-btn");
        let row1 = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row1.append(&find_entry);
        row1.append(&count_label);
        row1.append(&find_prev_btn);
        row1.append(&find_next_btn);
        row1.append(&find_regex_btn);
        row1.append(&find_case_btn);
        row1.append(&find_word_btn);
        row1.append(&find_close_btn);
        let find_replace_btn = gtk::Button::with_label("Replace");
        let find_replace_all_btn = gtk::Button::with_label("Replace All");
        let row2 = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row2.append(&replace_entry);
        row2.append(&find_replace_btn);
        row2.append(&find_replace_all_btn);
        find_box.append(&row1);
        find_box.append(&row2);
        find_box.append(&error_label);
        find_box.set_visible(false);
        overlay.add_overlay(&find_box);
        // Palette: dim blocker + centered box.
        let palette_blocker = gtk::Box::new(gtk::Orientation::Vertical, 0);
        palette_blocker.set_hexpand(true);
        palette_blocker.set_vexpand(true);
        palette_blocker.add_css_class("palette-blocker");
        palette_blocker.set_visible(false);
        overlay.add_overlay(&palette_blocker);
        let palette_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        palette_box.set_halign(gtk::Align::Center);
        palette_box.set_valign(gtk::Align::Center);
        palette_box.set_width_request(620);
        palette_box.add_css_class("palette");
        palette_box.set_visible(false);
        let palette_entry = gtk::Entry::builder()
            .placeholder_text("Type a command or search files…")
            .build();
        let palette_rows = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let palette_scroll = gtk::ScrolledWindow::builder()
            .child(&palette_rows)
            .height_request(320)
            .vexpand(true)
            .build();
        palette_box.append(&palette_entry);
        palette_box.append(&palette_scroll);
        overlay.add_overlay(&palette_box);

        window.set_child(Some(&overlay));

        let css_provider = gtk::CssProvider::new();
        let window_for_signals = window.clone();
        let app = Rc::new(RefCell::new(Self {
            window,
            root_holder,
            tree: Tree::Empty,
            focused_leaf: 0,
            next_leaf_id: 1,
            next_uid: 1,
            config,
            zoom: 13.0,
            css_provider,
            find_box,
            find_entry,
            replace_entry,
            count_label,
            error_label,
            find_regex_btn,
            find_case_btn,
            find_word_btn,
            find_prev_btn,
            find_next_btn,
            find_close_btn,
            find_replace_btn,
            find_replace_all_btn,
            find_use_regex: true,
            find_case: false,
            find_word: false,
            find_matches: Vec::new(),
            find_current: 0,
            find_last_valid: String::new(),
            worker: crate::worker::Worker::spawn(),
            find_gen: Arc::new(AtomicU64::new(0)),
            palette_blocker,
            palette_box,
            palette_entry,
            palette_rows,
            palette_scroll,
            palette_mode: PaletteMode::Commands,
            palette_items: Vec::new(),
            palette_selected: 0,
            quick_open_dir: PathBuf::from("."),
            pending_k: false,
            pending_k_gen: 0,
            autofill_gen: Arc::new(AtomicU64::new(0)),
            preview_gen: Arc::new(AtomicU64::new(0)),
            replace_gen: Arc::new(AtomicU64::new(0)),
            pending_after_save_as: None,
            quit_queue: Vec::new(),
            close_all_queue: Vec::new(),
            quitting: false,
            external_prompted: HashSet::new(),
        }));
        app.borrow_mut().apply_css();
        app.borrow_mut().rebuild_root();
        // Key handling (capture phase, whole window).
        let controller = gtk::EventControllerKey::new();
        controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        let app_key = app.clone();
        controller.connect_key_pressed(move |_, keyval, _code, state| {
            let mut app = app_key.borrow_mut();
            let handled = app.handle_key(keyval, state);
            drop(app);
            if handled {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        window_for_signals.add_controller(controller);
        // Window close -> dirty check.
        let app_close = app.clone();
        window_for_signals.connect_close_request(move |_| {
            // Re-entrant by design: begin_quit() -> window.close() fires
            // this again, and Ctrl+Q reaches it while the key controller
            // holds borrow_mut. Never panic here; if we can't borrow,
            // a quit is already in progress, so let the close proceed.
            let Ok(app) = app_close.try_borrow() else {
                return glib::Propagation::Proceed;
            };
            if app.quitting {
                return glib::Propagation::Proceed;
            }
            let dirty = app.any_dirty();
            drop(app);
            if dirty {
                if let Ok(mut app) = app_close.try_borrow_mut() {
                    app.begin_quit();
                }
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        // External-change poll (2 s).
        let app_poll = app.clone();
        glib::timeout_add_seconds_local(2, move || {
            app_poll.borrow_mut().check_external_changes();
            glib::ControlFlow::Continue
        });
        // Find/palette wiring must happen after set_self() (main), so the
        // closures capture a live Weak<App>. See App::wire_ui.
        app
    }

    // ---------- appearance ----------

    /// The built-in GtkSourceView scheme matching the system dark
    /// preference: `Adwaita-dark` when dark, `Adwaita` otherwise.
    /// No generated schemes — stock GtkSourceView schemes only.
    fn system_scheme() -> Option<sourceview5::StyleScheme> {
        let dark = gtk::Settings::default().is_some_and(|s| {
            s.property::<gtk::InterfaceColorScheme>("gtk-interface-color-scheme")
                == gtk::InterfaceColorScheme::Dark
        });
        sourceview5::StyleSchemeManager::default().scheme(if dark {
            "Adwaita-dark"
        } else {
            "Adwaita"
        })
    }

    fn apply_css(&self) {
        // Layout/typography only; colors come from the system GTK theme
        // (REQUIREMENTS.md §3). Only the editor font size is interpolated
        // (zoom); every color below is a GTK theme variable.
        let css = format!(
            r#"
.tabbar {{ border-bottom: 1px solid @borders; min-height: 36px; }}
.tabbar .tab {{ border-right: 1px solid @borders; }}
.tabbar .tab.active {{ box-shadow: inset 0 2px 0 @accent_color; }}
.tabbar .tab button {{ background: transparent; border: none; border-radius: 0; padding: 0 14px; font-size: 13px; box-shadow: none; }}
.tabbar .tab button.tab-close {{ padding: 0 8px; }}
.tabbar .dirty-dot {{ background: @warning_color; border-radius: 50%; min-width: 8px; min-height: 8px; margin: 0 8px 0 2px; }}
paned {{ background: @borders; }}
paned:hover {{ background: @accent_color; }}
.findbar {{ background: @popover_bg_color; border: 1px solid @borders; border-radius: 8px; padding: 8px; }}
.findbar .count {{ font-size: 12px; }}
.findbar .toggle {{ font-size: 11px; border-radius: 5px; border: 1px solid @borders; background: transparent; }}
.findbar .icon-btn {{ min-width: 30px; min-height: 30px; padding: 0; }}
.findbar .toggle.on {{ border-color: @accent_color; }}
.error {{ color: @error_color; font-size: 12px; }}
.palette {{ background: @popover_bg_color; border: 1px solid @borders; border-radius: 10px; padding: 6px; }}
.palette entry {{ background: transparent; border: none; border-bottom: 1px solid @borders; border-radius: 0; padding: 13px 16px; font-size: 15px; box-shadow: none; }}
.palette-blocker {{ background: @shade_color; }}
.palette-row {{ background: transparent; border: none; border-radius: 6px; padding: 8px 10px; font-size: 13px; box-shadow: none; }}
.palette-row:hover {{ background: @shade_color; }}
.palette-row.active {{ background: @accent_color; color: @accent_fg_color; }}
.palette-row .kbd {{ font-size: 11px; }}
.palette-group {{ font-size: 11px; padding: 8px 10px 2px; }}
.editor-view {{ font-family: "JetBrains Mono", ui-monospace, Menlo, Consolas, monospace; font-size: {zoom}px; }}
.preview-view {{ font-family: system-ui, sans-serif; }}
"#,
            zoom = self.zoom
        );
        self.css_provider.load_from_string(&css);
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &self.css_provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
    }

    pub fn reload_config(&mut self) {
        self.config = config::load();
        self.apply_css();
        self.apply_editor_settings();
    }

    /// Re-apply editor settings (ruler, wrap) and font sizes after a
    /// config reload or zoom change. Colors are the system theme's.
    pub fn apply_editor_settings(&self) {
        let cfg = self.config.clone();
        let zoom = self.zoom;
        let mut leaves = Vec::new();
        self.tree.leaves(&mut leaves);
        for leaf in leaves {
            for tab in &leaf.borrow().tabs.clone() {
                match &tab.kind {
                    TabKind::Editor(e) => {
                        let mut e = e.borrow_mut();
                        if let Some(s) = Self::system_scheme() {
                            e.buffer.set_style_scheme(Some(&s));
                        }
                        e.apply_settings(&cfg);
                        e.apply_font(zoom);
                    }
                    TabKind::Preview(p) => p.borrow().apply_font(zoom + 2.0),
                }
            }
        }
    }

    fn toggle_wrap(&mut self) {
        self.config.editor.wrap = !self.config.editor.wrap;
        let wrap = self.config.editor.wrap;
        let mut leaves = Vec::new();
        self.tree.leaves(&mut leaves);
        for leaf in leaves {
            for tab in &leaf.borrow().tabs.clone() {
                if let TabKind::Editor(e) = &tab.kind {
                    e.borrow().set_wrap(wrap);
                }
            }
        }
    }

    // ---------- pane tree ----------

    fn rebuild_root(&self) {
        // Detach every leaf container from its current parent first,
        // using the parent-appropriate API. Bare unparent() on a
        // GtkPaned child only clears the parent pointer — the Paned
        // still stores the container as its start/end child, and when
        // the old Paned is destroyed it unparents the container again,
        // stealing it from the fresh tree (blank editor area).
        let mut leaves = Vec::new();
        self.tree.leaves(&mut leaves);
        for leaf in &leaves {
            let container = leaf.borrow().container.clone();
            detach_container(&container.upcast());
        }
        while let Some(child) = self.root_holder.first_child() {
            self.root_holder.remove(&child);
        }
        if leaves.is_empty() {
            let hint = gtk::Label::new(Some("Ctrl+O to open a file"));
            hint.set_halign(gtk::Align::Center);
            hint.set_valign(gtk::Align::Center);
            hint.set_margin_top(36);
            self.root_holder.append(&hint);
            return;
        }
        let widget = build_tree_widget(&self.tree);
        self.root_holder.append(&widget);
    }

    fn leaf_by_id(&self, id: u64) -> Option<Rc<RefCell<Leaf>>> {
        self.tree.find_leaf(id)
    }
    fn focused_leaf_rc(&self) -> Option<Rc<RefCell<Leaf>>> {
        self.leaf_by_id(self.focused_leaf)
    }

    fn make_leaf(&mut self) -> Rc<RefCell<Leaf>> {
        let id = self.next_leaf_id;
        self.next_leaf_id += 1;
        Rc::new(RefCell::new(Leaf::new(id)))
    }

    fn add_tab_to_leaf(&mut self, leaf: &Rc<RefCell<Leaf>>, entry: TabEntry) {
        let mut leaf = leaf.borrow_mut();
        let widget = entry.widget();
        let name = format!("tab-{}", entry.uid);
        // GtkStack::add_named does not reparent: detach from the old stack
        // first when moving a tab between leaves. Use GtkStack::remove
        // (not bare unparent) so the page leaves the old stack's
        // name table — otherwise add_named warns about a duplicate
        // child name when the tab moves back.
        if let Some(parent) = widget.parent() {
            if let Some(stack) = parent.downcast_ref::<gtk::Stack>() {
                stack.remove(&widget);
            } else {
                widget.unparent();
            }
        }
        leaf.stack.add_named(&widget, Some(&name));
        leaf.stack.set_visible_child_name(&name);
        // unparent() leaves the visible flag set, so the stack's
        // set_visible(true) becomes a no-op and the widget never re-maps.
        // Cycle hide/show to force the map.
        widget.set_visible(false);
        widget.set_visible(true);
        widget.queue_resize();
        leaf.tabs.push(entry);
        leaf.active = leaf.tabs.len() - 1;
    }

    fn refresh_leaf(&self, leaf: &Rc<RefCell<Leaf>>) {
        let sig = {
            let leaf = leaf.borrow();
            (
                leaf.active,
                leaf.tabs
                    .iter()
                    .map(|t| (t.title(), t.is_dirty()))
                    .collect::<Vec<_>>(),
            )
        };
        {
            let leaf = leaf.borrow();
            if leaf.tab_sig.as_ref() == Some(&sig) {
                // Tab bar already shows this state; only the visible
                // stack child needs (re)asserting below.
                if let Some(tab) = leaf.tabs.get(leaf.active) {
                    leaf.stack
                        .set_visible_child_name(&format!("tab-{}", tab.uid));
                }
                return;
            }
        }
        let mut leaf = leaf.borrow_mut();
        leaf.tab_sig = Some(sig);
        // Tab bar visibility + rebuild.
        while let Some(c) = leaf.tabbar.first_child() {
            leaf.tabbar.remove(&c);
        }
        if leaf.tabs.len() <= 1 {
            leaf.tabbar.set_visible(false);
        } else {
            leaf.tabbar.set_visible(true);
            for (i, tab) in leaf.tabs.iter().enumerate() {
                // One container per tab so the × / dirty dot sit inside
                // the tab's background, not beside it.
                let tab_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                tab_box.add_css_class("tab");
                if i == leaf.active {
                    tab_box.add_css_class("active");
                }
                let btn = gtk::Button::with_label(&tab.title());
                btn.set_hexpand(true);
                let leaf_id = leaf.id;
                let app = self_rc();
                btn.connect_clicked(move |_| {
                    if let Some(a) = app.upgrade() {
                        a.borrow_mut().activate_tab(leaf_id, i);
                    }
                });
                tab_box.append(&btn);
                if tab.is_dirty() {
                    // Dirty tabs show an amber dot instead of × (§5).
                    // Fixed 8×8, vertically centered — a plain Box
                    // would stretch to the tab bar height.
                    let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                    dot.add_css_class("dirty-dot");
                    dot.set_size_request(8, 8);
                    dot.set_valign(gtk::Align::Center);
                    tab_box.append(&dot);
                } else {
                    let close = gtk::Button::with_label("×");
                    close.add_css_class("tab-close");
                    let app2 = self_rc();
                    close.connect_clicked(move |_| {
                        if let Some(a) = app2.upgrade() {
                            a.borrow_mut().close_tab_checked(leaf_id, i);
                        }
                    });
                    tab_box.append(&close);
                }
                leaf.tabbar.append(&tab_box);
            }
        }
        if let Some(tab) = leaf.tabs.get(leaf.active) {
            leaf.stack
                .set_visible_child_name(&format!("tab-{}", tab.uid));
        }
    }

    fn activate_tab(&mut self, leaf_id: u64, index: usize) {
        if let Some(leaf) = self.leaf_by_id(leaf_id) {
            // Clamp first: never hold a RefMut while taking another borrow.
            let clamped = {
                let l = leaf.borrow();
                index.min(l.tabs.len().saturating_sub(1))
            };
            leaf.borrow_mut().active = clamped;
            self.focused_leaf = leaf_id;
            self.refresh_leaf(&leaf);
            self.focus_active_view(leaf_id);
        }
    }

    fn focus_active_view(&self, leaf_id: u64) {
        if let Some(leaf) = self.leaf_by_id(leaf_id) {
            if let Some(tab) = leaf.borrow().active_tab() {
                match &tab.kind {
                    TabKind::Editor(e) => {
                        e.borrow().view.grab_focus();
                    }
                    TabKind::Preview(p) => {
                        p.borrow().view.grab_focus();
                    }
                }
            }
        }
    }

    fn focused_editor(&self) -> Option<Rc<RefCell<EditorTab>>> {
        let leaf = self.focused_leaf_rc()?;
        let tab = leaf.borrow().active_tab()?;
        tab.editor()
    }
    fn focused_tab(&self) -> Option<TabEntry> {
        self.focused_leaf_rc()?.borrow().active_tab()
    }

    pub fn new_tab(&mut self) {
        let cfg = self.config.clone();
        let zoom = self.zoom;
        let scheme = Self::system_scheme();
        let editor = EditorTab::new(&cfg, scheme.as_ref());
        editor.apply_font(zoom);
        let editor = Rc::new(RefCell::new(editor));
        self.wire_editor(&editor);
        let entry = TabEntry {
            kind: TabKind::Editor(editor),
            uid: self.next_uid,
        };
        self.next_uid += 1;
        match self.focused_leaf_rc() {
            Some(leaf) => {
                self.add_tab_to_leaf(&leaf, entry);
                self.refresh_leaf(&leaf);
                self.focused_leaf = leaf.borrow().id;
                self.focus_active_view(self.focused_leaf);
            }
            None => {
                let leaf = self.make_leaf();
                let id = leaf.borrow().id;
                self.tree = Tree::Leaf(leaf.clone());
                self.add_tab_to_leaf(&leaf, entry);
                self.focused_leaf = id;
                self.rebuild_root();
                self.refresh_leaf(&leaf);
                self.focus_active_view(id);
            }
        }
    }

    fn wire_editor(&self, editor: &Rc<RefCell<EditorTab>>) {
        let app = self_rc();
        let ed = editor.clone();
        let ed_for_debounce = editor.clone();
        editor.borrow().buffer.connect_changed(move |_| {
            let Some(app) = app.upgrade() else { return };
            // Re-entrancy guard: programmatic edits (load_file, ghost
            // insert, find highlight) fire `changed` while the caller may
            // hold an App or editor borrow. Bail instead of panicking;
            // the outer operation completes the bookkeeping itself.
            let Ok(app_b) = app.try_borrow() else { return };
            let leaf_id = app_b.leaf_id_of_editor(&ed);
            drop(app_b);
            let Ok(mut ed) = ed.try_borrow_mut() else {
                return;
            };
            if !ed.suppress_dirty && !ed.dirty {
                ed.mark_dirty(true);
            }
            drop(ed);
            if let Some(lid) = leaf_id {
                if let Ok(a) = app.try_borrow() {
                    a.refresh_leaf_by_id(lid);
                }
            }
            // Preview sync: debounced, then parsed on the worker.
            let app2 = app.clone();
            let ed2 = ed_for_debounce.clone();
            let Ok(counter) = app2.try_borrow().map(|a| a.preview_gen.clone()) else {
                return;
            };
            let gen = counter.fetch_add(1, Ordering::SeqCst) + 1;
            glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
                if counter.load(Ordering::SeqCst) == gen {
                    if let Ok(a) = app2.try_borrow() {
                        a.submit_preview_for(&ed2);
                    }
                }
            });
        });
        let app2 = self_rc();
        let ed2 = editor.clone();
        editor.borrow().buffer.connect_cursor_moved(move |_| {
            let Some(app) = app2.upgrade() else { return };
            // The key handler may hold the editor borrow while inserting
            // (which fires cursor-moved); skip dismissal in that case.
            let Ok(mut ed) = ed2.try_borrow_mut() else {
                return;
            };
            if !ed.internal_cursor_move && ed.ghost.is_some() {
                ed.dismiss_ghost();
            }
            drop(ed);
            let _ = app;
        });
    }

    fn tab_entry_by_uid(&self, uid: u64) -> Option<TabEntry> {
        let mut leaves = Vec::new();
        self.tree.leaves(&mut leaves);
        for l in leaves {
            for t in &l.borrow().tabs {
                if t.uid == uid {
                    return Some(t.clone());
                }
            }
        }
        None
    }

    fn tab_uid_of_editor(&self, editor: &Rc<RefCell<EditorTab>>) -> Option<u64> {
        let mut leaves = Vec::new();
        self.tree.leaves(&mut leaves);
        for l in leaves {
            for t in &l.borrow().tabs {
                if let TabKind::Editor(e) = &t.kind {
                    if Rc::ptr_eq(e, editor) {
                        return Some(t.uid);
                    }
                }
            }
        }
        None
    }

    fn leaf_id_of_editor(&self, editor: &Rc<RefCell<EditorTab>>) -> Option<u64> {
        let mut leaves = Vec::new();
        self.tree.leaves(&mut leaves);
        for l in leaves {
            for t in &l.borrow().tabs {
                if let TabKind::Editor(e) = &t.kind {
                    if Rc::ptr_eq(e, editor) {
                        return Some(l.borrow().id);
                    }
                }
            }
        }
        None
    }
    fn refresh_leaf_by_id(&self, id: u64) {
        if let Some(l) = self.leaf_by_id(id) {
            self.refresh_leaf(&l);
        }
    }

    // ---------- files ----------

    pub fn open_path(&mut self, path: PathBuf) {
        // Already open? Capture (leaf_id, index) before any nested borrow:
        // activate_tab re-borrows the leaf mutably.
        let mut existing: Option<(u64, usize)> = None;
        let mut leaves = Vec::new();
        self.tree.leaves(&mut leaves);
        for leaf in leaves {
            let l = leaf.borrow();
            for (i, tab) in l.tabs.iter().enumerate() {
                if let TabKind::Editor(e) = &tab.kind {
                    if e.borrow().path.as_deref() == Some(path.as_path()) {
                        existing = Some((l.id, i));
                        break;
                    }
                }
            }
            if existing.is_some() {
                break;
            }
        }
        if let Some((leaf_id, i)) = existing {
            self.activate_tab(leaf_id, i);
            return;
        }
        let cfg = self.config.clone();
        let zoom = self.zoom;
        let scheme = Self::system_scheme();
        let mut editor = EditorTab::new(&cfg, scheme.as_ref());
        editor.apply_font(zoom);
        // Tab appears immediately; the file is read on the worker and
        // filled in by `apply_worker_result` (Load). On failure the
        // tab is removed there.
        editor.path = Some(path.clone());
        let editor = Rc::new(RefCell::new(editor));
        self.wire_editor(&editor);
        let entry = TabEntry {
            kind: TabKind::Editor(editor),
            uid: self.next_uid,
        };
        self.next_uid += 1;
        let leaf = self.focused_leaf_rc().unwrap_or_else(|| {
            let l = self.make_leaf();
            let id = l.borrow().id;
            if matches!(self.tree, Tree::Empty) {
                self.tree = Tree::Leaf(l.clone());
            }
            self.focused_leaf = id;
            l
        });
        let uid = entry.uid;
        self.add_tab_to_leaf(&leaf, entry);
        self.refresh_leaf(&leaf);
        self.rebuild_root();
        self.focus_active_view(leaf.borrow().id);
        self.worker.submit(crate::worker::Job::Load { uid, path });
    }

    fn open_dialog(&self) {
        let app = self_rc();
        let dialog = gtk::FileDialog::new();
        dialog.set_title("Open File");
        dialog.open(
            Some(&self.window),
            None::<&gtk::gio::Cancellable>,
            move |result: Result<gtk::gio::File, glib::Error>| {
                if let Ok(file) = result {
                    if let Some(path) = file.path() {
                        if let Some(app) = app.upgrade() {
                            app.borrow_mut().open_path(path);
                        }
                    }
                }
            },
        );
    }

    fn save_tab(&self, editor: &Rc<RefCell<EditorTab>>) -> bool {
        let mut ed = editor.borrow_mut();
        if ed.path.is_none() {
            return false;
        }
        let is_config = ed.path.as_deref() == Some(config::config_path().as_path());
        let ok = editor::save_file(&mut ed).is_ok();
        drop(ed);
        if ok && is_config {
            let app = self_rc();
            if let Some(app) = app.upgrade() {
                app.borrow_mut().reload_config();
            }
        }
        ok
    }

    fn save_as_dialog(&mut self, editor: Rc<RefCell<EditorTab>>, after: PendingKind) {
        self.pending_after_save_as = Some(after);
        let app = self_rc();
        let dialog = gtk::FileDialog::new();
        dialog.set_title("Save As");
        let initial = editor
            .borrow()
            .path
            .as_ref()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
        dialog.set_initial_name(initial.as_deref());
        dialog.save(
            Some(&self.window),
            None::<&gtk::gio::Cancellable>,
            move |result: Result<gtk::gio::File, glib::Error>| {
                let Some(app) = app.upgrade() else { return };
                if let Ok(file) = result {
                    if let Some(path) = file.path() {
                        let mut ed = editor.borrow_mut();
                        ed.path = Some(path);
                        let _ = editor::save_file(&mut ed);
                        drop(ed);
                        let is_config = editor.borrow().path.as_deref()
                            == Some(config::config_path().as_path());
                        let after = app
                            .borrow_mut()
                            .pending_after_save_as
                            .take()
                            .unwrap_or(PendingKind::AfterSaveAs);
                        if is_config {
                            app.borrow_mut().reload_config();
                        }
                        app.borrow_mut().continue_pending(after);
                    }
                }
            },
        );
    }

    fn request_save(&mut self, editor: Rc<RefCell<EditorTab>>, after: PendingKind) {
        if editor.borrow().path.is_some() {
            if self.save_tab(&editor) {
                self.continue_pending(after);
            }
        } else {
            self.save_as_dialog(editor, after);
        }
    }

    fn continue_pending(&mut self, kind: PendingKind) {
        match kind {
            PendingKind::CloseTab(tab) => self.remove_tab_entry(&tab),
            PendingKind::AfterSaveAs => {}
            PendingKind::QuitContinue => self.process_quit_queue(),
            PendingKind::CloseTabThenCloseAll(tab) => {
                self.remove_tab_entry(&tab);
                self.process_close_all_queue();
            }
        }
    }

    fn prompt_dirty(
        &self,
        editor: Rc<RefCell<EditorTab>>,
        on_save: PendingKind,
        on_discard: PendingKind,
    ) {
        let title = editor.borrow().title();
        let app = self_rc();
        // VS Code wording: question as heading, consequence as detail.
        // Order: Don't Save / Cancel / Save (Save is the default focus).
        show_choice(
            &self.window,
            &format!("Do you want to save the changes you made to {title}?"),
            "Your changes will be lost if you don't save them.",
            vec!["Do_n't Save", "_Cancel", "_Save"],
            2,
            1,
            move |idx| {
                let Some(app) = app.upgrade() else { return };
                match idx {
                    0 => app.borrow_mut().continue_pending(on_discard),
                    1 => {
                        // Cancel: abort an in-progress quit so future closes
                        // prompt again.
                        if matches!(on_save, PendingKind::QuitContinue) {
                            app.borrow_mut().quitting = false;
                        }
                    }
                    _ => app.borrow_mut().request_save(editor.clone(), on_save),
                }
            },
        );
    }

    fn close_tab_checked(&mut self, leaf_id: u64, index: usize) {
        let Some(leaf) = self.leaf_by_id(leaf_id) else {
            return;
        };
        let Some(tab) = leaf.borrow().tabs.get(index).cloned() else {
            return;
        };
        if let TabKind::Editor(e) = &tab.kind {
            if e.borrow().dirty {
                self.prompt_dirty(
                    e.clone(),
                    PendingKind::CloseTab(tab.clone()),
                    PendingKind::CloseTab(tab),
                );
                return;
            }
        }
        self.remove_tab_entry(&tab);
    }

    fn remove_tab_entry(&mut self, tab: &TabEntry) {
        let mut leaves = Vec::new();
        self.tree.leaves(&mut leaves);
        for leaf in leaves {
            let is_target = {
                let mut leaf = leaf.borrow_mut();
                if let Some(pos) = leaf.tabs.iter().position(|t| t.uid == tab.uid) {
                    leaf.tabs.remove(pos);
                    leaf.stack.remove(&tab.widget());
                    if leaf.active >= leaf.tabs.len() {
                        leaf.active = leaf.tabs.len().saturating_sub(1);
                    }
                    true
                } else {
                    false
                }
            };
            if is_target {
                let leaf_id = leaf.borrow().id;
                let empty = leaf.borrow().tabs.is_empty();
                if empty {
                    self.tree.remove_leaf(leaf_id);
                    self.rebuild_root();
                    let mut rest = Vec::new();
                    self.tree.leaves(&mut rest);
                    if let Some(l) = rest.first() {
                        self.focused_leaf = l.borrow().id;
                    }
                    if let Some(l) = self.focused_leaf_rc() {
                        self.refresh_leaf(&l);
                        self.focus_active_view(self.focused_leaf);
                    }
                } else {
                    self.refresh_leaf(&leaf);
                }
                return;
            }
        }
    }
    fn leaf_is_empty(&self, leaf: &Rc<RefCell<Leaf>>) -> bool {
        leaf.borrow().tabs.is_empty()
    }

    fn close_all_checked(&mut self, leaf_id: u64) {
        let Some(leaf) = self.leaf_by_id(leaf_id) else {
            return;
        };
        let tabs = leaf.borrow().tabs.clone();
        self.close_all_queue = tabs;
        self.process_close_all_queue();
    }
    fn process_close_all_queue(&mut self) {
        let Some(tab) = self.close_all_queue.pop() else {
            return;
        };
        if let TabKind::Editor(e) = &tab.kind {
            if e.borrow().dirty {
                self.prompt_dirty(
                    e.clone(),
                    PendingKind::CloseTabThenCloseAll(tab.clone()),
                    PendingKind::CloseTabThenCloseAll(tab),
                );
                return;
            }
        }
        self.remove_tab_entry(&tab);
        self.process_close_all_queue();
    }

    fn any_dirty(&self) -> bool {
        let mut leaves = Vec::new();
        self.tree.leaves(&mut leaves);
        leaves
            .iter()
            .any(|l| l.borrow().tabs.iter().any(|t| t.is_dirty()))
    }
    fn begin_quit(&mut self) {
        self.quitting = true;
        let mut leaves = Vec::new();
        self.tree.leaves(&mut leaves);
        self.quit_queue = Vec::new();
        for l in &leaves {
            for t in &l.borrow().tabs {
                if t.is_dirty() {
                    self.quit_queue.push(t.clone());
                }
            }
        }
        self.process_quit_queue();
    }
    fn process_quit_queue(&mut self) {
        let Some(tab) = self.quit_queue.pop() else {
            self.window.close();
            return;
        };
        if let TabKind::Editor(e) = &tab.kind {
            if e.borrow().dirty {
                self.prompt_dirty(
                    e.clone(),
                    PendingKind::QuitContinue,
                    PendingKind::QuitContinue,
                );
                return;
            }
        }
        self.process_quit_queue();
    }

    // ---------- tab moving / splits ----------

    fn neighbor_leaf(&self, from: u64, dir: Dir) -> Option<u64> {
        let mut rects = Vec::new();
        self.tree.rects(0.0, 0.0, 1.0, 1.0, &mut rects);
        let (_, (x, y, w, h)) = rects.iter().find(|(id, _)| *id == from)?;
        let (x, y, w, h) = (*x, *y, *w, *h);
        let mut best: Option<(f64, u64)> = None;
        for (id, (ox, oy, ow, oh)) in rects {
            if id == from {
                continue;
            }
            let (gap, overlap) = match dir {
                Dir::Right => (ox - (x + w), overlap_1d(y, h, oy, oh)),
                Dir::Left => (x - (ox + ow), overlap_1d(y, h, oy, oh)),
                Dir::Down => (oy - (y + h), overlap_1d(x, w, ox, ow)),
                Dir::Up => (y - (oy + oh), overlap_1d(x, w, ox, ow)),
            };
            if gap >= -0.001 && overlap > 0.0 {
                let score = gap - overlap * 0.001;
                if best.map(|(s, _)| score < s).unwrap_or(true) {
                    best = Some((score, id));
                }
            }
        }
        best.map(|(_, id)| id)
    }

    fn focus_pane(&mut self, dir: Dir) {
        if let Some(id) = self.neighbor_leaf(self.focused_leaf, dir) {
            self.focused_leaf = id;
            if let Some(leaf) = self.leaf_by_id(id) {
                self.refresh_leaf(&leaf);
                self.focus_active_view(id);
            }
        }
    }

    fn move_tab(&mut self, dir: Dir) {
        let Some(tab) = self.focused_tab() else {
            return;
        };
        let Some(source) = self.focused_leaf_rc() else {
            return;
        };
        let source_id = source.borrow().id;
        let horizontal = matches!(dir, Dir::Left | Dir::Right);
        let new_first = matches!(dir, Dir::Left | Dir::Up);
        if let Some(target_id) = self.neighbor_leaf(source_id, dir) {
            // Move into existing pane.
            let target = self.leaf_by_id(target_id).unwrap();
            let mut src = source.borrow_mut();
            if let Some(pos) = src.tabs.iter().position(|t| t.uid == tab.uid) {
                src.tabs.remove(pos);
            }
            if src.active >= src.tabs.len() {
                src.active = src.tabs.len().saturating_sub(1);
            }
            drop(src);
            if self.leaf_is_empty(&source) {
                self.tree.remove_leaf(source_id);
                self.rebuild_root();
            } else {
                self.refresh_leaf(&source);
            }
            self.add_tab_to_leaf(&target, tab);
            self.focused_leaf = target_id;
            self.refresh_leaf(&target);
            self.focus_active_view(target_id);
        } else {
            // Create a split — but only if the source has another tab (sole-tab move is a no-op).
            if source.borrow().tabs.len() <= 1 {
                return;
            }
            let mut src = source.borrow_mut();
            if let Some(pos) = src.tabs.iter().position(|t| t.uid == tab.uid) {
                src.tabs.remove(pos);
            }
            if src.active >= src.tabs.len() {
                src.active = src.tabs.len().saturating_sub(1);
            }
            drop(src);
            let new_leaf = self.make_leaf();
            let new_id = new_leaf.borrow().id;
            self.tree
                .split_leaf(source_id, new_leaf.clone(), horizontal, new_first);
            self.add_tab_to_leaf(&new_leaf, tab);
            self.focused_leaf = new_id;
            self.rebuild_root();
            self.refresh_leaf(&source);
            self.refresh_leaf(&new_leaf);
            self.focus_active_view(new_id);
        }
    }

    fn split_with_new_tab(&mut self, entry: TabEntry, horizontal: bool, new_first: bool) {
        let Some(source) = self.focused_leaf_rc() else {
            return;
        };
        let source_id = source.borrow().id;
        let new_leaf = self.make_leaf();
        let new_id = new_leaf.borrow().id;
        self.tree
            .split_leaf(source_id, new_leaf.clone(), horizontal, new_first);
        self.add_tab_to_leaf(&new_leaf, entry);
        self.focused_leaf = new_id;
        self.rebuild_root();
        self.refresh_leaf(&source);
        self.refresh_leaf(&new_leaf);
        self.focus_active_view(new_id);
    }

    // ---------- preview ----------

    fn open_preview(&mut self, side: bool) {
        let Some(editor) = self.focused_editor() else {
            return;
        };
        let path = editor.borrow().path.clone();
        let Some(path) = path else {
            // Untitled: ask to Save As first.
            let app = self_rc();
            let ed = editor.clone();
            show_choice(
                &self.window,
                "Save required",
                "Markdown preview requires a saved file. Save now?",
                vec!["_Save", "_Cancel"],
                0,
                1,
                move |idx| {
                    if idx == 0 {
                        if let Some(app) = app.upgrade() {
                            app.borrow_mut()
                                .save_as_dialog(ed, PendingKind::AfterSaveAs);
                            // After saving, preview opens via continue? Re-trigger manually:
                            // Poll: the save-as callback only continues pending; open preview then.
                        }
                    }
                },
            );
            return;
        };
        if !language::is_markdown(Some(&path)) {
            return;
        }
        // Existing preview for this file? Capture (leaf_id, index) first:
        // activate_tab re-borrows the leaf mutably.
        let mut existing: Option<(u64, usize)> = None;
        let mut leaves = Vec::new();
        self.tree.leaves(&mut leaves);
        for leaf in leaves {
            let l = leaf.borrow();
            for (i, tab) in l.tabs.iter().enumerate() {
                if let TabKind::Preview(p) = &tab.kind {
                    if p.borrow().source_path == path {
                        existing = Some((l.id, i));
                        break;
                    }
                }
            }
            if existing.is_some() {
                break;
            }
        }
        if let Some((leaf_id, i)) = existing {
            self.activate_tab(leaf_id, i);
            return;
        }
        let preview = PreviewTab::new(path.clone(), self.zoom + 2.0);
        preview::render(&preview, &editor.borrow().text());
        let preview = Rc::new(RefCell::new(preview));
        let entry = TabEntry {
            kind: TabKind::Preview(preview),
            uid: self.next_uid,
        };
        self.next_uid += 1;
        if side {
            self.split_with_new_tab(entry, true, false);
        } else {
            let leaf = self.focused_leaf_rc().unwrap();
            self.add_tab_to_leaf(&leaf, entry);
            self.refresh_leaf(&leaf);
            self.focus_active_view(leaf.borrow().id);
        }
    }

    /// Submit a parse job for the editor's preview tabs (one job per
    /// source path; coalescing keeps only the latest). Results are
    /// applied in `apply_worker_result`.
    fn submit_preview_for(&self, editor: &Rc<RefCell<EditorTab>>) {
        let Some(path) = editor.borrow().path.clone() else {
            return;
        };
        let generation = self.preview_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.worker.submit(crate::worker::Job::Preview {
            generation,
            counter: self.preview_gen.clone(),
            source_path: path,
            text: Arc::from(editor.borrow().text()),
        });
    }
    // ---------- external changes ----------

    fn check_external_changes(&mut self) {
        let mut leaves = Vec::new();
        self.tree.leaves(&mut leaves);
        let mut editors: Vec<Rc<RefCell<EditorTab>>> = Vec::new();
        for leaf in &leaves {
            for tab in &leaf.borrow().tabs {
                if let Some(e) = tab.editor() {
                    editors.push(e);
                }
            }
        }
        for ed in editors {
            let (path, last) = {
                let b = ed.borrow();
                (b.path.clone(), b.last_mtime)
            };
            let (Some(path), Some(last)) = (path, last) else {
                continue;
            };
            if self.external_prompted.contains(&path) {
                continue;
            }
            let Ok(mtime) = std::fs::metadata(&path).and_then(|m| m.modified()) else {
                continue;
            };
            if mtime != last {
                self.external_prompted.insert(path.clone());
                let dirty = ed.borrow().dirty;
                let app = self_rc();
                let ed2 = ed.clone();
                let msg = if dirty {
                    format!(
                        "{} changed on disk. Reloading will discard your unsaved changes.",
                        path.file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    )
                } else {
                    format!(
                        "{} changed on disk.",
                        path.file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    )
                };
                show_choice(
                    &self.window,
                    "File changed on disk",
                    &msg,
                    vec!["_Reload", "Keep _Editing"],
                    0,
                    1,
                    move |idx| {
                        let Some(app) = app.upgrade() else { return };
                        app.borrow_mut().external_prompted.remove(&path);
                        // load_file fires `changed`; do it without holding the
                        // App borrow so the handler can run freely.
                        if idx == 0 {
                            // Reload off-thread; preview refresh follows
                            // from the Load result.
                            if let Ok(a) = app.try_borrow() {
                                if let Some(uid) = a.tab_uid_of_editor(&ed2) {
                                    a.worker.submit(crate::worker::Job::Load { uid, path });
                                }
                            }
                        } else if let Ok(m) = std::fs::metadata(&path).and_then(|m| m.modified()) {
                            ed2.borrow_mut().last_mtime = Some(m);
                        }
                    },
                );
            }
        }
    }

    // ---------- find / replace ----------

    pub fn wire_ui(&self) {
        self.wire_find();
        self.wire_palette();
    }

    fn wire_find(&self) {
        let app = self_rc();
        self.find_entry.connect_changed(move |_| {
            if let Some(app) = app.upgrade() {
                app.borrow_mut().refresh_find();
            }
        });
        let app = self_rc();
        self.replace_entry.connect_changed(move |_| {
            if let Some(app) = app.upgrade() {
                app.borrow_mut().refresh_find();
            }
        });
        for (btn, field) in [
            (self.find_regex_btn.clone(), "regex"),
            (self.find_case_btn.clone(), "case"),
            (self.find_word_btn.clone(), "word"),
        ] {
            let _ = &btn;
            let app = self_rc();
            btn.connect_toggled(move |b| {
                if b.is_active() {
                    b.add_css_class("on");
                } else {
                    b.remove_css_class("on");
                }
                if let Some(app) = app.upgrade() {
                    let mut app = app.borrow_mut();
                    match field {
                        "regex" => app.find_use_regex = b.is_active(),
                        "case" => app.find_case = b.is_active(),
                        _ => app.find_word = b.is_active(),
                    }
                    app.refresh_find();
                }
            });
        }
        // Entry key handling: Enter / Shift+Enter / replace shortcuts / Esc.
        for (entry, is_find) in [
            (self.find_entry.clone(), true),
            (self.replace_entry.clone(), false),
        ] {
            let app = self_rc();
            let ctrl = gtk::EventControllerKey::new();
            ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
            ctrl.connect_key_pressed(move |_, keyval, _code, state| {
                if keyval != gtk::gdk::Key::Return && keyval != gtk::gdk::Key::KP_Enter {
                    return glib::Propagation::Proceed;
                }
                let Some(app) = app.upgrade() else {
                    return glib::Propagation::Stop;
                };
                let mut app = app.borrow_mut();
                let ctrl_m = state.contains(gtk::gdk::ModifierType::CONTROL_MASK);
                let alt_m = state.contains(gtk::gdk::ModifierType::ALT_MASK);
                let shift = state.contains(gtk::gdk::ModifierType::SHIFT_MASK);
                if ctrl_m && alt_m {
                    app.replace_one();
                } else if ctrl_m && shift {
                    app.replace_all();
                } else if is_find && shift {
                    app.find_prev();
                } else if is_find {
                    app.find_next();
                }
                glib::Propagation::Stop
            });
            entry.add_controller(ctrl);
            let app2 = self_rc();
            let ctrl2 = gtk::EventControllerKey::new();
            ctrl2.set_propagation_phase(gtk::PropagationPhase::Capture);
            ctrl2.connect_key_pressed(move |_, keyval, _c, _s| {
                if keyval == gtk::gdk::Key::Escape {
                    if let Some(app) = app2.upgrade() {
                        app.borrow_mut().close_find();
                    }
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            entry.add_controller(ctrl2);
        }
        for (btn, action) in [
            (self.find_prev_btn.clone(), FindAction::Prev),
            (self.find_next_btn.clone(), FindAction::Next),
            (self.find_replace_btn.clone(), FindAction::ReplaceOne),
            (self.find_replace_all_btn.clone(), FindAction::ReplaceAll),
            (self.find_close_btn.clone(), FindAction::Close),
        ] {
            let app = self_rc();
            btn.connect_clicked(move |_| {
                if let Some(app) = app.upgrade() {
                    let mut app = app.borrow_mut();
                    match action {
                        FindAction::Prev => app.find_prev(),
                        FindAction::Next => app.find_next(),
                        FindAction::ReplaceOne => app.replace_one(),
                        FindAction::ReplaceAll => app.replace_all(),
                        FindAction::Close => app.close_find(),
                    }
                }
            });
        }
    }

    fn open_find(&mut self, replace: bool) {
        self.find_box.set_visible(true);
        if replace {
            self.replace_entry.grab_focus();
        } else {
            self.find_entry.grab_focus();
        }
        self.refresh_find();
    }
    fn close_find(&mut self) {
        self.find_box.set_visible(false);
        self.find_matches.clear();
        self.find_current = 0;
        if let Some(ed) = self.focused_editor() {
            let ed = ed.borrow_mut();
            let start = ed.buffer.start_iter();
            let end = ed.buffer.end_iter();
            ed.buffer.remove_tag(&ed.find_tag, &start, &end);
            ed.buffer.remove_tag(&ed.current_tag, &start, &end);
        }
        self.focus_active_view(self.focused_leaf);
    }

    /// Dispatch a find scan to the worker thread over an `Arc<str>`
    /// snapshot; results are applied in `apply_worker_result` if the
    /// generation is still current. Empty pattern clears immediately.
    fn refresh_find(&mut self) {
        let Some(ed) = self.focused_editor() else {
            return;
        };
        let pattern = self.find_entry.text().to_string();
        if pattern.is_empty() {
            self.find_gen.fetch_add(1, Ordering::SeqCst);
            self.find_matches.clear();
            self.find_current = 0;
            self.count_label.set_text("No results");
            self.error_label.set_visible(false);
            let ed = ed.borrow_mut();
            let s = ed.buffer.start_iter();
            let e = ed.buffer.end_iter();
            ed.buffer.remove_tag(&ed.find_tag, &s, &e);
            ed.buffer.remove_tag(&ed.current_tag, &s, &e);
            return;
        }
        self.find_last_valid = pattern.clone();
        let generation = self.find_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.worker.submit(crate::worker::Job::Find {
            generation,
            counter: self.find_gen.clone(),
            tab_uid: self.focused_tab().map(|t| t.uid).unwrap_or(0),
            text: Arc::from(ed.borrow().text()),
            pattern,
            use_regex: self.find_use_regex,
            case: self.find_case,
            word: self.find_word,
        });
    }

    /// Apply a worker result on the main thread. Stale generations
    /// (or a result for a tab that is no longer focused) are dropped.
    fn apply_worker_result(&mut self, result: crate::worker::WorkerResult) {
        match result {
            crate::worker::WorkerResult::Find {
                generation,
                tab_uid,
                outcome,
            } => {
                if generation != self.find_gen.load(Ordering::SeqCst) {
                    return;
                }
                let Some(ed) = self.focused_editor() else {
                    return;
                };
                if self.focused_tab().map(|t| t.uid) != Some(tab_uid) {
                    return;
                }
                match outcome {
                    Ok(matches) => {
                        self.find_matches = matches;
                        if self.find_current >= self.find_matches.len() {
                            self.find_current = 0;
                        }
                        self.error_label.set_visible(false);
                        self.apply_find_highlights(&ed);
                        self.update_find_count();
                        self.scroll_to_current();
                    }
                    Err(e) => {
                        self.error_label.set_text(&format!("Invalid regex: {e}"));
                        self.error_label.set_visible(true);
                        // Keep last valid highlighting.
                    }
                }
            }
            crate::worker::WorkerResult::ReplaceAll {
                generation,
                tab_uid,
                outcome,
            } => {
                if generation != self.replace_gen.load(Ordering::SeqCst) {
                    return;
                }
                let Some(ed) = self.focused_editor() else {
                    return;
                };
                if self.focused_tab().map(|t| t.uid) != Some(tab_uid) {
                    return;
                }
                let Ok(new_text) = outcome else { return };
                let mut ed = ed.borrow_mut();
                let mut start = ed.buffer.start_iter();
                let mut end = ed.buffer.end_iter();
                ed.buffer.begin_user_action();
                ed.buffer.delete(&mut start, &mut end);
                let mut at = ed.buffer.start_iter();
                ed.buffer.insert(&mut at, &new_text);
                ed.buffer.end_user_action();
                ed.mark_dirty(true);
                drop(ed);
                self.refresh_find();
            }
            crate::worker::WorkerResult::Autofill {
                generation,
                tab_uid,
                cursor,
                suggestion,
            } => {
                if generation != self.autofill_gen.load(Ordering::SeqCst) {
                    return;
                }
                let Some(ed) = self.focused_editor() else {
                    return;
                };
                if self.focused_tab().map(|t| t.uid) != Some(tab_uid) {
                    return;
                }
                let Some(suffix) = suggestion else { return };
                let mut ed = ed.borrow_mut();
                // Cursor must still be where the snapshot saw it.
                if ed.cursor_offset() != cursor {
                    return;
                }
                ed.insert_ghost(cursor, &suffix);
            }
            crate::worker::WorkerResult::Preview {
                generation,
                source_path,
                ops,
            } => {
                if generation != self.preview_gen.load(Ordering::SeqCst) {
                    return;
                }
                let mut leaves = Vec::new();
                self.tree.leaves(&mut leaves);
                for leaf in leaves {
                    for tab in &leaf.borrow().tabs.clone() {
                        if let TabKind::Preview(p) = &tab.kind {
                            if p.borrow().source_path == source_path {
                                preview::apply(&p.borrow(), &ops);
                            }
                        }
                    }
                }
            }
            crate::worker::WorkerResult::Load { uid, outcome } => {
                let Some(entry) = self.tab_entry_by_uid(uid) else {
                    return;
                };
                match outcome {
                    Ok(text) => {
                        if let TabKind::Editor(editor_rc) = &entry.kind {
                            let mut ed = editor_rc.borrow_mut();
                            let path = ed.path.clone();
                            ed.set_text(&text);
                            ed.last_mtime = path
                                .as_deref()
                                .and_then(|p| std::fs::metadata(p).ok())
                                .and_then(|m| m.modified().ok());
                            drop(ed);
                            // External-change reloads land here too:
                            // refresh any preview of this source.
                            self.submit_preview_for(editor_rc);
                        }
                    }
                    Err(e) => {
                        eprintln!("initialxy-text: cannot open (load failed: {e})");
                        self.remove_tab_entry(&entry);
                    }
                }
            }
        }
    }

    fn apply_find_highlights(&self, ed: &Rc<RefCell<EditorTab>>) {
        let ed = ed.borrow_mut();
        let s = ed.buffer.start_iter();
        let e = ed.buffer.end_iter();
        ed.buffer.remove_tag(&ed.find_tag, &s, &e);
        ed.buffer.remove_tag(&ed.current_tag, &s, &e);
        for (i, (a, b)) in self.find_matches.iter().enumerate() {
            let start = ed.buffer.iter_at_offset(*a as i32);
            let end = ed.buffer.iter_at_offset(*b as i32);
            if i == self.find_current {
                ed.buffer.apply_tag(&ed.current_tag, &start, &end);
            } else {
                ed.buffer.apply_tag(&ed.find_tag, &start, &end);
            }
        }
    }
    fn update_find_count(&self) {
        if self.find_matches.is_empty() {
            self.count_label.set_text("No results");
        } else {
            self.count_label.set_text(&format!(
                "{} / {}",
                self.find_current + 1,
                self.find_matches.len()
            ));
        }
    }
    fn scroll_to_current(&self) {
        if let (Some(ed), Some((a, _))) = (
            self.focused_editor(),
            self.find_matches.get(self.find_current),
        ) {
            let ed = ed.borrow();
            let mut iter = ed.buffer.iter_at_offset(*a as i32);
            ed.buffer.select_range(&iter, &iter);
            ed.view.scroll_to_iter(&mut iter, 0.25, false, 0.0, 0.0);
        }
    }
    fn find_next(&mut self) {
        if self.find_matches.is_empty() {
            return;
        }
        let from = self.find_current;
        self.find_current = (from + 1) % self.find_matches.len();
        if let Some(ed) = self.focused_editor() {
            self.shift_current_highlight(&ed, from, self.find_current);
        }
        self.update_find_count();
        self.scroll_to_current();
    }
    fn find_prev(&mut self) {
        if self.find_matches.is_empty() {
            return;
        }
        let from = self.find_current;
        self.find_current = if from == 0 {
            self.find_matches.len() - 1
        } else {
            from - 1
        };
        if let Some(ed) = self.focused_editor() {
            self.shift_current_highlight(&ed, from, self.find_current);
        }
        self.update_find_count();
        self.scroll_to_current();
    }

    /// Move only the current-match tag from `from` to `to`; all other
    /// matches keep their `find-match` tag untouched (no full
    /// re-apply on every navigation step).
    fn shift_current_highlight(&self, ed: &Rc<RefCell<EditorTab>>, from: usize, to: usize) {
        if from == to {
            return;
        }
        let ed = ed.borrow_mut();
        if let Some((a, b)) = self.find_matches.get(from).copied() {
            let start = ed.buffer.iter_at_offset(a as i32);
            let end = ed.buffer.iter_at_offset(b as i32);
            ed.buffer.remove_tag(&ed.current_tag, &start, &end);
            ed.buffer.apply_tag(&ed.find_tag, &start, &end);
        }
        if let Some((a, b)) = self.find_matches.get(to).copied() {
            let start = ed.buffer.iter_at_offset(a as i32);
            let end = ed.buffer.iter_at_offset(b as i32);
            ed.buffer.apply_tag(&ed.current_tag, &start, &end);
        }
    }
    fn replace_one(&mut self) {
        let Some(ed) = self.focused_editor() else {
            return;
        };
        let Some((a, b)) = self.find_matches.get(self.find_current).cloned() else {
            return;
        };
        let template = self.replace_entry.text().to_string();
        let text = ed.borrow().text();
        let (ba, bb) = byte_range_from_chars(&text, a, b);
        let replacement = if self.find_use_regex {
            match find::build_regex(
                self.find_entry.text().as_ref(),
                true,
                self.find_case,
                self.find_word,
            ) {
                Ok(re) => re
                    .captures(&text[ba..bb])
                    .map(|c| find::expand_replacement(&template, &c))
                    .unwrap_or_else(|| template.clone()),
                Err(_) => template.clone(),
            }
        } else {
            let caps_re = regex::Regex::new("(?s).*").unwrap();
            if let Some(c) = caps_re.captures(&text[ba..bb]) {
                find::expand_replacement(&template, &c)
            } else {
                template.clone()
            }
        };
        {
            let mut ed = ed.borrow_mut();
            let mut start = ed.buffer.iter_at_offset(a as i32);
            let mut end = ed.buffer.iter_at_offset(b as i32);
            ed.buffer.begin_user_action();
            ed.buffer.delete(&mut start, &mut end);
            let mut at = ed.buffer.iter_at_offset(a as i32);
            ed.buffer.insert(&mut at, &replacement);
            ed.buffer.end_user_action();
            ed.mark_dirty(true);
        }
        self.refresh_find();
        self.find_next();
    }
    /// Compute the replacement off-thread; `apply_worker_result`
    /// swaps the new document in as a single undo action.
    fn replace_all(&mut self) {
        let Some(ed) = self.focused_editor() else {
            return;
        };
        let pattern = self.find_entry.text().to_string();
        if pattern.is_empty() {
            return;
        }
        let generation = self.replace_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.worker.submit(crate::worker::Job::ReplaceAll {
            generation,
            counter: self.replace_gen.clone(),
            tab_uid: self.focused_tab().map(|t| t.uid).unwrap_or(0),
            text: Arc::from(ed.borrow().text()),
            pattern,
            template: self.replace_entry.text().to_string(),
            use_regex: self.find_use_regex,
            case: self.find_case,
            word: self.find_word,
        });
    }

    // ---------- palette ----------

    fn wire_palette(&self) {
        let app = self_rc();
        self.palette_entry.connect_changed(move |_| {
            // try_borrow_mut: opening the palette calls set_text("")
            // while handle_key holds a borrow; open_palette refreshes
            // explicitly right after, so skipping here is safe.
            if let Some(app) = app.upgrade() {
                if let Ok(mut app) = app.try_borrow_mut() {
                    app.refresh_palette();
                }
            }
        });
        let app = self_rc();
        let ctrl = gtk::EventControllerKey::new();
        ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
        ctrl.connect_key_pressed(move |_, keyval, _c, _s| {
            let Some(app) = app.upgrade() else {
                return glib::Propagation::Stop;
            };
            let mut app = app.borrow_mut();
            match keyval {
                gtk::gdk::Key::Down => {
                    app.palette_move(1);
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Up => {
                    app.palette_move(-1);
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter => {
                    app.activate_palette_item();
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Escape => {
                    app.close_palette();
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        self.palette_entry.add_controller(ctrl);
    }

    /// The nth row button in palette_rows (skipping the group header
    /// label, which is not a Button).
    fn palette_row_widget(&self, index: usize) -> Option<gtk::Button> {
        let mut seen = 0;
        let mut child = self.palette_rows.first_child();
        while let Some(c) = child {
            let next = c.next_sibling();
            if let Ok(btn) = c.downcast::<gtk::Button>() {
                if seen == index {
                    return Some(btn);
                }
                seen += 1;
            }
            child = next;
        }
        None
    }

    /// Move the highlight without rebuilding the rows (a rebuild
    /// resets the scroll position and loses the selection off-screen).
    fn palette_move(&mut self, delta: isize) {
        if self.palette_items.is_empty() {
            return;
        }
        let n = self.palette_items.len() as isize;
        let prev = self.palette_selected;
        self.palette_selected = ((self.palette_selected as isize + delta).rem_euclid(n)) as usize;
        if let Some(old) = self.palette_row_widget(prev) {
            old.remove_css_class("active");
        }
        if let Some(new) = self.palette_row_widget(self.palette_selected) {
            new.add_css_class("active");
        }
        self.palette_scroll_into_view();
    }

    /// Adjust the scroll viewport so the selected row is fully visible.
    fn palette_scroll_into_view(&self) {
        let Some(row) = self.palette_row_widget(self.palette_selected) else {
            return;
        };
        let Some(alloc) = row.compute_bounds(&self.palette_rows) else {
            return;
        };
        let adj = self.palette_scroll.vadjustment();
        let (value, page) = (adj.value(), adj.page_size());
        let (top, bottom) = (alloc.y() as f64, (alloc.y() + alloc.height()) as f64);
        if top < value {
            adj.set_value(top);
        } else if bottom > value + page {
            adj.set_value(bottom - page);
        }
    }

    fn toggle_palette(&mut self) {
        if self.palette_box.is_visible() {
            self.close_palette();
        } else {
            self.open_palette(PaletteMode::Commands);
        }
    }
    fn open_palette(&mut self, mode: PaletteMode) {
        if mode == PaletteMode::QuickOpen {
            // Always start at the cwd; drill down from there.
            self.quick_open_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        }
        self.palette_mode = mode;
        self.palette_entry.set_text("");
        self.palette_blocker.set_visible(true);
        self.palette_box.set_visible(true);

        self.refresh_palette();
        self.palette_entry.grab_focus();
    }
    fn close_palette(&mut self) {
        self.palette_blocker.set_visible(false);
        self.palette_box.set_visible(false);
    }

    fn refresh_palette(&mut self) {
        // Word-wise filter: every whitespace-separated query word must
        // appear in the label (so "toggle wrap" matches
        // "View: Toggle Line Wrap").
        let query = self.palette_entry.text().to_string().to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        let matches = |label: &str| words.iter().all(|w| label.to_lowercase().contains(w));
        self.palette_items.clear();
        match self.palette_mode {
            PaletteMode::Commands => {
                for (name, id, shortcut) in commands() {
                    if words.is_empty() || matches(name) {
                        self.palette_items.push((
                            name.to_string(),
                            shortcut.to_string(),
                            id.to_string(),
                        ));
                    }
                }
            }
            PaletteMode::QuickOpen => {
                // One level only: `..` to go up, then the entries of
                // `quick_open_dir` (directories first). Selecting a
                // directory drills in; a file opens.
                if self.quick_open_dir.parent().is_some() {
                    self.palette_items
                        .push(("..".into(), String::new(), "up:".into()));
                }
                for path in list_dir_entries(&self.quick_open_dir) {
                    let is_dir = path.is_dir();
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if !words.is_empty() && !matches(&name) {
                        continue;
                    }
                    let display = if is_dir { format!("{name}/") } else { name };
                    let id = if is_dir {
                        format!("dir:{path:?}")
                    } else {
                        format!("file:{path:?}")
                    };
                    self.palette_items.push((display, String::new(), id));
                }
                self.palette_items.truncate(100);
            }
            PaletteMode::GoToLine => {
                // Single pseudo-item; Enter uses the query text directly.
                self.palette_items
                    .push(("Go to line…".into(), String::new(), "goto".into()));
            }
            PaletteMode::SetLanguage => {
                for (name, id) in crate::language::language_names() {
                    if words.is_empty() || matches(name) {
                        self.palette_items.push((
                            name.to_string(),
                            String::new(),
                            format!("lang:{id}"),
                        ));
                    }
                }
            }
        }
        if self.palette_selected >= self.palette_items.len() {
            self.palette_selected = 0;
        }
        self.rebuild_palette_rows();
    }

    fn rebuild_palette_rows(&self) {
        while let Some(c) = self.palette_rows.first_child() {
            self.palette_rows.remove(&c);
        }
        // Group header: "Commands" / current dir for Quick Open.
        if !self.palette_items.is_empty() {
            let header = match self.palette_mode {
                PaletteMode::Commands => "Commands".to_string(),
                PaletteMode::QuickOpen => {
                    format!("Files — {}", self.quick_open_dir.display())
                }
                PaletteMode::GoToLine => String::new(),
                PaletteMode::SetLanguage => "Languages".to_string(),
            };
            if !header.is_empty() {
                let h = gtk::Label::new(Some(&header));
                h.set_halign(gtk::Align::Start);
                h.add_css_class("palette-group");
                self.palette_rows.append(&h);
            }
        }
        for (i, (name, kbd, id)) in self.palette_items.iter().enumerate() {
            let btn = gtk::Button::new();
            btn.add_css_class("palette-row");
            if i == self.palette_selected {
                btn.add_css_class("active");
            }
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            let name_label = gtk::Label::new(Some(name));
            name_label.set_halign(gtk::Align::Start);
            name_label.set_hexpand(true);
            row.append(&name_label);
            if !kbd.is_empty() {
                let k = gtk::Label::new(Some(kbd));
                k.add_css_class("kbd");
                row.append(&k);
            }
            btn.set_child(Some(&row));
            let id = id.clone();
            let app = self_rc();
            btn.connect_clicked(move |_| {
                if let Some(app) = app.upgrade() {
                    let mut app = app.borrow_mut();
                    app.activate_palette_id(&id);
                }
            });
            self.palette_rows.append(&btn);
        }
    }

    fn activate_palette_item(&mut self) {
        let Some((_, _, id)) = self.palette_items.get(self.palette_selected).cloned() else {
            return;
        };
        if self.palette_mode == PaletteMode::GoToLine {
            let query = self.palette_entry.text().to_string();
            self.close_palette();
            if let Ok(n) = query.trim().parse::<i32>() {
                self.goto_line(n);
            }
            return;
        }
        self.activate_palette_id(&id);
    }

    /// Activate a palette row: Quick Open directory navigation stays
    /// in the palette; everything else closes it and runs the action.
    fn activate_palette_id(&mut self, id: &str) {
        if self.palette_mode == PaletteMode::QuickOpen {
            if id == "up:" {
                if let Some(parent) = self.quick_open_dir.parent() {
                    self.quick_open_dir = parent.to_path_buf();
                    self.palette_entry.set_text("");
                    self.refresh_palette();
                }
                return;
            }
            if let Some(rest) = id.strip_prefix("dir:") {
                self.quick_open_dir = PathBuf::from(rest);
                self.palette_entry.set_text("");
                self.refresh_palette();
                return;
            }
        }
        self.close_palette();
        self.run_palette_id(id);
    }

    fn run_palette_id(&mut self, id: &str) {
        if let Some(rest) = id.strip_prefix("lang:") {
            if let Some(e) = self.focused_editor() {
                e.borrow_mut()
                    .set_language(if rest.is_empty() { None } else { Some(rest) });
            }
            return;
        }
        if let Some(rest) = id.strip_prefix("file:") {
            let path = rest.parse::<PathBuf>().ok();
            if let Some(path) = path {
                self.open_path(path);
            }
            return;
        }
        match id {
            "new" => self.new_tab(),
            "open" => self.open_dialog(),
            "save" => {
                if let Some(e) = self.focused_editor() {
                    self.request_save(e, PendingKind::AfterSaveAs);
                }
            }
            "save_as" => {
                if let Some(e) = self.focused_editor() {
                    self.save_as_dialog(e, PendingKind::AfterSaveAs);
                }
            }
            "save_all" => self.save_all(),
            "close_tab" => {
                let id = self.focused_leaf;
                self.close_tab_checked(
                    id,
                    self.focused_leaf_rc()
                        .map(|l| l.borrow().active)
                        .unwrap_or(0),
                );
            }
            "close_all_pane" => {
                let id = self.focused_leaf;
                self.close_all_checked(id);
            }
            "quit" => self.begin_quit(),
            "next_tab" => self.next_tab(1),
            "prev_tab" => self.next_tab(-1),
            "focus_left" => self.focus_pane(Dir::Left),
            "focus_right" => self.focus_pane(Dir::Right),
            "focus_up" => self.focus_pane(Dir::Up),
            "focus_down" => self.focus_pane(Dir::Down),
            "move_left" => self.move_tab(Dir::Left),
            "move_right" => self.move_tab(Dir::Right),
            "move_up" => self.move_tab(Dir::Up),
            "move_down" => self.move_tab(Dir::Down),
            "find" => self.open_find(false),
            "replace" => self.open_find(true),
            "go_to_line" => self.open_palette(PaletteMode::GoToLine),
            "delete_line" => self.delete_line(),
            "format_json" => self.format_json(),
            "join_lines" => self.join_lines(),
            "sort_lines_asc" => self.sort_lines(true),
            "sort_lines_desc" => self.sort_lines(false),
            "move_line_up" => self.move_line(-1),
            "move_line_down" => self.move_line(1),
            "toggle_comment" => self.toggle_comment(),
            "select_next" => self.select_next_occurrence(),
            "preview" => self.open_preview(false),
            "preview_side" => self.open_preview(true),
            "toggle_wrap" => self.toggle_wrap(),
            "open_config" => self.open_config(),
            "quick_open" => self.open_palette(PaletteMode::QuickOpen),
            "set_language" => self.open_palette(PaletteMode::SetLanguage),
            "zoom_in" => self.set_zoom(self.zoom + 1.0),
            "zoom_out" => self.set_zoom(self.zoom - 1.0),
            "zoom_reset" => self.set_zoom(13.0),
            "fullscreen" => self.toggle_fullscreen(),
            _ => {}
        }
    }

    fn save_all(&self) {
        let mut leaves = Vec::new();
        self.tree.leaves(&mut leaves);
        for leaf in leaves {
            for tab in &leaf.borrow().tabs.clone() {
                if let Some(e) = tab.editor() {
                    if e.borrow().dirty && e.borrow().path.is_some() {
                        self.save_tab(&e);
                    }
                }
            }
        }
    }

    fn open_config(&mut self) {
        let path = config::config_path();
        if !path.exists() {
            let _ = std::fs::create_dir_all(path.parent().unwrap());
            let _ = std::fs::write(&path, config::default_config_text());
        }
        self.open_path(path);
    }

    fn next_tab(&mut self, delta: isize) {
        if let Some(leaf) = self.focused_leaf_rc() {
            // Capture everything before calling activate_tab, which
            // re-borrows the leaf mutably.
            let (len, active, id) = {
                let l = leaf.borrow();
                (l.tabs.len(), l.active, l.id)
            };
            if len == 0 {
                return;
            }
            let next = ((active as isize + delta).rem_euclid(len as isize)) as usize;
            self.activate_tab(id, next);
        }
    }

    fn goto_line(&self, line: i32) {
        if let Some(ed) = self.focused_editor() {
            let ed = ed.borrow();
            let line = line.clamp(1, ed.buffer.line_count());
            if let Some(mut iter) = ed.buffer.iter_at_line(line - 1) {
                ed.buffer.place_cursor(&iter);
                ed.view.scroll_to_iter(&mut iter, 0.25, false, 0.0, 0.0);
            }
        }
    }

    fn set_zoom(&mut self, size: f64) {
        self.zoom = size.clamp(8.0, 32.0);
        self.apply_css();
        let mut leaves = Vec::new();
        self.tree.leaves(&mut leaves);
        for leaf in leaves {
            for tab in &leaf.borrow().tabs.clone() {
                match &tab.kind {
                    TabKind::Editor(e) => e.borrow().apply_font(self.zoom),
                    TabKind::Preview(p) => p.borrow().apply_font(self.zoom + 2.0),
                }
            }
        }
    }
    fn toggle_fullscreen(&self) {
        if self.window.is_fullscreen() {
            self.window.unfullscreen();
        } else {
            self.window.fullscreen();
        }
    }

    // ---------- line editing ----------

    fn format_json(&self) {
        if let Some(ed) = self.focused_editor() {
            ed.borrow_mut().format_json();
        }
    }
    fn join_lines(&self) {
        if let Some(ed) = self.focused_editor() {
            ed.borrow_mut().join_lines();
        }
    }
    fn sort_lines(&self, ascending: bool) {
        if let Some(ed) = self.focused_editor() {
            ed.borrow_mut().sort_lines(ascending);
        }
    }
    fn delete_line(&self) {
        let Some(ed) = self.focused_editor() else {
            return;
        };
        let mut ed = ed.borrow_mut();
        let iter = ed.buffer.iter_at_mark(&ed.buffer.get_insert());
        let line = iter.line();
        let mut start = ed.buffer.iter_at_line(line).unwrap();
        let mut end = if line + 1 < ed.buffer.line_count() {
            ed.buffer.iter_at_line(line + 1).unwrap()
        } else {
            ed.buffer.end_iter()
        };
        ed.buffer.begin_user_action();
        ed.buffer.delete(&mut start, &mut end);
        ed.buffer.end_user_action();
        ed.mark_dirty(true);
    }
    fn move_line(&self, delta: i32) {
        let Some(ed) = self.focused_editor() else {
            return;
        };
        let mut ed = ed.borrow_mut();
        let iter = ed.buffer.iter_at_mark(&ed.buffer.get_insert());
        let line = iter.line();
        let target = line + delta;
        if target < 0 || target >= ed.buffer.line_count() {
            return;
        }
        let start = ed.buffer.iter_at_line(line).unwrap();
        let end = ed.buffer.iter_at_line(line + 1).unwrap();
        let text = ed.buffer.text(&start, &end, true);
        let (swap_start, swap_end) = if delta < 0 {
            (ed.buffer.iter_at_line(line - 1).unwrap(), end)
        } else {
            (
                start,
                ed.buffer
                    .iter_at_line(line + 2)
                    .unwrap_or_else(|| ed.buffer.end_iter()),
            )
        };
        let swapped = ed.buffer.text(&swap_start, &swap_end, true);
        let other = if delta < 0 {
            // swapped = prev_line + current_line; new order = current + prev
            let mut parts = swapped.splitn(2, '\n');
            let prev = parts.next().unwrap_or("");
            let cur = parts.next().unwrap_or("");
            format!("{cur}\n{prev}\n")
        } else {
            let mut parts = swapped.splitn(2, '\n');
            let cur = parts.next().unwrap_or("");
            let nxt = parts.next().unwrap_or("");
            format!("{nxt}\n{cur}\n")
        };
        let _ = text;
        ed.buffer.begin_user_action();
        let mut swap_start = swap_start;
        let mut swap_end = swap_end;
        ed.buffer.delete(&mut swap_start, &mut swap_end);
        let mut at = swap_start;
        ed.buffer.insert(&mut at, &other);
        ed.buffer.end_user_action();
        ed.mark_dirty(true);
    }
    fn toggle_comment(&self) {
        let Some(ed) = self.focused_editor() else {
            return;
        };
        let mut ed = ed.borrow_mut();
        let (bs, be) = ed.buffer.bounds();
        let (start_line, end_line) = if ed.buffer.has_selection() {
            (bs.line(), be.line())
        } else {
            let iter = ed.buffer.iter_at_mark(&ed.buffer.get_insert());
            (iter.line(), iter.line())
        };
        let prefix = comment_prefix(&ed);
        let mut all_commented = true;
        for line in start_line..=end_line {
            if let Some(iter) = ed.buffer.iter_at_line(line) {
                let line_text = ed.buffer.text(
                    &iter,
                    &ed.buffer
                        .iter_at_line(line + 1)
                        .unwrap_or_else(|| ed.buffer.end_iter()),
                    true,
                );
                if !line_text.trim_start().starts_with(&prefix) {
                    all_commented = false;
                }
            }
        }
        for line in (start_line..=end_line).rev() {
            if let Some(iter) = ed.buffer.iter_at_line(line) {
                let line_end = ed
                    .buffer
                    .iter_at_line(line + 1)
                    .unwrap_or_else(|| ed.buffer.end_iter());
                let line_text = ed.buffer.text(&iter, &line_end, true);
                if all_commented {
                    if let Some(pos) = line_text.find(&prefix) {
                        let mut del_start =
                            ed.buffer.iter_at_line_offset(line, pos as i32).unwrap();
                        let mut del_end = ed
                            .buffer
                            .iter_at_line_offset(line, (pos + prefix.len()) as i32)
                            .unwrap();
                        ed.buffer.delete(&mut del_start, &mut del_end);
                    }
                } else {
                    // Insert after leading whitespace.
                    let indent = line_text.len() - line_text.trim_start().len();
                    let mut at = ed.buffer.iter_at_line_offset(line, indent as i32).unwrap();
                    ed.buffer.insert(&mut at, &prefix);
                }
            }
        }
        ed.mark_dirty(true);
    }
    fn select_next_occurrence(&self) {
        let Some(ed) = self.focused_editor() else {
            return;
        };
        let ed = ed.borrow_mut();
        let (start_char, end_char) = if ed.buffer.has_selection() {
            let (s, e) = ed.buffer.bounds();
            (s.offset().max(0) as usize, e.offset().max(0) as usize)
        } else {
            let iter = ed.buffer.iter_at_mark(&ed.buffer.get_insert());
            let line_start = ed.buffer.iter_at_line_offset(iter.line(), 0).unwrap();
            let line_end = ed
                .buffer
                .iter_at_line_offset(iter.line(), iter.line_offset())
                .unwrap();
            let text = ed.buffer.text(&line_start, &line_end, true);
            let word: String = text
                .chars()
                .rev()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            if word.is_empty() {
                return;
            }
            (
                (iter.offset() - word.chars().count() as i32).max(0) as usize,
                iter.offset().max(0) as usize,
            )
        };
        let text = ed.text();
        let (ba, bb) = byte_range_from_chars(&text, start_char, end_char);
        let needle = &text[ba..bb];
        if needle.is_empty() {
            return;
        }
        let search_from = bb.min(text.len());
        let found = text[search_from..]
            .find(needle)
            .map(|i| (search_from + i, search_from + i + needle.len()))
            .or_else(|| text[..ba].rfind(needle).map(|i| (i, i + needle.len())));
        if let Some((fa, fb)) = found {
            let (ca, cb) = char_range_from_bytes(&text, fa, fb);
            let s = ed.buffer.iter_at_offset(ca as i32);
            let mut e = ed.buffer.iter_at_offset(cb as i32);
            ed.buffer.select_range(&s, &e);
            ed.view.scroll_to_iter(&mut e, 0.25, false, 0.0, 0.0);
        }
    }

    // ---------- key handling ----------

    fn schedule_autofill(&mut self) {
        // Bump the generation so any earlier pending suggestion is stale;
        // the debounce timer only dispatches if still current.
        let gen = self.autofill_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let counter = self.autofill_gen.clone();
        let app = self_rc();
        glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
            let Some(app) = app.upgrade() else { return };
            if counter.load(Ordering::SeqCst) != gen {
                return;
            }
            // Only suggest while the editor view itself has focus —
            // otherwise a ghost inserted behind the find bar/palette
            // would swallow Esc.
            let editor_has_focus =
                <gtk::Window as gtk::prelude::RootExt>::focus(&app.borrow().window)
                    .is_some_and(|w| w.is::<sourceview5::View>());
            if !editor_has_focus {
                return;
            }
            let (ed, min_len, tab_uid) = {
                let a = app.borrow();
                (
                    a.focused_editor(),
                    a.config.editor.completion_min_length,
                    a.focused_tab().map(|t| t.uid).unwrap_or(0),
                )
            };
            let Some(ed) = ed else { return };
            let snapshot = {
                let ed = ed.borrow();
                (Arc::from(ed.text()), ed.cursor_offset())
            };
            if let Ok(a) = app.try_borrow() {
                a.worker.submit(crate::worker::Job::Autofill {
                    generation: gen,
                    counter: counter.clone(),
                    tab_uid,
                    text: snapshot.0,
                    cursor: snapshot.1,
                    min_length: min_len,
                });
            };
        });
    }

    fn handle_key(&mut self, keyval: gtk::gdk::Key, state: gtk::gdk::ModifierType) -> bool {
        let ctrl = state.contains(gtk::gdk::ModifierType::CONTROL_MASK);
        let shift = state.contains(gtk::gdk::ModifierType::SHIFT_MASK);
        let alt = state.contains(gtk::gdk::ModifierType::ALT_MASK);
        let unicode = keyval.to_unicode();

        // Ctrl+K chord.
        if self.pending_k {
            self.clear_pending_k();
            if ctrl && matches!(unicode, Some('s' | 'S')) {
                self.save_all();
                return true;
            }
            if ctrl && matches!(unicode, Some('w' | 'W')) {
                let id = self.focused_leaf;
                self.close_all_checked(id);
                return true;
            }
            if ctrl && keyval == gtk::gdk::Key::Left {
                self.focus_pane(Dir::Left);
                return true;
            }
            if ctrl && keyval == gtk::gdk::Key::Right {
                self.focus_pane(Dir::Right);
                return true;
            }
            if ctrl && keyval == gtk::gdk::Key::Up {
                self.focus_pane(Dir::Up);
                return true;
            }
            if ctrl && keyval == gtk::gdk::Key::Down {
                self.focus_pane(Dir::Down);
                return true;
            }
            if matches!(unicode, Some('v' | 'V')) {
                self.open_preview(true);
                return true;
            }
            return false; // chord expired / unrecognized: fall through
        }
        if ctrl && matches!(unicode, Some('k' | 'K')) {
            self.pending_k = true;
            self.pending_k_gen += 1;
            let gen = self.pending_k_gen;
            let app = self_rc();
            glib::timeout_add_local_once(std::time::Duration::from_secs(1), move || {
                if let Some(app) = app.upgrade() {
                    // Capture first: the borrow temporary would otherwise
                    // live across the borrow_mut() below.
                    let current = app.borrow().pending_k_gen;
                    if current == gen {
                        app.borrow_mut().pending_k = false;
                    }
                }
            });
            return true;
        }

        // Ghost suggestion: Tab accepts, Esc dismisses, anything else dismisses + normal.
        if let Some(ed) = self.focused_editor() {
            let has_ghost = ed.borrow().ghost.is_some();
            if has_ghost {
                if !ctrl && !alt && keyval == gtk::gdk::Key::Tab {
                    ed.borrow_mut().accept_ghost();
                    return true;
                }
                if !ctrl && !alt && keyval == gtk::gdk::Key::Escape {
                    ed.borrow_mut().dismiss_ghost();
                    return true;
                }
                if !ctrl && !alt {
                    ed.borrow_mut().dismiss_ghost();
                    // fall through to normal handling
                }
            }
        }

        // Palette / find bar open: Esc closes (handled in their controllers too).
        if self.palette_box.is_visible() {
            if keyval == gtk::gdk::Key::Escape {
                self.close_palette();
                return true;
            }
            return false;
        }

        if !ctrl && keyval == gtk::gdk::Key::F11 {
            self.toggle_fullscreen();
            return true;
        }

        if ctrl && shift && matches!(unicode, Some('p' | 'P')) {
            self.toggle_palette();
            return true;
        }
        if ctrl && !shift && !alt && matches!(unicode, Some('p' | 'P')) {
            self.open_palette(PaletteMode::QuickOpen);
            return true;
        }

        if ctrl && !alt {
            match unicode {
                Some('n' | 'N') => {
                    self.new_tab();
                    return true;
                }
                Some('o' | 'O') => {
                    self.open_dialog();
                    return true;
                }
                Some('s' | 'S') => {
                    if shift {
                        if let Some(e) = self.focused_editor() {
                            self.save_as_dialog(e, PendingKind::AfterSaveAs);
                        }
                    } else if let Some(e) = self.focused_editor() {
                        self.request_save(e, PendingKind::AfterSaveAs);
                    }
                    return true;
                }
                Some('w' | 'W') => {
                    let id = self.focused_leaf;
                    let idx = self
                        .focused_leaf_rc()
                        .map(|l| l.borrow().active)
                        .unwrap_or(0);
                    self.close_tab_checked(id, idx);
                    return true;
                }
                Some('q' | 'Q') => {
                    self.begin_quit();
                    return true;
                }
                Some('f' | 'F') => {
                    self.open_find(false);
                    return true;
                }
                Some('h' | 'H') => {
                    self.open_find(true);
                    return true;
                }
                Some('g' | 'G') => {
                    self.open_palette(PaletteMode::GoToLine);
                    return true;
                }
                Some('z' | 'Z') => {
                    if shift {
                        if let Some(e) = self.focused_editor() {
                            e.borrow().buffer.redo();
                        }
                    } else if let Some(e) = self.focused_editor() {
                        e.borrow().buffer.undo();
                    }
                    return true;
                }
                Some('y' | 'Y') => {
                    if let Some(e) = self.focused_editor() {
                        e.borrow().buffer.redo();
                    }
                    return true;
                }
                Some('d' | 'D') => {
                    self.select_next_occurrence();
                    return true;
                }
                Some('j' | 'J') => {
                    self.join_lines();
                    return true;
                }
                Some('/') => {
                    self.toggle_comment();
                    return true;
                }
                Some('=' | '+') => {
                    self.set_zoom(self.zoom + 1.0);
                    return true;
                }
                Some('-') => {
                    self.set_zoom(self.zoom - 1.0);
                    return true;
                }
                Some('0') => {
                    self.set_zoom(13.0);
                    return true;
                }
                Some('1'..='9') => {
                    let n = unicode.unwrap() as usize - '1' as usize;
                    self.activate_tab(self.focused_leaf, n);
                    return true;
                }
                _ => {}
            }
            if keyval == gtk::gdk::Key::Tab {
                self.next_tab(if shift { -1 } else { 1 });
                return true;
            }
            if keyval == gtk::gdk::Key::Page_Down {
                self.next_tab(1);
                return true;
            }
            if keyval == gtk::gdk::Key::Page_Up {
                self.next_tab(-1);
                return true;
            }
            if shift && keyval == gtk::gdk::Key::Left {
                self.move_tab(Dir::Left);
                return true;
            }
            if shift && keyval == gtk::gdk::Key::Right {
                self.move_tab(Dir::Right);
                return true;
            }
            if shift && keyval == gtk::gdk::Key::Up {
                self.move_tab(Dir::Up);
                return true;
            }
            if shift && keyval == gtk::gdk::Key::Down {
                self.move_tab(Dir::Down);
                return true;
            }
            if shift && matches!(unicode, Some('k' | 'K')) {
                self.delete_line();
                return true;
            }
            if shift && matches!(unicode, Some('v' | 'V')) {
                self.open_preview(false);
                return true;
            }
        }
        if alt && !ctrl {
            if shift && matches!(unicode, Some('f' | 'F')) {
                self.format_json();
                return true;
            }
            if matches!(unicode, Some('z' | 'Z')) {
                self.toggle_wrap();
                return true;
            }
            if keyval == gtk::gdk::Key::Up {
                self.move_line(-1);
                return true;
            }
            if keyval == gtk::gdk::Key::Down {
                self.move_line(1);
                return true;
            }
            if matches!(unicode, Some('r' | 'R')) {
                self.find_regex_btn
                    .set_active(!self.find_regex_btn.is_active());
                return true;
            }
            if matches!(unicode, Some('c' | 'C')) {
                self.find_case_btn
                    .set_active(!self.find_case_btn.is_active());
                return true;
            }
            if matches!(unicode, Some('w' | 'W')) {
                self.find_word_btn
                    .set_active(!self.find_word_btn.is_active());
                return true;
            }
        }
        // Printable insertion -> schedule auto-fill debounce.
        if !ctrl && !alt && unicode.is_some_and(|c| !c.is_control()) {
            if let Some(focused) = <gtk::Window as gtk::prelude::RootExt>::focus(&self.window) {
                if focused.is::<sourceview5::View>() {
                    self.schedule_autofill();
                }
            }
        }
        false
    }

    fn clear_pending_k(&mut self) {
        self.pending_k = false;
        self.pending_k_gen += 1; // invalidate any pending expiry timer
    }
}

fn overlap_1d(a: f64, alen: f64, b: f64, blen: f64) -> f64 {
    (a + alen).min(b + blen) - a.max(b)
}

/// Detach a widget from its parent using the parent-appropriate API:
/// clearing a GtkPaned child slot (bare unparent() leaves the Paned
/// holding a stale reference that steals the widget back when the
/// Paned is destroyed) or GtkBox::remove for box parents.
fn detach_container(container: &gtk::Widget) {
    let Some(parent) = container.parent() else {
        return;
    };
    if let Some(paned) = parent.downcast_ref::<gtk::Paned>() {
        if paned
            .start_child()
            .is_some_and(|c| c.as_ptr() == container.as_ptr())
        {
            paned.set_start_child(None::<&gtk::Widget>);
        } else if paned
            .end_child()
            .is_some_and(|c| c.as_ptr() == container.as_ptr())
        {
            paned.set_end_child(None::<&gtk::Widget>);
        }
    } else if let Some(box_) = parent.downcast_ref::<gtk::Box>() {
        box_.remove(container);
    } else {
        container.unparent();
    }
}

fn build_tree_widget(tree: &Tree) -> gtk::Widget {
    match tree {
        Tree::Empty => gtk::Box::new(gtk::Orientation::Vertical, 0).upcast(),
        Tree::Leaf(l) => l.borrow().container.clone().upcast(),
        Tree::Split {
            horizontal,
            first,
            second,
        } => {
            let paned = gtk::Paned::new(if *horizontal {
                gtk::Orientation::Horizontal
            } else {
                gtk::Orientation::Vertical
            });
            paned.set_start_child(Some(&build_tree_widget(first)));
            paned.set_end_child(Some(&build_tree_widget(second)));
            paned.set_resize_start_child(true);
            paned.set_resize_end_child(true);
            paned.set_shrink_start_child(false);
            paned.set_shrink_end_child(false);
            paned.upcast()
        }
    }
}

fn comment_prefix(ed: &EditorTab) -> String {
    let lang = ed
        .buffer
        .language()
        .map(|l| l.id().to_string())
        .unwrap_or_default();
    match lang.as_str() {
        "python3" | "sh" | "ruby" => "# ".into(),
        "sql" => "-- ".into(),
        "html" | "xml" => "<!-- ".into(), // imperfect toggle; acceptable v1
        _ => "// ".into(),
    }
}

/// Small centered choice dialog (Save / Don't Save / Cancel style).
/// Native system-themed choice dialog (gtk::AlertDialog). The
/// callback receives the chosen button index; dismissal (Esc) is
/// reported as the cancel index.
fn show_choice(
    window: &gtk::Window,
    title: &str,
    message: &str,
    buttons: Vec<&'static str>,
    primary: usize,
    cancel: usize,
    callback: impl FnOnce(i32) + 'static,
) {
    // Button labels carry mnemonics (Alt+letter), VS Code-style:
    // _Cancel / Do_n't Save / _Save. GtkAlertDialog honors them.
    let dialog = gtk::AlertDialog::builder()
        .message(title)
        .detail(message)
        .buttons(buttons)
        .default_button(primary as i32)
        .cancel_button(cancel as i32)
        .modal(true)
        .build();
    dialog.choose(
        Some(window),
        None::<&gtk::gio::Cancellable>,
        move |result| {
            let idx = result.unwrap_or(cancel as i32);
            callback(idx);
        },
    );
}

fn commands() -> Vec<(&'static str, &'static str, &'static str)> {
    vec![
        ("File: New Tab", "new", "Ctrl+N"),
        ("File: Open File…", "open", "Ctrl+O"),
        ("File: Save", "save", "Ctrl+S"),
        ("File: Save As…", "save_as", "Ctrl+Shift+S"),
        ("File: Save All", "save_all", "Ctrl+K Ctrl+S"),
        ("File: Close Tab", "close_tab", "Ctrl+W"),
        (
            "File: Close All Tabs in Pane",
            "close_all_pane",
            "Ctrl+K Ctrl+W",
        ),
        ("File: Quit", "quit", "Ctrl+Q"),
        ("Tab: Next Tab", "next_tab", "Ctrl+Tab"),
        ("Tab: Previous Tab", "prev_tab", "Ctrl+Shift+Tab"),
        ("View: Focus Pane Left", "focus_left", "Ctrl+K Ctrl+←"),
        ("View: Focus Pane Right", "focus_right", "Ctrl+K Ctrl+→"),
        ("View: Focus Pane Up", "focus_up", "Ctrl+K Ctrl+↑"),
        ("View: Focus Pane Down", "focus_down", "Ctrl+K Ctrl+↓"),
        ("View: Move Tab to Left Split", "move_left", "Ctrl+Shift+←"),
        (
            "View: Move Tab to Right Split",
            "move_right",
            "Ctrl+Shift+→",
        ),
        ("View: Move Tab to Up Split", "move_up", "Ctrl+Shift+↑"),
        ("View: Move Tab to Down Split", "move_down", "Ctrl+Shift+↓"),
        ("Find: Find", "find", "Ctrl+F"),
        ("Find: Replace", "replace", "Ctrl+H"),
        ("Go to Line…", "go_to_line", "Ctrl+G"),
        ("Edit: Delete Line", "delete_line", "Ctrl+Shift+K"),
        ("Edit: Format JSON Document", "format_json", "Shift+Alt+F"),
        ("Edit: Join Lines", "join_lines", "Ctrl+J"),
        ("Edit: Sort Lines Ascending", "sort_lines_asc", ""),
        ("Edit: Sort Lines Descending", "sort_lines_desc", ""),
        ("Edit: Move Line Up", "move_line_up", "Alt+↑"),
        ("Edit: Move Line Down", "move_line_down", "Alt+↓"),
        ("Edit: Toggle Comment", "toggle_comment", "Ctrl+/"),
        ("Edit: Select Next Occurrence", "select_next", "Ctrl+D"),
        ("Markdown: Open Preview", "preview", "Ctrl+Shift+V"),
        (
            "Markdown: Open Preview to the Side",
            "preview_side",
            "Ctrl+K V",
        ),
        ("View: Toggle Line Wrap", "toggle_wrap", "Alt+Z"),
        ("Preferences: Open Config File", "open_config", ""),
        ("File: Quick Open…", "quick_open", "Ctrl+P"),
        ("File: Set Language…", "set_language", ""),
        ("View: Zoom In", "zoom_in", "Ctrl+="),
        ("View: Zoom Out", "zoom_out", "Ctrl+-"),
        ("View: Reset Zoom", "zoom_reset", "Ctrl+0"),
        ("View: Toggle Fullscreen", "fullscreen", "F11"),
    ]
}

/// Quick Open: list ONE directory level (like `ls`), never recursive.
/// Directories first, then files, each alphabetical (case-insensitive).
/// Hidden entries are skipped. A single `read_dir` is a short job by
/// design — no walking, no stat-heavy mtime sorting.
fn list_dir_entries(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            dirs.push(path);
        } else {
            files.push(path);
        }
    }
    let by_name = |a: &PathBuf, b: &PathBuf| {
        a.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase()
            .cmp(
                &b.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase(),
            )
    };
    dirs.sort_by(by_name);
    files.sort_by(by_name);
    dirs.into_iter().chain(files).collect()
}

/// Byte offsets for a char-offset range in one pass (no rescanning
/// from the start for each endpoint).
fn byte_range_from_chars(text: &str, start_char: usize, end_char: usize) -> (usize, usize) {
    let mut start_byte = text.len();
    let mut end_byte = text.len();
    let mut found_start = false;
    for (char_idx, (byte_idx, _)) in text.char_indices().enumerate() {
        if char_idx == start_char {
            start_byte = byte_idx;
            found_start = true;
        }
        if char_idx == end_char {
            end_byte = byte_idx;
            break;
        }
    }
    if !found_start && start_char > 0 {
        // start_char past the last char: both offsets clamp to len.
        start_byte = text.len();
    }
    (start_byte, end_byte)
}

/// Char offsets for a byte-offset range in one pass.
fn char_range_from_bytes(text: &str, start_byte: usize, end_byte: usize) -> (usize, usize) {
    let mut start_char = 0usize;
    let mut end_char = 0usize;
    for (byte_idx, _) in text.char_indices() {
        if byte_idx == start_byte {
            start_char = end_char;
        }
        if byte_idx >= end_byte {
            break;
        }
        end_char += 1;
    }
    (start_char, end_char)
}

// Self-reference via a thread-local Weak, set once in main.rs.
thread_local! {
    static SELF_WEAK: RefCell<Option<std::rc::Weak<RefCell<App>>>> = const { RefCell::new(None) };
}
pub fn set_self(app: &Rc<RefCell<App>>) {
    SELF_WEAK.with(|w| *w.borrow_mut() = Some(Rc::downgrade(app)));
}
fn self_rc() -> std::rc::Weak<RefCell<App>> {
    SELF_WEAK.with(|w| w.borrow().clone().unwrap_or_default())
}

/// Entry point for worker results, invoked on the main thread via
/// `MainContext::invoke` (see `worker.rs`).
pub(crate) fn deliver_worker_result(result: crate::worker::WorkerResult) {
    let Some(app) = self_rc().upgrade() else {
        return;
    };
    if let Ok(mut borrowed) = app.try_borrow_mut() {
        borrowed.apply_worker_result(result);
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    fn test_app() -> Rc<RefCell<App>> {
        App::new(gtk::Window::new())
    }
    fn all_leaves(app: &App) -> Vec<Rc<RefCell<Leaf>>> {
        let mut v = Vec::new();
        app.tree.leaves(&mut v);
        v
    }
    fn tab_counts(app: &App) -> Vec<usize> {
        all_leaves(app)
            .iter()
            .map(|l| l.borrow().tabs.len())
            .collect()
    }
    fn tmp_file(name: &str, contents: &str) -> PathBuf {
        let p =
            std::env::temp_dir().join(format!("initialxy-test-{}-{}", std::process::id(), name));
        std::fs::write(&p, contents).unwrap();
        p
    }

    #[gtk::test]
    fn new_tab_creates_single_leaf() {
        let app = test_app();
        app.borrow_mut().new_tab();
        let a = app.borrow();
        assert_eq!(tab_counts(&a), vec![1]);
        assert_eq!(a.focused_leaf, all_leaves(&a)[0].borrow().id);
    }
    #[gtk::test]
    fn activate_tab_switches_and_clamps() {
        let app = test_app();
        app.borrow_mut().new_tab();
        app.borrow_mut().new_tab();
        let leaf_id = app.borrow().focused_leaf;
        // Regression test: this used to panic (borrow_mut + borrow on the
        // same RefCell while computing the clamp).
        app.borrow_mut().activate_tab(leaf_id, 1);
        assert_eq!(app.borrow().leaf_by_id(leaf_id).unwrap().borrow().active, 1);
        app.borrow_mut().activate_tab(leaf_id, 0);
        assert_eq!(app.borrow().leaf_by_id(leaf_id).unwrap().borrow().active, 0);
        app.borrow_mut().activate_tab(leaf_id, 99);
        assert_eq!(
            app.borrow().leaf_by_id(leaf_id).unwrap().borrow().active,
            1,
            "out-of-range clamps to last"
        );
    }
    #[gtk::test]
    fn next_tab_cycles() {
        // Regression test: next_tab used to hold a leaf borrow across
        // activate_tab, panicking on Ctrl+Tab.
        let app = test_app();
        app.borrow_mut().new_tab();
        app.borrow_mut().new_tab();
        app.borrow_mut().new_tab();
        let leaf_id = app.borrow().focused_leaf;
        app.borrow_mut().next_tab(1);
        assert_eq!(
            app.borrow().leaf_by_id(leaf_id).unwrap().borrow().active,
            0,
            "wraps from last to first"
        );
        app.borrow_mut().next_tab(1);
        assert_eq!(app.borrow().leaf_by_id(leaf_id).unwrap().borrow().active, 1);
        app.borrow_mut().next_tab(-1);
        assert_eq!(app.borrow().leaf_by_id(leaf_id).unwrap().borrow().active, 0);
    }
    #[gtk::test]
    fn close_tab_keeps_active_valid() {
        let app = test_app();
        app.borrow_mut().new_tab();
        app.borrow_mut().new_tab();
        app.borrow_mut().new_tab();
        let leaf_id = app.borrow().focused_leaf;
        app.borrow_mut().activate_tab(leaf_id, 2);
        app.borrow_mut().close_tab_checked(leaf_id, 0);
        let leaf = app.borrow().leaf_by_id(leaf_id).unwrap();
        assert_eq!(leaf.borrow().tabs.len(), 2);
        assert!(
            leaf.borrow().active < 2,
            "active must stay in bounds after close"
        );
    }
    #[gtk::test]
    fn close_last_tab_empties_tree() {
        let app = test_app();
        app.borrow_mut().new_tab();
        let leaf_id = app.borrow().focused_leaf;
        app.borrow_mut().close_tab_checked(leaf_id, 0);
        assert!(
            matches!(app.borrow().tree, Tree::Empty),
            "closing the only tab empties the tree"
        );
    }
    #[gtk::test]
    fn move_tab_creates_split() {
        let app = test_app();
        app.borrow_mut().new_tab();
        app.borrow_mut().new_tab();
        app.borrow_mut().move_tab(Dir::Right);
        let a = app.borrow();
        assert!(
            matches!(a.tree, Tree::Split { .. }),
            "moving with a sibling tab must split"
        );
        let mut counts = tab_counts(&a);
        counts.sort();
        assert_eq!(counts, vec![1, 1], "each leaf gets one tab");
        assert_eq!(all_leaves(&a).len(), 2);
    }
    #[gtk::test]
    fn move_tab_sole_tab_is_noop() {
        let app = test_app();
        app.borrow_mut().new_tab();
        app.borrow_mut().move_tab(Dir::Right);
        let a = app.borrow();
        assert!(
            matches!(a.tree, Tree::Leaf(_)),
            "sole-tab move must not split"
        );
        assert_eq!(tab_counts(&a), vec![1]);
    }
    #[gtk::test]
    fn move_tab_left_creates_split_first() {
        let app = test_app();
        app.borrow_mut().new_tab();
        app.borrow_mut().new_tab();
        app.borrow_mut().move_tab(Dir::Left);
        assert!(matches!(app.borrow().tree, Tree::Split { .. }));
        // The focused leaf should be the new (first) one holding the moved tab.
        let focused = app.borrow().focused_leaf;
        assert_eq!(
            app.borrow()
                .leaf_by_id(focused)
                .unwrap()
                .borrow()
                .tabs
                .len(),
            1
        );
    }
    fn stack_visible_uid(leaf: &Rc<RefCell<Leaf>>) -> Option<String> {
        let l = leaf.borrow();
        l.stack.visible_child_name().map(|n| n.to_string())
    }
    #[gtk::test]
    fn move_then_close_keeps_remaining_tab_visible() {
        let app = test_app();
        app.borrow_mut().new_tab();
        app.borrow_mut().new_tab();
        app.borrow_mut().move_tab(Dir::Right);
        assert_eq!(
            all_leaves(&app.borrow()).len(),
            2,
            "split must create two leaves"
        );
        // Close the moved (focused) tab: the other leaf must stay visible.
        let leaf_id = app.borrow().focused_leaf;
        let idx = app.borrow().leaf_by_id(leaf_id).unwrap().borrow().active;
        app.borrow_mut().close_tab_checked(leaf_id, idx);
        let a = app.borrow();
        assert!(
            matches!(a.tree, Tree::Leaf(_)),
            "closing the moved tab must collapse the split"
        );
        let leaf = all_leaves(&a).into_iter().next().unwrap();
        assert_eq!(leaf.borrow().tabs.len(), 1);
        let uid = leaf.borrow().tabs[0].uid;
        assert_eq!(
            stack_visible_uid(&leaf),
            Some(format!("tab-{uid}")),
            "remaining leaf's stack must show its tab, not blank"
        );
        assert!(
            leaf.borrow().container.parent().is_some(),
            "remaining leaf must be attached to the window tree"
        );
    }
    #[gtk::test]
    fn move_then_move_back_restores_single_pane() {
        let app = test_app();
        app.borrow_mut().new_tab();
        app.borrow_mut().new_tab();
        app.borrow_mut().move_tab(Dir::Right);
        assert_eq!(all_leaves(&app.borrow()).len(), 2);
        app.borrow_mut().move_tab(Dir::Left);
        let a = app.borrow();
        assert!(
            matches!(a.tree, Tree::Leaf(_)),
            "moving back must collapse the split"
        );
        let leaf = all_leaves(&a).into_iter().next().unwrap();
        assert_eq!(leaf.borrow().tabs.len(), 2, "both tabs back in one pane");
        let uid = leaf.borrow().tabs[leaf.borrow().active].uid;
        assert_eq!(
            stack_visible_uid(&leaf),
            Some(format!("tab-{uid}")),
            "stack must show the active tab after moving back"
        );
    }
    fn pump() {
        let ctx = glib::MainContext::default();
        for _ in 0..20 {
            ctx.iteration(false);
        }
    }
    #[gtk::test]
    fn move_then_close_maps_remaining_leaf() {
        let window = gtk::Window::new();
        let app = App::new(window.clone());
        window.present();
        app.borrow_mut().new_tab();
        app.borrow_mut().new_tab();
        app.borrow_mut().move_tab(Dir::Right);
        pump();
        let leaf_id = app.borrow().focused_leaf;
        let idx = app.borrow().leaf_by_id(leaf_id).unwrap().borrow().active;
        app.borrow_mut().close_tab_checked(leaf_id, idx);
        pump();
        let a = app.borrow();
        assert!(matches!(a.tree, Tree::Leaf(_)));
        let leaf = all_leaves(&a).into_iter().next().unwrap();
        let container = leaf.borrow().container.clone();
        eprintln!(
            "container visible={} mapped={} parent={:?}",
            container.is_visible(),
            container.is_mapped(),
            container.parent().map(|p| p.type_().name().to_string())
        );
        assert!(
            container.is_mapped(),
            "remaining leaf container must be mapped after move+close"
        );
    }
    #[gtk::test]
    fn move_then_close_maps_remaining_leaf_with_files() {
        let window = gtk::Window::new();
        let app = App::new(window.clone());
        window.present();
        let p1 = tmp_file("mv1.rs", "fn a() {}\n");
        let p2 = tmp_file("mv2.rs", "fn b() {}\n");
        app.borrow_mut().new_tab(); // activate creates an untitled tab first
        app.borrow_mut().open_path(p1.clone());
        app.borrow_mut().open_path(p2.clone());
        pump();
        app.borrow_mut().move_tab(Dir::Right);
        pump();
        let leaf_id = app.borrow().focused_leaf;
        let idx = app.borrow().leaf_by_id(leaf_id).unwrap().borrow().active;
        app.borrow_mut().close_tab_checked(leaf_id, idx);
        pump();
        let a = app.borrow();
        assert!(matches!(a.tree, Tree::Leaf(_)), "split must collapse");
        let leaf = all_leaves(&a).into_iter().next().unwrap();
        let lb = leaf.borrow();
        let container = lb.container.clone();
        let visible = lb.stack.visible_child_name().map(|n| n.to_string());
        let expected = format!("tab-{}", lb.tabs[lb.active].uid);
        eprintln!(
            "after close: tabs={} container visible={} mapped={} stack_visible={:?} expected={}",
            lb.tabs.len(),
            container.is_visible(),
            container.is_mapped(),
            visible,
            expected
        );
        assert!(
            container.is_mapped(),
            "remaining leaf container must be mapped"
        );
        assert_eq!(
            visible.as_deref(),
            Some(expected.as_str()),
            "stack must show the active tab"
        );
        let _ = std::fs::remove_file(p1);
        let _ = std::fs::remove_file(p2);
    }
    #[test]
    fn list_dir_entries_one_level_dirs_first() {
        let root = std::env::temp_dir().join(format!("initialxy-listdir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("zeta")).unwrap();
        std::fs::create_dir_all(root.join("Alpha")).unwrap();
        std::fs::create_dir_all(root.join("zeta/nested")).unwrap();
        std::fs::write(root.join("zeta/nested/deep.rs"), "").unwrap();
        std::fs::write(root.join("beta.rs"), "").unwrap();
        std::fs::write(root.join("Alpha.rs"), "").unwrap();
        std::fs::write(root.join(".hidden"), "").unwrap();
        std::fs::create_dir_all(root.join(".hdir")).unwrap();

        let names: Vec<String> = list_dir_entries(&root)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        // Dirs first (alpha order, case-insensitive), then files;
        // nested contents and hidden entries never appear.
        assert_eq!(names, vec!["Alpha", "zeta", "Alpha.rs", "beta.rs"]);
        assert_eq!(
            list_dir_entries(&root.join("missing")),
            Vec::<PathBuf>::new()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    fn tag_names_at(ed: &EditorTab, offset: i32) -> Vec<String> {
        ed.buffer
            .iter_at_offset(offset)
            .tags()
            .iter()
            .filter_map(|t| t.name().map(|n| n.to_string()))
            .collect()
    }

    #[gtk::test]
    fn find_next_moves_only_current_tag() {
        let app = test_app();
        app.borrow_mut().new_tab();
        let ed = app.borrow().focused_editor().unwrap();
        ed.borrow_mut().set_text("foo bar foo");
        {
            let mut a = app.borrow_mut();
            a.find_matches = vec![(0, 3), (8, 11)];
            a.find_current = 0;
            a.apply_find_highlights(&ed);
        }
        assert!(tag_names_at(&ed.borrow(), 1).contains(&"find-current".to_string()));
        app.borrow_mut().find_next();
        let edb = ed.borrow();
        assert!(!tag_names_at(&edb, 1).contains(&"find-current".to_string()));
        assert!(tag_names_at(&edb, 9).contains(&"find-current".to_string()));
        // The non-current match keeps its plain find-match tag.
        assert!(tag_names_at(&edb, 1).contains(&"find-match".to_string()));
    }

    #[gtk::test]
    fn open_path_deduplicates() {
        let app = test_app();
        let p1 = tmp_file("a.rs", "fn main() {}\n");
        let p2 = tmp_file("b.rs", "fn other() {}\n");
        app.borrow_mut().open_path(p1.clone());
        app.borrow_mut().open_path(p1.clone());
        assert_eq!(
            tab_counts(&app.borrow()),
            vec![1],
            "opening the same file twice must not duplicate the tab"
        );
        app.borrow_mut().open_path(p2);
        assert_eq!(tab_counts(&app.borrow()), vec![2]);
        let _ = std::fs::remove_file(p1);
    }
    #[gtk::test]
    fn save_tab_roundtrip() {
        let app = test_app();
        let p = tmp_file("save.rs", "original\n");
        app.borrow_mut().open_path(p.clone());
        let ed = app.borrow().focused_editor().unwrap();
        ed.borrow_mut().set_text("changed content\n");
        ed.borrow_mut().mark_dirty(true);
        assert!(app.borrow().save_tab(&ed), "save of a pathed tab succeeds");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "changed content\n");
        assert!(!ed.borrow().dirty, "save clears dirty");
        let _ = std::fs::remove_file(p);
    }
}

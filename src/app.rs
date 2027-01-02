use crate::appearance::system_scheme;
use crate::commands::{Action, PaletteTarget};
use crate::config::{self, Config};
use crate::editor::EditorTab;
use crate::features::autofill::AutofillController;
use crate::features::find::{FindAction, FindCallbacks, FindController};
use crate::features::preview::PreviewController;
use crate::features::spellcheck::SpellcheckController;
use crate::files;
use crate::font::FontProvider;
use crate::language;
use crate::palette::{Palette, PaletteMode};
use crate::pane_view::{PaneView, TabCallback};
use crate::tab::{TabEntry, TabId, TabKind};
use crate::worker::WorkerTarget;
use crate::workspace::{Dir, LeafId, Workspace};
use futures_util::StreamExt;
use glib::prelude::*;
use gtk4 as gtk;
use sourceview5::prelude::*;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

/// Why a find re-search is being requested. The reason selects the
/// policy in `App::request_find_refresh`: only `DocumentChanged` is
/// debounced (and invalidates first); every other reason submits
/// immediately. New triggers should enter through that gate with a
/// reason instead of calling `refresh_find_for_leaf` directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindRefreshReason {
    /// Find entry text or an option toggle changed, or the bar opened.
    QueryChanged,
    /// The leaf's active tab changed (activation, split, move, close).
    TabActivated,
    /// A preview render replaced the searched buffer.
    PreviewRendered,
    /// A file load (or external-change reload) landed in the tab.
    Loaded,
    /// The active editor's text changed (typing, paste, undo/redo).
    DocumentChanged,
}

// ---------- Tabs & panes ----------

// ---------- Pending actions (dirty prompts, quit, close-all) ----------

#[derive(Clone)]
pub enum PendingKind {
    CloseTab(TabEntry),
    AfterSaveAs, // plain Ctrl+S on untitled: nothing further
    OpenPreview, // untitled preview: open the preview after Save As
    QuitContinue,
    CloseTabThenCloseAll(TabEntry),
}

// ---------- App ----------

/// Interval between external-change poll snapshots.
pub const EXTERNAL_POLL_SECS: u32 = 2;

/// The one owner of external-change prompt bookkeeping: which paths
/// are awaiting a user response, and the poll generation that makes
/// only the latest snapshot prompt. Per-editor `last_mtime` stays
/// on the editor (it is updated on save/load); everything about
/// "was the user asked?" goes through here, so the cleanup points
/// (prompt answered, tab closed) cannot drift apart.
struct ExternalChangeState {
    prompted: HashSet<PathBuf>,
    generation: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl ExternalChangeState {
    fn new() -> Self {
        Self {
            prompted: HashSet::new(),
            generation: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
        }
    }

    fn is_prompted(&self, path: &Path) -> bool {
        self.prompted.contains(path)
    }

    fn mark_prompted(&mut self, path: &Path) {
        self.prompted.insert(path.to_path_buf());
    }

    /// The user answered a prompt for `path`.
    fn respond(&mut self, path: &Path) {
        self.prompted.remove(path);
    }

    /// A tab for `path` closed: forget any pending prompt.
    fn forget(&mut self, path: &Path) {
        self.prompted.remove(path);
    }

    fn next_generation(&mut self) -> u64 {
        self.generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1
    }

    fn generation_counter(&self) -> std::sync::Arc<std::sync::atomic::AtomicU64> {
        self.generation.clone()
    }

    fn is_current(&self, generation: u64) -> bool {
        self.generation.load(std::sync::atomic::Ordering::SeqCst) == generation
    }
}

pub struct App {
    self_weak: Weak<RefCell<App>>,
    pub window: gtk::Window,
    pub workspace: Workspace,
    pub tabs: BTreeMap<TabId, TabEntry>,
    pub pane_view: PaneView,
    pub config: Config,
    pub css_provider: gtk::CssProvider,
    /// Owns live font settings and the current resolved typography model.
    fonts: FontProvider,
    /// One independent find/replace controller and find bar per pane.
    pub find: BTreeMap<LeafId, FindController>,
    /// Whether UI callbacks have been installed; leaves created later
    /// still get their find controller wired exactly once.
    ui_wired: bool,
    /// Single background worker (see `worker.rs`); find scans run
    /// off-thread over an `Arc<str>` snapshot of the buffer.
    pub worker: crate::worker::Worker,
    // Reusable palette component; providers and activation stay here/host.
    pub palette: Palette,
    // state
    pub pending_k: bool,
    /// Generation counters for one-shot debounce timers. Each schedule
    /// bumps the counter and the timer only acts if its captured value is
    /// still current — no SourceId is ever stored or removed.
    pub pending_k_gen: u64,
    /// Worker generation counters (shared with the worker thread).
    pub autofill: AutofillController,
    pub spellcheck: SpellcheckController,
    pub preview: PreviewController,
    pub pending_after_save_as: Option<PendingKind>,
    pub quit_queue: Vec<TabEntry>,
    /// True while a quit is in progress: window.close() re-emits
    /// close-request, and the handler must not re-enter begin_quit.
    pub quitting: bool,
    pub close_all_queue: Vec<TabEntry>,
    /// Prompt bookkeeping + poll generation for external changes.
    external: ExternalChangeState,
}

impl App {
    pub fn new(window: gtk::Window) -> Rc<RefCell<Self>> {
        // Before any language lookup (once-only; GTK is initialized by
        // then, since construction happens from activate/open, and
        // tests go straight to App::new under #[gtk::test]).
        crate::install_language_specs();
        let config = config::load();
        // Drop-in editor themes (config `[editor] theme = "..."`) resolve
        // through the scheme search path; install it before the first
        // scheme lookup, like the language specs above.
        crate::appearance::install_theme_search_path(&config::themes_dir());
        crate::appearance::apply_theme(config.editor.theme.clone());
        let fonts = FontProvider::new(&config);
        let (worker_sender, worker_receiver) = futures_channel::mpsc::unbounded();
        let root_holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let pane_view = PaneView::new(root_holder.clone());
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&root_holder));
        // Palette is a reusable component; the host only mounts it.
        let palette = Palette::new();
        overlay.add_overlay(palette.blocker());
        overlay.add_overlay(palette.container());

        window.set_child(Some(&overlay));

        let css_provider = gtk::CssProvider::new();
        let window_for_signals = window.clone();
        let app = Rc::new(RefCell::new(Self {
            self_weak: Weak::new(),
            window,
            workspace: Workspace::new(),
            tabs: BTreeMap::new(),
            pane_view,
            config,
            css_provider,
            fonts,
            find: BTreeMap::new(),
            ui_wired: false,
            worker: crate::worker::Worker::spawn(worker_sender),
            palette,
            pending_k: false,
            pending_k_gen: 0,
            autofill: AutofillController::new(),
            spellcheck: SpellcheckController::new(),
            preview: PreviewController::new(),
            pending_after_save_as: None,
            quit_queue: Vec::new(),
            close_all_queue: Vec::new(),
            quitting: false,
            external: ExternalChangeState::new(),
        }));
        app.borrow_mut().set_self(&app);
        let weak_app = app.borrow().self_rc();
        app.borrow().fonts.connect_changed(move || {
            defer_if_borrowed(&weak_app, |app| app.system_font_changed());
        });
        let app_for_results = Rc::downgrade(&app);
        let mut worker_receiver = worker_receiver;
        glib::MainContext::default().spawn_local(async move {
            while let Some(result) = worker_receiver.next().await {
                deliver_worker_result(&app_for_results, result);
            }
        });
        app.borrow_mut().apply_css();
        app.borrow_mut().rebuild_root();
        // Key handling (capture phase, whole window).
        let controller = gtk::EventControllerKey::new();
        controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        let app_key = app.clone();
        controller.connect_key_pressed(move |_, keyval, _code, state| {
            // try_borrow_mut: a key press arriving while a signal
            // handler holds a borrow must not panic; the key is
            // simply not handled this time.
            let Ok(mut app) = app_key.try_borrow_mut() else {
                return glib::Propagation::Proceed;
            };
            let handled = app.handle_key(keyval, state);
            drop(app);
            if handled {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        window_for_signals.add_controller(controller);
        app.borrow().wire_file_drop();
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
        // External-change poll (see EXTERNAL_POLL_SECS).
        let app_poll = app.clone();
        glib::timeout_add_seconds_local(EXTERNAL_POLL_SECS, move || {
            // try_borrow_mut: a timer must never panic if a signal
            // handler still holds a borrow; the next tick retries.
            if let Ok(mut app) = app_poll.try_borrow_mut() {
                app.check_external_changes();
            }
            glib::ControlFlow::Continue
        });
        // App::new installed the weak self before this point; wire_ui is
        // called by Composition after construction.
        app
    }

    // ---------- appearance ----------

    fn apply_css(&self) {
        self.css_provider
            .load_from_string(&crate::app_css::chrome_css(&self.fonts.snapshot()));
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &self.css_provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
    }

    fn system_font_changed(&mut self) {
        let config = self.config.clone();
        self.fonts.system_changed(&config);
        self.apply_css();
        self.apply_typography();
    }

    pub fn reload_config(&mut self) {
        self.config = config::load();
        // A theme edit may add/change drop-in scheme files: rescan so
        // apply_editor_settings picks the new scheme up. Previews
        // resolve the scheme on their next render.
        crate::appearance::apply_theme(self.config.editor.theme.clone());
        let config = self.config.clone();
        self.fonts.config_changed(&config);
        self.apply_css();
        self.apply_editor_settings();
    }

    /// Current editor/code size in pixels. Preview zoom is proportional to
    /// its own independent default.
    pub fn zoom(&self) -> f64 {
        self.fonts.zoom()
    }

    /// Return an immutable snapshot for constructing or updating a view.
    pub fn font_model(&self) -> crate::font::FontModel {
        self.fonts.snapshot()
    }

    fn apply_zoom_update(&self) {
        self.apply_css();
        self.apply_typography();
    }

    fn zoom_in(&mut self) {
        self.fonts.zoom_in();
        self.apply_zoom_update();
    }

    fn zoom_out(&mut self) {
        self.fonts.zoom_out();
        self.apply_zoom_update();
    }

    pub fn reset_zoom(&mut self) {
        let config = self.config.clone();
        self.fonts.reset_zoom(&config);
        self.apply_zoom_update();
    }

    /// Re-apply editor settings after a config reload. Colors remain
    /// system-owned and typography is applied through the provider snapshot.
    pub fn apply_editor_settings(&mut self) {
        let cfg = self.config.clone();
        self.each_editor(|e| {
            let mut e = e.borrow_mut();
            if let Some(s) = system_scheme() {
                e.set_style_scheme(Some(&s));
            }
            e.apply_settings(&cfg);
        });
        self.apply_typography();
        let editors = self.collect_editor_tabs();
        for editor in editors {
            self.request_spellcheck(editor, true);
        }
    }

    fn spellcheck_enabled(&self, editor: &EditorTab) -> bool {
        self.config.editor.use_spell_check
            && language::is_markdown_source(
                editor.path.as_deref(),
                editor.language_override.as_deref(),
            )
    }

    /// Request a spellcheck after a load (immediate) or an edit (debounced).
    /// The free-function wrappers below defer only when App itself is borrowed.
    fn request_spellcheck(&mut self, editor: Rc<RefCell<EditorTab>>, immediate: bool) {
        let Some((_, tab_uid)) = self.locate_editor(&editor) else {
            return;
        };
        let (enabled, revision) = {
            let Ok(ed) = editor.try_borrow() else {
                retry_spellcheck(&self.self_rc(), editor, immediate);
                return;
            };
            (self.spellcheck_enabled(&ed), ed.document_revision())
        };
        if !enabled {
            self.spellcheck.invalidate(tab_uid);
            if let Ok(ed) = editor.try_borrow() {
                ed.clear_spellcheck();
            }
            return;
        }
        if !immediate && self.spellcheck.has_submitted_revision(tab_uid, revision) {
            // The load's buffer-change callback deferred a debounce request;
            // the immediate load request already owns this exact snapshot.
            return;
        }
        {
            let Ok(ed) = editor.try_borrow() else {
                retry_spellcheck(&self.self_rc(), editor, immediate);
                return;
            };
            // Never leave markers computed for a previous snapshot visible
            // while the new check is pending.
            ed.clear_spellcheck();
        }
        if immediate {
            self.spellcheck.invalidate(tab_uid);
            self.submit_spellcheck_now(editor, tab_uid);
        } else {
            let weak = self.self_rc();
            self.spellcheck.schedule(tab_uid, move || {
                submit_spellcheck_for(&weak, editor);
            });
        }
    }

    fn submit_spellcheck_now(&mut self, editor: Rc<RefCell<EditorTab>>, tab_uid: TabId) {
        if self.locate_editor(&editor).map(|(_, uid)| uid) != Some(tab_uid) {
            return;
        }
        let Ok(ed) = editor.try_borrow() else {
            retry_spellcheck(&self.self_rc(), editor, true);
            return;
        };
        if !self.spellcheck_enabled(&ed) {
            self.spellcheck.invalidate(tab_uid);
            ed.clear_spellcheck();
            return;
        }
        self.spellcheck.submit(&ed, tab_uid, &self.worker);
    }

    /// Apply one typography snapshot without disturbing unrelated settings.
    fn apply_typography(&self) {
        let model = self.fonts.snapshot();
        self.each_editor(|e| e.borrow().apply_font(&model));
        self.each_tab(|tab| {
            if let TabKind::Preview(preview) = &tab.kind {
                preview.borrow().set_typography(&model);
            }
        });
    }

    pub(crate) fn toggle_wrap(&mut self) {
        self.config.editor.wrap = !self.config.editor.wrap;
        let wrap = self.config.editor.wrap;
        self.each_editor(|e| e.borrow().set_wrap(wrap));
    }

    // ---------- pane tree ----------

    fn rebuild_root(&mut self) {
        let valid: HashSet<LeafId> = self.workspace.leaves.keys().copied().collect();
        self.find.retain(|id, _| valid.contains(id));
        let leaf_ids: Vec<LeafId> = valid.iter().copied().collect();
        for id in leaf_ids {
            self.ensure_find(id);
        }
        let app = self.self_rc();
        let on_resize: crate::pane_view::PanedResizeCallback =
            Rc::new(move |first, second, fraction| {
                if let Some(app) = app.upgrade() {
                    if let Ok(mut app) = app.try_borrow_mut() {
                        app.workspace
                            .apply_split_fraction(&first, &second, fraction);
                    }
                }
            });
        let fraction_app = self.self_rc();
        let fraction_for: crate::pane_view::PanedFractionCallback =
            Rc::new(move |first, second| {
                let Some(app) = fraction_app.upgrade() else {
                    return 0.5;
                };
                let Ok(app) = app.try_borrow() else {
                    return 0.5;
                };
                let s1: f64 = first.iter().map(|id| app.workspace.leaf_weight(*id)).sum();
                let s2: f64 = second.iter().map(|id| app.workspace.leaf_weight(*id)).sum();
                if s1 + s2 <= 0.0 {
                    0.5
                } else {
                    s1 / (s1 + s2)
                }
            });
        self.pane_view
            .rebuild(&self.workspace, on_resize, fraction_for);
    }

    fn make_leaf(&mut self) -> LeafId {
        let id = self.workspace.create_leaf();
        self.pane_view.ensure_leaf(id);
        self.ensure_find(id);
        id
    }

    fn ensure_find(&mut self, leaf_id: LeafId) {
        if self.find.contains_key(&leaf_id) {
            return;
        }
        let controller = FindController::new(leaf_id);
        self.pane_view.ensure_leaf(leaf_id);
        self.pane_view
            .add_find_bar(leaf_id, controller.container().upcast_ref::<gtk::Widget>());
        self.find.insert(leaf_id, controller);
        if self.ui_wired {
            self.wire_find_controller(leaf_id);
        }
    }

    pub fn add_tab_to_leaf(&mut self, leaf_id: LeafId, entry: TabEntry) {
        self.workspace.add_tab(leaf_id, entry.uid);
        self.pane_view.add_tab(leaf_id, &entry);
    }

    fn tab_activate_callback(&self) -> TabCallback {
        let app = self.self_rc();
        Rc::new(move |leaf_id, index| {
            if let Some(app) = app.upgrade() {
                if let Ok(mut app) = app.try_borrow_mut() {
                    app.activate_tab(leaf_id, index);
                }
            }
        })
    }

    fn tab_close_callback(&self) -> TabCallback {
        let app = self.self_rc();
        Rc::new(move |leaf_id, index| {
            if let Some(app) = app.upgrade() {
                if let Ok(mut app) = app.try_borrow_mut() {
                    app.close_tab_checked(leaf_id, index);
                }
            }
        })
    }

    fn refresh_leaf(&mut self, leaf_id: LeafId) {
        self.ensure_find(leaf_id);
        let activate = self.tab_activate_callback();
        let close = self.tab_close_callback();
        self.pane_view
            .refresh_leaf(&self.workspace, &self.tabs, leaf_id, activate, close);
    }

    /// The leaf-settle sequence every tab/pane change ends with:
    /// rebuild the tab bar, focus the active view, resubmit a
    /// loading preview, and re-run a visible find. One place so a
    /// future step cannot be forgotten by one of the call sites.
    fn settle_leaf(&mut self, leaf_id: LeafId) {
        self.refresh_leaf(leaf_id);
        self.focus_active_view(leaf_id);
        self.refresh_loading_preview(leaf_id);
        self.request_find_refresh(leaf_id, FindRefreshReason::TabActivated);
    }

    /// Settle after a tab moves from `source` to `target`: the source
    /// only gets a tab-bar refresh and a find re-run (it must not
    /// steal focus or re-submit previews), while the target gets the
    /// full settle. The asymmetry is deliberate; both `move_tab`
    /// branches share this sequence.
    fn settle_moved_tab(&mut self, source: LeafId, target: LeafId) {
        // `refresh_leaf_by_id` no-ops when the move emptied and
        // removed the source leaf.
        self.refresh_leaf_by_id(source);
        self.settle_leaf(target);
        self.request_find_refresh(source, FindRefreshReason::TabActivated);
    }

    fn refresh_all_leaves(&mut self) {
        let ids: Vec<LeafId> = self.workspace.leaves.keys().copied().collect();
        for id in ids {
            self.refresh_leaf(id);
        }
    }

    pub fn activate_tab(&mut self, leaf_id: LeafId, index: usize) {
        if self.workspace.leaf(leaf_id).is_some() {
            self.workspace.set_active(leaf_id, index);
            self.workspace.focused_leaf = Some(leaf_id);
            // This leaf keeps its own query; switching its active tab
            // re-runs that query against the new document.
            self.settle_leaf(leaf_id);
        }
    }

    fn focus_active_view(&self, leaf_id: LeafId) {
        let Some(tab_id) = self.workspace.active_tab(leaf_id) else {
            return;
        };
        let Some(tab) = self.tabs.get(&tab_id) else {
            return;
        };
        match &tab.kind {
            TabKind::Editor(editor) => {
                editor.borrow().view.grab_focus();
            }
            TabKind::Preview(preview) => {
                preview.borrow().view.grab_focus();
            }
        }
    }

    pub fn focused_editor(&self) -> Option<Rc<RefCell<EditorTab>>> {
        let leaf = self.workspace.focused_leaf_state()?;
        let tab = self.tabs.get(&leaf.active_tab()?)?;
        tab.editor()
    }

    pub fn focused_tab(&self) -> Option<TabEntry> {
        let leaf = self.workspace.focused_leaf_state()?;
        self.tabs.get(&leaf.active_tab()?).cloned()
    }

    /// Build a fresh editor tab entry (wired, font applied) for `path`.
    pub fn new_editor_entry(&mut self, path: Option<PathBuf>) -> TabEntry {
        let cfg = self.config.clone();
        let model = self.fonts.snapshot();
        let scheme = system_scheme();
        let mut editor = EditorTab::new(&cfg, scheme.as_ref());
        editor.apply_font(&model);
        editor.path = path;
        let editor = Rc::new(RefCell::new(editor));
        self.wire_editor(&editor);
        let uid = self.workspace.allocate_tab_id();
        let entry = TabEntry {
            kind: TabKind::Editor(editor),
            uid,
        };
        self.tabs.insert(uid, entry.clone());
        entry
    }

    /// Return the focused leaf, creating and attaching a root leaf when needed.
    fn root_or_focused_leaf(&mut self) -> (LeafId, bool) {
        if let Some(id) = self.workspace.focused_leaf {
            if self.workspace.leaf(id).is_some() {
                return (id, false);
            }
        }
        if let Some(id) = self.workspace.all_leaves().first().copied() {
            self.workspace.focused_leaf = Some(id);
            return (id, false);
        }
        let id = self.make_leaf();
        self.workspace.attach_root(id);
        (id, true)
    }

    pub fn new_tab(&mut self) {
        let entry = self.new_editor_entry(None);
        let (leaf_id, created) = self.root_or_focused_leaf();
        self.add_tab_to_leaf(leaf_id, entry);
        self.workspace.focused_leaf = Some(leaf_id);
        if created {
            self.rebuild_root();
        }
        self.settle_leaf(leaf_id);
    }

    fn wire_editor(&self, editor: &Rc<RefCell<EditorTab>>) {
        let app = self.self_rc();
        let ed = editor.clone();
        let ed_for_debounce = editor.clone();
        let ed_for_find = editor.clone();
        let ed_for_spellcheck = editor.clone();
        editor.borrow().buffer.connect_changed(move |_| {
            // Schedule before the reentrancy guard: ghost insertion and
            // dismissal deliberately happen while the editor is borrowed.
            schedule_preview_for(&app, ed_for_debounce.clone());
            schedule_find_for(&app, ed_for_find.clone());
            schedule_spellcheck_for(&app, ed_for_spellcheck.clone());
            let Some(app) = app.upgrade() else { return };
            // Re-entrancy guard: programmatic edits (load_file, ghost
            // insert, find highlight) fire `changed` while the caller may
            // hold an App or editor borrow. Bail instead of panicking;
            // the outer operation completes the bookkeeping itself.
            let Ok(app_b) = app.try_borrow() else { return };
            let leaf_id = app_b.locate_editor(&ed).map(|(leaf_id, _)| leaf_id);
            drop(app_b);
            let Ok(mut ed) = ed.try_borrow_mut() else {
                return;
            };
            if !ed.suppressing_dirty() && !ed.dirty {
                ed.mark_dirty(true);
            }
            drop(ed);
            if let Some(lid) = leaf_id {
                if let Ok(mut a) = app.try_borrow_mut() {
                    a.refresh_leaf_by_id(lid);
                }
            }
        });
        // Clicking into a pane's editor must make that pane the
        // focused leaf, or focused-editor actions (Ctrl+Z, save, find)
        // keep targeting whichever leaf was focused last — e.g. a side
        // preview — even though the editor has keyboard focus.
        let app_focus = self.self_rc();
        let ed_focus = editor.clone();
        let focus_ctrl = gtk::EventControllerFocus::new();
        focus_ctrl.connect_enter(move |_| {
            let Some(app) = app_focus.upgrade() else {
                return;
            };
            let Ok(app_b) = app.try_borrow() else {
                return;
            };
            let leaf_id = app_b.locate_editor(&ed_focus).map(|(leaf_id, _)| leaf_id);
            drop(app_b);
            if let Some(leaf_id) = leaf_id {
                if let Ok(mut a) = app.try_borrow_mut() {
                    a.workspace.focused_leaf = Some(leaf_id);
                }
            }
        });
        editor.borrow().view.add_controller(focus_ctrl);
        let app2 = self.self_rc();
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

    /// Every attached leaf in tree order.
    pub fn all_leaves(&self) -> Vec<LeafId> {
        self.workspace.all_leaves()
    }

    /// Clone tab entries before invoking callbacks so callbacks can borrow
    /// the host and editors freely.
    fn each_tab(&self, mut f: impl FnMut(&TabEntry)) {
        let entries: Vec<TabEntry> = self
            .all_leaves()
            .into_iter()
            .flat_map(|leaf_id| {
                self.workspace
                    .leaf(leaf_id)
                    .into_iter()
                    .flat_map(|leaf| leaf.tabs.iter().copied())
                    .filter_map(|tab_id| self.tabs.get(&tab_id).cloned())
                    .collect::<Vec<_>>()
            })
            .collect();
        for tab in &entries {
            f(tab);
        }
    }

    fn each_editor(&self, mut f: impl FnMut(Rc<RefCell<EditorTab>>)) {
        self.each_tab(|tab| {
            if let Some(editor) = tab.editor() {
                f(editor);
            }
        });
    }

    /// Snapshot of every editor tab, for callers that need `&mut self`
    /// (and thus cannot mutate `self` inside an `each_editor` closure).
    fn collect_editor_tabs(&self) -> Vec<Rc<RefCell<EditorTab>>> {
        let mut out = Vec::new();
        self.each_editor(|e| out.push(e));
        out
    }

    fn find_tab_by_uid(&self, uid: TabId) -> Option<TabEntry> {
        self.workspace
            .tab_location(uid)
            .and_then(|_| self.tabs.get(&uid).cloned())
    }

    fn locate_editor(&self, editor: &Rc<RefCell<EditorTab>>) -> Option<(LeafId, TabId)> {
        self.tabs.iter().find_map(|(uid, tab)| {
            let TabKind::Editor(candidate) = &tab.kind else {
                return None;
            };
            if Rc::ptr_eq(candidate, editor) {
                self.workspace
                    .tab_location(*uid)
                    .map(|(leaf_id, _)| (leaf_id, *uid))
            } else {
                None
            }
        })
    }

    fn editor_for_path(&self, path: &Path) -> Option<Rc<RefCell<EditorTab>>> {
        self.tabs.values().find_map(|tab| {
            let TabKind::Editor(editor) = &tab.kind else {
                return None;
            };
            let matches = editor.borrow().path.as_deref() == Some(path);
            matches.then(|| editor.clone())
        })
    }

    fn refresh_leaf_by_id(&mut self, id: LeafId) {
        if self.workspace.leaf(id).is_some() {
            self.refresh_leaf(id);
        }
    }

    // ---------- files ----------

    /// Copy the focused file's path to the system clipboard. Markdown
    /// previews copy their source file; untitled buffers have no path and
    /// are intentionally left unchanged.
    fn copy_focused_path(&self, relative: bool) {
        let Some(tab) = self.focused_tab() else {
            return;
        };
        let path = match &tab.kind {
            TabKind::Editor(editor) => editor.borrow().path.clone(),
            TabKind::Preview(preview) => Some(preview.borrow().source_path.clone()),
        };
        let Some(path) = path else {
            return;
        };
        let path = if relative {
            files::relative_path(&path, self.palette.quick_open_dir())
        } else {
            files::absolute_path(&path)
        };
        if let Some(display) = gtk::gdk::Display::default() {
            display.clipboard().set_text(&path.to_string_lossy());
        }
    }

    fn wire_file_drop(&self) {
        // Capture phase keeps external files from being consumed by an
        // editor or preview text view first. Other drag payloads retain
        // their normal widget behavior.
        let drop_target = gtk::DropTarget::new(glib::Type::INVALID, gtk::gdk::DragAction::COPY);
        drop_target.set_types(&[
            gtk::gdk::FileList::static_type(),
            gtk::gio::File::static_type(),
        ]);
        drop_target.set_propagation_phase(gtk::PropagationPhase::Capture);
        let app_drop = self.self_rc();
        drop_target.connect_drop(move |_, value, _, _| {
            let Some(app) = app_drop.upgrade() else {
                return false;
            };
            let Ok(mut app) = app.try_borrow_mut() else {
                return false;
            };
            app.open_dropped_value(value)
        });
        self.window.add_controller(drop_target);
    }

    fn open_dropped_value(&mut self, value: &glib::Value) -> bool {
        if let Ok(files) = value.get::<gtk::gdk::FileList>() {
            self.open_files(&files.files())
        } else if let Ok(file) = value.get::<gtk::gio::File>() {
            self.open_files(std::slice::from_ref(&file))
        } else {
            false
        }
    }

    /// Open every local regular file, ignoring directories and non-local
    /// URIs. Returns whether at least one file was accepted.
    pub fn open_files(&mut self, files: &[gtk::gio::File]) -> bool {
        let mut opened = false;
        for file in files {
            let Some(path) = file.path() else {
                continue;
            };
            if !path.is_file() {
                continue;
            }
            self.open_path(path);
            opened = true;
        }
        opened
    }

    /// Clean Untitled tabs are placeholders: opening a real file
    /// replaces them. Dirty Untitled tabs are kept (they have work).
    /// Named so the side effect of `open_path` is discoverable rather
    /// than buried in its dedup logic.
    fn stale_untitled(&self) -> Vec<TabEntry> {
        self.tabs
            .values()
            .filter(|tab| {
                matches!(&tab.kind, TabKind::Editor(e)
                    if e.borrow().path.is_none() && !e.borrow().dirty)
            })
            .cloned()
            .collect()
    }

    /// Locate an already-open editor tab for `path`, if any. The one
    /// traversal for "editor by path"; `PreviewController::locate` is
    /// the equivalent query for preview tabs.
    fn existing_editor_location(&self, path: &Path) -> Option<(LeafId, usize)> {
        self.all_leaves().into_iter().find_map(|leaf_id| {
            let leaf = self.workspace.leaf(leaf_id)?;
            leaf.tabs.iter().enumerate().find_map(|(index, tab_id)| {
                let tab = self.tabs.get(tab_id)?;
                let TabKind::Editor(editor) = &tab.kind else {
                    return None;
                };
                (editor.borrow().path.as_deref() == Some(path)).then_some((leaf_id, index))
            })
        })
    }

    pub fn open_path(&mut self, path: PathBuf) {
        let existing = self.existing_editor_location(&path);
        if let Some((leaf_id, index)) = existing {
            self.activate_tab(leaf_id, index);
            return;
        }

        let stale_untitled = self.stale_untitled();
        // The tab appears immediately; its contents arrive via Load.
        let entry = self.new_editor_entry(Some(path.clone()));
        let (leaf_id, created) = self.root_or_focused_leaf();
        let uid = entry.uid;
        self.add_tab_to_leaf(leaf_id, entry.clone());
        for stale in stale_untitled {
            if stale.uid != entry.uid {
                self.remove_tab_entry(&stale);
            }
        }
        self.workspace.focused_leaf = Some(leaf_id);
        // A new root leaf needs a structural rebuild; attaching to an
        // existing leaf only needs the leaf settle.
        if created {
            self.rebuild_root();
        }
        self.settle_leaf(leaf_id);
        self.worker.submit(crate::worker::Job::Load { uid, path });
    }

    pub(crate) fn open_dialog(&self) {
        let app = self.self_rc();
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

    /// Save through the filesystem boundary, then update editor state only
    /// after the atomic rename succeeds.
    fn save_editor(editor: &mut EditorTab) -> std::io::Result<()> {
        let path = editor
            .path
            .clone()
            .ok_or_else(|| std::io::Error::other("no path"))?;
        files::save_atomic(&path, &editor.text())?;
        editor.last_mtime = files::modified_time(&path).ok();
        editor.mark_dirty(false);
        Ok(())
    }

    /// Takes `&mut self` because callers (`request_save`, `save_all`)
    /// hold the outer `RefCell<App>` borrow across the call: re-borrowing
    /// it here (the old config-reload path) panicked with
    /// "RefCell already borrowed".
    pub fn save_tab(&mut self, editor: &Rc<RefCell<EditorTab>>) -> bool {
        let mut ed = editor.borrow_mut();
        let Some(path) = ed.path.clone() else {
            return false;
        };
        let is_config = is_config_path(Some(&path));
        let ok = match Self::save_editor(&mut ed) {
            Ok(()) => true,
            Err(e) => {
                // A silent failed save is the worst failure mode an
                // editor can have: tell the user, keep the dirty
                // state, and let the caller skip its continuation.
                show_error(
                    &self.window,
                    "Could not save",
                    &format!("{}: {e}", path.display()),
                );
                false
            }
        };
        drop(ed);
        if ok && is_config {
            self.reload_config();
        }
        ok
    }

    pub(crate) fn save_as_dialog(&mut self, editor: Rc<RefCell<EditorTab>>, after: PendingKind) {
        self.pending_after_save_as = Some(after);
        let app = self.self_rc();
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
                        let old_path = ed.path.clone();
                        ed.path = Some(path.clone());
                        if let Err(e) = Self::save_editor(&mut ed) {
                            // Keep the old path and do not run the
                            // continuation: nothing was saved.
                            ed.path = old_path;
                            drop(ed);
                            let window = app.borrow().window.clone();
                            show_error(
                                &window,
                                "Could not save",
                                &format!("{}: {e}", path.display()),
                            );
                            return;
                        }
                        drop(ed);
                        // Save As can change the effective source language;
                        // re-evaluate spell checking without changing the
                        // tab's in-memory indentation policy.
                        app.borrow_mut().request_spellcheck(editor.clone(), true);
                        let is_config = is_config_path(editor.borrow().path.as_deref());
                        let after = app
                            .borrow_mut()
                            .pending_after_save_as
                            .take()
                            .unwrap_or(PendingKind::AfterSaveAs);
                        app.borrow_mut().refresh_all_leaves();
                        if is_config {
                            app.borrow_mut().reload_config();
                        }
                        app.borrow_mut().continue_pending(after);
                    }
                }
            },
        );
    }

    pub(crate) fn request_save(&mut self, editor: Rc<RefCell<EditorTab>>, after: PendingKind) {
        if editor.borrow().path.is_some() {
            if self.save_tab(&editor) {
                self.refresh_all_leaves();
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
            PendingKind::OpenPreview => self.open_preview(false),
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
        let app = self.self_rc();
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

    /// If `tab` is a dirty editor, prompt Save / Don't Save / Cancel
    /// and return true (the caller must stop). `on_save` runs after a
    /// successful save, `on_discard` when the user discards.
    fn prompt_if_dirty(
        &mut self,
        tab: &TabEntry,
        on_save: PendingKind,
        on_discard: PendingKind,
    ) -> bool {
        if let TabKind::Editor(e) = &tab.kind {
            if e.borrow().dirty {
                self.prompt_dirty(e.clone(), on_save, on_discard);
                return true;
            }
        }
        false
    }

    pub fn close_tab_checked(&mut self, leaf_id: LeafId, index: usize) {
        let Some(tab_id) = self
            .workspace
            .leaf(leaf_id)
            .and_then(|leaf| leaf.tabs.get(index).copied())
        else {
            return;
        };
        let Some(tab) = self.tabs.get(&tab_id).cloned() else {
            return;
        };
        if self.prompt_if_dirty(
            &tab,
            PendingKind::CloseTab(tab.clone()),
            PendingKind::CloseTab(tab.clone()),
        ) {
            return;
        }
        self.remove_tab_entry(&tab);
    }

    fn remove_tab_entry(&mut self, tab: &TabEntry) {
        self.spellcheck.forget(tab.uid);
        // Capture for pruning: a closed editor's path should stop
        // suppressing external-change prompts, and a closed
        // preview's source counter should not linger forever.
        let preview_source = match &tab.kind {
            TabKind::Preview(preview) => Some(preview.borrow().source_path.clone()),
            _ => None,
        };
        let editor_path = match &tab.kind {
            TabKind::Editor(editor) => editor.borrow().path.clone(),
            _ => None,
        };
        let Some(leaf_id) = self.workspace.remove_tab(tab.uid) else {
            self.tabs.remove(&tab.uid);
            self.prune_closed_tab(&preview_source, &editor_path);
            return;
        };
        self.pane_view.remove_tab(leaf_id, tab);
        self.tabs.remove(&tab.uid);
        self.prune_closed_tab(&preview_source, &editor_path);
        let removed_leaf = self.workspace.remove_leaf_if_empty(leaf_id);
        if removed_leaf {
            self.find.remove(&leaf_id);
            self.rebuild_root();
            if let Some(focused) = self.workspace.focused_leaf {
                self.settle_leaf(focused);
            }
        } else {
            self.settle_leaf(leaf_id);
        }
    }
    /// Drop per-source/per-path bookkeeping for a closed tab.
    fn prune_closed_tab(
        &mut self,
        preview_source: &Option<PathBuf>,
        editor_path: &Option<PathBuf>,
    ) {
        if let Some(path) = editor_path {
            self.external.forget(path);
        }
        if let Some(source) = preview_source {
            let still_previewed = self.tabs.values().any(|tab| match &tab.kind {
                TabKind::Preview(preview) => preview.borrow().source_path == *source,
                _ => false,
            });
            if !still_previewed {
                self.preview.forget_source(source);
            }
        }
    }

    fn close_all_checked(&mut self, leaf_id: LeafId) {
        let Some(leaf) = self.workspace.leaf(leaf_id) else {
            return;
        };
        self.close_all_queue = leaf
            .tabs
            .iter()
            .filter_map(|tab_id| self.tabs.get(tab_id).cloned())
            .collect();
        self.process_close_all_queue();
    }
    fn process_close_all_queue(&mut self) {
        let Some(tab) = self.close_all_queue.pop() else {
            return;
        };
        if self.prompt_if_dirty(
            &tab,
            PendingKind::CloseTabThenCloseAll(tab.clone()),
            PendingKind::CloseTabThenCloseAll(tab.clone()),
        ) {
            return;
        }
        self.remove_tab_entry(&tab);
        self.process_close_all_queue();
    }

    fn any_dirty(&self) -> bool {
        self.all_leaves().into_iter().any(|leaf_id| {
            self.workspace.leaf(leaf_id).is_some_and(|leaf| {
                leaf.tabs
                    .iter()
                    .any(|tab_id| self.tabs.get(tab_id).is_some_and(TabEntry::is_dirty))
            })
        })
    }
    pub(crate) fn begin_quit(&mut self) {
        self.quitting = true;
        let mut queue = Vec::new();
        self.each_tab(|t| {
            if t.is_dirty() {
                queue.push(t.clone());
            }
        });
        self.quit_queue = queue;
        self.process_quit_queue();
    }
    fn process_quit_queue(&mut self) {
        let Some(tab) = self.quit_queue.pop() else {
            self.window.close();
            return;
        };
        if self.prompt_if_dirty(&tab, PendingKind::QuitContinue, PendingKind::QuitContinue) {
            return;
        }
        self.process_quit_queue();
    }

    // ---------- tab moving / splits ----------

    fn neighbor_leaf(&self, from: LeafId, dir: Dir) -> Option<LeafId> {
        self.workspace.neighbor_leaf(from, dir)
    }

    pub(crate) fn focus_pane(&mut self, dir: Dir) {
        let Some(from) = self.workspace.focused_leaf else {
            return;
        };
        if let Some(id) = self.neighbor_leaf(from, dir) {
            self.workspace.focused_leaf = Some(id);
            self.settle_leaf(id);
        }
    }

    pub fn move_tab(&mut self, dir: Dir) {
        let Some(tab) = self.focused_tab() else {
            return;
        };
        let Some(source_id) = self.workspace.focused_leaf else {
            return;
        };
        let horizontal = matches!(dir, Dir::Left | Dir::Right);
        let new_first = matches!(dir, Dir::Left | Dir::Up);
        if let Some(target_id) = self.neighbor_leaf(source_id, dir) {
            let Some(actual_source) = self.workspace.remove_tab(tab.uid) else {
                return;
            };
            self.pane_view.remove_tab(actual_source, &tab);
            if self.workspace.remove_leaf_if_empty(actual_source) {
                self.rebuild_root();
            } else {
                self.refresh_leaf(actual_source);
            }
            self.add_tab_to_leaf(target_id, tab);
            self.workspace.focused_leaf = Some(target_id);
            self.settle_moved_tab(actual_source, target_id);
        } else {
            // A sole tab cannot be moved into a new split.
            if self
                .workspace
                .leaf(source_id)
                .is_none_or(|leaf| leaf.tabs.len() <= 1)
            {
                return;
            }
            self.workspace.remove_tab(tab.uid);
            self.pane_view.remove_tab(source_id, &tab);
            let new_weight = self.workspace.new_leaf_weight();
            let new_leaf = self.make_leaf();
            self.workspace.weights.insert(new_leaf, new_weight);
            self.workspace
                .split_leaf(source_id, new_leaf, horizontal, new_first);
            self.add_tab_to_leaf(new_leaf, tab);
            self.workspace.focused_leaf = Some(new_leaf);
            self.rebuild_root();
            self.settle_moved_tab(source_id, new_leaf);
        }
    }

    pub fn split_with_new_tab(&mut self, entry: TabEntry, horizontal: bool, new_first: bool) {
        let Some(source_id) = self.workspace.focused_leaf else {
            return;
        };
        // The new pane takes the mean weight (1/(n+1) of the total);
        // existing panes keep their relative proportions.
        let new_weight = self.workspace.new_leaf_weight();
        let new_leaf = self.make_leaf();
        self.workspace.weights.insert(new_leaf, new_weight);
        self.workspace
            .split_leaf(source_id, new_leaf, horizontal, new_first);
        self.add_tab_to_leaf(new_leaf, entry);
        self.workspace.focused_leaf = Some(new_leaf);
        self.rebuild_root();
        self.refresh_leaf(source_id);
        self.settle_leaf(new_leaf);
    }

    // ---------- preview ----------

    pub fn open_preview(&mut self, side: bool) {
        let Some(editor) = self.focused_editor() else {
            return;
        };
        let (path, language_override) = {
            let editor = editor.borrow();
            (editor.path.clone(), editor.language_override.clone())
        };
        let Some(path) = path else {
            let app = self.self_rc();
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
                                .save_as_dialog(ed, PendingKind::OpenPreview);
                        }
                    }
                },
            );
            return;
        };
        if !language::is_markdown_source(Some(&path), language_override.as_deref()) {
            return;
        }
        let existing = self.preview.locate(&self.tabs, &self.workspace, &path);
        if let Some((leaf_id, index)) = existing {
            self.activate_tab(leaf_id, index);
            return;
        }

        let model = self.fonts.snapshot();
        let entry = self
            .preview
            .create_tab(path.clone(), &mut self.workspace, &model);
        self.wire_preview_focus(&entry);
        self.wire_preview_link(&entry);
        self.tabs.insert(entry.uid, entry.clone());
        if side {
            self.split_with_new_tab(entry, true, false);
        } else if let Some(leaf_id) = self.workspace.focused_leaf {
            self.add_tab_to_leaf(leaf_id, entry);
            self.settle_leaf(leaf_id);
        }
        // Attach first, then submit the initial snapshot. focus/activation
        // retries will cover a loading preview if another job supersedes it.
        self.submit_preview_for(&editor);
    }

    /// Route preview link clicks: web URLs go to the default browser
    /// via the system launcher, internal file paths open as editor tabs,
    /// and same-document fragments stay within the preview's navigator.
    fn wire_preview_link(&self, entry: &TabEntry) {
        use crate::preview_view::{open_preview_link, PreviewLinkHandler, PreviewLinkTarget};
        let TabKind::Preview(preview) = &entry.kind else {
            return;
        };
        let app = self.self_rc();
        // Same-document anchors are dispatched locally by the preview;
        // the host handler only needs external and internal paths.
        let handler: PreviewLinkHandler = Rc::new(move |target| match target {
            PreviewLinkTarget::External(url) => open_preview_link(&url),
            PreviewLinkTarget::Internal(path) => {
                if let Some(app) = app.upgrade() {
                    if let Ok(mut app) = app.try_borrow_mut() {
                        app.open_path(path);
                    }
                }
            }
            PreviewLinkTarget::Anchor(_) => {}
        });
        preview.borrow().set_link_handler(handler);
    }

    /// Record the preview's leaf as focused when its view gains
    /// keyboard focus, mirroring the editor focus-in wiring.
    fn wire_preview_focus(&self, entry: &TabEntry) {
        let TabKind::Preview(preview) = &entry.kind else {
            return;
        };
        let app = self.self_rc();
        let preview = preview.clone();
        let view = preview.borrow().view.clone();
        let focus_ctrl = gtk::EventControllerFocus::new();
        focus_ctrl.connect_enter(move |_| {
            let Some(app) = app.upgrade() else {
                return;
            };
            let Ok(app_b) = app.try_borrow() else {
                return;
            };
            let leaf_id = app_b.tabs.iter().find_map(|(uid, tab)| {
                let TabKind::Preview(candidate) = &tab.kind else {
                    return None;
                };
                Rc::ptr_eq(candidate, &preview).then(|| {
                    app_b
                        .workspace
                        .tab_location(*uid)
                        .map(|(leaf_id, _)| leaf_id)
                })?
            });
            drop(app_b);
            if let Some(leaf_id) = leaf_id {
                if let Ok(mut a) = app.try_borrow_mut() {
                    a.workspace.focused_leaf = Some(leaf_id);
                }
            }
        });
        view.add_controller(focus_ctrl);
    }

    /// Submit a parse job for the editor's preview tabs (one job per
    /// source path; coalescing keeps only the latest job for that path).
    /// Results are applied in `apply_worker_result`.
    fn submit_preview_for(&self, editor: &Rc<RefCell<EditorTab>>) {
        if !self.try_submit_preview_for(editor) {
            deliver_preview_for(&self.self_rc(), editor.clone());
        }
    }

    /// Try to submit a preview snapshot. Returns `false` only when the
    /// editor is temporarily borrowed; `true` means the request was
    /// submitted or intentionally skipped because it is not previewable.
    pub fn try_submit_preview_for(&self, editor: &Rc<RefCell<EditorTab>>) -> bool {
        let Ok(editor) = editor.try_borrow() else {
            return false;
        };
        if preview_source_for_editor(self, &editor).is_some() {
            self.preview.submit(&editor, &self.worker);
        }
        true
    }

    /// A render replaces the preview buffer, so visible searches must be
    /// recomputed against the new rendered text. Only active preview tabs
    /// are refreshed; hidden tabs keep their own leaf state untouched.
    fn refresh_preview_finds(&mut self, source_path: &Path) {
        let mut leaf_ids = Vec::new();
        for (uid, tab) in &self.tabs {
            let TabKind::Preview(preview) = &tab.kind else {
                continue;
            };
            if preview.borrow().source_path.as_path() != source_path {
                continue;
            }
            if let Some((leaf_id, _)) = self.workspace.tab_location(*uid) {
                if self.workspace.active_tab(leaf_id) == Some(*uid) {
                    leaf_ids.push(leaf_id);
                }
            }
        }
        leaf_ids.sort_unstable();
        leaf_ids.dedup();
        for leaf_id in leaf_ids {
            self.request_find_refresh(leaf_id, FindRefreshReason::PreviewRendered);
        }
    }

    pub fn refresh_loading_preview(&self, leaf_id: LeafId) {
        let Some(tab_id) = self.workspace.active_tab(leaf_id) else {
            return;
        };
        let Some(tab) = self.tabs.get(&tab_id) else {
            return;
        };
        let TabKind::Preview(preview) = &tab.kind else {
            return;
        };
        let source_path = {
            let preview = preview.borrow();
            preview.loading.get().then(|| preview.source_path.clone())
        };
        let Some(source_path) = source_path else {
            return;
        };
        if let Some(editor) = self.editor_for_path(&source_path) {
            // Activation can happen while App is mutably borrowed. Use the
            // existing deferred path rather than re-borrowing App or editor.
            deliver_preview_for(&self.self_rc(), editor);
        }
    }
    // ---------- external changes ----------

    /// Snapshot `(path, last known mtime)` pairs and stat them on
    /// the worker; changed paths are prompted from the result.
    /// The main thread does no filesystem I/O here.
    fn check_external_changes(&mut self) {
        let mut entries = Vec::new();
        self.each_editor(|ed| {
            let (path, last) = {
                let b = ed.borrow();
                (b.path.clone(), b.last_mtime)
            };
            if let (Some(path), Some(last)) = (path, last) {
                if !self.external.is_prompted(&path) {
                    entries.push((path, last));
                }
            }
        });
        // Invalidate an older in-flight poll even when this snapshot has
        // no candidates; an empty poll still supersedes the previous one.
        let generation = self.external.next_generation();
        if entries.is_empty() {
            return;
        }
        self.worker.submit(crate::worker::Job::ExternalCheck {
            gen: crate::worker::Generation::new(self.external.generation_counter(), generation),
            entries,
        });
    }

    fn prompt_external_change(
        &self,
        ed: &Rc<RefCell<EditorTab>>,
        path: PathBuf,
        mtime: std::time::SystemTime,
    ) {
        let dirty = ed.borrow().dirty;
        let app = self.self_rc();
        let ed2 = ed.clone();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let msg = if dirty {
            format!("{name} changed on disk. Reloading will discard your unsaved changes.")
        } else {
            format!("{name} changed on disk.")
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
                app.borrow_mut().external.respond(&path);
                if idx == 0 {
                    // Reload off-thread; preview refresh follows
                    // from the Load result.
                    if let Ok(a) = app.try_borrow() {
                        if let Some((_, uid)) = a.locate_editor(&ed2) {
                            a.worker.submit(crate::worker::Job::Load { uid, path });
                        }
                    }
                } else if let Ok(mut ed) = ed2.try_borrow_mut() {
                    ed.last_mtime = Some(mtime);
                }
            },
        );
    }

    // ---------- find / replace ----------

    pub fn wire_ui(&mut self) {
        self.ui_wired = true;
        let leaf_ids: Vec<LeafId> = self.find.keys().copied().collect();
        for leaf_id in leaf_ids {
            self.wire_find_controller(leaf_id);
        }
        self.wire_palette();
    }

    fn wire_find_controller(&mut self, leaf_id: LeafId) {
        let refresh_app = self.self_rc();
        let refresh: Rc<dyn Fn()> = Rc::new(move || deliver_find_refresh(&refresh_app, leaf_id));
        let action_app = self.self_rc();
        let action: Rc<dyn Fn(FindAction)> = Rc::new(move |action| {
            if let Some(app) = action_app.upgrade() {
                if let Ok(mut app) = app.try_borrow_mut() {
                    app.find_action(leaf_id, action);
                }
            }
        });
        let focus_app = self.self_rc();
        let focus: Rc<dyn Fn()> = Rc::new(move || {
            if let Some(app) = focus_app.upgrade() {
                if let Ok(mut app) = app.try_borrow_mut() {
                    app.workspace.focused_leaf = Some(leaf_id);
                }
            }
        });
        if let Some(controller) = self.find.get_mut(&leaf_id) {
            controller.wire(FindCallbacks {
                refresh,
                action,
                focus,
            });
        }
    }

    fn active_tab_in_leaf(&self, leaf_id: LeafId) -> Option<TabEntry> {
        let tab_id = self.workspace.active_tab(leaf_id)?;
        self.tabs.get(&tab_id).cloned()
    }

    pub fn open_find(&mut self, replace: bool) {
        let Some(leaf_id) = self.workspace.focused_leaf else {
            return;
        };
        self.ensure_find(leaf_id);
        let can_replace = self
            .active_tab_in_leaf(leaf_id)
            .is_some_and(|tab| matches!(tab.kind, TabKind::Editor(_)));
        if let Some(controller) = self.find.get(&leaf_id) {
            controller.set_replace_visible(can_replace);
            controller.open(replace && can_replace);
        }
        self.request_find_refresh(leaf_id, FindRefreshReason::QueryChanged);
    }

    fn close_find_for_leaf(&mut self, leaf_id: LeafId) {
        let Some(tab) = self.active_tab_in_leaf(leaf_id) else {
            return;
        };
        if let Some(controller) = self.find.get_mut(&leaf_id) {
            controller.close();
        }
        if let Some(controller) = self.find.get(&leaf_id) {
            match &tab.kind {
                TabKind::Editor(editor) => controller.clear_highlights(&editor.borrow()),
                TabKind::Preview(preview) => controller.clear_highlights(&preview.borrow()),
            }
        }
        if self.workspace.focused_leaf == Some(leaf_id) {
            self.focus_active_view(leaf_id);
        }
    }

    /// The single policy gate for find re-searches. Every trigger in
    /// the app (query edits, tab/pane changes, preview renders, loads,
    /// document edits) enters through here with a reason, and only
    /// `DocumentChanged` is special: it invalidates the current matches
    /// immediately and debounces the re-search, so bursts of edits
    /// submit one worker job. All other reasons submit immediately.
    /// Callers never decide debounce or visibility policy themselves;
    /// `refresh_find_for_leaf` enforces the open-bar guard.
    fn request_find_refresh(&mut self, leaf_id: LeafId, reason: FindRefreshReason) {
        if reason != FindRefreshReason::DocumentChanged {
            self.refresh_find_for_leaf(leaf_id);
            return;
        }
        // Only an editor as the leaf's active tab can be re-searched
        // this way: when a preview is active, the editor's preview
        // re-render refreshes the search via `PreviewRendered` instead.
        let weak = self.self_rc();
        let Some(tab) = self.active_tab_in_leaf(leaf_id) else {
            return;
        };
        let TabKind::Editor(editor) = &tab.kind else {
            return;
        };
        let Some(controller) = self.find.get_mut(&leaf_id) else {
            return;
        };
        if !controller.is_open() {
            return;
        }
        // The edit that triggered this may still hold the editor
        // borrowed; `schedule_find_for` retries on the idle turn in
        // that case, and this guard keeps a direct call panic-free.
        let Ok(document) = editor.try_borrow() else {
            return;
        };
        controller.invalidate_matches(&document);
        drop(document);
        controller.schedule_refresh(move || deliver_find_refresh(&weak, leaf_id));
    }

    /// Dispatch a find scan to the worker thread over an owned snapshot.
    /// Each leaf has its own generation, so adjacent pane searches do not
    /// invalidate one another. Empty patterns clear immediately.
    fn refresh_find_for_leaf(&mut self, leaf_id: LeafId) {
        // A debounced re-search can fire after the bar was closed;
        // never resurrect highlights for a closed bar.
        if !self
            .find
            .get(&leaf_id)
            .is_some_and(|controller| controller.is_open())
        {
            return;
        }
        let Some(tab) = self.active_tab_in_leaf(leaf_id) else {
            return;
        };
        let Some(controller) = self.find.get_mut(&leaf_id) else {
            return;
        };
        match &tab.kind {
            TabKind::Editor(editor) => {
                controller.refresh(&editor.borrow(), tab.uid, &self.worker);
            }
            TabKind::Preview(preview) => {
                controller.refresh(&preview.borrow(), tab.uid, &self.worker);
            }
        }
    }

    /// Apply a worker result on the main thread. Stale generations
    /// (or a result for a tab that is no longer focused) are dropped.
    pub fn apply_worker_result(&mut self, result: crate::worker::WorkerResult) {
        let target = result.target();
        match (target, result) {
            (
                WorkerTarget::Find(leaf_id, tab_id),
                result @ crate::worker::WorkerResult::Find { .. },
            ) => {
                let Some(tab) = self.active_tab_in_leaf(leaf_id) else {
                    return;
                };
                if tab.uid != tab_id {
                    return;
                }
                match &tab.kind {
                    TabKind::Editor(editor) => {
                        if let Some(controller) = self.find.get_mut(&leaf_id) {
                            controller.apply_result(result, &editor.borrow(), tab_id);
                        }
                    }
                    TabKind::Preview(preview) => {
                        if let Some(controller) = self.find.get_mut(&leaf_id) {
                            controller.apply_result(result, &preview.borrow(), tab_id);
                        }
                    }
                }
            }
            (
                WorkerTarget::ReplaceAll(leaf_id, tab_id),
                result @ crate::worker::WorkerResult::ReplaceAll { .. },
            ) => {
                let Some(tab) = self.active_tab_in_leaf(leaf_id) else {
                    return;
                };
                if tab.uid != tab_id {
                    return;
                }
                let TabKind::Editor(editor) = &tab.kind else {
                    return;
                };
                let mut editor = editor.borrow_mut();
                if let Some(controller) = self.find.get_mut(&leaf_id) {
                    controller.apply_replace_all(result, &mut editor, tab_id, tab_id, &self.worker);
                }
            }
            (
                WorkerTarget::Autofill(tab_id),
                result @ crate::worker::WorkerResult::Autofill { .. },
            ) => {
                if self.focused_tab().map(|tab| tab.uid) != Some(tab_id) {
                    return;
                }
                let Some(ed) = self.focused_editor() else {
                    return;
                };
                let mut ed = ed.borrow_mut();
                self.autofill.apply(result, &mut ed, tab_id);
            }
            (
                WorkerTarget::Spellcheck(tab_id),
                result @ crate::worker::WorkerResult::Spellcheck { .. },
            ) => {
                let Some(entry) = self.find_tab_by_uid(tab_id) else {
                    return;
                };
                let TabKind::Editor(editor) = &entry.kind else {
                    return;
                };
                let mut ed = editor.borrow_mut();
                self.spellcheck.apply(result, &mut ed, tab_id);
            }
            (
                WorkerTarget::Preview(source_path),
                result @ crate::worker::WorkerResult::Preview { .. },
            ) => {
                if self.preview.apply(result, &self.tabs, &source_path) {
                    self.refresh_preview_finds(&source_path);
                }
            }
            (
                WorkerTarget::ExternalCheck,
                crate::worker::WorkerResult::ExternalCheck {
                    generation,
                    entries,
                },
            ) => {
                if !self.external.is_current(generation) {
                    return;
                }
                for (path, mtime) in entries {
                    if self.external.is_prompted(&path) {
                        continue;
                    }
                    let Some(ed) = self.editor_for_path(&path) else {
                        continue;
                    };
                    self.external.mark_prompted(&path);
                    self.prompt_external_change(&ed, path, mtime);
                }
            }
            (WorkerTarget::Load(uid), crate::worker::WorkerResult::Load { outcome, .. }) => {
                let Some(entry) = self.find_tab_by_uid(uid) else {
                    return;
                };
                match outcome {
                    Ok(outcome) => {
                        if let TabKind::Editor(editor_rc) = &entry.kind {
                            let mut ed = editor_rc.borrow_mut();
                            let path = ed.path.clone();
                            ed.set_text(&outcome.text);
                            ed.last_mtime =
                                path.as_deref().and_then(|p| files::modified_time(p).ok());
                            if outcome.lossy {
                                // The bytes on disk are not what is
                                // shown; stay dirty so a save cannot
                                // silently destroy the original file.
                                ed.mark_dirty(true);
                            }
                            drop(ed);
                            if outcome.lossy {
                                show_error(
                                    &self.window,
                                    "Opened with replacement characters",
                                    "The file is not valid UTF-8; invalid bytes were replaced with U+FFFD. The tab is marked modified.",
                                );
                            }
                            // A load is a new document snapshot, so check it
                            // immediately rather than waiting for a keystroke.
                            self.request_spellcheck(editor_rc.clone(), true);
                            // External-change reloads land here too:
                            // refresh any preview of this source and the
                            // visible search in this leaf.
                            self.submit_preview_for(editor_rc);
                            if let Some((leaf_id, _)) = self.workspace.tab_location(uid) {
                                self.request_find_refresh(leaf_id, FindRefreshReason::Loaded);
                            }
                        }
                    }
                    Err(e) => {
                        let path = match &entry.kind {
                            TabKind::Editor(editor) => editor.borrow().path.clone(),
                            _ => None,
                        };
                        show_error(
                            &self.window,
                            "Could not open file",
                            &format!(
                                "{}: {e}",
                                path.map(|p| p.display().to_string())
                                    .unwrap_or_else(|| "<unknown>".into())
                            ),
                        );
                        self.remove_tab_entry(&entry);
                    }
                }
            }
            // A target/result mismatch is a programming error; discard it
            // rather than allowing a feature to claim the wrong result.
            _ => {}
        }
    }

    fn find_action(&mut self, leaf_id: LeafId, action: FindAction) {
        match action {
            FindAction::Prev => self.find_prev_for_leaf(leaf_id),
            FindAction::Next => self.find_next_for_leaf(leaf_id),
            FindAction::ReplaceOne => self.replace_one_for_leaf(leaf_id),
            FindAction::ReplaceAll => self.replace_all_for_leaf(leaf_id),
            FindAction::Close => self.close_find_for_leaf(leaf_id),
        }
    }

    pub fn apply_find_highlights(&self, ed: &Rc<RefCell<EditorTab>>) {
        // Resolve via the editor's actual leaf, not the focused leaf:
        // the signature takes an editor, so its leaf owns the matches.
        let Some((leaf_id, _)) = self.locate_editor(ed) else {
            return;
        };
        if let Some(controller) = self.find.get(&leaf_id) {
            controller.apply_find_highlights(&ed.borrow());
        }
    }

    pub fn find_next(&mut self) {
        if let Some(leaf_id) = self.workspace.focused_leaf {
            self.find_next_for_leaf(leaf_id);
        }
    }

    pub fn find_next_for_leaf(&mut self, leaf_id: LeafId) {
        let Some(tab) = self.active_tab_in_leaf(leaf_id) else {
            return;
        };
        let Some(controller) = self.find.get_mut(&leaf_id) else {
            return;
        };
        match &tab.kind {
            TabKind::Editor(editor) => controller.next(&editor.borrow()),
            TabKind::Preview(preview) => controller.next(&preview.borrow()),
        }
    }

    fn find_prev_for_leaf(&mut self, leaf_id: LeafId) {
        let Some(tab) = self.active_tab_in_leaf(leaf_id) else {
            return;
        };
        let Some(controller) = self.find.get_mut(&leaf_id) else {
            return;
        };
        match &tab.kind {
            TabKind::Editor(editor) => controller.prev(&editor.borrow()),
            TabKind::Preview(preview) => controller.prev(&preview.borrow()),
        }
    }

    pub fn replace_one_for_leaf(&mut self, leaf_id: LeafId) {
        let Some(tab) = self.active_tab_in_leaf(leaf_id) else {
            return;
        };
        let TabKind::Editor(editor) = &tab.kind else {
            return;
        };
        let mut editor = editor.borrow_mut();
        if let Some(controller) = self.find.get_mut(&leaf_id) {
            controller.replace_one(&mut editor, tab.uid, &self.worker);
        }
    }

    /// Compute the replacement off-thread; the controller applies the
    /// result as a single undo action in the originating leaf.
    pub fn replace_all(&mut self) {
        if let Some(leaf_id) = self.workspace.focused_leaf {
            self.replace_all_for_leaf(leaf_id);
        }
    }

    fn replace_all_for_leaf(&mut self, leaf_id: LeafId) {
        let Some(tab) = self.active_tab_in_leaf(leaf_id) else {
            return;
        };
        let TabKind::Editor(editor) = &tab.kind else {
            return;
        };
        if let Some(controller) = self.find.get_mut(&leaf_id) {
            controller.replace_all(&mut editor.borrow_mut(), tab.uid, &self.worker);
        }
    }

    // ---------- palette ----------

    fn wire_palette(&mut self) {
        let app = self.self_rc();
        let callback: crate::palette::ActivationCallback = Rc::new(move |target| {
            if let Some(app) = app.upgrade() {
                if let Ok(mut app) = app.try_borrow_mut() {
                    app.activate_palette_target(target);
                }
            }
        });
        self.palette.set_activation_callback(callback);

        let app = self.self_rc();
        self.palette.entry.connect_changed(move |_| {
            // Opening the palette clears the entry while the host may already
            // be borrowed; open_palette refreshes explicitly afterwards.
            if let Some(app) = app.upgrade() {
                if let Ok(mut app) = app.try_borrow_mut() {
                    app.refresh_palette();
                }
            }
        });
        let app = self.self_rc();
        let ctrl = gtk::EventControllerKey::new();
        ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
        ctrl.connect_key_pressed(move |_, keyval, _c, state| {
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
                gtk::gdk::Key::Tab => {
                    if app.palette.is_quick_open() {
                        app.palette.complete_tab();
                        glib::Propagation::Stop
                    } else {
                        glib::Propagation::Proceed
                    }
                }
                gtk::gdk::Key::BackSpace => {
                    // Bash-style word rubout, Quick Open only; other
                    // modes keep the entry's single-character delete.
                    let alt = state.contains(gtk::gdk::ModifierType::ALT_MASK);
                    let ctrl = state.contains(gtk::gdk::ModifierType::CONTROL_MASK);
                    if alt && !ctrl && app.palette.delete_word_backward() {
                        glib::Propagation::Stop
                    } else {
                        glib::Propagation::Proceed
                    }
                }
                gtk::gdk::Key::Escape => {
                    app.close_palette();
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        self.palette.entry.add_controller(ctrl);
    }

    pub(crate) fn palette_move(&mut self, delta: isize) {
        self.palette.move_selection(delta);
    }

    pub fn open_palette(&mut self, mode: PaletteMode) {
        // Quick Open deliberately keeps its last `cd` directory
        // across openings; only the query is cleared.
        self.palette.open(mode);
        self.refresh_palette();
        self.palette.entry.grab_focus();
    }
    pub(crate) fn close_palette(&mut self) {
        self.palette.close();
    }

    pub fn refresh_palette(&mut self) {
        self.palette.refresh();
    }

    pub(crate) fn activate_palette_item(&mut self) {
        if self.palette.is_quick_open() {
            if let Some(target) = self.palette.enter_quick_open() {
                self.activate_palette_target(target);
            }
            return;
        }
        let Some(item) = self.palette.selected_item() else {
            return;
        };
        if item.target == PaletteTarget::GoToLine {
            let query = self.palette.query();
            self.close_palette();
            if let Ok(n) = query.trim().parse::<i32>() {
                self.goto_line(n);
            }
            return;
        }
        self.activate_palette_target(item.target);
    }

    fn activate_palette_target(&mut self, target: PaletteTarget) {
        if let Some(target) = self.palette.activate_target(target) {
            self.run_palette_target(target);
        }
    }

    fn run_palette_target(&mut self, target: PaletteTarget) {
        match target {
            PaletteTarget::Action(action) => self.run_action(action),
            PaletteTarget::OpenPath(path) => self.open_path(path),
            PaletteTarget::SetLanguage(id) => {
                if let Some(editor) = self.focused_editor() {
                    editor.borrow_mut().set_language(id.as_deref());
                    self.request_spellcheck(editor, true);
                }
            }
            PaletteTarget::ParentDir | PaletteTarget::NavigateDir(_) | PaletteTarget::GoToLine => {}
        }
    }

    pub(crate) fn run_action(&mut self, action: Action) {
        match action {
            Action::NewTab => self.new_tab(),
            Action::OpenFile => self.open_dialog(),
            Action::CopyPath => self.copy_focused_path(false),
            Action::CopyRelativePath => self.copy_focused_path(true),
            Action::Save => {
                if let Some(editor) = self.focused_editor() {
                    self.request_save(editor, PendingKind::AfterSaveAs);
                }
            }
            Action::SaveAs => {
                if let Some(editor) = self.focused_editor() {
                    self.save_as_dialog(editor, PendingKind::AfterSaveAs);
                }
            }
            Action::SaveAll => self.save_all(),
            Action::CloseTab => {
                if let Some(leaf_id) = self.workspace.focused_leaf {
                    let index = self
                        .workspace
                        .leaf(leaf_id)
                        .map(|leaf| leaf.active)
                        .unwrap_or(0);
                    self.close_tab_checked(leaf_id, index);
                }
            }
            Action::CloseAllPane => {
                if let Some(leaf_id) = self.workspace.focused_leaf {
                    self.close_all_checked(leaf_id);
                }
            }
            Action::Quit => self.begin_quit(),
            Action::NextTab => self.next_tab(1),
            Action::PreviousTab => self.next_tab(-1),
            Action::FocusLeft => self.focus_pane(Dir::Left),
            Action::FocusRight => self.focus_pane(Dir::Right),
            Action::FocusUp => self.focus_pane(Dir::Up),
            Action::FocusDown => self.focus_pane(Dir::Down),
            Action::MoveLeft => self.move_tab(Dir::Left),
            Action::MoveRight => self.move_tab(Dir::Right),
            Action::MoveUp => self.move_tab(Dir::Up),
            Action::MoveDown => self.move_tab(Dir::Down),
            Action::Find => self.open_find(false),
            Action::Replace => self.open_find(true),
            Action::GoToLine => self.open_palette(PaletteMode::GoToLine),
            Action::DeleteLine => self.delete_line(),
            Action::FormatJson => self.format_json(),
            Action::JoinLines => self.join_lines(),
            Action::SortLinesAsc => self.sort_lines(true),
            Action::SortLinesDesc => self.sort_lines(false),
            Action::MoveLineUp => self.move_line(-1),
            Action::MoveLineDown => self.move_line(1),
            Action::ToggleComment => self.toggle_comment(),
            Action::IndentWithTabs => {
                if let Some(editor) = self.focused_editor() {
                    editor
                        .borrow_mut()
                        .set_indent_unit(crate::indent::IndentUnit::Tabs);
                }
            }
            Action::IndentWithSpaces => {
                if let Some(editor) = self.focused_editor() {
                    editor
                        .borrow_mut()
                        .set_indent_unit(crate::indent::IndentUnit::Spaces);
                }
            }
            Action::SetTabSize2 => {
                if let Some(editor) = self.focused_editor() {
                    editor.borrow_mut().set_tab_size(2);
                }
            }
            Action::SetTabSize4 => {
                if let Some(editor) = self.focused_editor() {
                    editor.borrow_mut().set_tab_size(4);
                }
            }
            Action::SelectNext => self.select_next_occurrence(),
            Action::Preview => self.open_preview(false),
            Action::PreviewSide => self.open_preview(true),
            Action::ToggleWrap => self.toggle_wrap(),
            Action::OpenConfig => self.open_config(),
            Action::CommandPalette => self.open_palette(PaletteMode::Commands),
            Action::QuickOpen => self.open_palette(PaletteMode::QuickOpen),
            Action::SetLanguage => self.open_palette(PaletteMode::SetLanguage),
            Action::ZoomIn => self.zoom_in(),
            Action::ZoomOut => self.zoom_out(),
            Action::ZoomReset => self.reset_zoom(),
            Action::Fullscreen => self.toggle_fullscreen(),
            Action::Undo => {
                if let Some(editor) = self.focused_editor() {
                    editor.borrow().buffer.undo();
                }
            }
            Action::Redo => {
                if let Some(editor) = self.focused_editor() {
                    editor.borrow().buffer.redo();
                }
            }
        }
    }

    pub(crate) fn save_all(&mut self) {
        // Collect first: `save_tab` needs `&mut self`, which cannot be
        // captured by the `each_editor` closure while it borrows `self`.
        let dirty: Vec<Rc<RefCell<EditorTab>>> = self
            .collect_editor_tabs()
            .into_iter()
            .filter(|e| e.borrow().dirty && e.borrow().path.is_some())
            .collect();
        for e in &dirty {
            self.save_tab(e);
        }
        self.refresh_all_leaves();
    }

    fn open_config(&mut self) {
        let path = config::config_path();
        if !path.exists() {
            let _ = std::fs::create_dir_all(path.parent().unwrap());
            let _ = std::fs::write(&path, config::default_config_text());
        }
        self.open_path(path);
    }

    pub fn next_tab(&mut self, delta: isize) {
        let Some(leaf_id) = self.workspace.focused_leaf else {
            return;
        };
        let Some(leaf) = self.workspace.leaf(leaf_id) else {
            return;
        };
        if leaf.tabs.is_empty() {
            return;
        }
        let next = ((leaf.active as isize + delta).rem_euclid(leaf.tabs.len() as isize)) as usize;
        self.activate_tab(leaf_id, next);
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

    pub fn set_zoom(&mut self, size: f64) {
        self.fonts.set_zoom(size);
        self.apply_zoom_update();
    }
    pub(crate) fn toggle_fullscreen(&self) {
        if self.window.is_fullscreen() {
            self.window.unfullscreen();
        } else {
            self.window.fullscreen();
        }
    }

    // ---------- line editing ----------

    pub(crate) fn format_json(&self) {
        if let Some(ed) = self.focused_editor() {
            ed.borrow_mut().format_json();
        }
    }
    pub(crate) fn join_lines(&self) {
        if let Some(ed) = self.focused_editor() {
            ed.borrow_mut().join_lines();
        }
    }
    fn sort_lines(&self, ascending: bool) {
        if let Some(ed) = self.focused_editor() {
            ed.borrow_mut().sort_lines(ascending);
        }
    }
    pub(crate) fn delete_line(&self) {
        if let Some(ed) = self.focused_editor() {
            ed.borrow_mut().delete_line();
        }
    }
    pub(crate) fn move_line(&self, delta: i32) {
        if let Some(ed) = self.focused_editor() {
            ed.borrow_mut().move_line(delta);
        }
    }
    pub(crate) fn toggle_comment(&self) {
        if let Some(ed) = self.focused_editor() {
            ed.borrow_mut().toggle_comment();
        }
    }
    pub(crate) fn select_next_occurrence(&self) {
        if let Some(ed) = self.focused_editor() {
            ed.borrow_mut().select_next_occurrence();
        }
    }

    // ---------- key handling ----------

    pub(crate) fn schedule_autofill(&mut self) {
        // Bump the generation so any earlier pending suggestion is stale;
        // the debounce timer only dispatches if still current.
        let app = self.self_rc();
        self.autofill.schedule(move || {
            let Some(app) = app.upgrade() else { return };
            // Only suggest while the editor view itself has focus —
            // otherwise a ghost inserted behind the find bar/palette
            // would swallow Esc.
            // try_borrow throughout: if a signal handler holds the
            // borrow, drop this debounce tick; the next keystroke
            // schedules a fresh one. Never panic from a timer.
            let Ok(a) = app.try_borrow() else { return };
            let editor_has_focus = <gtk::Window as gtk::prelude::RootExt>::focus(&a.window)
                .is_some_and(|w| w.is::<sourceview5::View>());
            if !editor_has_focus {
                return;
            }
            let (ed, min_len, tab_uid) = (
                a.focused_editor(),
                a.config.editor.completion_min_length,
                a.focused_tab().map(|t| t.uid).unwrap_or(TabId(0)),
            );
            drop(a);
            let Some(ed) = ed else { return };
            if let Ok(a) = app.try_borrow() {
                a.autofill.submit(&ed.borrow(), tab_uid, min_len, &a.worker);
            };
        });
    }

    pub fn handle_key(&mut self, keyval: gtk::gdk::Key, state: gtk::gdk::ModifierType) -> bool {
        crate::keys::handle_key(self, keyval, state)
    }
}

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

/// Single-button error/info dialog (native `gtk::AlertDialog`).
/// Used for save/load failures the user must not miss; the tab or
/// dirty state is left untouched so work is not lost.
fn show_error(window: &gtk::Window, title: &str, detail: &str) {
    let dialog = gtk::AlertDialog::builder()
        .message(title)
        .detail(detail)
        .buttons(vec!["_OK"])
        .default_button(0)
        .cancel_button(0)
        .modal(true)
        .build();
    dialog.choose(Some(window), None::<&gtk::gio::Cancellable>, |_| {});
}

fn is_config_path(path: Option<&std::path::Path>) -> bool {
    path == Some(config::config_path().as_path())
}

/// Schedule a debounced spellcheck for an editor snapshot. Loads use
/// `submit_spellcheck_for` for an immediate request instead.
pub fn schedule_spellcheck_for(app: &Weak<RefCell<App>>, editor: Rc<RefCell<EditorTab>>) {
    defer_if_borrowed(app, move |app| app.request_spellcheck(editor, false));
}

pub fn submit_spellcheck_for(app: &Weak<RefCell<App>>, editor: Rc<RefCell<EditorTab>>) {
    defer_if_borrowed(app, move |app| app.request_spellcheck(editor, true));
}

fn retry_spellcheck(app: &Weak<RefCell<App>>, editor: Rc<RefCell<EditorTab>>, immediate: bool) {
    let app = app.clone();
    glib::idle_add_local_once(move || {
        if immediate {
            submit_spellcheck_for(&app, editor);
        } else {
            schedule_spellcheck_for(&app, editor);
        }
    });
}

/// Schedule a debounced preview refresh, retrying if the App is still
/// borrowed by a signal handler.
pub fn schedule_preview_for(app: &Weak<RefCell<App>>, editor: Rc<RefCell<EditorTab>>) {
    let Some(rc) = app.upgrade() else {
        return;
    };
    if let Ok(app_b) = rc.try_borrow() {
        let source_path = {
            let Ok(ed) = editor.try_borrow() else {
                drop(app_b);
                let app = app.clone();
                glib::idle_add_local_once(move || schedule_preview_for(&app, editor.clone()));
                return;
            };
            preview_source_for_editor(&app_b, &ed)
        };
        if let Some(source_path) = source_path {
            let callback_app = app.clone();
            app_b.preview.schedule(source_path, move || {
                deliver_preview_for(&callback_app, editor);
            });
        }
        return;
    }
    let app = app.clone();
    glib::idle_add_local_once(move || schedule_preview_for(&app, editor));
}

/// Route a document edit into the find refresh policy: only when this
/// editor is its leaf's active tab, request a `DocumentChanged`
/// re-search (invalidate now, debounce the worker job). Retries on the
/// idle turn if a signal handler still holds the App borrow, mirroring
/// `schedule_preview_for`.
pub fn schedule_find_for(app: &Weak<RefCell<App>>, editor: Rc<RefCell<EditorTab>>) {
    let Some(rc) = app.upgrade() else {
        return;
    };
    if let Ok(mut app_b) = rc.try_borrow_mut() {
        // The editing code may still hold the editor borrowed (its
        // `changed` signal fires mid-edit); retry on the idle turn
        // rather than dropping the invalidation.
        if editor.try_borrow().is_err() {
            drop(app_b);
            let app = app.clone();
            glib::idle_add_local_once(move || schedule_find_for(&app, editor.clone()));
            return;
        }
        if let Some((leaf_id, tab_uid)) = app_b.locate_editor(&editor) {
            if app_b.workspace.active_tab(leaf_id) == Some(tab_uid) {
                app_b.request_find_refresh(leaf_id, FindRefreshReason::DocumentChanged);
            }
        }
        return;
    }
    let app = app.clone();
    glib::idle_add_local_once(move || schedule_find_for(&app, editor));
}

fn preview_source_for_editor(app: &App, editor: &EditorTab) -> Option<PathBuf> {
    let path = editor.path.clone()?;
    if !language::is_markdown_source(Some(&path), editor.language_override.as_deref()) {
        return None;
    }
    app.preview
        .locate(&app.tabs, &app.workspace, &path)
        .map(|_| path)
}

fn deliver_preview_for(app: &Weak<RefCell<App>>, editor: Rc<RefCell<EditorTab>>) {
    let Some(rc) = app.upgrade() else {
        return;
    };
    if let Ok(app_b) = rc.try_borrow() {
        if app_b.try_submit_preview_for(&editor) {
            return;
        }
    }
    // A ghost edit or another programmatic change may still hold a
    // borrow. Retry on the main context instead of dropping the refresh.
    let app = app.clone();
    glib::idle_add_local_once(move || deliver_preview_for(&app, editor));
}

/// Run `f` with a mutable App borrow, deferring via the idle
/// source when a signal handler currently holds the borrow.
/// Dropping the work instead would lose requests (find refreshes,
/// worker results) that must not be lost.
fn defer_if_borrowed(weak: &Weak<RefCell<App>>, f: impl FnOnce(&mut App) + 'static) {
    let Some(rc) = weak.upgrade() else {
        return;
    };
    if let Ok(mut borrowed) = rc.try_borrow_mut() {
        f(&mut borrowed);
        return;
    }
    let weak = weak.clone();
    glib::idle_add_local_once(move || defer_if_borrowed(&weak, f));
}

/// Refresh find from a signal without dropping the request when the signal
/// is emitted while the App key handler still holds its mutable borrow.
fn deliver_find_refresh(app: &Weak<RefCell<App>>, leaf_id: LeafId) {
    defer_if_borrowed(app, move |app| app.refresh_find_for_leaf(leaf_id));
}

/// Deliver on the main context, deferring if a signal handler still holds
/// the App borrow. Dropping a result here would leave stale find/highlight
/// state after an otherwise successful replacement.
fn deliver_worker_result(app: &Weak<RefCell<App>>, result: crate::worker::WorkerResult) {
    defer_if_borrowed(app, move |app| app.apply_worker_result(result));
}

impl App {
    /// Install the application-scoped weak self-reference during composition.
    fn set_self(&mut self, app: &Rc<RefCell<App>>) {
        self.self_weak = Rc::downgrade(app);
    }

    pub fn self_rc(&self) -> Weak<RefCell<App>> {
        self.self_weak.clone()
    }
}

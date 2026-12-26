use crate::commands::{Action, PaletteTarget};
use crate::config::{self, Config};
use crate::editor::EditorTab;
use crate::features::autofill::{AutofillController, GhostKey};
use crate::features::find::{FindAction, FindCallbacks, FindController};
use crate::features::preview::PreviewController;
use crate::files;
use crate::language;
use crate::palette::{Palette, PaletteMode};
use crate::pane_view::{PaneView, TabCallback};
use crate::tab::{TabEntry, TabId, TabKind};
use crate::worker::WorkerTarget;
use crate::workspace::{Dir, LeafId, Workspace};
#[cfg(test)]
use crate::workspace::{LeafState, Tree};
use futures_util::StreamExt;
use glib::prelude::*;
use gtk4 as gtk;
use sourceview5::prelude::*;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

// ---------- Tabs & panes ----------

// ---------- Pending actions (dirty prompts, quit, close-all) ----------

#[derive(Clone)]
pub(crate) enum PendingKind {
    CloseTab(TabEntry),
    AfterSaveAs, // plain Ctrl+S on untitled: nothing further
    OpenPreview, // untitled preview: open the preview after Save As
    QuitContinue,
    CloseTabThenCloseAll(TabEntry),
}

// ---------- App ----------

/// Read the base size from GTK's font name (for example, `Cantarell 11`).
/// Pango font names use points; application CSS and zoom use pixels.
fn system_font_size_px() -> f64 {
    const FALLBACK: f64 = 13.0;
    let Some(settings) = gtk::Settings::default() else {
        return FALLBACK;
    };
    let Some(font_name) = settings.gtk_font_name() else {
        return FALLBACK;
    };
    let description = pango::FontDescription::from_string(&font_name);
    let size = description.size();
    if size <= 0 {
        return FALLBACK;
    }
    let size = size as f64 / pango::SCALE as f64;
    let pixels = if description.is_size_absolute() {
        size
    } else {
        size * 96.0 / 72.0
    };
    if pixels.is_finite() && pixels > 0.0 {
        pixels
    } else {
        FALLBACK
    }
}

fn effective_font_size(config: &Config) -> f64 {
    config
        .editor
        .font_size
        .unwrap_or_else(system_font_size_px)
        .clamp(8.0, 32.0)
}

pub struct App {
    self_weak: Weak<RefCell<App>>,
    pub window: gtk::Window,
    pub workspace: Workspace,
    pub tabs: BTreeMap<TabId, TabEntry>,
    pub pane_view: PaneView,
    pub config: Config,
    pub zoom: f64,
    pub css_provider: gtk::CssProvider,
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
    pub preview: PreviewController,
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
        // Before any language lookup (once-only; ensure_window already
        // called it in production, tests go straight to App::new).
        crate::install_language_specs();
        let config = config::load();
        let zoom = effective_font_size(&config);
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
            zoom,
            css_provider,
            find: BTreeMap::new(),
            ui_wired: false,
            worker: crate::worker::Worker::spawn(worker_sender),
            palette,
            pending_k: false,
            pending_k_gen: 0,
            autofill: AutofillController::new(),
            preview: PreviewController::new(),
            pending_after_save_as: None,
            quit_queue: Vec::new(),
            close_all_queue: Vec::new(),
            quitting: false,
            external_prompted: HashSet::new(),
        }));
        app.borrow_mut().set_self(&app);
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
        // App::new installed the weak self before this point; wire_ui is
        // called by Composition after construction.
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
        // (docs/REQUIREMENTS.md §3). The shared editor/preview base size is
        // interpolated (zoom); every color below is a GTK theme variable.
        let css = format!(
            r#"
.tabbar {{ border-bottom: 1px solid @borders; min-height: 36px; background: @window_bg_color; }}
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
        let old_font_size = self.config.editor.font_size;
        self.config = config::load();
        // A changed default establishes a new zoom baseline. Other config
        // edits preserve a user's current zoom level.
        if old_font_size != self.config.editor.font_size {
            self.zoom = self.default_font_size();
        }
        self.apply_css();
        self.apply_editor_settings();
    }

    fn default_font_size(&self) -> f64 {
        effective_font_size(&self.config)
    }

    fn reset_zoom(&mut self) {
        let size = self.default_font_size();
        self.set_zoom(size);
    }

    /// Re-apply editor settings (ruler, wrap) and the shared base font size
    /// after a config reload or zoom change. Colors are the system theme's.
    pub fn apply_editor_settings(&self) {
        let cfg = self.config.clone();
        let zoom = self.zoom;
        self.each_editor(|e| {
            let mut e = e.borrow_mut();
            if let Some(s) = Self::system_scheme() {
                e.buffer.set_style_scheme(Some(&s));
            }
            e.apply_settings(&cfg);
            e.apply_font(zoom);
        });
        self.each_tab(|tab| {
            if let TabKind::Preview(preview) = &tab.kind {
                preview.borrow().set_body_size(zoom);
            }
        });
    }

    fn toggle_wrap(&mut self) {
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

    fn add_tab_to_leaf(&mut self, leaf_id: LeafId, entry: TabEntry) {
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
        let multi_tab = self
            .workspace
            .leaf(leaf_id)
            .is_some_and(|leaf| leaf.tabs.len() > 1);
        if let Some(controller) = self.find.get(&leaf_id) {
            controller
                .container()
                .set_margin_top(if multi_tab { 48 } else { 12 });
        }
    }

    fn refresh_all_leaves(&mut self) {
        let ids: Vec<LeafId> = self.workspace.leaves.keys().copied().collect();
        for id in ids {
            self.refresh_leaf(id);
        }
    }

    fn activate_tab(&mut self, leaf_id: LeafId, index: usize) {
        if self.workspace.leaf(leaf_id).is_some() {
            self.workspace.set_active(leaf_id, index);
            self.workspace.focused_leaf = Some(leaf_id);
            self.refresh_leaf(leaf_id);
            self.focus_active_view(leaf_id);
            self.refresh_loading_preview(leaf_id);
            // This leaf keeps its own query; switching its active tab
            // re-runs that query against the new document.
            self.refresh_find_if_visible(leaf_id);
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

    fn focused_editor(&self) -> Option<Rc<RefCell<EditorTab>>> {
        let leaf = self.workspace.focused_leaf_state()?;
        let tab = self.tabs.get(&leaf.active_tab()?)?;
        tab.editor()
    }

    fn focused_tab(&self) -> Option<TabEntry> {
        let leaf = self.workspace.focused_leaf_state()?;
        self.tabs.get(&leaf.active_tab()?).cloned()
    }

    /// Build a fresh editor tab entry (wired, font applied) for `path`.
    fn new_editor_entry(&mut self, path: Option<PathBuf>) -> TabEntry {
        let cfg = self.config.clone();
        let zoom = self.zoom;
        let scheme = Self::system_scheme();
        let mut editor = EditorTab::new(&cfg, scheme.as_ref());
        editor.apply_font(zoom);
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
        self.refresh_leaf(leaf_id);
        self.focus_active_view(leaf_id);
        self.refresh_find_if_visible(leaf_id);
    }

    fn wire_editor(&self, editor: &Rc<RefCell<EditorTab>>) {
        let app = self.self_rc();
        let ed = editor.clone();
        let ed_for_debounce = editor.clone();
        editor.borrow().buffer.connect_changed(move |_| {
            // Schedule before the reentrancy guard: ghost insertion and
            // dismissal deliberately happen while the editor is borrowed.
            schedule_preview_for(&app, ed_for_debounce.clone());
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
            if !ed.suppress_dirty && !ed.dirty {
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
    fn all_leaves(&self) -> Vec<LeafId> {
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

    pub fn open_path(&mut self, path: PathBuf) {
        let existing = self.all_leaves().into_iter().find_map(|leaf_id| {
            let leaf = self.workspace.leaf(leaf_id)?;
            leaf.tabs.iter().enumerate().find_map(|(index, tab_id)| {
                let tab = self.tabs.get(tab_id)?;
                let TabKind::Editor(editor) = &tab.kind else {
                    return None;
                };
                (editor.borrow().path.as_deref() == Some(path.as_path()))
                    .then_some((leaf_id, index))
            })
        });
        if let Some((leaf_id, index)) = existing {
            self.activate_tab(leaf_id, index);
            return;
        }

        // A clean Untitled is just a placeholder: opening a real file
        // replaces it. Dirty Untitled tabs are kept (they have work).
        let stale_untitled: Vec<TabEntry> = self
            .tabs
            .values()
            .filter(|tab| {
                matches!(&tab.kind, TabKind::Editor(e)
                    if e.borrow().path.is_none() && !e.borrow().dirty)
            })
            .cloned()
            .collect();
        // The tab appears immediately; its contents arrive via Load.
        let entry = self.new_editor_entry(Some(path.clone()));
        let (leaf_id, _created) = self.root_or_focused_leaf();
        let uid = entry.uid;
        self.add_tab_to_leaf(leaf_id, entry.clone());
        for stale in stale_untitled {
            if stale.uid != entry.uid {
                self.remove_tab_entry(&stale);
            }
        }
        self.workspace.focused_leaf = Some(leaf_id);
        // Keep the original open path's structural refresh: it re-establishes
        // stack ownership and focus after a file tab is added.
        self.rebuild_root();
        self.refresh_leaf(leaf_id);
        self.focus_active_view(leaf_id);
        self.refresh_find_if_visible(leaf_id);
        self.worker.submit(crate::worker::Job::Load { uid, path });
    }

    fn open_dialog(&self) {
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

    fn save_tab(&self, editor: &Rc<RefCell<EditorTab>>) -> bool {
        let mut ed = editor.borrow_mut();
        if ed.path.is_none() {
            return false;
        }
        let is_config = is_config_path(ed.path.as_deref());
        let ok = Self::save_editor(&mut ed).is_ok();
        drop(ed);
        if ok && is_config {
            let app = self.self_rc();
            if let Some(app) = app.upgrade() {
                app.borrow_mut().reload_config();
            }
        }
        ok
    }

    fn save_as_dialog(&mut self, editor: Rc<RefCell<EditorTab>>, after: PendingKind) {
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
                        ed.path = Some(path);
                        let _ = Self::save_editor(&mut ed);
                        drop(ed);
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

    fn request_save(&mut self, editor: Rc<RefCell<EditorTab>>, after: PendingKind) {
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

    fn close_tab_checked(&mut self, leaf_id: LeafId, index: usize) {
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
        let Some(leaf_id) = self.workspace.remove_tab(tab.uid) else {
            self.tabs.remove(&tab.uid);
            return;
        };
        self.pane_view.remove_tab(leaf_id, tab);
        self.tabs.remove(&tab.uid);
        let removed_leaf = self.workspace.remove_leaf_if_empty(leaf_id);
        if removed_leaf {
            self.find.remove(&leaf_id);
            self.rebuild_root();
            if let Some(focused) = self.workspace.focused_leaf {
                self.refresh_leaf(focused);
                self.focus_active_view(focused);
            }
        } else {
            self.refresh_leaf(leaf_id);
            self.refresh_find_if_visible(leaf_id);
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
    fn begin_quit(&mut self) {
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

    fn focus_pane(&mut self, dir: Dir) {
        let Some(from) = self.workspace.focused_leaf else {
            return;
        };
        if let Some(id) = self.neighbor_leaf(from, dir) {
            self.workspace.focused_leaf = Some(id);
            self.refresh_leaf(id);
            self.focus_active_view(id);
            self.refresh_loading_preview(id);
            self.refresh_find_if_visible(id);
        }
    }

    fn move_tab(&mut self, dir: Dir) {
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
            self.refresh_leaf(target_id);
            self.focus_active_view(target_id);
            self.refresh_loading_preview(target_id);
            self.refresh_find_if_visible(actual_source);
            self.refresh_find_if_visible(target_id);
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
            self.refresh_leaf(source_id);
            self.refresh_leaf(new_leaf);
            self.focus_active_view(new_leaf);
            self.refresh_loading_preview(new_leaf);
            self.refresh_find_if_visible(source_id);
            self.refresh_find_if_visible(new_leaf);
        }
    }

    fn split_with_new_tab(&mut self, entry: TabEntry, horizontal: bool, new_first: bool) {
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
        self.refresh_leaf(new_leaf);
        self.focus_active_view(new_leaf);
        self.refresh_find_if_visible(new_leaf);
    }

    // ---------- preview ----------

    fn open_preview(&mut self, side: bool) {
        let Some(editor) = self.focused_editor() else {
            return;
        };
        let path = editor.borrow().path.clone();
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
        if !language::is_markdown(Some(&path)) {
            return;
        }
        let existing = self.preview.locate(&self.tabs, &self.workspace, &path);
        if let Some((leaf_id, index)) = existing {
            self.activate_tab(leaf_id, index);
            return;
        }

        let entry = self
            .preview
            .create_tab(path.clone(), &mut self.workspace, self.zoom);
        self.wire_preview_focus(&entry);
        self.tabs.insert(entry.uid, entry.clone());
        if side {
            self.split_with_new_tab(entry, true, false);
        } else if let Some(leaf_id) = self.workspace.focused_leaf {
            self.add_tab_to_leaf(leaf_id, entry);
            self.refresh_leaf(leaf_id);
            self.focus_active_view(leaf_id);
            self.refresh_find_if_visible(leaf_id);
        }
        // Attach first, then submit the initial snapshot. focus/activation
        // retries will cover a loading preview if another job supersedes it.
        self.submit_preview_for(&editor);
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
    /// source path; coalescing keeps only the latest). Results are
    /// applied in `apply_worker_result`.
    fn submit_preview_for(&self, editor: &Rc<RefCell<EditorTab>>) {
        if self.try_submit_preview_for(editor).is_err() {
            deliver_preview_for(&self.self_rc(), editor.clone());
        }
    }

    /// Try to submit a preview snapshot. `Err` means the editor is
    /// temporarily borrowed; `Ok` means the request was submitted or
    /// intentionally skipped because it is not previewable.
    fn try_submit_preview_for(&self, editor: &Rc<RefCell<EditorTab>>) -> Result<(), ()> {
        let editor = editor.try_borrow().map_err(|_| ())?;
        if preview_source_for_editor(self, &editor).is_some() {
            self.preview.submit(&editor, &self.worker);
        }
        Ok(())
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
            self.refresh_find_if_visible(leaf_id);
        }
    }

    fn refresh_loading_preview(&self, leaf_id: LeafId) {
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

    fn check_external_changes(&mut self) {
        let mut editors: Vec<Rc<RefCell<EditorTab>>> = Vec::new();
        self.each_editor(|e| editors.push(e));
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
            let Ok(mtime) = files::modified_time(&path) else {
                continue;
            };
            if mtime != last {
                self.external_prompted.insert(path.clone());
                let dirty = ed.borrow().dirty;
                let app = self.self_rc();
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
                                if let Some((_, uid)) = a.locate_editor(&ed2) {
                                    a.worker.submit(crate::worker::Job::Load { uid, path });
                                }
                            }
                        } else if let Ok(m) = files::modified_time(&path) {
                            ed2.borrow_mut().last_mtime = Some(m);
                        }
                    },
                );
            }
        }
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

    fn open_find(&mut self, replace: bool) {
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
        self.refresh_find_for_leaf(leaf_id);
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

    fn refresh_find_if_visible(&mut self, leaf_id: LeafId) {
        if self
            .find
            .get(&leaf_id)
            .is_some_and(|controller| controller.is_open())
        {
            self.refresh_find_for_leaf(leaf_id);
        }
    }

    /// Dispatch a find scan to the worker thread over an owned snapshot.
    /// Each leaf has its own generation, so adjacent pane searches do not
    /// invalidate one another. Empty patterns clear immediately.
    fn refresh_find_for_leaf(&mut self, leaf_id: LeafId) {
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
    fn apply_worker_result(&mut self, result: crate::worker::WorkerResult) {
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
                WorkerTarget::Preview(source_path),
                result @ crate::worker::WorkerResult::Preview { .. },
            ) => {
                if self.preview.apply(result, &self.tabs, &source_path) {
                    self.refresh_preview_finds(&source_path);
                }
            }
            (WorkerTarget::Load(uid), crate::worker::WorkerResult::Load { outcome, .. }) => {
                let Some(entry) = self.find_tab_by_uid(uid) else {
                    return;
                };
                match outcome {
                    Ok(text) => {
                        if let TabKind::Editor(editor_rc) = &entry.kind {
                            let mut ed = editor_rc.borrow_mut();
                            let path = ed.path.clone();
                            ed.set_text(&text);
                            ed.last_mtime =
                                path.as_deref().and_then(|p| files::modified_time(p).ok());
                            drop(ed);
                            // External-change reloads land here too:
                            // refresh any preview of this source and the
                            // visible search in this leaf.
                            self.submit_preview_for(editor_rc);
                            if let Some((leaf_id, _)) = self.workspace.tab_location(uid) {
                                self.refresh_find_if_visible(leaf_id);
                            }
                        }
                    }
                    Err(e) => {
                        eprintln!("initialxy-text: cannot open (load failed: {e})");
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

    #[cfg(test)]
    fn apply_find_highlights(&self, ed: &Rc<RefCell<EditorTab>>) {
        let Some(leaf_id) = self.workspace.focused_leaf else {
            return;
        };
        if let Some(controller) = self.find.get(&leaf_id) {
            controller.apply_find_highlights(&ed.borrow());
        }
    }

    #[cfg(test)]
    fn find_next(&mut self) {
        if let Some(leaf_id) = self.workspace.focused_leaf {
            self.find_next_for_leaf(leaf_id);
        }
    }

    fn find_next_for_leaf(&mut self, leaf_id: LeafId) {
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

    fn replace_one_for_leaf(&mut self, leaf_id: LeafId) {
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
    #[cfg(test)]
    fn replace_all(&mut self) {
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
            controller.replace_all(&editor.borrow(), tab.uid, &self.worker);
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
                gtk::gdk::Key::Tab => {
                    if app.palette.is_quick_open() {
                        app.palette.complete_tab();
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

    fn palette_move(&mut self, delta: isize) {
        self.palette.move_selection(delta);
    }

    fn toggle_palette(&mut self) {
        if self.palette.is_visible() {
            self.close_palette();
        } else {
            self.open_palette(PaletteMode::Commands);
        }
    }
    fn open_palette(&mut self, mode: PaletteMode) {
        // Quick Open deliberately keeps its last `cd` directory
        // across openings; only the query is cleared.
        self.palette.open(mode);
        self.refresh_palette();
        self.palette.entry.grab_focus();
    }
    fn close_palette(&mut self) {
        self.palette.close();
    }

    fn refresh_palette(&mut self) {
        self.palette.refresh();
    }

    fn activate_palette_item(&mut self) {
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
                }
            }
            PaletteTarget::ParentDir | PaletteTarget::NavigateDir(_) | PaletteTarget::GoToLine => {}
        }
    }

    fn run_action(&mut self, action: Action) {
        match action {
            Action::NewTab => self.new_tab(),
            Action::OpenFile => self.open_dialog(),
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
            Action::SelectNext => self.select_next_occurrence(),
            Action::Preview => self.open_preview(false),
            Action::PreviewSide => self.open_preview(true),
            Action::ToggleWrap => self.toggle_wrap(),
            Action::OpenConfig => self.open_config(),
            Action::QuickOpen => self.open_palette(PaletteMode::QuickOpen),
            Action::SetLanguage => self.open_palette(PaletteMode::SetLanguage),
            Action::ZoomIn => self.set_zoom(self.zoom + 1.0),
            Action::ZoomOut => self.set_zoom(self.zoom - 1.0),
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

    fn save_all(&mut self) {
        self.each_editor(|e| {
            if e.borrow().dirty && e.borrow().path.is_some() {
                self.save_tab(&e);
            }
        });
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

    fn next_tab(&mut self, delta: isize) {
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

    fn set_zoom(&mut self, size: f64) {
        self.zoom = size.clamp(8.0, 32.0);
        self.apply_css();
        // Editors and previews share both the base size and its scaling.
        self.apply_editor_settings();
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
        if let Some(ed) = self.focused_editor() {
            ed.borrow_mut().delete_line();
        }
    }
    fn move_line(&self, delta: i32) {
        if let Some(ed) = self.focused_editor() {
            ed.borrow_mut().move_line(delta);
        }
    }
    fn toggle_comment(&self) {
        if let Some(ed) = self.focused_editor() {
            ed.borrow_mut().toggle_comment();
        }
    }
    fn select_next_occurrence(&self) {
        if let Some(ed) = self.focused_editor() {
            ed.borrow_mut().select_next_occurrence();
        }
    }

    // ---------- key handling ----------

    fn schedule_autofill(&mut self) {
        // Bump the generation so any earlier pending suggestion is stale;
        // the debounce timer only dispatches if still current.
        let app = self.self_rc();
        self.autofill.schedule(move || {
            let Some(app) = app.upgrade() else { return };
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
                    a.focused_tab().map(|t| t.uid).unwrap_or(TabId(0)),
                )
            };
            let Some(ed) = ed else { return };
            if let Ok(a) = app.try_borrow() {
                a.autofill.submit(&ed.borrow(), tab_uid, min_len, &a.worker);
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
                self.run_action(Action::CloseAllPane);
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
        // Ctrl+Shift+K is Delete Line, not the start of a chord.
        if ctrl && !shift && matches!(unicode, Some('k' | 'K')) {
            self.pending_k = true;
            self.pending_k_gen += 1;
            let gen = self.pending_k_gen;
            let app = self.self_rc();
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
            let had_ghost = ed.borrow().ghost.is_some();
            let key = {
                let mut editor = ed.borrow_mut();
                self.autofill.handle_key(keyval, ctrl, alt, &mut editor)
            };
            // Accepting removes only the tag, so no buffer `changed`
            // signal is emitted. Refresh the linked preview explicitly.
            if had_ghost && keyval == gtk::gdk::Key::Tab && matches!(key, GhostKey::Handled) {
                schedule_preview_for(&self.self_rc(), ed.clone());
            }
            match key {
                GhostKey::Handled => return true,
                GhostKey::FallThrough | GhostKey::NotHandled => {}
            }
        }

        // Palette navigation and activation stay in the host dispatcher so
        // they cannot leak into the editor after the palette closes.
        if self.palette.is_visible() {
            if ctrl && shift && matches!(unicode, Some('p' | 'P')) {
                self.close_palette();
                return true;
            }
            match keyval {
                gtk::gdk::Key::Down => {
                    self.palette_move(1);
                    return true;
                }
                gtk::gdk::Key::Up => {
                    self.palette_move(-1);
                    return true;
                }
                gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter => {
                    self.activate_palette_item();
                    return true;
                }
                gtk::gdk::Key::Escape => {
                    self.close_palette();
                    return true;
                }
                _ => return false,
            }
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
                    self.run_action(Action::CloseTab);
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
                    self.run_action(if shift { Action::Redo } else { Action::Undo });
                    return true;
                }
                Some('y' | 'Y') => {
                    self.run_action(Action::Redo);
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
                    self.reset_zoom();
                    return true;
                }
                Some('1'..='9') => {
                    let n = unicode.unwrap() as usize - '1' as usize;
                    if let Some(leaf_id) = self.workspace.focused_leaf {
                        self.activate_tab(leaf_id, n);
                    }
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
                if let Some(controller) = self
                    .workspace
                    .focused_leaf
                    .and_then(|leaf_id| self.find.get(&leaf_id))
                {
                    controller.toggle_regex();
                }
                return true;
            }
            if matches!(unicode, Some('c' | 'C')) {
                if let Some(controller) = self
                    .workspace
                    .focused_leaf
                    .and_then(|leaf_id| self.find.get(&leaf_id))
                {
                    controller.toggle_case();
                }
                return true;
            }
            if matches!(unicode, Some('w' | 'W')) {
                if let Some(controller) = self
                    .workspace
                    .focused_leaf
                    .and_then(|leaf_id| self.find.get(&leaf_id))
                {
                    controller.toggle_word();
                }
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

fn is_config_path(path: Option<&std::path::Path>) -> bool {
    path == Some(config::config_path().as_path())
}

/// Schedule a debounced preview refresh, retrying if the App is still
/// borrowed by a signal handler.
fn schedule_preview_for(app: &Weak<RefCell<App>>, editor: Rc<RefCell<EditorTab>>) {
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

fn preview_source_for_editor(app: &App, editor: &EditorTab) -> Option<PathBuf> {
    let path = editor.path.clone()?;
    if !language::is_markdown(Some(&path)) {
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
        if app_b.try_submit_preview_for(&editor).is_ok() {
            return;
        }
    }
    // A ghost edit or another programmatic change may still hold a
    // borrow. Retry on the main context instead of dropping the refresh.
    let app = app.clone();
    glib::idle_add_local_once(move || deliver_preview_for(&app, editor));
}

/// Refresh find from a signal without dropping the request when the signal
/// is emitted while the App key handler still holds its mutable borrow.
fn deliver_find_refresh(app: &Weak<RefCell<App>>, leaf_id: LeafId) {
    let Some(rc) = app.upgrade() else {
        return;
    };
    if let Ok(mut borrowed) = rc.try_borrow_mut() {
        borrowed.refresh_find_for_leaf(leaf_id);
        return;
    }
    let app = app.clone();
    glib::idle_add_local_once(move || deliver_find_refresh(&app, leaf_id));
}

/// Deliver on the main context, deferring if a signal handler still holds
/// the App borrow. Dropping a result here would leave stale find/highlight
/// state after an otherwise successful replacement.
fn deliver_worker_result(app: &Weak<RefCell<App>>, result: crate::worker::WorkerResult) {
    let Some(rc) = app.upgrade() else {
        return;
    };
    if let Ok(mut borrowed) = rc.try_borrow_mut() {
        borrowed.apply_worker_result(result);
        return;
    }
    let app = app.clone();
    glib::idle_add_local_once(move || deliver_worker_result(&app, result));
}

impl App {
    /// Install the application-scoped weak self-reference during composition.
    fn set_self(&mut self, app: &Rc<RefCell<App>>) {
        self.self_weak = Rc::downgrade(app);
    }

    fn self_rc(&self) -> Weak<RefCell<App>> {
        self.self_weak.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    fn test_app() -> Rc<RefCell<App>> {
        App::new(gtk::Window::new())
    }

    fn tab_counts(app: &App) -> Vec<usize> {
        app.all_leaves()
            .iter()
            .map(|id| app.workspace.leaf(*id).unwrap().tabs.len())
            .collect()
    }

    fn focused_leaf(app: &App) -> LeafId {
        app.workspace.focused_leaf.unwrap()
    }

    fn focused_find(app: &App) -> &FindController {
        &app.find[&focused_leaf(app)]
    }

    fn focused_find_mut(app: &mut App) -> &mut FindController {
        let leaf_id = focused_leaf(app);
        app.find.get_mut(&leaf_id).unwrap()
    }

    fn leaf_state(app: &App, id: LeafId) -> LeafState {
        app.workspace.leaf(id).unwrap().clone()
    }

    fn stack_visible_uid(app: &App, leaf_id: LeafId) -> Option<String> {
        app.pane_view
            .leaf_view(leaf_id)
            .unwrap()
            .stack
            .visible_child_name()
            .map(|name| name.to_string())
    }

    fn replace_all_result(app: &App, replacement: &str) -> crate::worker::WorkerResult {
        let editor = app.focused_editor().unwrap();
        let editor = editor.borrow();
        crate::worker::WorkerResult::ReplaceAll {
            generation: focused_find(app).replace_generation.load(Ordering::SeqCst),
            document_revision: editor.document_revision(),
            leaf_id: focused_leaf(app),
            tab_uid: app.focused_tab().unwrap().uid,
            outcome: Ok(replacement.into()),
        }
    }

    fn tmp_file(name: &str, contents: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("initialxy-test-{}-{name}", std::process::id()));
        std::fs::write(&path, contents).unwrap();
        path
    }

    #[gtk::test]
    fn new_tab_creates_single_leaf() {
        let app = test_app();
        app.borrow_mut().new_tab();
        let app = app.borrow();
        assert_eq!(tab_counts(&app), vec![1]);
        assert_eq!(Some(focused_leaf(&app)), app.all_leaves().first().copied());
    }

    #[gtk::test]
    fn activate_tab_switches_and_clamps() {
        let app = test_app();
        for _ in 0..2 {
            app.borrow_mut().new_tab();
        }
        let leaf_id = focused_leaf(&app.borrow());
        for (requested, expected) in [(1, 1), (0, 0), (99, 1)] {
            app.borrow_mut().activate_tab(leaf_id, requested);
            assert_eq!(leaf_state(&app.borrow(), leaf_id).active, expected);
        }
    }

    #[gtk::test]
    fn next_tab_cycles() {
        let app = test_app();
        for _ in 0..3 {
            app.borrow_mut().new_tab();
        }
        let leaf_id = focused_leaf(&app.borrow());
        for expected in [0, 1, 2] {
            app.borrow_mut().next_tab(1);
            assert_eq!(leaf_state(&app.borrow(), leaf_id).active, expected);
        }
    }

    #[gtk::test]
    fn close_tab_keeps_active_valid() {
        let app = test_app();
        for _ in 0..3 {
            app.borrow_mut().new_tab();
        }
        let leaf_id = focused_leaf(&app.borrow());
        app.borrow_mut().close_tab_checked(leaf_id, 0);
        let leaf = leaf_state(&app.borrow(), leaf_id);
        assert_eq!(leaf.tabs.len(), 2);
        assert!(leaf.active < leaf.tabs.len());
    }

    #[gtk::test]
    fn close_last_tab_empties_tree() {
        let app = test_app();
        app.borrow_mut().new_tab();
        let leaf_id = focused_leaf(&app.borrow());
        app.borrow_mut().close_tab_checked(leaf_id, 0);
        assert!(matches!(app.borrow().workspace.tree, Tree::Empty));
    }

    #[gtk::test]
    fn move_tab_creates_split() {
        let app = test_app();
        app.borrow_mut().new_tab();
        app.borrow_mut().new_tab();
        app.borrow_mut().move_tab(Dir::Right);
        let app = app.borrow();
        let mut counts = tab_counts(&app);
        counts.sort_unstable();
        assert_eq!(counts, vec![1, 1]);
        assert_eq!(app.all_leaves().len(), 2);
    }

    #[gtk::test]
    fn move_tab_sole_tab_is_noop() {
        let app = test_app();
        app.borrow_mut().new_tab();
        app.borrow_mut().move_tab(Dir::Right);
        let app = app.borrow();
        assert!(matches!(app.workspace.tree, Tree::Leaf(_)));
        assert_eq!(tab_counts(&app), vec![1]);
    }

    #[gtk::test]
    fn move_tab_left_creates_split_first() {
        let app = test_app();
        app.borrow_mut().new_tab();
        app.borrow_mut().new_tab();
        app.borrow_mut().move_tab(Dir::Left);
        let app = app.borrow();
        assert!(matches!(app.workspace.tree, Tree::Split { .. }));
        assert_eq!(leaf_state(&app, focused_leaf(&app)).tabs.len(), 1);
    }

    #[gtk::test]
    fn move_then_close_keeps_remaining_tab_visible() {
        let app = test_app();
        app.borrow_mut().new_tab();
        app.borrow_mut().new_tab();
        app.borrow_mut().move_tab(Dir::Right);
        let (moving, remaining) = {
            let app = app.borrow();
            let moving = focused_leaf(&app);
            let remaining = app
                .all_leaves()
                .into_iter()
                .find(|id| *id != moving)
                .unwrap();
            (moving, remaining)
        };
        app.borrow_mut().close_tab_checked(moving, 0);
        pump();
        let app = app.borrow();
        assert!(matches!(app.workspace.tree, Tree::Leaf(_)));
        assert_eq!(leaf_state(&app, remaining).tabs.len(), 1);
        let uid = leaf_state(&app, remaining).tabs[0];
        assert_eq!(
            stack_visible_uid(&app, remaining),
            Some(format!("tab-{uid}"))
        );
        assert!(app
            .pane_view
            .leaf_view(remaining)
            .unwrap()
            .container
            .parent()
            .is_some());
    }

    #[gtk::test]
    fn move_then_move_back_restores_single_pane() {
        let app = test_app();
        app.borrow_mut().new_tab();
        app.borrow_mut().new_tab();
        app.borrow_mut().move_tab(Dir::Right);
        app.borrow_mut().move_tab(Dir::Left);
        let app = app.borrow();
        assert!(matches!(app.workspace.tree, Tree::Leaf(_)));
        assert_eq!(tab_counts(&app), vec![2]);
        let leaf = leaf_state(&app, focused_leaf(&app));
        let uid = leaf.tabs[leaf.active];
        assert_eq!(
            stack_visible_uid(&app, focused_leaf(&app)),
            Some(format!("tab-{uid}"))
        );
    }

    fn pump() {
        let context = glib::MainContext::default();
        for _ in 0..20 {
            context.iteration(false);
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
        let (moving, remaining) = {
            let app = app.borrow();
            let moving = focused_leaf(&app);
            let remaining = app
                .all_leaves()
                .into_iter()
                .find(|id| *id != moving)
                .unwrap();
            (moving, remaining)
        };
        app.borrow_mut().close_tab_checked(moving, 0);
        pump();
        let app = app.borrow();
        assert!(matches!(app.workspace.tree, Tree::Leaf(_)));
        assert!(app
            .pane_view
            .leaf_view(remaining)
            .unwrap()
            .container
            .is_mapped());
    }

    #[gtk::test]
    fn move_then_close_maps_remaining_leaf_with_files() {
        let window = gtk::Window::new();
        let app = App::new(window.clone());
        window.present();
        let first = tmp_file("mv1.rs", "fn a() {}\n");
        let second = tmp_file("mv2.rs", "fn b() {}\n");
        app.borrow_mut().new_tab();
        app.borrow_mut().open_path(first.clone());
        app.borrow_mut().open_path(second.clone());
        pump();
        app.borrow_mut().move_tab(Dir::Right);
        pump();
        let (moving, remaining) = {
            let app = app.borrow();
            let moving = focused_leaf(&app);
            let remaining = app
                .all_leaves()
                .into_iter()
                .find(|id| *id != moving)
                .unwrap();
            (moving, remaining)
        };
        let index = leaf_state(&app.borrow(), moving).active;
        app.borrow_mut().close_tab_checked(moving, index);
        pump();
        let app = app.borrow();
        assert!(matches!(app.workspace.tree, Tree::Leaf(_)));
        let leaf = leaf_state(&app, remaining);
        let expected = format!("tab-{}", leaf.tabs[leaf.active]);
        assert_eq!(stack_visible_uid(&app, remaining), Some(expected));
        assert!(app
            .pane_view
            .leaf_view(remaining)
            .unwrap()
            .container
            .is_mapped());
        drop(app);
        let _ = std::fs::remove_file(first);
        let _ = std::fs::remove_file(second);
    }

    fn tag_names_at(editor: &EditorTab, offset: i32) -> Vec<String> {
        editor
            .buffer
            .iter_at_offset(offset)
            .tags()
            .iter()
            .filter_map(|tag| tag.name().map(|name| name.to_string()))
            .collect()
    }

    #[gtk::test]
    fn find_next_moves_only_current_tag() {
        let app = test_app();
        app.borrow_mut().new_tab();
        let editor = app.borrow().focused_editor().unwrap();
        editor.borrow_mut().set_text("foo bar foo");
        {
            let mut app = app.borrow_mut();
            focused_find_mut(&mut app).matches = vec![(0, 3), (8, 11)];
            focused_find_mut(&mut app).current = 0;
            app.apply_find_highlights(&editor);
        }
        assert!(tag_names_at(&editor.borrow(), 1).contains(&"find-current".to_string()));
        app.borrow_mut().find_next();
        let editor = editor.borrow();
        assert!(!tag_names_at(&editor, 1).contains(&"find-current".to_string()));
        assert!(tag_names_at(&editor, 9).contains(&"find-current".to_string()));
        assert!(tag_names_at(&editor, 1).contains(&"find-match".to_string()));
    }

    #[gtk::test]
    fn find_controllers_are_independent_per_pane() {
        let app = test_app();
        app.borrow().window.present();
        pump();
        app.borrow_mut().new_tab();
        let first_leaf = focused_leaf(&app.borrow());
        let first_editor = app.borrow().focused_editor().unwrap();
        first_editor.borrow_mut().set_text("foo foo");
        let entry = app.borrow_mut().new_editor_entry(None);
        app.borrow_mut().split_with_new_tab(entry, true, false);
        let second_leaf = focused_leaf(&app.borrow());
        let second_editor = app.borrow().focused_editor().unwrap();
        second_editor.borrow_mut().set_text("bar bar");

        app.borrow_mut().workspace.focused_leaf = Some(first_leaf);
        app.borrow_mut().open_find(false);
        app.borrow_mut()
            .find
            .get_mut(&first_leaf)
            .unwrap()
            .entry
            .set_text("foo");
        app.borrow_mut().workspace.focused_leaf = Some(second_leaf);
        app.borrow_mut().open_find(false);
        app.borrow_mut()
            .find
            .get_mut(&second_leaf)
            .unwrap()
            .entry
            .set_text("bar");

        let (first_tab, second_tab, first_generation, second_generation) = {
            let app = app.borrow();
            let first_tab = app.workspace.active_tab(first_leaf).unwrap();
            let second_tab = app.workspace.active_tab(second_leaf).unwrap();
            (
                first_tab,
                second_tab,
                app.find[&first_leaf].generation.load(Ordering::SeqCst),
                app.find[&second_leaf].generation.load(Ordering::SeqCst),
            )
        };
        // A result for the other pane is valid even while this pane has
        // keyboard focus: each leaf owns its own search state.
        app.borrow_mut()
            .apply_worker_result(crate::worker::WorkerResult::Find {
                generation: first_generation,
                leaf_id: first_leaf,
                tab_uid: first_tab,
                outcome: Ok(vec![(0, 3), (4, 7)]),
            });
        assert!(tag_names_at(&first_editor.borrow(), 1).contains(&"find-current".to_string()));
        assert!(!tag_names_at(&second_editor.borrow(), 1).contains(&"find-current".to_string()));

        app.borrow_mut()
            .apply_worker_result(crate::worker::WorkerResult::Find {
                generation: second_generation,
                leaf_id: second_leaf,
                tab_uid: second_tab,
                outcome: Ok(vec![(0, 3), (4, 7)]),
            });
        assert!(tag_names_at(&second_editor.borrow(), 1).contains(&"find-current".to_string()));
        let app = app.borrow();
        assert_eq!(app.find.len(), 2);
        assert!(app.find[&first_leaf].is_open());
        assert!(app.find[&second_leaf].is_open());
        assert_eq!(app.find[&first_leaf].entry.text(), "foo");
        assert_eq!(app.find[&second_leaf].entry.text(), "bar");
    }

    #[gtk::test]
    fn replace_all_result_is_routed_to_its_originating_pane() {
        let app = test_app();
        app.borrow_mut().new_tab();
        let first_leaf = focused_leaf(&app.borrow());
        let first_editor = app.borrow().focused_editor().unwrap();
        first_editor.borrow_mut().set_text("foo foo");
        let entry = app.borrow_mut().new_editor_entry(None);
        app.borrow_mut().split_with_new_tab(entry, true, false);
        let second_leaf = focused_leaf(&app.borrow());
        let second_editor = app.borrow().focused_editor().unwrap();
        second_editor.borrow_mut().set_text("bar bar");
        app.borrow_mut().workspace.focused_leaf = Some(second_leaf);

        let (first_tab, generation, revision) = {
            let app = app.borrow();
            (
                app.workspace.active_tab(first_leaf).unwrap(),
                app.find[&first_leaf]
                    .replace_generation
                    .load(Ordering::SeqCst),
                first_editor.borrow().document_revision(),
            )
        };
        app.borrow_mut()
            .apply_worker_result(crate::worker::WorkerResult::ReplaceAll {
                generation,
                document_revision: revision,
                leaf_id: first_leaf,
                tab_uid: first_tab,
                outcome: Ok("new new".into()),
            });
        assert_eq!(first_editor.borrow().text(), "new new");
        assert_eq!(second_editor.borrow().text(), "bar bar");
    }

    #[gtk::test]
    fn focus_shortcut_and_find_bar_update_the_current_leaf() {
        let app = test_app();
        app.borrow().window.present();
        app.borrow_mut().wire_ui();
        app.borrow_mut().new_tab();
        let first_leaf = focused_leaf(&app.borrow());
        let entry = app.borrow_mut().new_editor_entry(None);
        app.borrow_mut().split_with_new_tab(entry, true, false);
        let second_leaf = focused_leaf(&app.borrow());

        app.borrow_mut().workspace.focused_leaf = Some(second_leaf);
        app.borrow_mut().open_find(false);
        pump();
        assert!(app
            .borrow_mut()
            .handle_key(gtk::gdk::Key::k, gtk::gdk::ModifierType::CONTROL_MASK));
        assert!(app
            .borrow_mut()
            .handle_key(gtk::gdk::Key::Left, gtk::gdk::ModifierType::CONTROL_MASK));
        pump();
        assert_eq!(focused_leaf(&app.borrow()), first_leaf);

        let second_entry = app.borrow().find[&second_leaf].entry.clone();
        second_entry.grab_focus();
        pump();
        assert_eq!(focused_leaf(&app.borrow()), second_leaf);
    }

    #[gtk::test]
    fn moving_tab_with_open_find_preserves_pane_focus() {
        let app = test_app();
        app.borrow().window.present();
        app.borrow_mut().wire_ui();
        app.borrow_mut().new_tab();
        app.borrow_mut().new_tab();
        let source_leaf = focused_leaf(&app.borrow());
        app.borrow_mut().open_find(false);
        pump();
        app.borrow_mut().move_tab(Dir::Right);
        pump();
        let target_leaf = focused_leaf(&app.borrow());
        assert_ne!(target_leaf, source_leaf);
        assert_eq!(app.borrow().all_leaves().len(), 2);
        assert!(app.borrow().find[&source_leaf].is_open());
        assert!(!app.borrow().find[&target_leaf].is_open());
    }

    #[gtk::test]
    fn moving_last_tab_into_neighbor_with_find_preserves_pane_focus() {
        let app = test_app();
        app.borrow().window.present();
        app.borrow_mut().wire_ui();
        app.borrow_mut().new_tab();
        app.borrow_mut().new_tab();
        let source_leaf = focused_leaf(&app.borrow());
        let third = app.borrow_mut().new_editor_entry(None);
        app.borrow_mut().split_with_new_tab(third, true, false);
        let target_leaf = focused_leaf(&app.borrow());
        app.borrow_mut().workspace.focused_leaf = Some(source_leaf);
        app.borrow_mut().open_find(false);
        app.borrow_mut().workspace.focused_leaf = Some(target_leaf);
        app.borrow_mut().open_find(false);
        pump();
        app.borrow_mut().move_tab(Dir::Left);
        pump();
        assert_eq!(app.borrow().all_leaves(), vec![source_leaf]);
        assert_eq!(focused_leaf(&app.borrow()), source_leaf);
        assert!(app.borrow().find[&source_leaf].is_open());
    }

    #[gtk::test]
    fn preview_find_highlights_and_navigates_rendered_text() {
        let app = test_app();
        app.borrow_mut().new_tab();
        let path = tmp_file("preview-find.md", "# Hello\n\nHello again\n");
        let editor = app.borrow().focused_editor().unwrap();
        {
            let mut editor = editor.borrow_mut();
            editor.path = Some(path.clone());
            editor.set_text("# Hello\n\nHello again\n");
        }
        app.borrow_mut().open_preview(false);
        let (leaf_id, tab_id, preview) = {
            let app = app.borrow();
            let leaf_id = focused_leaf(&app);
            let tab_id = app.workspace.active_tab(leaf_id).unwrap();
            let TabKind::Preview(preview) = &app.tabs[&tab_id].kind else {
                panic!("expected preview tab");
            };
            (leaf_id, tab_id, preview.clone())
        };
        crate::preview_view::render(&preview.borrow(), "# Hello\n\nHello again\n");
        app.borrow_mut().open_find(false);
        let (generation, matches) = {
            let app = app.borrow();
            let generation = app.find[&leaf_id].generation.load(Ordering::SeqCst);
            let text = {
                let preview = preview.borrow();
                let start = preview.buffer.start_iter();
                let end = preview.buffer.end_iter();
                preview.buffer.text(&start, &end, false).to_string()
            };
            let matches = crate::worker::compute_find(
                &text,
                &crate::find::Search {
                    pattern: "Hello".into(),
                    use_regex: false,
                    case: true,
                    word: false,
                },
            )
            .unwrap();
            (generation, matches)
        };
        assert!(matches.len() >= 2);
        app.borrow_mut()
            .apply_worker_result(crate::worker::WorkerResult::Find {
                generation,
                leaf_id,
                tab_uid: tab_id,
                outcome: Ok(matches.clone()),
            });
        assert!(
            tag_names_at_preview(&preview.borrow(), matches[0].0 as i32 + 1)
                .contains(&"find-current".to_string())
        );
        app.borrow_mut().find_next_for_leaf(leaf_id);
        assert!(
            tag_names_at_preview(&preview.borrow(), matches[1].0 as i32 + 1)
                .contains(&"find-current".to_string())
        );
        let _ = std::fs::remove_file(path);
    }

    fn tag_names_at_preview(preview: &crate::preview_view::PreviewTab, offset: i32) -> Vec<String> {
        preview
            .buffer
            .iter_at_offset(offset)
            .tags()
            .iter()
            .filter_map(|tag| tag.name().map(|name| name.to_string()))
            .collect()
    }

    #[gtk::test]
    fn open_path_deduplicates() {
        let app = test_app();
        let first = tmp_file("a.rs", "fn a() {}\n");
        let second = tmp_file("b.rs", "fn b() {}\n");
        app.borrow_mut().open_path(first.clone());
        app.borrow_mut().open_path(first.clone());
        assert_eq!(tab_counts(&app.borrow()), vec![1]);
        app.borrow_mut().open_path(second.clone());
        assert_eq!(tab_counts(&app.borrow()), vec![2]);
        let _ = std::fs::remove_file(first);
        let _ = std::fs::remove_file(second);
    }

    #[gtk::test]
    fn clicking_editor_view_makes_its_leaf_focused() {
        let app = test_app();
        app.borrow_mut().new_tab();
        let first_leaf = focused_leaf(&app.borrow());
        let first_editor = app.borrow().focused_editor().unwrap();
        // Split a second pane; focus moves to the new leaf.
        let entry = app.borrow_mut().new_editor_entry(None);
        app.borrow_mut().split_with_new_tab(entry, true, false);
        assert_ne!(focused_leaf(&app.borrow()), first_leaf);
        // Clicking back into the first pane's editor view must make
        // it the focused leaf again (this is what Ctrl+Z relies on).
        first_editor.borrow().view.grab_focus();
        assert_eq!(focused_leaf(&app.borrow()), first_leaf);
    }

    #[gtk::test]
    fn open_path_closes_clean_untitled_but_keeps_dirty_one() {
        let app = test_app();
        let file = tmp_file("untitled-close.rs", "fn x() {}\n");
        app.borrow_mut().new_tab(); // clean Untitled placeholder
        app.borrow_mut().open_path(file.clone());
        assert_eq!(
            tab_counts(&app.borrow()),
            vec![1],
            "clean Untitled should close"
        );
        // A dirty Untitled has work and must survive opening a file.
        app.borrow_mut().new_tab();
        let editor = app.borrow().focused_editor().unwrap();
        editor.borrow_mut().set_text("unsaved work");
        let second = tmp_file("untitled-dirty.rs", "fn y() {}\n");
        app.borrow_mut().open_path(second.clone());
        assert_eq!(
            tab_counts(&app.borrow()),
            vec![2],
            "dirty Untitled must be kept"
        );
        let _ = std::fs::remove_file(file);
        let _ = std::fs::remove_file(second);
    }

    #[test]
    fn configured_font_size_overrides_system_default() {
        let mut config = Config::default();
        config.editor.font_size = Some(18.0);
        assert_eq!(effective_font_size(&config), 18.0);
    }

    #[gtk::test]
    fn zoom_reset_uses_the_configured_default() {
        let app = test_app();
        app.borrow_mut().new_tab();
        {
            let mut app = app.borrow_mut();
            app.config.editor.font_size = Some(18.0);
            app.set_zoom(18.0);
            app.set_zoom(23.0);
            app.reset_zoom();
            assert_eq!(app.zoom, 18.0);
        }
    }

    #[test]
    fn commands_have_unique_actions() {
        let mut actions: Vec<_> = crate::commands::COMMANDS
            .iter()
            .map(|command| command.action)
            .collect();
        actions.sort_unstable();
        actions.dedup();
        assert_eq!(actions.len(), crate::commands::COMMANDS.len());
        assert!(!crate::commands::COMMANDS.is_empty());
    }

    #[gtk::test]
    fn handle_key_ctrl_n_and_tab_cycle() {
        let app = test_app();
        let control = gtk::gdk::ModifierType::CONTROL_MASK;
        assert!(app.borrow_mut().handle_key(gtk::gdk::Key::n, control));
        assert!(app.borrow_mut().handle_key(gtk::gdk::Key::n, control));
        assert_eq!(tab_counts(&app.borrow()), vec![2]);
        assert!(app.borrow_mut().handle_key(gtk::gdk::Key::Tab, control));
        assert_eq!(
            leaf_state(&app.borrow(), focused_leaf(&app.borrow())).active,
            0
        );
    }

    #[gtk::test]
    fn palette_return_is_consumed_by_dispatcher() {
        let app = test_app();
        app.borrow_mut().new_tab();
        app.borrow().window.present();
        app.borrow_mut().open_palette(PaletteMode::Commands);
        app.borrow().palette.entry.set_text("File: New Tab");
        app.borrow_mut().refresh_palette();
        assert!(app
            .borrow_mut()
            .handle_key(gtk::gdk::Key::Return, gtk::gdk::ModifierType::empty()));
        assert!(!app.borrow().palette.is_visible());
        assert_eq!(tab_counts(&app.borrow()), vec![2]);
    }

    #[gtk::test]
    fn ctrl_shift_k_deletes_line_instead_of_starting_chord() {
        let app = test_app();
        app.borrow_mut().new_tab();
        let editor = app.borrow().focused_editor().unwrap();
        editor.borrow_mut().set_text("one\ntwo\nthree");
        editor.borrow_mut().place_cursor(4);
        let modifiers = gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::SHIFT_MASK;
        assert!(app.borrow_mut().handle_key(gtk::gdk::Key::k, modifiers));
        assert_eq!(editor.borrow().text(), "one\nthree");
        assert!(!app.borrow().pending_k);
    }

    #[gtk::test]
    fn replace_all_rejects_result_after_document_edit() {
        let app = test_app();
        app.borrow_mut().new_tab();
        let editor = app.borrow().focused_editor().unwrap();
        editor.borrow_mut().set_text("foo foo");
        let result = replace_all_result(&app.borrow(), "bar bar");
        {
            let editor = editor.borrow_mut();
            let mut end = editor.buffer.end_iter();
            editor.buffer.insert(&mut end, " user");
        }
        app.borrow_mut().apply_worker_result(result);
        assert_eq!(editor.borrow().text(), "foo foo user");
    }

    #[gtk::test]
    fn replace_all_repeated_invocation_rejects_previous_result() {
        let app = test_app();
        app.borrow_mut().new_tab();
        let editor = app.borrow().focused_editor().unwrap();
        editor.borrow_mut().set_text("foo");
        {
            let mut app = app.borrow_mut();
            focused_find_mut(&mut app).entry.set_text("foo");
            focused_find_mut(&mut app).replace_entry.set_text("bar");
        }
        app.borrow_mut().replace_all();
        let stale_result = replace_all_result(&app.borrow(), "stale");
        app.borrow_mut().replace_all();
        app.borrow_mut().apply_worker_result(stale_result);
        assert_eq!(editor.borrow().text(), "foo");
    }

    #[gtk::test]
    fn replace_all_applies_result_for_current_revision() {
        let app = test_app();
        app.borrow_mut().new_tab();
        let editor = app.borrow().focused_editor().unwrap();
        editor.borrow_mut().set_text("foo foo");
        let result = replace_all_result(&app.borrow(), "bar bar");
        app.borrow_mut().apply_worker_result(result);
        assert_eq!(editor.borrow().text(), "bar bar");
        assert!(editor.borrow().dirty);
    }

    #[gtk::test]
    fn replace_option_changes_invalidate_pending_replace() {
        let app = test_app();
        app.borrow_mut().new_tab();
        app.borrow_mut().wire_ui();
        let before = focused_find(&app.borrow())
            .replace_generation
            .load(Ordering::SeqCst);
        {
            let mut app = app.borrow_mut();
            focused_find_mut(&mut app).replace_entry.set_text("new");
        }
        assert!(
            focused_find(&app.borrow())
                .replace_generation
                .load(Ordering::SeqCst)
                > before
        );
    }

    #[gtk::test]
    fn preview_requests_require_markdown_and_subscriber() {
        let app = test_app();
        app.borrow_mut().new_tab();
        let editor = app.borrow().focused_editor().unwrap();
        let markdown = tmp_file("preview-gate.md", "# Hello\n");
        let rust = tmp_file("preview-gate.rs", "fn main() {}\n");

        editor.borrow_mut().path = Some(markdown.clone());
        let weak = app.borrow().self_rc();
        schedule_preview_for(&weak, editor.clone());
        {
            let app = app.borrow();
            assert!(app.try_submit_preview_for(&editor).is_ok());
            assert_eq!(app.preview.generation_value(&markdown), 0);
        }

        app.borrow_mut().open_preview(false);
        assert!(app.borrow().preview.generation_value(&markdown) > 0);

        // Attach a non-Markdown preview directly to exercise the gate
        // even though the normal open-preview action rejects it.
        {
            let mut app = app.borrow_mut();
            let app = &mut *app;
            let entry = app
                .preview
                .create_tab(rust.clone(), &mut app.workspace, 13.0);
            let uid = entry.uid;
            app.tabs.insert(uid, entry.clone());
            let leaf = app.workspace.focused_leaf.unwrap();
            app.add_tab_to_leaf(leaf, entry);
        }
        editor.borrow_mut().path = Some(rust.clone());
        let weak = app.borrow().self_rc();
        schedule_preview_for(&weak, editor.clone());
        {
            let app = app.borrow();
            assert!(app.try_submit_preview_for(&editor).is_ok());
            assert_eq!(app.preview.generation_value(&rust), 0);
        }
        let _ = std::fs::remove_file(markdown);
        let _ = std::fs::remove_file(rust);
    }

    #[gtk::test]
    fn loading_preview_refresh_submits_new_generation() {
        let app = test_app();
        app.borrow_mut().new_tab();
        let path = tmp_file("preview-loading.md", "# Hello\n");
        let editor = app.borrow().focused_editor().unwrap();
        {
            let mut editor = editor.borrow_mut();
            editor.path = Some(path.clone());
            editor.set_text("# Hello\n");
        }
        app.borrow_mut().open_preview(false);
        let (leaf, index) = {
            let app = app.borrow();
            app.preview
                .locate(&app.tabs, &app.workspace, &path)
                .unwrap()
        };
        {
            let app = app.borrow();
            let tab_id = app.workspace.leaf(leaf).unwrap().tabs[index];
            let tab = app.tabs.get(&tab_id).unwrap();
            let TabKind::Preview(preview) = &tab.kind else {
                panic!("expected preview tab");
            };
            preview.borrow().loading.set(true);
        }
        let before = app.borrow().preview.generation_value(&path);
        {
            let app = app.borrow();
            app.refresh_loading_preview(leaf);
        }
        assert!(app.borrow().preview.generation_value(&path) > before);
        let _ = std::fs::remove_file(path);
    }

    #[gtk::test]
    fn save_tab_roundtrip() {
        let app = test_app();
        let path = tmp_file("save.rs", "original\n");
        app.borrow_mut().open_path(path.clone());
        let editor = app.borrow().focused_editor().unwrap();
        editor.borrow_mut().set_text("changed content\n");
        editor.borrow_mut().mark_dirty(true);
        assert!(app.borrow().save_tab(&editor));
        assert!(!editor.borrow().dirty);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "changed content\n");
        let _ = std::fs::remove_file(path);
    }
}

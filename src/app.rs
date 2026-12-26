use crate::commands::{Action, PaletteTarget};
use crate::config::{self, Config};
use crate::editor::{self, EditorTab};
use crate::find;
use crate::language;
use crate::palette::{Palette, PaletteMode};
use crate::pane_view::{PaneView, TabCallback};
use crate::preview::{self, PreviewTab};
use crate::tab::{TabEntry, TabId, TabKind};
use crate::workspace::{Dir, LeafId, Workspace};
#[cfg(test)]
use crate::workspace::{LeafState, Tree};
use glib::prelude::*;
use gtk4 as gtk;
use sourceview5::prelude::*;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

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
    pub workspace: Workspace,
    pub tabs: BTreeMap<TabId, TabEntry>,
    pub pane_view: PaneView,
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
    /// Single background worker (see `worker.rs`); find scans run
    /// off-thread over an `Arc<str>` snapshot of the buffer.
    pub worker: crate::worker::Worker,
    /// Generation counter for find jobs; shared with the worker so
    /// stale jobs are discarded before computing and on apply.
    pub find_gen: Arc<AtomicU64>,
    // Reusable palette component; providers and activation stay here/host.
    pub palette: Palette,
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
        // Before any language lookup (once-only; ensure_window already
        // called it in production, tests go straight to App::new).
        crate::install_language_specs();
        let config = config::load();
        let root_holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let pane_view = PaneView::new(root_holder.clone());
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
        // Palette is a reusable component; the host only mounts it.
        let palette = Palette::new();
        overlay.add_overlay(palette.blocker());
        overlay.add_overlay(palette.container());

        window.set_child(Some(&overlay));

        let css_provider = gtk::CssProvider::new();
        let window_for_signals = window.clone();
        let app = Rc::new(RefCell::new(Self {
            window,
            workspace: Workspace::new(),
            tabs: BTreeMap::new(),
            pane_view,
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
            worker: crate::worker::Worker::spawn(),
            find_gen: Arc::new(AtomicU64::new(0)),
            palette,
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
        self.each_editor(|e| {
            let mut e = e.borrow_mut();
            if let Some(s) = Self::system_scheme() {
                e.buffer.set_style_scheme(Some(&s));
            }
            e.apply_settings(&cfg);
            e.apply_font(zoom);
        });
    }

    fn toggle_wrap(&mut self) {
        self.config.editor.wrap = !self.config.editor.wrap;
        let wrap = self.config.editor.wrap;
        self.each_editor(|e| e.borrow().set_wrap(wrap));
    }

    // ---------- pane tree ----------

    fn rebuild_root(&mut self) {
        self.pane_view.rebuild(&self.workspace);
    }

    fn make_leaf(&mut self) -> LeafId {
        let id = self.workspace.create_leaf();
        self.pane_view.ensure_leaf(id);
        id
    }

    fn add_tab_to_leaf(&mut self, leaf_id: LeafId, entry: TabEntry) {
        self.workspace.add_tab(leaf_id, entry.uid);
        self.pane_view.add_tab(leaf_id, &entry);
    }

    fn tab_activate_callback(&self) -> TabCallback {
        let app = self_rc();
        Rc::new(move |leaf_id, index| {
            if let Some(app) = app.upgrade() {
                if let Ok(mut app) = app.try_borrow_mut() {
                    app.activate_tab(leaf_id, index);
                }
            }
        })
    }

    fn tab_close_callback(&self) -> TabCallback {
        let app = self_rc();
        Rc::new(move |leaf_id, index| {
            if let Some(app) = app.upgrade() {
                if let Ok(mut app) = app.try_borrow_mut() {
                    app.close_tab_checked(leaf_id, index);
                }
            }
        })
    }

    fn refresh_leaf(&mut self, leaf_id: LeafId) {
        let activate = self.tab_activate_callback();
        let close = self.tab_close_callback();
        self.pane_view
            .refresh_leaf(&self.workspace, &self.tabs, leaf_id, activate, close);
    }

    fn activate_tab(&mut self, leaf_id: LeafId, index: usize) {
        if self.workspace.leaf(leaf_id).is_some() {
            self.workspace.set_active(leaf_id, index);
            self.workspace.focused_leaf = Some(leaf_id);
            self.refresh_leaf(leaf_id);
            self.focus_active_view(leaf_id);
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

        // The tab appears immediately; its contents arrive via Load.
        let entry = self.new_editor_entry(Some(path.clone()));
        let (leaf_id, _created) = self.root_or_focused_leaf();
        let uid = entry.uid;
        self.add_tab_to_leaf(leaf_id, entry);
        self.workspace.focused_leaf = Some(leaf_id);
        // Keep the original open path's structural refresh: it re-establishes
        // stack ownership and focus after a file tab is added.
        self.rebuild_root();
        self.refresh_leaf(leaf_id);
        self.focus_active_view(leaf_id);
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
        let is_config = is_config_path(ed.path.as_deref());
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
                        let is_config = is_config_path(editor.borrow().path.as_deref());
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
            self.rebuild_root();
            if let Some(focused) = self.workspace.focused_leaf {
                self.refresh_leaf(focused);
                self.focus_active_view(focused);
            }
        } else {
            self.refresh_leaf(leaf_id);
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
            let new_leaf = self.make_leaf();
            self.workspace
                .split_leaf(source_id, new_leaf, horizontal, new_first);
            self.add_tab_to_leaf(new_leaf, tab);
            self.workspace.focused_leaf = Some(new_leaf);
            self.rebuild_root();
            self.refresh_leaf(source_id);
            self.refresh_leaf(new_leaf);
            self.focus_active_view(new_leaf);
        }
    }

    fn split_with_new_tab(&mut self, entry: TabEntry, horizontal: bool, new_first: bool) {
        let Some(source_id) = self.workspace.focused_leaf else {
            return;
        };
        let new_leaf = self.make_leaf();
        self.workspace
            .split_leaf(source_id, new_leaf, horizontal, new_first);
        self.add_tab_to_leaf(new_leaf, entry);
        self.workspace.focused_leaf = Some(new_leaf);
        self.rebuild_root();
        self.refresh_leaf(source_id);
        self.refresh_leaf(new_leaf);
        self.focus_active_view(new_leaf);
    }

    // ---------- preview ----------

    fn open_preview(&mut self, side: bool) {
        let Some(editor) = self.focused_editor() else {
            return;
        };
        let path = editor.borrow().path.clone();
        let Some(path) = path else {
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
        let existing = self.all_leaves().into_iter().find_map(|leaf_id| {
            let leaf = self.workspace.leaf(leaf_id)?;
            leaf.tabs.iter().enumerate().find_map(|(index, tab_id)| {
                let tab = self.tabs.get(tab_id)?;
                let TabKind::Preview(preview) = &tab.kind else {
                    return None;
                };
                (preview.borrow().source_path == path).then_some((leaf_id, index))
            })
        });
        if let Some((leaf_id, index)) = existing {
            self.activate_tab(leaf_id, index);
            return;
        }

        let preview = PreviewTab::new(path.clone());
        preview::render(&preview, &editor.borrow().text());
        let preview = Rc::new(RefCell::new(preview));
        let uid = self.workspace.allocate_tab_id();
        let entry = TabEntry {
            kind: TabKind::Preview(preview),
            uid,
        };
        self.tabs.insert(uid, entry.clone());
        if side {
            self.split_with_new_tab(entry, true, false);
        } else if let Some(leaf_id) = self.workspace.focused_leaf {
            self.add_tab_to_leaf(leaf_id, entry);
            self.refresh_leaf(leaf_id);
            self.focus_active_view(leaf_id);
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
            gen: crate::worker::Generation::new(self.preview_gen.clone(), generation),
            source_path: path,
            text: Arc::from(editor.borrow().text()),
        });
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
                                if let Some((_, uid)) = a.locate_editor(&ed2) {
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

    pub fn wire_ui(&mut self) {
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
        if let Some(focused) = self.workspace.focused_leaf {
            self.focus_active_view(focused);
        }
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
        let generation = self.find_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.worker.submit(crate::worker::Job::Find {
            gen: crate::worker::Generation::new(self.find_gen.clone(), generation),
            tab_uid: self.focused_tab().map(|t| t.uid).unwrap_or(TabId(0)),
            text: Arc::from(ed.borrow().text()),
            search: crate::worker::Search {
                pattern,
                use_regex: self.find_use_regex,
                case: self.find_case,
                word: self.find_word,
            },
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
                for tab in self.tabs.values() {
                    if let TabKind::Preview(preview_tab) = &tab.kind {
                        if preview_tab.borrow().source_path == source_path {
                            preview::apply(&preview_tab.borrow(), &ops);
                        }
                    }
                }
            }
            crate::worker::WorkerResult::Load { uid, outcome } => {
                let Some(entry) = self.find_tab_by_uid(uid) else {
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
        let (ba, bb) = editor::byte_range_from_chars(&text, a, b);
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
            find::expand_literal(&template, &text[ba..bb])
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
            gen: crate::worker::Generation::new(self.replace_gen.clone(), generation),
            tab_uid: self.focused_tab().map(|t| t.uid).unwrap_or(TabId(0)),
            text: Arc::from(ed.borrow().text()),
            search: crate::worker::Search {
                pattern,
                use_regex: self.find_use_regex,
                case: self.find_case,
                word: self.find_word,
            },
            template: self.replace_entry.text().to_string(),
        });
    }

    // ---------- palette ----------

    fn wire_palette(&mut self) {
        let app = self_rc();
        let callback: crate::palette::ActivationCallback = Rc::new(move |target| {
            if let Some(app) = app.upgrade() {
                if let Ok(mut app) = app.try_borrow_mut() {
                    app.activate_palette_target(target);
                }
            }
        });
        self.palette.set_activation_callback(callback);

        let app = self_rc();
        self.palette.entry.connect_changed(move |_| {
            // Opening the palette clears the entry while the host may already
            // be borrowed; open_palette refreshes explicitly afterwards.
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
        if mode == PaletteMode::QuickOpen {
            self.palette.reset_quick_open();
        }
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
            Action::ZoomReset => self.set_zoom(13.0),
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

    fn save_all(&self) {
        self.each_editor(|e| {
            if e.borrow().dirty && e.borrow().path.is_some() {
                self.save_tab(&e);
            }
        });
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
        let zoom = self.zoom;
        self.each_editor(|e| e.borrow().apply_font(zoom));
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
                    a.focused_tab().map(|t| t.uid).unwrap_or(TabId(0)),
                )
            };
            let Some(ed) = ed else { return };
            let snapshot = {
                let ed = ed.borrow();
                (Arc::from(ed.text()), ed.cursor_offset())
            };
            if let Ok(a) = app.try_borrow() {
                a.worker.submit(crate::worker::Job::Autofill {
                    gen: crate::worker::Generation::new(counter.clone(), gen),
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
        if self.palette.is_visible() {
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
                    self.set_zoom(13.0);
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

    fn tab_counts(app: &App) -> Vec<usize> {
        app.all_leaves()
            .iter()
            .map(|id| app.workspace.leaf(*id).unwrap().tabs.len())
            .collect()
    }

    fn focused_leaf(app: &App) -> LeafId {
        app.workspace.focused_leaf.unwrap()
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
            app.find_matches = vec![(0, 3), (8, 11)];
            app.find_current = 0;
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

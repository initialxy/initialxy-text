//! Find/replace feature controller and its GTK bar.

use crate::editor::{self, EditorTab};
use crate::features::Debouncer;
use crate::find::{self, Search};
use crate::preview_view::PreviewTab;
use crate::tab::TabId;
use crate::worker::{Generation, Job, Worker, WorkerResult};
use crate::workspace::LeafId;
use gtk::prelude::*;
use gtk4 as gtk;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindAction {
    Prev,
    Next,
    ReplaceOne,
    ReplaceAll,
    Close,
}

/// Uniform outer spacing of the find bar on all four sides. The bar
/// overlays only the editor stack, so this is the same whether or not
/// a tab bar is shown above it.
pub const FIND_BAR_MARGIN: i32 = 12;

/// Action for Enter/KP_Enter in a find-bar entry, or `None` to leave
/// the key to default handling. Plain Enter finds next from the find
/// entry and replaces the current match from the replace entry;
/// Ctrl+Alt/Ctrl+Shift chords work from either entry.
pub fn enter_action(is_find: bool, control: bool, alt: bool, shift: bool) -> Option<FindAction> {
    if control && alt {
        Some(FindAction::ReplaceOne)
    } else if control && shift {
        Some(FindAction::ReplaceAll)
    } else if is_find && shift {
        Some(FindAction::Prev)
    } else if is_find {
        Some(FindAction::Next)
    } else if !control && !alt && !shift {
        Some(FindAction::ReplaceOne)
    } else {
        None
    }
}

/// Whether Tab in the find entry should jump straight to the replace
/// entry instead of following the default focus chain: without
/// Shift, and only when the replace row is shown.
pub fn tab_to_replace(shift: bool, replace_visible: bool) -> bool {
    !shift && replace_visible
}

pub struct FindCallbacks {
    pub refresh: Rc<dyn Fn()>,
    pub action: Rc<dyn Fn(FindAction)>,
    pub focus: Rc<dyn Fn()>,
}

/// A read-only view of the GTK surface used by find navigation and
/// highlighting. Editor and preview tabs both expose this small surface;
/// replacement remains editor-only in `App`.
#[derive(Clone)]
pub struct FindSurface {
    buffer: gtk::TextBuffer,
    view: gtk::TextView,
    find_tag: gtk::TextTag,
    current_tag: gtk::TextTag,
}

/// Common find input for editable documents and rendered previews.
pub trait FindDocument {
    fn find_surface(&self) -> FindSurface;
    fn find_text(&self) -> String;
}

impl FindDocument for EditorTab {
    fn find_surface(&self) -> FindSurface {
        FindSurface {
            buffer: self.buffer.clone().upcast(),
            view: self.view.clone().upcast(),
            find_tag: self.find_tag.clone(),
            current_tag: self.current_tag.clone(),
        }
    }

    fn find_text(&self) -> String {
        // Ghost suffixes are suggestions, not document text: a find
        // scan must not match text the preview does not show.
        self.document_text()
    }
}

impl FindDocument for PreviewTab {
    fn find_surface(&self) -> FindSurface {
        FindSurface {
            buffer: self.buffer.clone(),
            view: self.view.clone(),
            find_tag: self.find_tag.clone(),
            current_tag: self.current_tag.clone(),
        }
    }

    fn find_text(&self) -> String {
        let start = self.buffer.start_iter();
        let end = self.buffer.end_iter();
        self.buffer.text(&start, &end, false).to_string()
    }
}

// `App` often passes a temporary `RefCell` borrow directly. Forward the
// trait through that guard so generic find operations retain the same
// call sites for editors and previews.
impl<T: FindDocument> FindDocument for std::cell::Ref<'_, T> {
    fn find_surface(&self) -> FindSurface {
        (**self).find_surface()
    }

    fn find_text(&self) -> String {
        (**self).find_text()
    }
}

pub struct FindController {
    /// Leaf identity keeps independent pane searches and worker results
    /// from being applied to one another.
    pub leaf_id: LeafId,
    container: gtk::Box,
    pub entry: gtk::Entry,
    pub replace_entry: gtk::Entry,
    count_label: gtk::Label,
    error_label: gtk::Label,
    regex_btn: gtk::ToggleButton,
    case_btn: gtk::ToggleButton,
    word_btn: gtk::ToggleButton,
    prev_btn: gtk::Button,
    next_btn: gtk::Button,
    close_btn: gtk::Button,
    replace_btn: gtk::Button,
    replace_all_btn: gtk::Button,
    replace_row: gtk::Box,
    wired: bool,
    /// Logical open state, owned here rather than derived from widget
    /// visibility: ancestor reparenting can temporarily hide the
    /// container without the bar being closed. `open`/`close` set it;
    /// visibility is an output of the state.
    is_open: Cell<bool>,
    pub use_regex: bool,
    pub case: bool,
    pub word: bool,
    pub matches: Vec<(usize, usize)>,
    pub current: usize,
    /// Set by `replace_one`: the next applied refresh result should
    /// advance `current` within the *new* match list instead of
    /// navigating against the pre-replacement offsets.
    pending_advance: bool,
    pub generation: Arc<AtomicU64>,
    pub replace_generation: Arc<AtomicU64>,
    /// Debounce for document-edit re-searches: a newer edit invalidates
    /// the pending timer, so only the last edit in a burst submits a
    /// worker job. Separate from `generation`, which tracks submitted
    /// Find jobs.
    debounce: Debouncer,
}

impl FindController {
    pub fn new(leaf_id: LeafId) -> Self {
        let container = gtk::Box::new(gtk::Orientation::Vertical, 6);
        container.set_halign(gtk::Align::End);
        container.set_valign(gtk::Align::Start);
        container.set_margin_start(FIND_BAR_MARGIN);
        container.set_margin_end(FIND_BAR_MARGIN);
        container.set_margin_top(FIND_BAR_MARGIN);
        container.set_margin_bottom(FIND_BAR_MARGIN);
        container.add_css_class("findbar");

        let entry = gtk::Entry::builder().placeholder_text("Find").build();
        let replace_entry = gtk::Entry::builder().placeholder_text("Replace").build();
        let count_label = gtk::Label::new(Some(""));
        let error_label = gtk::Label::new(Some(""));
        error_label.add_css_class("error");
        // Left-aligned with the entries above: same container padding
        // on the left, no centering offset.
        error_label.set_halign(gtk::Align::Start);
        error_label.set_xalign(0.0);
        error_label.set_visible(false);

        let make_toggle = |label: &str, on: bool| {
            let button = gtk::ToggleButton::new();
            button.set_label(label);
            button.set_active(on);
            button.add_css_class("toggle");
            button.add_css_class("icon-btn");
            if on {
                button.add_css_class("on");
            }
            button
        };
        let regex_btn = make_toggle(".*", true);
        let case_btn = make_toggle("Aa", false);
        let word_btn = make_toggle("ab", false);

        entry.set_hexpand(true);
        replace_entry.set_hexpand(true);
        count_label.set_valign(gtk::Align::Center);
        count_label.set_halign(gtk::Align::Center);
        count_label.set_width_request(78);
        count_label.set_text("No results");
        let prev_btn = gtk::Button::with_label("↑");
        prev_btn.add_css_class("icon-btn");
        let next_btn = gtk::Button::with_label("↓");
        next_btn.add_css_class("icon-btn");
        let close_btn = gtk::Button::with_label("✕");
        close_btn.add_css_class("icon-btn");
        let row1 = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row1.append(&entry);
        row1.append(&count_label);
        row1.append(&prev_btn);
        row1.append(&next_btn);
        row1.append(&regex_btn);
        row1.append(&case_btn);
        row1.append(&word_btn);
        row1.append(&close_btn);
        let replace_btn = gtk::Button::with_label("Replace");
        let replace_all_btn = gtk::Button::with_label("Replace All");
        let row2 = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row2.append(&replace_entry);
        row2.append(&replace_btn);
        row2.append(&replace_all_btn);
        container.append(&row1);
        container.append(&row2);
        container.append(&error_label);
        container.set_visible(false);

        Self {
            leaf_id,
            container,
            entry,
            replace_entry,
            count_label,
            error_label,
            regex_btn,
            case_btn,
            word_btn,
            prev_btn,
            next_btn,
            close_btn,
            replace_btn,
            replace_all_btn,
            replace_row: row2,
            wired: false,
            is_open: Cell::new(false),
            use_regex: true,
            case: false,
            word: false,
            matches: Vec::new(),
            current: 0,
            pending_advance: false,
            generation: Arc::new(AtomicU64::new(0)),
            replace_generation: Arc::new(AtomicU64::new(0)),
            debounce: Debouncer::new(),
        }
    }

    pub fn container(&self) -> &gtk::Box {
        &self.container
    }

    pub fn error_label(&self) -> &gtk::Label {
        &self.error_label
    }

    /// Logical open state, independent of temporary ancestor visibility
    /// during GTK reparenting.
    pub fn is_open(&self) -> bool {
        self.is_open.get()
    }

    pub fn wire(&mut self, callbacks: FindCallbacks) {
        if self.wired {
            return;
        }
        self.wired = true;
        let focus = callbacks.focus.clone();
        let focus_ctrl = gtk::EventControllerFocus::new();
        focus_ctrl.connect_enter(move |_| focus());
        self.container.add_controller(focus_ctrl);
        let replace_generation = self.replace_generation.clone();
        let refresh = callbacks.refresh.clone();
        self.entry.connect_changed(move |_| {
            replace_generation.fetch_add(1, Ordering::SeqCst);
            refresh();
        });
        // Typing a replacement only invalidates pending ReplaceAll
        // work; it does not change the query, so it must not re-search.
        let replace_generation = self.replace_generation.clone();
        self.replace_entry.connect_changed(move |_| {
            replace_generation.fetch_add(1, Ordering::SeqCst);
        });

        for button in [
            self.regex_btn.clone(),
            self.case_btn.clone(),
            self.word_btn.clone(),
        ] {
            let replace_generation = self.replace_generation.clone();
            let refresh = callbacks.refresh.clone();
            button.connect_toggled(move |button| {
                replace_generation.fetch_add(1, Ordering::SeqCst);
                if button.is_active() {
                    button.add_css_class("on");
                } else {
                    button.remove_css_class("on");
                }
                refresh();
            });
        }

        for (entry, is_find) in [
            (self.entry.clone(), true),
            (self.replace_entry.clone(), false),
        ] {
            let action_callback = callbacks.action.clone();
            let controller = gtk::EventControllerKey::new();
            controller.set_propagation_phase(gtk::PropagationPhase::Capture);
            controller.connect_key_pressed(move |_, keyval, _code, state| {
                if keyval != gtk::gdk::Key::Return && keyval != gtk::gdk::Key::KP_Enter {
                    return glib::Propagation::Proceed;
                }
                let Some(action) = enter_action(
                    is_find,
                    state.contains(gtk::gdk::ModifierType::CONTROL_MASK),
                    state.contains(gtk::gdk::ModifierType::ALT_MASK),
                    state.contains(gtk::gdk::ModifierType::SHIFT_MASK),
                ) else {
                    return glib::Propagation::Proceed;
                };
                action_callback(action);
                glib::Propagation::Stop
            });
            entry.add_controller(controller);

            if is_find {
                let replace_entry = self.replace_entry.clone();
                let replace_row = self.replace_row.clone();
                let controller = gtk::EventControllerKey::new();
                controller.set_propagation_phase(gtk::PropagationPhase::Capture);
                controller.connect_key_pressed(move |_, keyval, _code, state| {
                    if keyval == gtk::gdk::Key::Tab
                        && tab_to_replace(
                            state.contains(gtk::gdk::ModifierType::SHIFT_MASK),
                            replace_row.property::<bool>("visible"),
                        )
                    {
                        replace_entry.grab_focus();
                        glib::Propagation::Stop
                    } else {
                        glib::Propagation::Proceed
                    }
                });
                entry.add_controller(controller);
            }

            let action_callback = callbacks.action.clone();
            let controller = gtk::EventControllerKey::new();
            controller.set_propagation_phase(gtk::PropagationPhase::Capture);
            controller.connect_key_pressed(move |_, keyval, _code, _state| {
                if keyval == gtk::gdk::Key::Escape {
                    action_callback(FindAction::Close);
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
            entry.add_controller(controller);
        }

        for (button, action) in [
            (self.prev_btn.clone(), FindAction::Prev),
            (self.next_btn.clone(), FindAction::Next),
            (self.replace_btn.clone(), FindAction::ReplaceOne),
            (self.replace_all_btn.clone(), FindAction::ReplaceAll),
            (self.close_btn.clone(), FindAction::Close),
        ] {
            let action_callback = callbacks.action.clone();
            button.connect_clicked(move |_| action_callback(action));
        }
    }

    pub fn open(&self, replace: bool) {
        self.is_open.set(true);
        self.container.set_visible(true);
        if replace && self.replace_row.property::<bool>("visible") {
            self.replace_entry.grab_focus();
        } else {
            self.entry.grab_focus();
        }
    }

    /// Markdown previews are read-only: keep search available but do not
    /// show replacement controls that cannot modify the rendered buffer.
    pub fn set_replace_visible(&self, visible: bool) {
        self.replace_row.set_visible(visible);
    }

    pub fn close(&mut self) {
        self.is_open.set(false);
        self.container.set_visible(false);
        self.replace_generation.fetch_add(1, Ordering::SeqCst);
        // Cancel a pending debounced re-search from a document edit.
        self.debounce.invalidate();
        self.pending_advance = false;
        self.reset_match_state();
    }

    /// Shared reset for the match list and its status UI: bump the
    /// generation so in-flight results are stale, drop the matches,
    /// and restore the idle count/error display. Callers add their
    /// own extras (`close`: debounce + `pending_advance`; the
    /// invalidate/empty-pattern paths: `clear_highlights`).
    fn reset_match_state(&mut self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.matches.clear();
        self.current = 0;
        self.count_label.set_text("No results");
        self.error_label.set_visible(false);
    }

    pub fn clear_highlights<D: FindDocument>(&self, document: &D) {
        let surface = document.find_surface();
        let start = surface.buffer.start_iter();
        let end = surface.buffer.end_iter();
        surface.buffer.remove_tag(&surface.find_tag, &start, &end);
        surface
            .buffer
            .remove_tag(&surface.current_tag, &start, &end);
    }

    pub fn toggle_regex(&self) {
        self.regex_btn.set_active(!self.regex_btn.is_active());
    }

    pub fn toggle_case(&self) {
        self.case_btn.set_active(!self.case_btn.is_active());
    }

    pub fn toggle_word(&self) {
        self.word_btn.set_active(!self.word_btn.is_active());
    }

    fn sync_options(&mut self) {
        self.use_regex = self.regex_btn.is_active();
        self.case = self.case_btn.is_active();
        self.word = self.word_btn.is_active();
    }

    /// Schedule a debounced re-search after a document edit. A newer
    /// edit invalidates the pending timer, so only the last edit in a
    /// burst reaches the worker. The callback runs on the main context
    /// and submits a fresh snapshot via the normal refresh path.
    pub fn schedule_refresh<F>(&self, callback: F)
    where
        F: FnOnce() + 'static,
    {
        self.debounce.schedule(callback);
    }

    /// Drop matches computed against a document revision that no longer
    /// exists (an edit, undo, or redo). Pending Find jobs are invalidated
    /// and highlights removed immediately, so next/previous/replace
    /// cannot act on pre-edit offsets while the debounced re-search is
    /// pending. `pending_advance` is deliberately preserved: a
    /// `replace_one` refresh invalidated this way still wants the next
    /// applied result to advance within its new match list.
    pub fn invalidate_matches<D: FindDocument>(&mut self, document: &D) {
        self.reset_match_state();
        self.clear_highlights(document);
    }

    pub fn refresh<D: FindDocument>(&mut self, document: &D, tab_id: TabId, worker: &Worker) {
        self.sync_options();
        let pattern = self.entry.text().to_string();
        if pattern.is_empty() {
            self.reset_match_state();
            self.clear_highlights(document);
            return;
        }
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        worker.submit(Job::Find {
            gen: Generation::new(self.generation.clone(), generation),
            leaf_id: self.leaf_id,
            tab_uid: tab_id,
            text: Arc::from(document.find_text()),
            search: Search {
                pattern,
                use_regex: self.use_regex,
                case: self.case,
                word: self.word,
            },
        });
    }

    pub fn apply_result<D: FindDocument>(
        &mut self,
        result: WorkerResult,
        document: &D,
        focused_tab: TabId,
    ) -> bool {
        let WorkerResult::Find {
            generation,
            leaf_id,
            tab_uid,
            outcome,
        } = result
        else {
            return false;
        };
        if generation != self.generation.load(Ordering::SeqCst)
            || self.leaf_id != leaf_id
            || focused_tab != tab_uid
        {
            return false;
        }
        match outcome {
            Ok(matches) => {
                let advance = std::mem::take(&mut self.pending_advance);
                self.matches = matches;
                if advance && !self.matches.is_empty() {
                    // Replace-one: move to the next match in the new
                    // (post-replacement) list, not the stale one.
                    self.current = (self.current + 1) % self.matches.len();
                } else if self.current >= self.matches.len() {
                    self.current = 0;
                }
                self.error_label.set_visible(false);
                self.apply_find_highlights(document);
                self.update_count();
                self.scroll_to_current(document);
            }
            Err(error) => {
                self.pending_advance = false;
                self.error_label
                    .set_text(&format!("Invalid regex: {error}"));
                self.error_label.set_visible(true);
            }
        }
        true
    }

    pub fn apply_find_highlights<D: FindDocument>(&self, document: &D) {
        let surface = document.find_surface();
        let start = surface.buffer.start_iter();
        let end = surface.buffer.end_iter();
        surface.buffer.remove_tag(&surface.find_tag, &start, &end);
        surface
            .buffer
            .remove_tag(&surface.current_tag, &start, &end);
        for (index, (start, end)) in self.matches.iter().enumerate() {
            let start = surface.buffer.iter_at_offset(*start as i32);
            let end = surface.buffer.iter_at_offset(*end as i32);
            if index == self.current {
                surface.buffer.apply_tag(&surface.current_tag, &start, &end);
            } else {
                surface.buffer.apply_tag(&surface.find_tag, &start, &end);
            }
        }
    }

    fn update_count(&self) {
        if self.matches.is_empty() {
            self.count_label.set_text("No results");
        } else {
            self.count_label
                .set_text(&format!("{} / {}", self.current + 1, self.matches.len()));
        }
    }

    fn scroll_to_current<D: FindDocument>(&self, document: &D) {
        let Some((start, _)) = self.matches.get(self.current) else {
            return;
        };
        let surface = document.find_surface();
        let mut iter = surface.buffer.iter_at_offset(*start as i32);
        // Scroll only: find navigation highlights via tags and must
        // not steal the user's selection/caret.
        surface
            .view
            .scroll_to_iter(&mut iter, 0.25, false, 0.0, 0.0);
    }

    pub fn next<D: FindDocument>(&mut self, document: &D) {
        if self.matches.is_empty() {
            return;
        }
        let from = self.current;
        self.current = (from + 1) % self.matches.len();
        self.shift_current_highlight(document, from, self.current);
        self.update_count();
        self.scroll_to_current(document);
    }

    pub fn prev<D: FindDocument>(&mut self, document: &D) {
        if self.matches.is_empty() {
            return;
        }
        let from = self.current;
        self.current = if from == 0 {
            self.matches.len() - 1
        } else {
            from - 1
        };
        self.shift_current_highlight(document, from, self.current);
        self.update_count();
        self.scroll_to_current(document);
    }

    fn shift_current_highlight<D: FindDocument>(&self, document: &D, from: usize, to: usize) {
        if from == to {
            return;
        }
        let surface = document.find_surface();
        if let Some((start, end)) = self.matches.get(from).copied() {
            let start = surface.buffer.iter_at_offset(start as i32);
            let end = surface.buffer.iter_at_offset(end as i32);
            surface
                .buffer
                .remove_tag(&surface.current_tag, &start, &end);
            surface.buffer.apply_tag(&surface.find_tag, &start, &end);
        }
        if let Some((start, end)) = self.matches.get(to).copied() {
            let start = surface.buffer.iter_at_offset(start as i32);
            let end = surface.buffer.iter_at_offset(end as i32);
            surface.buffer.apply_tag(&surface.current_tag, &start, &end);
        }
    }

    pub fn replace_one(&mut self, editor: &mut EditorTab, tab_id: TabId, worker: &Worker) {
        // A visible ghost would shift buffer offsets relative to the
        // document offsets in `matches`; dismiss it first so the
        // snapshot and the edit operate on the same text.
        editor.dismiss_ghost();
        let Some((start_char, end_char)) = self.matches.get(self.current).copied() else {
            return;
        };
        let template = self.replace_entry.text().to_string();
        let text = editor.document_text();
        let (start_byte, end_byte) = editor::byte_range_from_chars(&text, start_char, end_char);
        // Re-capture in the whole document, not the isolated match
        // slice: `^`/`$`/`\b` and multiline matches then see the same
        // context they were found with. Pick the capture whose whole
        // match is exactly the stored range. `expand_template` is the
        // single place that decides the mode: regex expands escapes
        // and `$` references, plain inserts the template literally.
        let replacement = match find::build_regex(
            self.entry.text().as_ref(),
            self.use_regex,
            self.case,
            self.word,
        ) {
            Ok(regex) => regex
                .captures_iter(&text)
                .find(|captures| {
                    captures
                        .get(0)
                        .is_some_and(|m| m.start() == start_byte && m.end() == end_byte)
                })
                .map(|captures| find::expand_template(&template, &captures, self.use_regex))
                .unwrap_or_else(|| template.clone()),
            Err(_) => template.clone(),
        };
        {
            let mut start = editor.buffer.iter_at_offset(start_char as i32);
            let mut end = editor.buffer.iter_at_offset(end_char as i32);
            editor.buffer.begin_user_action();
            editor.buffer.delete(&mut start, &mut end);
            let mut at = editor.buffer.iter_at_offset(start_char as i32);
            editor.buffer.insert(&mut at, &replacement);
            editor.buffer.end_user_action();
            editor.mark_dirty(true);
        }
        // Advance only when the refresh result lands: `matches` is
        // still the pre-replacement list here.
        self.refresh(editor, tab_id, worker);
        self.pending_advance = true;
    }

    pub fn replace_all(&mut self, editor: &mut EditorTab, tab_id: TabId, worker: &Worker) {
        editor.dismiss_ghost();
        self.sync_options();
        let pattern = self.entry.text().to_string();
        if pattern.is_empty() {
            return;
        }
        let document_generation = Generation::new(
            editor.document_revision_counter(),
            editor.document_revision(),
        );
        let generation = self.replace_generation.fetch_add(1, Ordering::SeqCst) + 1;
        worker.submit(Job::ReplaceAll {
            gen: Generation::new(self.replace_generation.clone(), generation),
            document_generation,
            leaf_id: self.leaf_id,
            tab_uid: tab_id,
            text: Arc::from(editor.feature_snapshot()),
            search: Search {
                pattern,
                use_regex: self.use_regex,
                case: self.case,
                word: self.word,
            },
            template: self.replace_entry.text().to_string(),
        });
    }

    pub fn apply_replace_all(
        &mut self,
        result: WorkerResult,
        editor: &mut EditorTab,
        tab_id: TabId,
        focused_tab: TabId,
        worker: &Worker,
    ) -> bool {
        let WorkerResult::ReplaceAll {
            generation,
            document_revision,
            leaf_id,
            tab_uid,
            outcome,
        } = result
        else {
            return false;
        };
        if generation != self.replace_generation.load(Ordering::SeqCst)
            || self.leaf_id != leaf_id
            || focused_tab != tab_uid
            || editor.document_revision() != document_revision
        {
            return false;
        }
        let Ok(new_text) = outcome else {
            return false;
        };
        let mut start = editor.buffer.start_iter();
        let mut end = editor.buffer.end_iter();
        editor.buffer.begin_user_action();
        editor.buffer.delete(&mut start, &mut end);
        let mut at = editor.buffer.start_iter();
        editor.buffer.insert(&mut at, &new_text);
        editor.buffer.end_user_action();
        editor.mark_dirty(true);
        self.refresh(editor, tab_id, worker);
        true
    }
}

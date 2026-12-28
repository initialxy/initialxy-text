//! Reusable list-palette UI and its built-in providers.
//!
//! The component owns widgets, query state, selection, and Quick Open's
//! one-level directory location. The host supplies an activation callback and
//! executes the resulting typed target; it does not own palette row state.

use crate::commands::{PaletteItem, PaletteTarget, COMMANDS};
use crate::files::{list_dir_entries, resolve_quick_path};
use glib::prelude::*;
use gtk::prelude::*;
use gtk4 as gtk;
use std::path::PathBuf;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteMode {
    Commands,
    QuickOpen,
    GoToLine,
    SetLanguage,
}

/// Which filesystem entries Tab completion may consider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CompletionScope {
    AllEntries,
    DirectoriesOnly,
}

/// A final-path-segment candidate and whether it names a directory.
struct CompletionCandidate {
    name: String,
    is_dir: bool,
}

pub type ActivationCallback = Rc<dyn Fn(PaletteTarget)>;

/// Maximum Quick Open results kept in the palette.
pub const QUICK_OPEN_CAP: usize = 100;

pub struct Palette {
    blocker: gtk::Box,
    container: gtk::Box,
    pub entry: gtk::Entry,
    rows: gtk::Box,
    scroll: gtk::ScrolledWindow,
    mode: PaletteMode,
    items: Vec<PaletteItem>,
    selected: usize,
    /// Whether the highlighted row was chosen explicitly with the arrow
    /// keys, rather than being the implicit first row after a refresh.
    selection_explicit: bool,
    quick_open_dir: PathBuf,
    /// Directory the current Quick Open listing was read from (may be
    /// a virtual path expression, not just `quick_open_dir`).
    listing_dir: PathBuf,
    activation: Option<ActivationCallback>,
}

impl Palette {
    pub fn new() -> Self {
        let blocker = gtk::Box::new(gtk::Orientation::Vertical, 0);
        blocker.set_hexpand(true);
        blocker.set_vexpand(true);
        blocker.add_css_class("palette-blocker");
        blocker.set_visible(false);

        let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
        container.set_halign(gtk::Align::Center);
        container.set_valign(gtk::Align::Center);
        container.set_width_request(620);
        container.add_css_class("palette");
        container.set_visible(false);

        let entry = gtk::Entry::builder()
            .placeholder_text(Self::placeholder_text(PaletteMode::Commands))
            .build();
        let rows = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&rows)
            .height_request(320)
            .vexpand(true)
            .build();
        container.append(&entry);
        container.append(&scroll);

        // Quick Open starts at the process cwd; `cd` then moves it
        // and the directory persists across openings.
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Self {
            blocker,
            container,
            entry,
            rows,
            scroll,
            mode: PaletteMode::Commands,
            items: Vec::new(),
            selected: 0,
            selection_explicit: false,
            quick_open_dir: cwd.clone(),
            listing_dir: cwd,
            activation: None,
        }
    }

    pub fn blocker(&self) -> &gtk::Box {
        &self.blocker
    }

    pub fn container(&self) -> &gtk::Box {
        &self.container
    }

    pub fn set_activation_callback(&mut self, callback: ActivationCallback) {
        self.activation = Some(callback);
    }

    pub fn is_visible(&self) -> bool {
        self.container.is_visible()
    }

    pub fn is_quick_open(&self) -> bool {
        self.mode == PaletteMode::QuickOpen
    }

    pub fn query(&self) -> String {
        self.entry.text().to_string()
    }

    pub fn selected_item(&self) -> Option<PaletteItem> {
        self.items.get(self.selected).cloned()
    }

    /// The current result list, in display order.
    pub fn items(&self) -> &[PaletteItem] {
        &self.items
    }

    /// Quick Open's base directory, as rebased by `cd` commands.
    pub fn quick_open_dir(&self) -> &std::path::Path {
        &self.quick_open_dir
    }

    pub fn set_quick_open_dir(&mut self, dir: PathBuf) {
        self.quick_open_dir = dir;
    }

    pub fn open(&mut self, mode: PaletteMode) {
        self.mode = mode;
        self.entry
            .set_placeholder_text(Some(Self::placeholder_text(mode)));
        self.selection_explicit = false;
        self.set_entry_text("");
        self.blocker.set_visible(true);
        self.container.set_visible(true);
    }

    pub fn close(&mut self) {
        self.blocker.set_visible(false);
        self.container.set_visible(false);
    }

    fn placeholder_text(mode: PaletteMode) -> &'static str {
        match mode {
            PaletteMode::Commands => "Search commands to run",
            PaletteMode::QuickOpen => "Open a file · Tab completes · cd sets base dir",
            PaletteMode::GoToLine => "Go to line...",
            PaletteMode::SetLanguage => "Search languages...",
        }
    }

    /// Rebuild provider items and rows for the current mode and query.
    pub fn refresh(&mut self) {
        let query = self.query().to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        let matches = |label: &str| words.iter().all(|w| label.to_lowercase().contains(w));
        // A rebuild is caused by a new query or directory, so start at the
        // first available row rather than retaining a stale selection.
        self.selected = 0;
        self.selection_explicit = false;
        self.items.clear();

        match self.mode {
            PaletteMode::Commands => {
                for command in COMMANDS {
                    if words.is_empty() || matches(command.name) {
                        self.items.push(PaletteItem::action(command.action));
                    }
                }
            }
            PaletteMode::QuickOpen => {
                // Bash-like path expression: the query is a path relative
                // to `quick_open_dir` (or absolute / `~/` / `../`), whose
                // final segment filters the listing of the directory
                // named by the preceding segments. A leading `cd ` makes
                // the remainder a directory to list instead.
                let query_text = self.query();
                let (_, expr) = split_cd(&query_text);
                let (base_dir, filter, virtual_path) =
                    quick_open_listing(&self.quick_open_dir, expr);
                self.listing_dir = base_dir.clone();
                if !virtual_path && filter.is_empty() && base_dir.parent().is_some() {
                    self.items.push(PaletteItem {
                        label: "..".into(),
                        hint: String::new(),
                        target: PaletteTarget::ParentDir,
                    });
                }
                let filter_lower = filter.to_lowercase();
                let filter_words: Vec<&str> = filter_lower.split_whitespace().collect();
                for path in list_dir_entries(&base_dir) {
                    let is_dir = path.is_dir();
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if !filter_words.is_empty()
                        && !filter_words.iter().all(|w| name.to_lowercase().contains(w))
                    {
                        continue;
                    }
                    let target = if is_dir {
                        PaletteTarget::NavigateDir(path.clone())
                    } else {
                        PaletteTarget::OpenPath(path.clone())
                    };
                    self.items.push(PaletteItem {
                        label: if is_dir { format!("{name}/") } else { name },
                        hint: String::new(),
                        target,
                    });
                }
                // `list_dir_entries` supplies directories before files, but
                // a prefix match must outrank a substring match even when
                // the latter is a directory. Keep the provider's order
                // within each rank so the listing remains stable.
                let prefix = filter_lower.trim();
                self.items.sort_by_key(|item| {
                    let name = item.label.strip_suffix('/').unwrap_or(&item.label);
                    !name.to_lowercase().starts_with(prefix)
                });
                self.items.truncate(QUICK_OPEN_CAP);
            }
            PaletteMode::GoToLine => {
                self.items.push(PaletteItem {
                    label: "Go to line…".into(),
                    hint: String::new(),
                    target: PaletteTarget::GoToLine,
                });
            }
            PaletteMode::SetLanguage => {
                for (name, id) in crate::language::language_names() {
                    if words.is_empty() || matches(name) {
                        self.items.push(PaletteItem {
                            label: name.to_string(),
                            hint: String::new(),
                            target: PaletteTarget::SetLanguage(if id.is_empty() {
                                None
                            } else {
                                Some(id.to_string())
                            }),
                        });
                    }
                }
            }
        }

        if self.selected >= self.items.len() {
            self.selected = 0;
        }
        self.rebuild_rows();
    }

    fn row_widget(&self, index: usize) -> Option<gtk::Button> {
        let mut seen = 0;
        let mut child = self.rows.first_child();
        while let Some(widget) = child {
            let next = widget.next_sibling();
            if let Ok(button) = widget.downcast::<gtk::Button>() {
                if seen == index {
                    return Some(button);
                }
                seen += 1;
            }
            child = next;
        }
        None
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.items.is_empty() {
            return;
        }
        let n = self.items.len() as isize;
        self.selection_explicit = true;
        let previous = self.selected;
        self.selected = ((self.selected as isize + delta).rem_euclid(n)) as usize;
        if let Some(old) = self.row_widget(previous) {
            old.remove_css_class("active");
        }
        if let Some(new) = self.row_widget(self.selected) {
            new.add_css_class("active");
        }
        self.scroll_into_view();
    }

    fn scroll_into_view(&self) {
        let Some(row) = self.row_widget(self.selected) else {
            return;
        };
        let Some(alloc) = row.compute_bounds(&self.rows) else {
            return;
        };
        let adjustment = self.scroll.vadjustment();
        let (value, page) = (adjustment.value(), adjustment.page_size());
        let (top, bottom) = (alloc.y() as f64, (alloc.y() + alloc.height()) as f64);
        if top < value {
            adjustment.set_value(top);
        } else if bottom > value + page {
            adjustment.set_value(bottom - page);
        }
    }

    fn rebuild_rows(&mut self) {
        while let Some(child) = self.rows.first_child() {
            self.rows.remove(&child);
        }
        if !self.items.is_empty() {
            let header = match self.mode {
                PaletteMode::Commands => "Commands".to_string(),
                PaletteMode::QuickOpen => {
                    format!("Files — {}", self.listing_dir.display())
                }
                PaletteMode::GoToLine => String::new(),
                PaletteMode::SetLanguage => "Languages".to_string(),
            };
            if !header.is_empty() {
                let label = gtk::Label::new(Some(&header));
                label.set_halign(gtk::Align::Start);
                label.add_css_class("palette-group");
                self.rows.append(&label);
            }
        }

        for (index, item) in self.items.iter().enumerate() {
            let button = gtk::Button::new();
            button.add_css_class("palette-row");
            if index == self.selected {
                button.add_css_class("active");
            }
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            let name = gtk::Label::new(Some(&item.label));
            name.set_halign(gtk::Align::Start);
            name.set_hexpand(true);
            row.append(&name);
            if !item.hint.is_empty() {
                let hint = gtk::Label::new(Some(&item.hint));
                hint.add_css_class("kbd");
                row.append(&hint);
            }
            button.set_child(Some(&row));
            if let Some(callback) = self.activation.clone() {
                let target = item.target.clone();
                button.connect_clicked(move |_| callback(target.clone()));
            }
            self.rows.append(&button);
        }
    }

    /// Set the entry text and park the cursor at the end with no
    /// selection, so the next keystroke appends instead of replacing.
    fn set_entry_text(&self, text: &str) {
        self.entry.set_text(text);
    }

    /// Park the cursor at the end with no selection. Must run after
    /// `grab_focus()`, which selects the whole entry text.
    fn park_cursor(&self) {
        let end = self.entry.text().len() as i32;
        self.entry.set_position(end);
        self.entry.select_region(end, end);
    }

    /// The filter for Quick Open's final path segment. An empty filter
    /// means that no prefix has been typed, even when earlier segments
    /// such as `Downloads/` are present.
    fn quick_open_filter(&self) -> String {
        let query = self.query();
        let (_, expr) = split_cd(&query);
        quick_open_listing(&self.quick_open_dir, expr).1
    }

    /// Put a Quick Open row into the path expression without changing the
    /// Quick Open base directory. Earlier path segments are retained, so
    /// selecting `docs/` for `git/project/s` produces `git/project/docs/`.
    fn populate_target(&mut self, target: &PaletteTarget) {
        let (name, directory) = match target {
            PaletteTarget::ParentDir => ("..".to_string(), true),
            PaletteTarget::NavigateDir(path) => (
                path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string()),
                true,
            ),
            PaletteTarget::OpenPath(path) => (
                path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string()),
                false,
            ),
            _ => return,
        };
        let query = self.query();
        let (cd, expr) = split_cd(&query);
        let prefix = expr.rfind('/').map(|i| &expr[..=i]).unwrap_or("");
        let mut path = format!("{prefix}{name}");
        if directory {
            path.push('/');
        }
        let text = if cd { format!("cd {path}") } else { path };
        self.set_entry_text(&text);
        self.refresh();
        self.entry.grab_focus();
        self.park_cursor();
    }

    /// Activate the highlighted Quick Open row. Directories are inserted
    /// into the expression; files are returned for the host to open.
    fn activate_selected_quick_open(&mut self) -> Option<PaletteTarget> {
        let target = self.selected_item().map(|item| item.target)?;
        if matches!(
            &target,
            PaletteTarget::NavigateDir(_) | PaletteTarget::ParentDir
        ) {
            self.populate_target(&target);
            None
        } else {
            Some(target)
        }
    }

    /// Delete the word behind the cursor in Quick Open, bash
    /// `unix-word-rubout`-style (bound to Alt+BackSpace): one path
    /// segment, with `/` as a word boundary, so repeated presses walk
    /// up directories (`src/sub/` -> `src/` -> ``). A non-empty
    /// selection is deleted as a whole instead. Refreshes the listing
    /// and parks the cursor at the deletion point. Returns whether
    /// anything was deleted; a no-op outside Quick Open.
    pub fn delete_word_backward(&mut self) -> bool {
        if !self.is_quick_open() {
            return false;
        }
        if let Some((start, end)) = self.entry.selection_bounds() {
            if start != end {
                self.entry.delete_text(start, end);
                self.entry.set_position(start);
                self.entry.select_region(start, start);
                self.refresh();
                return true;
            }
        }
        let text = self.query();
        let cursor = self.entry.position().max(0) as usize;
        let Some((start, end)) = word_backward_range(&text, cursor) else {
            return false;
        };
        self.entry.delete_text(start as i32, end as i32);
        self.entry.set_position(start as i32);
        self.entry.select_region(start as i32, start as i32);
        self.refresh();
        true
    }

    /// Tab completion for Quick Open. An explicitly arrow-selected row,
    /// or the implicit row when the final path segment has no prefix,
    /// is inserted into the path. Otherwise complete a unique match in full
    /// or extend multiple matches to their longest common prefix. A `cd <dir>`
    /// expression still changes the base directory.
    /// Focus stays on the entry throughout.
    pub fn complete_tab(&mut self) {
        if !self.is_quick_open() {
            return;
        }
        if self.selection_explicit {
            if let Some(item) = self.selected_item() {
                self.populate_target(&item.target);
                return;
            }
        }
        let text = self.query();
        if let (true, rest) = split_cd(&text) {
            let target = resolve_quick_path(&self.quick_open_dir, rest.trim());
            if target.is_dir() {
                self.quick_open_dir = target;
                self.set_entry_text("");
                self.refresh();
                self.entry.grab_focus();
                self.park_cursor();
            } else if !rest.trim().is_empty() {
                // Complete the final segment among sibling directories.
                self.complete_segment(rest, "cd ", CompletionScope::DirectoriesOnly);
            }
            return;
        }
        if self.quick_open_filter().is_empty() {
            if let Some(item) = self.selected_item() {
                self.populate_target(&item.target);
                return;
            }
        }
        if text.ends_with('/') {
            // Already confirmed a directory; just relist.
            self.refresh();
            self.entry.grab_focus();
            self.park_cursor();
            return;
        }
        self.complete_segment(&text, "", CompletionScope::AllEntries);
    }

    fn complete_segment(&mut self, text: &str, prefix: &str, scope: CompletionScope) {
        let (dir_expr, last) = match text.rsplit_once('/') {
            Some((dir, last)) => (dir, last),
            None => ("", text),
        };
        let base = resolve_quick_path(&self.quick_open_dir, dir_expr);
        let candidates: Vec<CompletionCandidate> = list_dir_entries(&base)
            .into_iter()
            .filter_map(|p| {
                let is_dir = p.is_dir();
                if !matches!(scope, CompletionScope::AllEntries) && !is_dir {
                    return None;
                }
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|name| name.to_lowercase().starts_with(&last.to_lowercase()))
                    .map(|name| CompletionCandidate { name, is_dir })
            })
            .collect();
        if candidates.len() == 1 {
            let CompletionCandidate { name, is_dir } = candidates.into_iter().next().unwrap();
            let joined = if dir_expr.is_empty() {
                name
            } else {
                format!("{dir_expr}/{name}")
            };
            let suffix = if is_dir { "/" } else { "" };
            self.set_entry_text(&format!("{prefix}{joined}{suffix}"));
            self.refresh();
            self.entry.grab_focus();
            self.park_cursor();
        } else if candidates.len() > 1 {
            // Complete to the longest common prefix, like a shell.
            let mut common = candidates[0].name.clone();
            for candidate in &candidates[1..] {
                while !candidate.name.starts_with(&common) {
                    common.pop();
                }
            }
            if common.len() > last.len() {
                let joined = if dir_expr.is_empty() {
                    common
                } else {
                    format!("{dir_expr}/{common}")
                };
                self.set_entry_text(&format!("{prefix}{joined}"));
                self.refresh();
                self.entry.grab_focus();
                self.park_cursor();
            }
        }
    }

    /// Enter in Quick Open: an explicitly selected row wins. With no
    /// final-segment prefix, the highlighted row wins as well. Otherwise
    /// resolve the typed path first (file opens, directory extends the
    /// expression, `cd` re-bases), falling back to the selected row.
    /// Returns `Some(target)` for the host to execute (closing the
    /// palette), or `None` when navigation stayed inside the palette.
    pub fn enter_quick_open(&mut self) -> Option<PaletteTarget> {
        if !self.is_quick_open() {
            return self.selected_item().map(|item| item.target);
        }
        if self.selection_explicit {
            return self.activate_selected_quick_open();
        }
        let text = self.query();
        if let (true, rest) = split_cd(&text) {
            let target = resolve_quick_path(&self.quick_open_dir, rest.trim());
            if target.is_dir() {
                self.quick_open_dir = target;
                self.set_entry_text("");
                self.refresh();
                self.entry.grab_focus();
                self.park_cursor();
                return None;
            }
            return self.activate_selected_quick_open();
        }
        if self.quick_open_filter().is_empty() {
            return self.activate_selected_quick_open();
        }
        if !text.is_empty() {
            let resolved = resolve_quick_path(&self.quick_open_dir, &text);
            if resolved.is_file() {
                return Some(PaletteTarget::OpenPath(resolved));
            }
            if resolved.is_dir() {
                if !text.ends_with('/') {
                    self.set_entry_text(&format!("{text}/"));
                    self.refresh();
                }
                self.entry.grab_focus();
                self.park_cursor();
                return None;
            }
        }
        self.activate_selected_quick_open()
    }

    /// Handle Quick Open navigation internally. Returns a target that the host
    /// should close the palette for and execute, or `None` when navigation
    /// stayed inside the palette. Directory rows insert a path expression;
    /// only an explicit `cd` command may rebase the Quick Open directory.
    pub fn activate_target(&mut self, target: PaletteTarget) -> Option<PaletteTarget> {
        if self.mode == PaletteMode::QuickOpen
            && matches!(
                &target,
                PaletteTarget::NavigateDir(_) | PaletteTarget::ParentDir
            )
        {
            self.populate_target(&target);
            return None;
        }
        self.close();
        Some(target)
    }
}
impl Default for Palette {
    fn default() -> Self {
        Self::new()
    }
}

/// Split a Quick Open query into (`cd` mode, path expression). Only
/// a leading `cd ` (or bare `cd`) counts; `cd` inside a path does not.
pub fn split_cd(query: &str) -> (bool, &str) {
    if query == "cd" {
        (true, "")
    } else if let Some(rest) = query.strip_prefix("cd ") {
        (true, rest)
    } else {
        (false, query)
    }
}

/// Char-index range `(start, cursor)` to delete for a bash-style
/// word rubout behind `cursor` (a character index, as `GtkEntry`
/// reports it), or `None` when the cursor is at the start. Whitespace
/// immediately behind the cursor is deleted together with the word,
/// and a trailing `/` belongs to the segment it terminates, so one
/// press removes a whole path segment and repeated presses walk up
/// directories. The text before `start` is never touched.
pub fn word_backward_range(text: &str, cursor: usize) -> Option<(usize, usize)> {
    let chars: Vec<char> = text.chars().collect();
    let mut start = cursor.min(chars.len());
    if start == 0 {
        return None;
    }
    while start > 0 && chars[start - 1].is_whitespace() {
        start -= 1;
    }
    while start > 0 && chars[start - 1] == '/' {
        start -= 1;
    }
    while start > 0 && !chars[start - 1].is_whitespace() && chars[start - 1] != '/' {
        start -= 1;
    }
    Some((start, cursor))
}

/// Split a path expression into the directory to list and the filter
/// for its final segment. A trailing `/` means every segment names a
/// directory. Returns (directory, filter, virtual) where `virtual`
/// reports whether the expression went beyond `quick_open_dir` itself.
pub fn quick_open_listing(quick_open_dir: &std::path::Path, expr: &str) -> (PathBuf, String, bool) {
    let expr = expr.trim();
    if expr.is_empty() {
        return (quick_open_dir.to_path_buf(), String::new(), false);
    }
    let trailing = expr.ends_with('/');
    let segments: Vec<&str> = expr.split('/').filter(|s| !s.is_empty()).collect();
    let (dir_segments, filter) = if trailing {
        (segments.clone(), String::new())
    } else {
        match segments.split_last() {
            Some((last, dir)) => (dir.to_vec(), last.to_string()),
            None => (Vec::new(), String::new()),
        }
    };
    let dir_expr = dir_segments.join("/");
    let base = resolve_quick_path(quick_open_dir, &dir_expr);
    let virtual_path = !dir_segments.is_empty();
    (base, filter, virtual_path)
}

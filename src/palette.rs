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

pub type ActivationCallback = Rc<dyn Fn(PaletteTarget)>;

pub struct Palette {
    blocker: gtk::Box,
    container: gtk::Box,
    pub entry: gtk::Entry,
    rows: gtk::Box,
    scroll: gtk::ScrolledWindow,
    mode: PaletteMode,
    items: Vec<PaletteItem>,
    selected: usize,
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
            .placeholder_text("Type a command or search files…")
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

    pub fn open(&mut self, mode: PaletteMode) {
        self.mode = mode;
        self.set_entry_text("");
        self.blocker.set_visible(true);
        self.container.set_visible(true);
    }

    pub fn close(&mut self) {
        self.blocker.set_visible(false);
        self.container.set_visible(false);
    }

    /// Rebuild provider items and rows for the current mode and query.
    pub fn refresh(&mut self) {
        let query = self.query().to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        let matches = |label: &str| words.iter().all(|w| label.to_lowercase().contains(w));
        // A rebuild is caused by a new query or directory, so start at the
        // first available row rather than retaining a stale selection.
        self.selected = 0;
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
                self.items.truncate(100);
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

    /// Tab completion for Quick Open (bash-like): complete the final
    /// path segment to a directory, appending `/` so the next segment
    /// can be typed; a unique directory match navigates immediately.
    /// A `cd <dir>` expression changes the Quick Open base directory.
    /// Focus stays on the entry throughout.
    pub fn complete_tab(&mut self) {
        if !self.is_quick_open() {
            return;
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
                self.complete_segment(rest, "cd ");
            }
            return;
        }
        if text.ends_with('/') {
            // Already confirmed a directory; just relist.
            self.refresh();
            self.entry.grab_focus();
            self.park_cursor();
            return;
        }
        self.complete_segment(&text, "");
    }

    fn complete_segment(&mut self, text: &str, prefix: &str) {
        let (dir_expr, last) = match text.rsplit_once('/') {
            Some((dir, last)) => (dir, last),
            None => ("", text),
        };
        let base = resolve_quick_path(&self.quick_open_dir, dir_expr);
        let candidates: Vec<String> = list_dir_entries(&base)
            .into_iter()
            .filter(|p| p.is_dir())
            .filter_map(|p| {
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|name| name.to_lowercase().starts_with(&last.to_lowercase()))
            })
            .collect();
        if candidates.len() == 1 {
            let dir = candidates.into_iter().next().unwrap();
            let joined = if dir_expr.is_empty() {
                dir
            } else {
                format!("{dir_expr}/{dir}")
            };
            self.set_entry_text(&format!("{prefix}{joined}/"));
            self.refresh();
            self.entry.grab_focus();
            self.park_cursor();
        } else if candidates.len() > 1 {
            // Complete to the longest common prefix, like a shell.
            let mut common = candidates[0].clone();
            for candidate in &candidates[1..] {
                while !candidate.starts_with(&common) {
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

    /// Enter in Quick Open: resolve the path expression first (file
    /// opens, directory extends the expression, `cd` re-bases), falling
    /// back to the selected row. Returns `Some(target)` for the host
    /// to execute (closing the palette), or `None` when navigation
    /// stayed inside the palette.
    pub fn enter_quick_open(&mut self) -> Option<PaletteTarget> {
        if !self.is_quick_open() {
            return self.selected_item().map(|item| item.target);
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
            return self.selected_item().map(|item| item.target);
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
        self.selected_item().map(|item| item.target)
    }

    /// Handle Quick Open navigation internally. Returns a target that the host
    /// should close the palette for and execute, or `None` when navigation
    /// stayed inside the palette.
    pub fn activate_target(&mut self, target: PaletteTarget) -> Option<PaletteTarget> {
        if self.mode == PaletteMode::QuickOpen {
            match &target {
                PaletteTarget::ParentDir => {
                    if let Some(parent) = self.quick_open_dir.parent() {
                        self.quick_open_dir = parent.to_path_buf();
                        self.set_entry_text("");
                        self.refresh();
                        self.entry.grab_focus();
                        self.park_cursor();
                    }
                    return None;
                }
                PaletteTarget::NavigateDir(path) => {
                    self.quick_open_dir = path.clone();
                    self.set_entry_text("");
                    self.refresh();
                    self.entry.grab_focus();
                    self.park_cursor();
                    return None;
                }
                _ => {}
            }
        }
        self.close();
        Some(target)
    }
}

/// Split a Quick Open query into (`cd` mode, path expression). Only
/// a leading `cd ` (or bare `cd`) counts; `cd` inside a path does not.
fn split_cd(query: &str) -> (bool, &str) {
    if query == "cd" {
        (true, "")
    } else if let Some(rest) = query.strip_prefix("cd ") {
        (true, rest)
    } else {
        (false, query)
    }
}

/// Split a path expression into the directory to list and the filter
/// for its final segment. A trailing `/` means every segment names a
/// directory. Returns (directory, filter, virtual) where `virtual`
/// reports whether the expression went beyond `quick_open_dir` itself.
fn quick_open_listing(quick_open_dir: &std::path::Path, expr: &str) -> (PathBuf, String, bool) {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn quick_open_fixture() -> (Palette, PathBuf) {
        let root = std::env::temp_dir().join(format!("initialxy-quickopen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src/sub")).unwrap();
        std::fs::write(root.join("src/main.rs"), "").unwrap();
        std::fs::write(root.join("src/lib.rs"), "").unwrap();
        std::fs::write(root.join("README.md"), "").unwrap();
        let mut palette = Palette::new();
        palette.quick_open_dir = root.clone();
        palette.open(PaletteMode::QuickOpen);
        palette.refresh();
        (palette, root)
    }

    #[gtk::test]
    fn quick_open_tab_completes_directory_and_keeps_entry_focus() {
        let (mut palette, root) = quick_open_fixture();
        palette.entry.set_text("sr");
        palette.refresh();
        palette.complete_tab();
        assert_eq!(palette.entry.text().as_str(), "src/");
        assert!(palette.is_visible(), "palette must stay open on Tab");
        // Next segment filters inside src/.
        palette.entry.set_text("src/ma");
        palette.refresh();
        let labels: Vec<&str> = palette.items.iter().map(|i| i.label.as_str()).collect();
        assert!(labels.contains(&"main.rs"), "items: {labels:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[gtk::test]
    fn quick_open_completion_leaves_cursor_at_end_unselected() {
        let (mut palette, root) = quick_open_fixture();
        palette.entry.set_text("sr");
        palette.refresh();
        palette.complete_tab();
        assert_eq!(palette.entry.text().as_str(), "src/");
        palette.entry.grab_focus();
        assert_eq!(
            gtk::prelude::EditableExt::selection_bounds(&palette.entry),
            None,
            "no selection may remain after completion"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[gtk::test]
    fn quick_open_enter_on_directory_extends_path_and_on_file_opens() {
        let (mut palette, root) = quick_open_fixture();
        palette.entry.set_text("src");
        assert_eq!(
            palette.enter_quick_open(),
            None,
            "dir should stay in palette"
        );
        assert_eq!(palette.entry.text().as_str(), "src/");
        palette.entry.set_text("src/main.rs");
        assert_eq!(
            palette.enter_quick_open(),
            Some(PaletteTarget::OpenPath(root.join("src/main.rs")))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[gtk::test]
    fn quick_open_cd_rebases_and_dotdot_navigates() {
        let (mut palette, root) = quick_open_fixture();
        palette.entry.set_text("cd src");
        assert_eq!(palette.enter_quick_open(), None);
        assert_eq!(palette.quick_open_dir, root.join("src"));
        assert_eq!(palette.entry.text().as_str(), "");
        palette.entry.set_text("../README.md");
        assert_eq!(
            palette.enter_quick_open(),
            Some(PaletteTarget::OpenPath(root.join("README.md")))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[gtk::test]
    fn quick_open_cd_persists_across_reopenings() {
        let (mut palette, root) = quick_open_fixture();
        palette.entry.set_text("cd src");
        assert_eq!(palette.enter_quick_open(), None);
        assert_eq!(palette.quick_open_dir, root.join("src"));
        // Reopening Quick Open must not forget the `cd` directory.
        palette.close();
        palette.open(PaletteMode::QuickOpen);
        palette.refresh();
        assert_eq!(palette.quick_open_dir, root.join("src"));
        let labels: Vec<&str> = palette.items.iter().map(|i| i.label.as_str()).collect();
        assert!(labels.contains(&"main.rs"), "items: {labels:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn quick_open_listing_splits_path_expression() {
        let base = PathBuf::from("/home/user/proj");
        assert_eq!(
            quick_open_listing(&base, "src/ma"),
            (base.join("src"), "ma".to_string(), true)
        );
        assert_eq!(
            quick_open_listing(&base, "src/"),
            (base.join("src"), String::new(), true)
        );
        assert_eq!(
            quick_open_listing(&base, "main"),
            (base.clone(), "main".to_string(), false)
        );
        assert_eq!(split_cd("cd src"), (true, "src"));
        assert_eq!(split_cd("src"), (false, "src"));
    }

    #[test]
    fn palette_targets_remain_typed() {
        let path = PathBuf::from("/tmp/example.rs");
        let item = PaletteItem {
            label: "example.rs".into(),
            hint: String::new(),
            target: PaletteTarget::OpenPath(path.clone()),
        };
        assert_eq!(item.target, PaletteTarget::OpenPath(path));
        assert_eq!(
            PaletteItem::action(crate::commands::Action::Find).target,
            PaletteTarget::Action(crate::commands::Action::Find)
        );
    }
}

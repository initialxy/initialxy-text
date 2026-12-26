//! Reusable list-palette UI and its built-in providers.
//!
//! The component owns widgets, query state, selection, and Quick Open's
//! one-level directory location. The host supplies an activation callback and
//! executes the resulting typed target; it does not own palette row state.

use crate::commands::{PaletteItem, PaletteTarget, COMMANDS};
use crate::files::list_dir_entries;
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

        Self {
            blocker,
            container,
            entry,
            rows,
            scroll,
            mode: PaletteMode::Commands,
            items: Vec::new(),
            selected: 0,
            quick_open_dir: PathBuf::from("."),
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

    pub fn query(&self) -> String {
        self.entry.text().to_string()
    }

    pub fn selected_item(&self) -> Option<PaletteItem> {
        self.items.get(self.selected).cloned()
    }

    pub fn open(&mut self, mode: PaletteMode) {
        self.mode = mode;
        self.entry.set_text("");
        self.blocker.set_visible(true);
        self.container.set_visible(true);
    }

    pub fn close(&mut self) {
        self.blocker.set_visible(false);
        self.container.set_visible(false);
    }

    pub fn reset_quick_open(&mut self) {
        self.quick_open_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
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
                if self.quick_open_dir.parent().is_some() && words.is_empty() {
                    self.items.push(PaletteItem {
                        label: "..".into(),
                        hint: String::new(),
                        target: PaletteTarget::ParentDir,
                    });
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
                    format!("Files — {}", self.quick_open_dir.display())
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

    /// Handle Quick Open navigation internally. Returns a target that the host
    /// should close the palette for and execute, or `None` when navigation
    /// stayed inside the palette.
    pub fn activate_target(&mut self, target: PaletteTarget) -> Option<PaletteTarget> {
        if self.mode == PaletteMode::QuickOpen {
            match &target {
                PaletteTarget::ParentDir => {
                    if let Some(parent) = self.quick_open_dir.parent() {
                        self.quick_open_dir = parent.to_path_buf();
                        self.entry.set_text("");
                        self.refresh();
                    }
                    return None;
                }
                PaletteTarget::NavigateDir(path) => {
                    self.quick_open_dir = path.clone();
                    self.entry.set_text("");
                    self.refresh();
                    return None;
                }
                _ => {}
            }
        }
        self.close();
        Some(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

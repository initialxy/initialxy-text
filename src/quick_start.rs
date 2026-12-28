//! The empty-workspace quick-start guide.
//!
//! This is deliberately a small, non-interactive view: the guide is a
//! visual reminder of the existing bindings, not a second command
//! dispatcher. Each cell has a plain label and native keycap widgets;
//! colors and surfaces come from the system GTK theme.

use crate::commands::Action;
use gtk::prelude::*;
use gtk4 as gtk;

struct GuideCommand {
    label: &'static str,
    action: Action,
}

/// Commands shown in the empty workspace, in row-major order. Shortcuts
/// come from the typed command registry; these are reminders, not
/// additional actions.
const GUIDE_COMMANDS: &[GuideCommand] = &[
    GuideCommand {
        label: "Command Palette",
        action: Action::CommandPalette,
    },
    GuideCommand {
        label: "Quick Open",
        action: Action::QuickOpen,
    },
    GuideCommand {
        label: "Markdown Preview",
        action: Action::Preview,
    },
    GuideCommand {
        label: "Split Right",
        action: Action::MoveRight,
    },
    GuideCommand {
        label: "New Tab",
        action: Action::NewTab,
    },
    GuideCommand {
        label: "Close Tab",
        action: Action::CloseTab,
    },
];

/// Build the centered two-column guide.
///
/// The returned grid is center-aligned so its parent can center it
/// without stretching the command rows across the whole window.
pub fn new() -> gtk::Grid {
    let grid = gtk::Grid::new();
    grid.add_css_class("quick-start");
    grid.set_column_spacing(56);
    grid.set_row_spacing(20);
    grid.set_column_homogeneous(true);
    grid.set_halign(gtk::Align::Center);
    grid.set_valign(gtk::Align::Center);

    for (index, guide_command) in GUIDE_COMMANDS.iter().enumerate() {
        let command = gtk::Box::new(gtk::Orientation::Horizontal, 18);
        command.set_hexpand(true);

        let label = gtk::Label::new(Some(guide_command.label));
        label.add_css_class("quick-start-label");
        label.set_halign(gtk::Align::Start);
        label.set_hexpand(true);
        command.append(&label);
        let shortcut = guide_command
            .action
            .definition()
            .expect("quick-start commands must have metadata")
            .shortcut;
        command.append(&shortcut_widget(shortcut));

        grid.attach(&command, (index % 2) as i32, (index / 2) as i32, 1, 1);
    }
    grid
}

fn shortcut_widget(shortcut: &str) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    row.add_css_class("quick-start-shortcut");
    row.set_halign(gtk::Align::End);
    row.set_valign(gtk::Align::Center);

    let mut keys = shortcut.split('+').peekable();
    while let Some(key) = keys.next() {
        let key_label = gtk::Label::new(Some(key));
        key_label.add_css_class("quick-start-key");
        row.append(&key_label);
        if keys.peek().is_some() {
            let plus = gtk::Label::new(Some("+"));
            plus.add_css_class("quick-start-plus");
            row.append(&plus);
        }
    }
    row
}

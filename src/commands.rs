//! Typed application actions and their palette metadata.
//!
//! Commands are data, while the host remains responsible for executing them.
//! Keeping the action type in one place prevents palette entries and keyboard
//! handling from drifting into separate string-based dispatch systems.

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Action {
    NewTab,
    OpenFile,
    Save,
    SaveAs,
    SaveAll,
    CloseTab,
    CloseAllPane,
    Quit,
    NextTab,
    PreviousTab,
    FocusLeft,
    FocusRight,
    FocusUp,
    FocusDown,
    MoveLeft,
    MoveRight,
    MoveUp,
    MoveDown,
    Find,
    Replace,
    GoToLine,
    DeleteLine,
    FormatJson,
    JoinLines,
    SortLinesAsc,
    SortLinesDesc,
    MoveLineUp,
    MoveLineDown,
    ToggleComment,
    SelectNext,
    Preview,
    PreviewSide,
    ToggleWrap,
    OpenConfig,
    QuickOpen,
    SetLanguage,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Fullscreen,
    Undo,
    Redo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandDef {
    pub action: Action,
    pub name: &'static str,
    pub shortcut: &'static str,
}

pub const COMMANDS: &[CommandDef] = &[
    CommandDef {
        action: Action::NewTab,
        name: "File: New Tab",
        shortcut: "Ctrl+N",
    },
    CommandDef {
        action: Action::OpenFile,
        name: "File: Open File…",
        shortcut: "Ctrl+O",
    },
    CommandDef {
        action: Action::Save,
        name: "File: Save",
        shortcut: "Ctrl+S",
    },
    CommandDef {
        action: Action::SaveAs,
        name: "File: Save As…",
        shortcut: "Ctrl+Shift+S",
    },
    CommandDef {
        action: Action::SaveAll,
        name: "File: Save All",
        shortcut: "Ctrl+K Ctrl+S",
    },
    CommandDef {
        action: Action::CloseTab,
        name: "File: Close Tab",
        shortcut: "Ctrl+W",
    },
    CommandDef {
        action: Action::CloseAllPane,
        name: "File: Close All Tabs in Pane",
        shortcut: "Ctrl+K Ctrl+W",
    },
    CommandDef {
        action: Action::Quit,
        name: "File: Quit",
        shortcut: "Ctrl+Q",
    },
    CommandDef {
        action: Action::NextTab,
        name: "Tab: Next Tab",
        shortcut: "Ctrl+Tab",
    },
    CommandDef {
        action: Action::PreviousTab,
        name: "Tab: Previous Tab",
        shortcut: "Ctrl+Shift+Tab",
    },
    CommandDef {
        action: Action::FocusLeft,
        name: "View: Focus Pane Left",
        shortcut: "Ctrl+K Ctrl+←",
    },
    CommandDef {
        action: Action::FocusRight,
        name: "View: Focus Pane Right",
        shortcut: "Ctrl+K Ctrl+→",
    },
    CommandDef {
        action: Action::FocusUp,
        name: "View: Focus Pane Up",
        shortcut: "Ctrl+K Ctrl+↑",
    },
    CommandDef {
        action: Action::FocusDown,
        name: "View: Focus Pane Down",
        shortcut: "Ctrl+K Ctrl+↓",
    },
    CommandDef {
        action: Action::MoveLeft,
        name: "View: Move Tab to Left Split",
        shortcut: "Ctrl+Shift+←",
    },
    CommandDef {
        action: Action::MoveRight,
        name: "View: Move Tab to Right Split",
        shortcut: "Ctrl+Shift+→",
    },
    CommandDef {
        action: Action::MoveUp,
        name: "View: Move Tab to Up Split",
        shortcut: "Ctrl+Shift+↑",
    },
    CommandDef {
        action: Action::MoveDown,
        name: "View: Move Tab to Down Split",
        shortcut: "Ctrl+Shift+↓",
    },
    CommandDef {
        action: Action::Find,
        name: "Find: Find",
        shortcut: "Ctrl+F",
    },
    CommandDef {
        action: Action::Replace,
        name: "Find: Replace",
        shortcut: "Ctrl+H",
    },
    CommandDef {
        action: Action::GoToLine,
        name: "Go to Line…",
        shortcut: "Ctrl+G",
    },
    CommandDef {
        action: Action::DeleteLine,
        name: "Edit: Delete Line",
        shortcut: "Ctrl+Shift+K",
    },
    CommandDef {
        action: Action::FormatJson,
        name: "Edit: Format JSON Document",
        shortcut: "Shift+Alt+F",
    },
    CommandDef {
        action: Action::JoinLines,
        name: "Edit: Join Lines",
        shortcut: "Ctrl+J",
    },
    CommandDef {
        action: Action::SortLinesAsc,
        name: "Edit: Sort Lines Ascending",
        shortcut: "",
    },
    CommandDef {
        action: Action::SortLinesDesc,
        name: "Edit: Sort Lines Descending",
        shortcut: "",
    },
    CommandDef {
        action: Action::MoveLineUp,
        name: "Edit: Move Line Up",
        shortcut: "Alt+↑",
    },
    CommandDef {
        action: Action::MoveLineDown,
        name: "Edit: Move Line Down",
        shortcut: "Alt+↓",
    },
    CommandDef {
        action: Action::ToggleComment,
        name: "Edit: Toggle Comment",
        shortcut: "Ctrl+/",
    },
    CommandDef {
        action: Action::SelectNext,
        name: "Edit: Select Next Occurrence",
        shortcut: "Ctrl+D",
    },
    CommandDef {
        action: Action::Preview,
        name: "Markdown: Open Preview",
        shortcut: "Ctrl+Shift+V",
    },
    CommandDef {
        action: Action::PreviewSide,
        name: "Markdown: Open Preview to the Side",
        shortcut: "Ctrl+K V",
    },
    CommandDef {
        action: Action::ToggleWrap,
        name: "View: Toggle Line Wrap",
        shortcut: "Alt+Z",
    },
    CommandDef {
        action: Action::OpenConfig,
        name: "Preferences: Open Config File",
        shortcut: "",
    },
    CommandDef {
        action: Action::QuickOpen,
        name: "File: Quick Open…",
        shortcut: "Ctrl+P",
    },
    CommandDef {
        action: Action::SetLanguage,
        name: "File: Set Language…",
        shortcut: "",
    },
    CommandDef {
        action: Action::ZoomIn,
        name: "View: Zoom In",
        shortcut: "Ctrl+=",
    },
    CommandDef {
        action: Action::ZoomOut,
        name: "View: Zoom Out",
        shortcut: "Ctrl+-",
    },
    CommandDef {
        action: Action::ZoomReset,
        name: "View: Reset Zoom",
        shortcut: "Ctrl+0",
    },
    CommandDef {
        action: Action::Fullscreen,
        name: "View: Toggle Fullscreen",
        shortcut: "F11",
    },
];

impl Action {
    pub fn definition(self) -> Option<&'static CommandDef> {
        COMMANDS.iter().find(|command| command.action == self)
    }
}

/// A typed destination for a palette row. Dynamic rows no longer need to
/// encode paths or language IDs into dispatch strings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaletteTarget {
    Action(Action),
    OpenPath(PathBuf),
    NavigateDir(PathBuf),
    ParentDir,
    SetLanguage(Option<String>),
    GoToLine,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteItem {
    pub label: String,
    pub hint: String,
    pub target: PaletteTarget,
}

impl PaletteItem {
    pub fn action(action: Action) -> Self {
        let command = action
            .definition()
            .expect("action must have command metadata");
        Self {
            label: command.name.to_string(),
            hint: command.shortcut.to_string(),
            target: PaletteTarget::Action(action),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn command_actions_are_unique_and_have_metadata() {
        let actions: HashSet<_> = COMMANDS.iter().map(|command| command.action).collect();
        assert_eq!(actions.len(), COMMANDS.len());
        for command in COMMANDS {
            assert_eq!(command.action.definition(), Some(command));
            assert!(!command.name.is_empty());
        }
    }

    #[test]
    fn palette_action_items_use_the_registry() {
        let item = PaletteItem::action(Action::Find);
        assert_eq!(item.target, PaletteTarget::Action(Action::Find));
        assert_eq!(item.label, "Find: Find");
        assert_eq!(item.hint, "Ctrl+F");
    }
}

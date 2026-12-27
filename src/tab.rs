//! Tab identity and the editor/preview tab variants.
//!
//! The workspace model stores only `TabId`s. This module owns the GTK-backed
//! tab entries so the pure pane tree does not depend on widgets.

use crate::editor::EditorTab;
use crate::preview_view::PreviewTab;
use gtk::prelude::*;
use gtk4 as gtk;
use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TabId(pub u64);

impl fmt::Display for TabId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone)]
pub enum TabKind {
    Editor(Rc<RefCell<EditorTab>>),
    Preview(Rc<RefCell<PreviewTab>>),
}

#[derive(Clone)]
pub struct TabEntry {
    pub kind: TabKind,
    pub uid: TabId,
}

impl TabEntry {
    pub fn widget(&self) -> gtk::Widget {
        match &self.kind {
            TabKind::Editor(editor) => editor.borrow().container.clone().upcast(),
            TabKind::Preview(preview) => preview.borrow().container.clone().upcast(),
        }
    }

    pub fn title(&self) -> String {
        match &self.kind {
            TabKind::Editor(editor) => editor.borrow().title(),
            TabKind::Preview(preview) => preview.borrow().title(),
        }
    }

    /// Let a preview refresh anchored child layout after a pane move.
    pub fn sync_preview_tables(&self) {
        if let TabKind::Preview(preview) = &self.kind {
            preview.borrow().sync_table_widths();
        }
    }

    pub fn is_dirty(&self) -> bool {
        matches!(&self.kind, TabKind::Editor(editor) if editor.borrow().dirty)
    }

    pub fn editor(&self) -> Option<Rc<RefCell<EditorTab>>> {
        if let TabKind::Editor(editor) = &self.kind {
            Some(editor.clone())
        } else {
            None
        }
    }
}

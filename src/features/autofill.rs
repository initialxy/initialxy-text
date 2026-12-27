//! Debounced auto-fill worker state and result application.

use crate::editor::EditorTab;
use crate::tab::TabId;
use crate::worker::{Generation, Job, Worker, WorkerResult};
use gtk4 as gtk;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GhostKey {
    Handled,
    FallThrough,
    NotHandled,
}

pub struct AutofillController {
    generation: Arc<AtomicU64>,
}

impl AutofillController {
    pub fn new() -> Self {
        Self {
            generation: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Invalidate the previous debounce/result before scheduling a new one.
    pub fn invalidate(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Schedule a debounce callback with generation-based invalidation.
    /// The callback runs on the main context and never touches GTK off-thread.
    pub fn schedule<F>(&self, callback: F)
    where
        F: FnOnce() + 'static,
    {
        let counter = self.generation.clone();
        let generation = self.invalidate();
        glib::timeout_add_local_once(Duration::from_millis(300), move || {
            if counter.load(Ordering::SeqCst) == generation {
                callback();
            }
        });
    }

    /// Take a fresh immutable snapshot and submit one bounded suggestion job.
    pub fn submit(&self, editor: &EditorTab, tab_id: TabId, min_length: usize, worker: &Worker) {
        let generation = self.invalidate();
        worker.submit(Job::Autofill {
            gen: Generation::new(self.generation.clone(), generation),
            tab_uid: tab_id,
            text: Arc::from(editor.text()),
            cursor: editor.cursor_offset(),
            min_length,
        });
    }

    /// Decide whether a key accepts, dismisses, or passes through a ghost.
    pub fn handle_key(
        &self,
        keyval: gtk::gdk::Key,
        ctrl: bool,
        alt: bool,
        editor: &mut EditorTab,
    ) -> GhostKey {
        if editor.ghost.is_none() {
            return GhostKey::NotHandled;
        }
        if !ctrl && !alt && keyval == gtk::gdk::Key::Tab {
            editor.accept_ghost();
            return GhostKey::Handled;
        }
        if !ctrl && !alt && keyval == gtk::gdk::Key::Escape {
            editor.dismiss_ghost();
            return GhostKey::Handled;
        }
        if !ctrl && !alt {
            editor.dismiss_ghost();
            return GhostKey::FallThrough;
        }
        GhostKey::NotHandled
    }

    /// Apply only a current result for the focused tab at the same cursor.
    pub fn apply(&self, result: WorkerResult, editor: &mut EditorTab, focused_tab: TabId) -> bool {
        let WorkerResult::Autofill {
            generation,
            tab_uid,
            cursor,
            suggestion,
        } = result
        else {
            return false;
        };
        if generation != self.generation.load(Ordering::SeqCst)
            || focused_tab != tab_uid
            || editor.cursor_offset() != cursor
        {
            return false;
        }
        let Some(suffix) = suggestion else {
            return false;
        };
        editor.insert_ghost(cursor, &suffix)
    }
}
impl Default for AutofillController {
    fn default() -> Self {
        Self::new()
    }
}

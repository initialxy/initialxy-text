//! Debounced Markdown spell-check state and main-thread tag application.
//!
//! Dictionary/FFI details live in `spellcheck_native`; this controller only
//! owns per-tab generation state and immutable worker snapshots.

use crate::editor::EditorTab;
use crate::features::Debouncer;
use crate::tab::TabId;
use crate::worker::{Generation, Job, Worker, WorkerResult};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::Arc;

pub struct SpellcheckController {
    // A single controller can service independent open tabs without one
    // tab's keystrokes invalidating another tab's pending check.
    debouncers: RefCell<BTreeMap<TabId, Debouncer>>,
    /// Revision most recently submitted for each tab. This suppresses a
    /// duplicate debounce request emitted by the same load/set_text cycle.
    submitted: RefCell<BTreeMap<TabId, u64>>,
}

impl SpellcheckController {
    pub fn new() -> Self {
        Self {
            debouncers: RefCell::new(BTreeMap::new()),
            submitted: RefCell::new(BTreeMap::new()),
        }
    }

    fn debouncer(&self, tab_id: TabId) -> Debouncer {
        self.debouncers
            .borrow_mut()
            .entry(tab_id)
            .or_default()
            .clone()
    }

    /// Arm a generation-checked debounce for one open tab.
    pub fn schedule<F>(&self, tab_id: TabId, callback: F)
    where
        F: FnOnce() + 'static,
    {
        self.debouncer(tab_id).schedule(callback);
    }

    /// Invalidate both a pending timer and any already-submitted job.
    pub fn invalidate(&self, tab_id: TabId) -> u64 {
        self.submitted.borrow_mut().remove(&tab_id);
        self.debouncer(tab_id).invalidate()
    }

    pub(crate) fn has_submitted_revision(&self, tab_id: TabId, revision: u64) -> bool {
        self.submitted.borrow().get(&tab_id) == Some(&revision)
    }

    /// Invalidate and release per-tab state when the tab closes, including
    /// any already queued worker job.
    pub fn forget(&self, tab_id: TabId) {
        self.invalidate(tab_id);
        self.debouncers.borrow_mut().remove(&tab_id);
        self.submitted.borrow_mut().remove(&tab_id);
    }

    /// Submit one immutable full-document snapshot. The editor revision is
    /// carried separately from the controller generation so edits and loads
    /// reject stale results even if no newer spellcheck job was submitted.
    pub fn submit(&self, editor: &EditorTab, tab_id: TabId, worker: &Worker) {
        let (counter, generation) = self.debouncer(tab_id).next();
        let document_counter = editor.document_revision_counter();
        let document_revision = editor.document_revision();
        self.submitted
            .borrow_mut()
            .insert(tab_id, document_revision);
        worker.submit(Job::Spellcheck {
            gen: Generation::new(counter, generation),
            document_generation: Generation::new(document_counter, document_revision),
            tab_uid: tab_id,
            text: Arc::from(editor.feature_snapshot()),
        });
    }

    /// Apply only a result belonging to this tab, generation, and document
    /// revision. Dictionary errors intentionally clear markers and remain
    /// non-modal; the next request can retry if the environment changes.
    pub fn apply(&self, result: WorkerResult, editor: &mut EditorTab, tab_id: TabId) -> bool {
        let WorkerResult::Spellcheck {
            generation,
            document_revision,
            tab_uid,
            outcome,
        } = result
        else {
            return false;
        };
        if tab_uid != tab_id || editor.document_revision() != document_revision {
            return false;
        }
        let current = self
            .debouncers
            .borrow()
            .get(&tab_id)
            .is_some_and(|debouncer| debouncer.is_current(generation));
        if !current {
            return false;
        }
        match outcome {
            Ok(ranges) => editor.set_spellcheck_ranges(&ranges),
            Err(_) => editor.clear_spellcheck(),
        }
        true
    }
}

impl Default for SpellcheckController {
    fn default() -> Self {
        Self::new()
    }
}

//! Markdown preview worker state and result routing.

use crate::preview::{self, PreviewTab};
use crate::tab::{TabEntry, TabId, TabKind};
use crate::worker::{Generation, Job, Worker, WorkerResult};
use crate::workspace::{LeafId, Workspace};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub struct PreviewController {
    generation: Arc<AtomicU64>,
}

impl PreviewController {
    pub fn new() -> Self {
        Self {
            generation: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn invalidate(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Find an existing preview for a source without changing focus or tabs.
    pub fn locate(
        &self,
        tabs: &BTreeMap<TabId, TabEntry>,
        workspace: &Workspace,
        source_path: &Path,
    ) -> Option<(LeafId, usize)> {
        workspace.all_leaves().into_iter().find_map(|leaf_id| {
            let leaf = workspace.leaf(leaf_id)?;
            leaf.tabs.iter().enumerate().find_map(|(index, tab_id)| {
                let tab = tabs.get(tab_id)?;
                let TabKind::Preview(preview) = &tab.kind else {
                    return None;
                };
                (preview.borrow().source_path == source_path).then_some((leaf_id, index))
            })
        })
    }

    /// Build a preview tab and perform the existing initial main-thread render.
    pub fn create_tab(
        &self,
        source_path: PathBuf,
        text: &str,
        workspace: &mut Workspace,
    ) -> TabEntry {
        let preview = PreviewTab::new(source_path);
        preview::render(&preview, text);
        let uid = workspace.allocate_tab_id();
        TabEntry {
            kind: TabKind::Preview(Rc::new(RefCell::new(preview))),
            uid,
        }
    }

    /// Schedule a debounce callback with generation-based invalidation.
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

    /// Submit a parse job for the source's preview tabs. The worker
    /// coalesces pending preview jobs, so only the latest snapshot survives.
    pub fn submit(&self, editor: &crate::editor::EditorTab, worker: &Worker) {
        let Some(source_path) = editor.path.clone() else {
            return;
        };
        let generation = self.invalidate();
        worker.submit(Job::Preview {
            gen: Generation::new(self.generation.clone(), generation),
            source_path,
            text: Arc::from(editor.text()),
        });
    }

    /// Apply a result only to preview tabs for the matching source path.
    pub fn apply(&self, result: WorkerResult, tabs: &BTreeMap<TabId, TabEntry>) -> bool {
        let WorkerResult::Preview {
            generation,
            source_path,
            ops,
        } = result
        else {
            return false;
        };
        if generation != self.generation.load(Ordering::SeqCst) {
            return false;
        }
        let mut applied = false;
        for tab in tabs.values() {
            let TabKind::Preview(preview_tab) = &tab.kind else {
                continue;
            };
            if preview_tab.borrow().source_path == source_path {
                preview::apply(&preview_tab.borrow(), &ops);
                applied = true;
            }
        }
        applied
    }
}

//! Markdown preview worker state and result routing.

use crate::preview_view::{self, PreviewTab};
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

    #[cfg(test)]
    pub fn generation_value(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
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

    /// Build an empty preview tab. The app submits the initial snapshot after
    /// attaching the tab so worker results cannot arrive before it is visible.
    pub fn create_tab(
        &self,
        source_path: PathBuf,
        workspace: &mut Workspace,
        body_size: f64,
    ) -> TabEntry {
        let preview = PreviewTab::new(source_path, body_size);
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
            text: Arc::from(editor.document_text()),
        });
    }

    /// Apply a result only to preview tabs for the matching source path.
    pub fn apply(
        &self,
        result: WorkerResult,
        tabs: &BTreeMap<TabId, TabEntry>,
        expected_source: &Path,
    ) -> bool {
        let WorkerResult::Preview {
            generation,
            source_path: result_source,
            ops,
        } = result
        else {
            return false;
        };
        if generation != self.generation.load(Ordering::SeqCst)
            || result_source.as_path() != expected_source
        {
            return false;
        }
        let mut applied = false;
        for tab in tabs.values() {
            let TabKind::Preview(preview_tab) = &tab.kind else {
                continue;
            };
            if preview_tab.borrow().source_path.as_path() == expected_source {
                preview_view::apply(&preview_tab.borrow(), &ops);
                applied = true;
            }
        }
        applied
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::RenderOp;
    use gtk4 as gtk;
    use gtk4::prelude::*;

    #[gtk::test]
    fn locate_and_apply_are_source_scoped() {
        let controller = PreviewController::new();
        let mut workspace = Workspace::new();
        let leaf = workspace.create_leaf();
        workspace.attach_root(leaf);
        let source = PathBuf::from("/tmp/a.md");
        let entry = controller.create_tab(source.clone(), &mut workspace, 13.0);
        let uid = entry.uid;
        workspace.add_tab(leaf, uid);
        let mut tabs = BTreeMap::new();
        tabs.insert(uid, entry);
        let TabKind::Preview(preview) = &tabs.get(&uid).unwrap().kind else {
            panic!("expected preview tab");
        };
        {
            let preview = preview.borrow();
            assert!(preview.loading.get());
            let start = preview.buffer.start_iter();
            let end = preview.buffer.end_iter();
            assert_eq!(preview.buffer.text(&start, &end, false), "");
        }

        assert_eq!(
            controller.locate(&tabs, &workspace, &source),
            Some((leaf, 0))
        );
        assert_eq!(
            controller.locate(&tabs, &workspace, Path::new("/tmp/b.md")),
            None
        );

        let generation = controller.invalidate();
        let result = WorkerResult::Preview {
            generation,
            source_path: source.clone(),
            ops: vec![RenderOp::Text {
                text: "new".into(),
                tags: vec!["body".into()],
            }],
        };
        assert!(controller.apply(result, &tabs, &source));
        let TabKind::Preview(preview) = &tabs.get(&uid).unwrap().kind else {
            panic!("expected preview tab");
        };
        let preview = preview.borrow();
        let start = preview.buffer.start_iter();
        let end = preview.buffer.end_iter();
        assert_eq!(preview.buffer.text(&start, &end, false), "new");
        assert!(!preview.loading.get());

        let wrong_source = WorkerResult::Preview {
            generation,
            source_path: PathBuf::from("/tmp/b.md"),
            ops: Vec::new(),
        };
        assert!(!controller.apply(wrong_source, &tabs, &source));
    }
}

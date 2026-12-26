//! Markdown preview worker state and result routing.

use crate::preview_view::{self, PreviewTab};
use crate::tab::{TabEntry, TabId, TabKind};
use crate::worker::{Generation, Job, Worker, WorkerResult};
use crate::workspace::{LeafId, Workspace};
use gtk4 as gtk;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub struct PreviewController {
    /// Main-thread request state, keyed by source. Each counter is
    /// shared with the worker so jobs for different sources remain
    /// independent while stale results are still rejected.
    sources: RefCell<BTreeMap<PathBuf, Arc<AtomicU64>>>,
    /// One display-wide stylesheet provider shared by all preview tabs.
    /// Initialized lazily so constructing the pure controller does not require GTK.
    preview_css_provider: RefCell<Option<gtk::CssProvider>>,
    /// One table-padding provider shared by all preview tabs. Editor zoom is
    /// global, so updating this provider updates every anchored table together.
    table_css_provider: RefCell<Option<gtk::CssProvider>>,
}

impl PreviewController {
    pub fn new() -> Self {
        Self {
            sources: RefCell::new(BTreeMap::new()),
            preview_css_provider: RefCell::new(None),
            table_css_provider: RefCell::new(None),
        }
    }

    fn shared_css_provider(&self) -> gtk::CssProvider {
        if self.preview_css_provider.borrow().is_none() {
            let provider = crate::preview_view::new_preview_css_provider();
            *self.preview_css_provider.borrow_mut() = Some(provider);
        }
        self.preview_css_provider
            .borrow()
            .as_ref()
            .expect("preview CSS provider initialized")
            .clone()
    }

    fn shared_table_css_provider(&self) -> gtk::CssProvider {
        if self.table_css_provider.borrow().is_none() {
            *self.table_css_provider.borrow_mut() = Some(gtk::CssProvider::new());
        }
        self.table_css_provider
            .borrow()
            .as_ref()
            .expect("table CSS provider initialized")
            .clone()
    }

    fn generation_counter(&self, source_path: &Path) -> Arc<AtomicU64> {
        self.sources
            .borrow_mut()
            .entry(source_path.to_path_buf())
            .or_insert_with(|| Arc::new(AtomicU64::new(0)))
            .clone()
    }

    fn next_generation(&self, source_path: &Path) -> (Arc<AtomicU64>, u64) {
        let counter = self.generation_counter(source_path);
        let generation = counter.fetch_add(1, Ordering::SeqCst) + 1;
        (counter, generation)
    }

    #[cfg(test)]
    pub fn invalidate(&self, source_path: &Path) -> u64 {
        self.next_generation(source_path).1
    }

    #[cfg(test)]
    pub fn generation_value(&self, source_path: &Path) -> u64 {
        self.sources
            .borrow()
            .get(source_path)
            .map(|counter| counter.load(Ordering::SeqCst))
            .unwrap_or(0)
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
        let preview = PreviewTab::new_with_css_provider(
            source_path,
            body_size,
            self.shared_css_provider(),
            self.shared_table_css_provider(),
        );
        let uid = workspace.allocate_tab_id();
        TabEntry {
            kind: TabKind::Preview(Rc::new(RefCell::new(preview))),
            uid,
        }
    }

    /// Schedule a debounce callback for one source. A newer request for
    /// the same source invalidates the timer; other sources are unaffected.
    pub fn schedule<F>(&self, source_path: PathBuf, callback: F)
    where
        F: FnOnce() + 'static,
    {
        let (counter, generation) = self.next_generation(&source_path);
        glib::timeout_add_local_once(Duration::from_millis(300), move || {
            if counter.load(Ordering::SeqCst) == generation {
                callback();
            }
        });
    }

    /// Submit a parse job for the source's preview tabs. The app checks
    /// that a preview subscriber exists; the worker coalesces only
    /// pending jobs for this same source.
    pub fn submit(&self, editor: &crate::editor::EditorTab, worker: &Worker) {
        let Some(source_path) = editor.path.clone() else {
            return;
        };
        if !crate::language::is_markdown(Some(&source_path)) {
            return;
        }
        let (counter, generation) = self.next_generation(&source_path);
        worker.submit(Job::Preview {
            gen: Generation::new(counter, generation),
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
            batch,
        } = result
        else {
            return false;
        };
        let current_generation = self
            .sources
            .borrow()
            .get(result_source.as_path())
            .map(|counter| counter.load(Ordering::SeqCst));
        if current_generation != Some(generation) || result_source.as_path() != expected_source {
            return false;
        }
        let mut applied = false;
        for tab in tabs.values() {
            let TabKind::Preview(preview_tab) = &tab.kind else {
                continue;
            };
            if preview_tab.borrow().source_path.as_path() == expected_source {
                preview_view::apply(&preview_tab.borrow(), &batch);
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

    #[test]
    fn generations_are_independent_per_source() {
        let controller = PreviewController::new();
        let a = Path::new("/tmp/a.md");
        let b = Path::new("/tmp/b.md");
        let a_generation = controller.invalidate(a);
        let b_generation = controller.invalidate(b);
        controller.invalidate(a);
        assert!(controller.generation_value(a) > a_generation);
        assert_eq!(controller.generation_value(b), b_generation);
    }

    #[gtk::test]
    fn preview_css_providers_are_shared_lazily() {
        let controller = PreviewController::new();
        assert!(controller.preview_css_provider.borrow().is_none());
        assert!(controller.table_css_provider.borrow().is_none());
        let first = controller.shared_css_provider();
        let second = controller.shared_css_provider();
        assert_eq!(first, second);
        let first = controller.shared_table_css_provider();
        let second = controller.shared_table_css_provider();
        assert_eq!(first, second);
    }

    #[gtk::test]
    #[allow(deprecated)]
    fn shared_table_provider_updates_existing_tabs() {
        let controller = PreviewController::new();
        let mut workspace = Workspace::new();
        let first = controller.create_tab(PathBuf::from("/tmp/a.md"), &mut workspace, 13.0);
        let second = controller.create_tab(PathBuf::from("/tmp/b.md"), &mut workspace, 13.0);
        let TabKind::Preview(first_preview) = &first.kind else {
            panic!("expected first preview");
        };
        let TabKind::Preview(second_preview) = &second.kind else {
            panic!("expected second preview");
        };
        let markdown = "| A | B |\n|---|---|\n| one | two |\n";
        crate::preview_view::render(&first_preview.borrow(), markdown);
        crate::preview_view::render(&second_preview.borrow(), markdown);
        let first_label = {
            let preview = first_preview.borrow();
            let grids = preview.table_grids.borrow();
            grids[0]
                .first_child()
                .unwrap()
                .downcast::<gtk::Label>()
                .unwrap()
        };
        let second_label = {
            let preview = second_preview.borrow();
            let grids = preview.table_grids.borrow();
            grids[0]
                .first_child()
                .unwrap()
                .downcast::<gtk::Label>()
                .unwrap()
        };
        assert_eq!(first_label.style_context().padding().top() as i32, 6);
        assert_eq!(second_label.style_context().padding().top() as i32, 6);

        first_preview.borrow().set_body_size(18.0);
        for _ in 0..20 {
            glib::MainContext::default().iteration(false);
        }
        assert_eq!(first_label.style_context().padding().top() as i32, 8);
        assert_eq!(second_label.style_context().padding().top() as i32, 8);
    }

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

        let generation = controller.invalidate(&source);
        let result = WorkerResult::Preview {
            generation,
            source_path: source.clone(),
            batch: crate::preview::RenderBatch::from_ops(vec![RenderOp::Text {
                text: "new".into(),
                tags: vec!["body".into()],
            }]),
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

        // Invalidating another source must not stale this result.
        controller.invalidate(Path::new("/tmp/b.md"));
        let independent = WorkerResult::Preview {
            generation,
            source_path: source.clone(),
            batch: crate::preview::RenderBatch::from_ops(Vec::new()),
        };
        assert!(controller.apply(independent, &tabs, &source));

        // A newer request for the same source does stale it.
        controller.invalidate(&source);
        let stale = WorkerResult::Preview {
            generation,
            source_path: source.clone(),
            batch: crate::preview::RenderBatch::from_ops(Vec::new()),
        };
        assert!(!controller.apply(stale, &tabs, &source));

        let wrong_source = WorkerResult::Preview {
            generation,
            source_path: PathBuf::from("/tmp/b.md"),
            batch: crate::preview::RenderBatch::from_ops(Vec::new()),
        };
        assert!(!controller.apply(wrong_source, &tabs, &source));
    }
}

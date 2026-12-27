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

    pub fn shared_css_provider(&self) -> gtk::CssProvider {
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

    pub fn shared_table_css_provider(&self) -> gtk::CssProvider {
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

    /// Drop a source's generation counter once no preview tab for it
    /// remains. A pending worker job for the source is then rejected
    /// by the generation check in `apply`, as designed.
    pub fn forget_source(&self, source_path: &Path) {
        self.sources.borrow_mut().remove(source_path);
    }

    pub fn invalidate(&self, source_path: &Path) -> u64 {
        self.next_generation(source_path).1
    }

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
        glib::timeout_add_local_once(crate::features::DEBOUNCE, move || {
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
impl Default for PreviewController {
    fn default() -> Self {
        Self::new()
    }
}

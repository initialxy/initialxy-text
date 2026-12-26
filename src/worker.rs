//! Single background worker thread: the app's only off-main-thread
//! compute path. The main thread submits owned, `Send` jobs (immutable
//! `Arc<str>` snapshots, patterns, paths); the worker computes plain
//! data and sends results through an application-owned futures channel.
//! GTK objects are never touched off-thread.
//!
//! Queue: `Mutex<VecDeque<Job>>` + `Condvar` (not `mpsc`), so a new
//! job of a latest-wins kind replaces a pending job with the same
//! destination — Find by pane, Autofill by tab, Preview by source path —
//! so only the latest relevant snapshot survives.
//! Discrete actions (ReplaceAll, Load) are never
//! coalesced. Queue bookkeeping is the only shared mutable state;
//! document data is never shared.
//!
//! Staleness: every generation-tracked job carries a generation and
//! an `Arc<AtomicU64>` counter. A job whose generation is no longer
//! current is discarded before computing, and again when its result
//! is applied on the main thread. All jobs are short and bounded by
//! design — no chunking, no priority queues (see docs/REQUIREMENTS.md §1).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use crate::find::Search;
use crate::tab::TabId;
use crate::workspace::LeafId;
use futures_channel::mpsc::UnboundedSender;

#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum JobKind {
    Find,
    ReplaceAll,
    Autofill,
    Preview,
    Load,
}

/// A job's generation stamp: the value submitted plus the shared
/// counter it was drawn from. Current iff no newer job bumped it.
#[derive(Clone, Debug)]
pub struct Generation {
    pub value: u64,
    pub counter: Arc<AtomicU64>,
}
impl Generation {
    pub fn new(counter: Arc<AtomicU64>, value: u64) -> Self {
        Self { value, counter }
    }
    pub fn is_current(&self) -> bool {
        self.value == self.counter.load(Ordering::SeqCst)
    }
}

pub enum Job {
    Find {
        gen: Generation,
        leaf_id: LeafId,
        tab_uid: TabId,
        text: Arc<str>,
        search: Search,
    },
    ReplaceAll {
        gen: Generation,
        document_generation: Generation,
        leaf_id: LeafId,
        tab_uid: TabId,
        text: Arc<str>,
        search: Search,
        template: String,
    },
    Autofill {
        gen: Generation,
        tab_uid: TabId,
        text: Arc<str>,
        cursor: usize,
        min_length: usize,
    },
    Preview {
        gen: Generation,
        source_path: std::path::PathBuf,
        text: Arc<str>,
    },
    Load {
        uid: TabId,
        path: std::path::PathBuf,
    },
}

impl Job {
    #[cfg(test)]
    fn kind(&self) -> JobKind {
        match self {
            Job::Find { .. } => JobKind::Find,
            Job::ReplaceAll { .. } => JobKind::ReplaceAll,
            Job::Autofill { .. } => JobKind::Autofill,
            Job::Preview { .. } => JobKind::Preview,
            Job::Load { .. } => JobKind::Load,
        }
    }

    /// Latest-wins work is coalesced within its destination. Finds in
    /// separate panes and previews for separate sources must both
    /// survive. Discrete actions are never coalesced.
    fn coalesces_with(&self, pending: &Job) -> bool {
        match (self, pending) {
            (Job::Find { leaf_id: a, .. }, Job::Find { leaf_id: b, .. }) => a == b,
            (Job::Autofill { tab_uid: a, .. }, Job::Autofill { tab_uid: b, .. }) => a == b,
            (Job::Preview { source_path: a, .. }, Job::Preview { source_path: b, .. }) => a == b,
            _ => false,
        }
    }

    /// True while this job's generation is still the latest submitted.
    /// Discrete jobs (Load) have no generation and are always current.
    fn is_current(&self) -> bool {
        match self {
            Job::Find { gen, .. } | Job::Autofill { gen, .. } | Job::Preview { gen, .. } => {
                gen.is_current()
            }
            Job::ReplaceAll {
                gen,
                document_generation,
                ..
            } => gen.is_current() && document_generation.is_current(),
            Job::Load { .. } => true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkerTarget {
    Find(LeafId, TabId),
    ReplaceAll(LeafId, TabId),
    Autofill(TabId),
    Preview(std::path::PathBuf),
    Load(TabId),
}

pub enum WorkerResult {
    Find {
        generation: u64,
        leaf_id: LeafId,
        tab_uid: TabId,
        /// Char-offset matches, or the regex error message.
        outcome: Result<Vec<(usize, usize)>, String>,
    },
    ReplaceAll {
        generation: u64,
        /// Editor revision captured with the input snapshot.
        document_revision: u64,
        leaf_id: LeafId,
        tab_uid: TabId,
        /// The fully replaced document, or the regex error message.
        outcome: Result<String, String>,
    },
    Autofill {
        generation: u64,
        tab_uid: TabId,
        cursor: usize,
        suggestion: Option<String>,
    },
    Preview {
        generation: u64,
        source_path: std::path::PathBuf,
        batch: crate::preview::RenderBatch,
    },
    Load {
        uid: TabId,
        outcome: Result<String, String>,
    },
}

impl WorkerResult {
    /// The explicit destination for this result. Delivery uses this target
    /// rather than controller registration order or a first-claim hook.
    pub fn target(&self) -> WorkerTarget {
        match self {
            WorkerResult::Find {
                leaf_id, tab_uid, ..
            } => WorkerTarget::Find(*leaf_id, *tab_uid),
            WorkerResult::ReplaceAll {
                leaf_id, tab_uid, ..
            } => WorkerTarget::ReplaceAll(*leaf_id, *tab_uid),
            WorkerResult::Autofill { tab_uid, .. } => WorkerTarget::Autofill(*tab_uid),
            WorkerResult::Preview { source_path, .. } => WorkerTarget::Preview(source_path.clone()),
            WorkerResult::Load { uid, .. } => WorkerTarget::Load(*uid),
        }
    }
}

/// Job queue shared between the main thread (producer) and the worker
/// (consumer). The worker blocks on the condvar while the queue is
/// empty; `submit` coalesces latest-wins kinds and wakes it.
pub struct JobQueue {
    state: Mutex<VecDeque<Job>>,
    available: Condvar,
}

impl JobQueue {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(VecDeque::new()),
            available: Condvar::new(),
        }
    }

    pub fn submit(&self, job: Job) {
        let mut queue = self.state.lock().unwrap();
        // Coalesce by kind and destination: Find by leaf, Autofill by
        // tab, and Preview by source path. Independent destinations
        // retain their pending jobs.
        queue.retain(|pending| !job.coalesces_with(pending));
        queue.push_back(job);
        self.available.notify_one();
    }

    fn take(&self) -> Job {
        let mut queue = self.state.lock().unwrap();
        loop {
            if let Some(job) = queue.pop_front() {
                return job;
            }
            queue = self.available.wait(queue).unwrap();
        }
    }

    #[cfg(test)]
    fn pending_kinds(&self) -> Vec<JobKind> {
        self.state
            .lock()
            .unwrap()
            .iter()
            .map(|job| job.kind())
            .collect()
    }

    #[cfg(test)]
    fn pending_preview_sources(&self) -> Vec<std::path::PathBuf> {
        self.state
            .lock()
            .unwrap()
            .iter()
            .filter_map(|job| match job {
                Job::Preview { source_path, .. } => Some(source_path.clone()),
                _ => None,
            })
            .collect()
    }
}

/// The single worker thread. The app owns the queue handle and result
/// sender; the detached thread lives for the process lifetime.
pub struct Worker {
    queue: Arc<JobQueue>,
    _handle: JoinHandle<()>,
}

impl Worker {
    pub fn spawn(sender: UnboundedSender<WorkerResult>) -> Self {
        let queue = Arc::new(JobQueue::new());
        let queue_for_thread = queue.clone();
        let handle = std::thread::spawn(move || worker_loop(queue_for_thread, sender));
        Self {
            queue,
            _handle: handle,
        }
    }

    pub fn submit(&self, job: Job) {
        self.queue.submit(job);
    }
}

fn worker_loop(queue: Arc<JobQueue>, sender: UnboundedSender<WorkerResult>) {
    loop {
        let job = queue.take();
        // Stale by the time it was dequeued: discard without computing.
        if !job.is_current() {
            continue;
        }
        let result = run_job(job);
        // The application owns the receiving main-context task. The worker
        // only sends plain data and never captures GTK or App objects.
        let _ = sender.unbounded_send(result);
    }
}

fn run_job(job: Job) -> WorkerResult {
    match job {
        Job::Find {
            gen,
            leaf_id,
            tab_uid,
            text,
            search,
            ..
        } => WorkerResult::Find {
            generation: gen.value,
            leaf_id,
            tab_uid,
            outcome: compute_find(&text, &search),
        },
        Job::ReplaceAll {
            gen,
            document_generation,
            leaf_id,
            tab_uid,
            text,
            search,
            template,
            ..
        } => WorkerResult::ReplaceAll {
            generation: gen.value,
            document_revision: document_generation.value,
            leaf_id,
            tab_uid,
            outcome: compute_replace_all(&text, &search, &template),
        },
        Job::Autofill {
            gen,
            tab_uid,
            text,
            cursor,
            min_length,
            ..
        } => WorkerResult::Autofill {
            generation: gen.value,
            tab_uid,
            cursor,
            suggestion: crate::text::suggest_suffix(&text, cursor, min_length),
        },
        Job::Preview {
            gen,
            source_path,
            text,
            ..
        } => {
            let document = crate::preview::parse_document(&text);
            let batch = crate::preview::render_batch(&document);
            WorkerResult::Preview {
                generation: gen.value,
                source_path,
                batch,
            }
        }
        Job::Load { uid, path } => WorkerResult::Load {
            uid,
            outcome: crate::files::load(&path).map_err(|e| e.to_string()),
        },
    }
}

/// Scan `text` for `pattern`, returning char-offset matches in a
/// single pass (no per-match `char_from_byte` rescans).
pub fn compute_find(text: &str, search: &Search) -> Result<Vec<(usize, usize)>, String> {
    let re = crate::find::build_regex(&search.pattern, search.use_regex, search.case, search.word)?;
    let mut matches = Vec::new();
    let mut last_byte = 0usize;
    let mut char_off = 0usize;
    for m in re.find_iter(text) {
        char_off += text[last_byte..m.start()].chars().count();
        let start = char_off;
        char_off += text[m.start()..m.end()].chars().count();
        matches.push((start, char_off));
        last_byte = m.end();
    }
    Ok(matches)
}

/// Replace every match of `pattern` in `text` with the `$n`-expanded
/// `template`, returning the whole new document.
pub fn compute_replace_all(text: &str, search: &Search, template: &str) -> Result<String, String> {
    let re = crate::find::build_regex(&search.pattern, search.use_regex, search.case, search.word)?;
    Ok(re
        .replace_all(text, |caps: &regex::Captures| {
            crate::find::expand_replacement(template, caps)
        })
        .into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn result_targets_are_explicit() {
        let find = WorkerResult::Find {
            generation: 1,
            leaf_id: LeafId(3),
            tab_uid: TabId(7),
            outcome: Ok(Vec::new()),
        };
        assert_eq!(find.target(), WorkerTarget::Find(LeafId(3), TabId(7)));
        let preview = WorkerResult::Preview {
            generation: 2,
            source_path: std::path::PathBuf::from("/tmp/a.md"),
            batch: crate::preview::RenderBatch::from_ops(Vec::new()),
        };
        assert_eq!(
            preview.target(),
            WorkerTarget::Preview(std::path::PathBuf::from("/tmp/a.md"))
        );
    }

    fn counter() -> Arc<AtomicU64> {
        Arc::new(AtomicU64::new(1))
    }

    fn search(pattern: &str, use_regex: bool) -> Search {
        Search {
            pattern: pattern.into(),
            use_regex,
            case: false,
            word: false,
        }
    }

    fn find_job(counter: &Arc<AtomicU64>, generation: u64) -> Job {
        Job::Find {
            gen: Generation::new(counter.clone(), generation),
            leaf_id: LeafId(3),
            tab_uid: TabId(7),
            text: Arc::from("hello"),
            search: search("ell", false),
        }
    }

    fn replace_all_job(replace_counter: &Arc<AtomicU64>, document_counter: &Arc<AtomicU64>) -> Job {
        Job::ReplaceAll {
            gen: Generation::new(replace_counter.clone(), 1),
            document_generation: Generation::new(document_counter.clone(), 1),
            leaf_id: LeafId(3),
            tab_uid: TabId(7),
            text: Arc::from("a a"),
            search: search("a", false),
            template: "b".into(),
        }
    }

    #[test]
    fn compute_find_returns_char_offsets() {
        // Non-ASCII: byte offsets would land past the second match.
        assert_eq!(
            compute_find("héllo héllo", &search("héllo", false)).unwrap(),
            vec![(0, 5), (6, 11)]
        );
        assert_eq!(
            compute_find("aaa bbb", &search("a+", true)).unwrap(),
            vec![(0, 3)]
        );
        assert_eq!(
            compute_find("no match", &search("zzz", false)).unwrap(),
            Vec::<(usize, usize)>::new()
        );
    }

    #[test]
    fn compute_find_invalid_regex_is_error() {
        assert!(compute_find("text", &search("(", true)).is_err());
    }

    #[test]
    fn compute_replace_all_expands_groups() {
        assert_eq!(
            compute_replace_all("foo 1 bar 2", &search(r"\d", true), "$0!").unwrap(),
            "foo 1! bar 2!"
        );
        assert_eq!(
            compute_replace_all("a1 b2", &search(r"(\w)(\d)", true), "$2$1").unwrap(),
            "1a 2b"
        );
        assert!(compute_replace_all("x", &search("(", true), "").is_err());
    }

    #[test]
    fn replace_all_document_generation_invalidates_pending_job() {
        let replace = counter();
        let document = counter();
        let job = replace_all_job(&replace, &document);
        assert!(job.is_current());
        document.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        assert!(!job.is_current());
    }

    #[test]
    fn replace_all_result_preserves_document_revision() {
        let replace = counter();
        let document = counter();
        let result = run_job(replace_all_job(&replace, &document));
        match result {
            WorkerResult::ReplaceAll {
                document_revision,
                outcome,
                ..
            } => {
                assert_eq!(document_revision, 1);
                assert_eq!(outcome.unwrap(), "b b");
            }
            _ => panic!("expected ReplaceAll result"),
        }
    }

    #[test]
    fn submit_coalesces_same_kind() {
        let queue = JobQueue::new();
        let c = counter();
        queue.submit(find_job(&c, 1));
        queue.submit(find_job(&c, 2));
        // Only the latest find job survives in the queue.
        assert_eq!(queue.pending_kinds(), vec![JobKind::Find]);
    }

    #[test]
    fn find_jobs_in_different_panes_are_not_coalesced() {
        let queue = JobQueue::new();
        let c = counter();
        let mut first = find_job(&c, 1);
        let mut second = find_job(&c, 1);
        if let Job::Find { leaf_id, .. } = &mut first {
            *leaf_id = LeafId(1);
        }
        if let Job::Find { leaf_id, .. } = &mut second {
            *leaf_id = LeafId(2);
        }
        queue.submit(first);
        queue.submit(second);
        assert_eq!(queue.pending_kinds(), vec![JobKind::Find, JobKind::Find]);
    }

    #[test]
    fn preview_jobs_coalesce_only_within_the_same_source() {
        let queue = JobQueue::new();
        let a = counter();
        let b = counter();
        let preview_job = |counter: &Arc<AtomicU64>, generation, source: &str| Job::Preview {
            gen: Generation::new(counter.clone(), generation),
            source_path: std::path::PathBuf::from(source),
            text: Arc::from("# snapshot"),
        };
        queue.submit(preview_job(&a, 1, "/tmp/a.md"));
        queue.submit(preview_job(&a, 2, "/tmp/a.md"));
        queue.submit(preview_job(&b, 1, "/tmp/b.md"));
        let sources = queue.pending_preview_sources();
        assert_eq!(sources.len(), 2);
        assert!(sources.contains(&std::path::PathBuf::from("/tmp/a.md")));
        assert!(sources.contains(&std::path::PathBuf::from("/tmp/b.md")));
    }

    #[test]
    fn discrete_jobs_are_not_coalesced() {
        let queue = JobQueue::new();
        queue.submit(Job::Load {
            uid: TabId(1),
            path: std::path::PathBuf::from("/tmp/a"),
        });
        queue.submit(Job::Load {
            uid: TabId(2),
            path: std::path::PathBuf::from("/tmp/b"),
        });
        assert_eq!(queue.pending_kinds(), vec![JobKind::Load, JobKind::Load]);
    }

    #[test]
    fn stale_job_is_not_current() {
        let c = Arc::new(AtomicU64::new(2));
        assert!(!find_job(&c, 1).is_current());
        assert!(find_job(&c, 2).is_current());
    }
}

//! Single background worker thread: the app's only off-main-thread
//! compute path. The main thread submits owned, `Send` jobs (immutable
//! `Arc<str>` snapshots, patterns, paths); the worker computes plain
//! data and posts results back through `glib::MainContext::invoke`.
//! GTK objects are never touched off-thread.
//!
//! Queue: `Mutex<VecDeque<Job>>` + `Condvar` (not `mpsc`), so a new
//! job of a kind replaces any pending job of the same kind — only the
//! latest survives (coalescing). Queue bookkeeping is the only shared
//! mutable state; document data is never shared.
//!
//! Staleness: every job carries a generation and an `Arc<AtomicU64>`
//! counter. A job whose generation is no longer current is discarded
//! before computing, and again when its result is applied on the main
//! thread. All jobs are short and bounded by design — no chunking,
//! no priority queues (see REQUIREMENTS.md §1).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum JobKind {
    Find,
}

pub enum Job {
    Find {
        generation: u64,
        counter: Arc<AtomicU64>,
        tab_uid: u64,
        text: Arc<str>,
        pattern: String,
        use_regex: bool,
        case: bool,
        word: bool,
    },
}

impl Job {
    fn kind(&self) -> JobKind {
        JobKind::Find
    }

    /// True while this job's generation is still the latest submitted.
    fn is_current(&self) -> bool {
        let (generation, counter) = match self {
            Job::Find {
                generation,
                counter,
                ..
            } => (*generation, counter),
        };
        generation == counter.load(Ordering::SeqCst)
    }
}

pub enum WorkerResult {
    Find {
        generation: u64,
        tab_uid: u64,
        /// Char-offset matches, or the regex error message.
        outcome: Result<Vec<(usize, usize)>, String>,
    },
}

/// Job queue shared between the main thread (producer) and the worker
/// (consumer). The worker blocks on the condvar while the queue is
/// empty; `submit` coalesces by kind and wakes it.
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
        // Coalesce: drop any pending job of the same kind — only the
        // latest submission of each kind is ever run.
        queue.retain(|pending| pending.kind() != job.kind());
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
}

/// The single worker thread. Lives for the process lifetime (the App
/// is held in a thread_local and never dropped), so the thread is
/// never joined.
pub struct Worker {
    queue: Arc<JobQueue>,
    _handle: JoinHandle<()>,
}

impl Worker {
    pub fn spawn() -> Self {
        let queue = Arc::new(JobQueue::new());
        let queue_for_thread = queue.clone();
        let handle = std::thread::spawn(move || worker_loop(queue_for_thread));
        Self {
            queue,
            _handle: handle,
        }
    }

    pub fn submit(&self, job: Job) {
        self.queue.submit(job);
    }
}

fn worker_loop(queue: Arc<JobQueue>) {
    loop {
        let job = queue.take();
        // Stale by the time it was dequeued: discard without computing.
        if !job.is_current() {
            continue;
        }
        let result = run_job(job);
        glib::MainContext::default().invoke(move || {
            crate::app::deliver_worker_result(result);
        });
    }
}

fn run_job(job: Job) -> WorkerResult {
    let Job::Find {
        generation,
        tab_uid,
        text,
        pattern,
        use_regex,
        case,
        word,
        ..
    } = job;
    WorkerResult::Find {
        generation,
        tab_uid,
        outcome: compute_find(&text, &pattern, use_regex, case, word),
    }
}

/// Scan `text` for `pattern`, returning char-offset matches in a
/// single pass (no per-match `char_from_byte` rescans).
pub fn compute_find(
    text: &str,
    pattern: &str,
    use_regex: bool,
    case: bool,
    word: bool,
) -> Result<Vec<(usize, usize)>, String> {
    let re = crate::find::build_regex(pattern, use_regex, case, word)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn counter() -> Arc<AtomicU64> {
        Arc::new(AtomicU64::new(1))
    }

    fn find_job(counter: &Arc<AtomicU64>, generation: u64) -> Job {
        Job::Find {
            generation,
            counter: counter.clone(),
            tab_uid: 7,
            text: Arc::from("hello"),
            pattern: "ell".into(),
            use_regex: false,
            case: false,
            word: false,
        }
    }

    #[test]
    fn compute_find_returns_char_offsets() {
        // Non-ASCII: byte offsets would land past the second match.
        assert_eq!(
            compute_find("héllo héllo", "héllo", false, false, false).unwrap(),
            vec![(0, 5), (6, 11)]
        );
        assert_eq!(
            compute_find("aaa bbb", "a+", true, false, false).unwrap(),
            vec![(0, 3)]
        );
        assert_eq!(
            compute_find("no match", "zzz", false, false, false).unwrap(),
            Vec::<(usize, usize)>::new()
        );
    }

    #[test]
    fn compute_find_invalid_regex_is_error() {
        assert!(compute_find("text", "(", true, false, false).is_err());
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
    fn stale_job_is_not_current() {
        let c = Arc::new(AtomicU64::new(2));
        assert!(!find_job(&c, 1).is_current());
        assert!(find_job(&c, 2).is_current());
    }
}

//! Single background worker thread: the app's only off-main-thread
//! compute path. The main thread submits owned, `Send` jobs (immutable
//! `Arc<str>` snapshots, patterns, paths); the worker computes plain
//! data and posts results back through `glib::MainContext::invoke`.
//! GTK objects are never touched off-thread.
//!
//! Queue: `Mutex<VecDeque<Job>>` + `Condvar` (not `mpsc`), so a new
//! job of a latest-wins kind (Find, Autofill, Preview) replaces any
//! pending job of the same kind — only the latest survives
//! (coalescing). Discrete actions (ReplaceAll, Load) are never
//! coalesced. Queue bookkeeping is the only shared mutable state;
//! document data is never shared.
//!
//! Staleness: every generation-tracked job carries a generation and
//! an `Arc<AtomicU64>` counter. A job whose generation is no longer
//! current is discarded before computing, and again when its result
//! is applied on the main thread. All jobs are short and bounded by
//! design — no chunking, no priority queues (see REQUIREMENTS.md §1).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum JobKind {
    Find,
    ReplaceAll,
    Autofill,
    Preview,
    Load,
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
    ReplaceAll {
        generation: u64,
        counter: Arc<AtomicU64>,
        tab_uid: u64,
        text: Arc<str>,
        pattern: String,
        template: String,
        use_regex: bool,
        case: bool,
        word: bool,
    },
    Autofill {
        generation: u64,
        counter: Arc<AtomicU64>,
        tab_uid: u64,
        text: Arc<str>,
        cursor: usize,
        min_length: usize,
    },
    Preview {
        generation: u64,
        counter: Arc<AtomicU64>,
        source_path: std::path::PathBuf,
        text: Arc<str>,
    },
    Load {
        uid: u64,
        path: std::path::PathBuf,
    },
}

impl Job {
    fn kind(&self) -> JobKind {
        match self {
            Job::Find { .. } => JobKind::Find,
            Job::ReplaceAll { .. } => JobKind::ReplaceAll,
            Job::Autofill { .. } => JobKind::Autofill,
            Job::Preview { .. } => JobKind::Preview,
            Job::Load { .. } => JobKind::Load,
        }
    }

    /// Latest-wins kinds (keystroke/debounce driven): a new job of
    /// the same kind replaces any pending one. Discrete actions
    /// (ReplaceAll, Load) are never coalesced.
    fn coalesces(&self) -> bool {
        matches!(
            self,
            Job::Find { .. } | Job::Autofill { .. } | Job::Preview { .. }
        )
    }

    /// True while this job's generation is still the latest submitted.
    /// Discrete jobs (Load) have no generation and are always current.
    fn is_current(&self) -> bool {
        let (generation, counter) = match self {
            Job::Find {
                generation,
                counter,
                ..
            }
            | Job::ReplaceAll {
                generation,
                counter,
                ..
            }
            | Job::Autofill {
                generation,
                counter,
                ..
            }
            | Job::Preview {
                generation,
                counter,
                ..
            } => (*generation, counter),
            Job::Load { .. } => return true,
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
    ReplaceAll {
        generation: u64,
        tab_uid: u64,
        /// The fully replaced document, or the regex error message.
        outcome: Result<String, String>,
    },
    Autofill {
        generation: u64,
        tab_uid: u64,
        cursor: usize,
        suggestion: Option<String>,
    },
    Preview {
        generation: u64,
        source_path: std::path::PathBuf,
        ops: Vec<crate::preview::RenderOp>,
    },
    Load {
        uid: u64,
        outcome: Result<String, String>,
    },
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
        // Coalesce latest-wins kinds: drop any pending job of the
        // same kind — only the latest submission is ever run.
        if job.coalesces() {
            queue.retain(|pending| pending.kind() != job.kind());
        }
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
    match job {
        Job::Find {
            generation,
            tab_uid,
            text,
            pattern,
            use_regex,
            case,
            word,
            ..
        } => WorkerResult::Find {
            generation,
            tab_uid,
            outcome: compute_find(&text, &pattern, use_regex, case, word),
        },
        Job::ReplaceAll {
            generation,
            tab_uid,
            text,
            pattern,
            template,
            use_regex,
            case,
            word,
            ..
        } => WorkerResult::ReplaceAll {
            generation,
            tab_uid,
            outcome: compute_replace_all(&text, &pattern, &template, use_regex, case, word),
        },
        Job::Autofill {
            generation,
            tab_uid,
            text,
            cursor,
            min_length,
            ..
        } => WorkerResult::Autofill {
            generation,
            tab_uid,
            cursor,
            suggestion: crate::editor::suggest_suffix(&text, cursor, min_length),
        },
        Job::Preview {
            generation,
            source_path,
            text,
            ..
        } => WorkerResult::Preview {
            generation,
            source_path,
            ops: crate::preview::parse(&text),
        },
        Job::Load { uid, path } => WorkerResult::Load {
            uid,
            outcome: std::fs::read_to_string(&path).map_err(|e| e.to_string()),
        },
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

/// Replace every match of `pattern` in `text` with the `$n`-expanded
/// `template`, returning the whole new document.
pub fn compute_replace_all(
    text: &str,
    pattern: &str,
    template: &str,
    use_regex: bool,
    case: bool,
    word: bool,
) -> Result<String, String> {
    let re = crate::find::build_regex(pattern, use_regex, case, word)?;
    Ok(re
        .replace_all(text, |caps: &regex::Captures| {
            crate::find::expand_replacement(template, caps)
        })
        .into_owned())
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
    fn compute_replace_all_expands_groups() {
        assert_eq!(
            compute_replace_all("foo 1 bar 2", r"\d", "$0!", true, false, false).unwrap(),
            "foo 1! bar 2!"
        );
        assert_eq!(
            compute_replace_all("a1 b2", r"(\w)(\d)", "$2$1", true, false, false).unwrap(),
            "1a 2b"
        );
        assert!(compute_replace_all("x", "(", "", true, false, false).is_err());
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
    fn discrete_jobs_are_not_coalesced() {
        let queue = JobQueue::new();
        queue.submit(Job::Load {
            uid: 1,
            path: std::path::PathBuf::from("/tmp/a"),
        });
        queue.submit(Job::Load {
            uid: 2,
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

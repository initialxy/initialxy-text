//! Single background worker thread: the app's only off-main-thread
//! compute path. The main thread submits owned, `Send` jobs (immutable
//! `Arc<str>` snapshots, patterns, paths); the worker computes plain
//! data and sends results through an application-owned futures channel.
//! GTK objects are never touched off-thread.
//!
//! Queue: `Mutex<VecDeque<Job>>` + `Condvar` (not `mpsc`), so a new
//! job of a latest-wins kind replaces a pending job with the same
//! destination — Find by pane, Autofill/Spellcheck by tab, Preview by
//! source path — so only the latest relevant snapshot survives.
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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum JobKind {
    Find,
    ReplaceAll,
    Autofill,
    Preview,
    Spellcheck,
    Load,
    ExternalCheck,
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
    Spellcheck {
        gen: Generation,
        document_generation: Generation,
        tab_uid: TabId,
        text: Arc<str>,
    },
    Load {
        uid: TabId,
        path: std::path::PathBuf,
    },
    /// Stat a snapshot of `(path, last known mtime)` pairs; the
    /// result reports only paths whose mtime changed.
    ExternalCheck {
        gen: Generation,
        entries: Vec<(std::path::PathBuf, std::time::SystemTime)>,
    },
}

impl Job {
    pub fn kind(&self) -> JobKind {
        match self {
            Job::Find { .. } => JobKind::Find,
            Job::ReplaceAll { .. } => JobKind::ReplaceAll,
            Job::Autofill { .. } => JobKind::Autofill,
            Job::Preview { .. } => JobKind::Preview,
            Job::Spellcheck { .. } => JobKind::Spellcheck,
            Job::Load { .. } => JobKind::Load,
            Job::ExternalCheck { .. } => JobKind::ExternalCheck,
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
            (Job::Spellcheck { tab_uid: a, .. }, Job::Spellcheck { tab_uid: b, .. }) => a == b,
            // One global poll: only the latest snapshot matters.
            (Job::ExternalCheck { .. }, Job::ExternalCheck { .. }) => true,
            _ => false,
        }
    }

    /// True while this job's generation is still the latest submitted.
    /// Discrete jobs (Load) have no generation and are always current.
    pub fn is_current(&self) -> bool {
        match self {
            Job::Find { gen, .. }
            | Job::Autofill { gen, .. }
            | Job::Preview { gen, .. }
            | Job::ExternalCheck { gen, .. } => gen.is_current(),
            Job::ReplaceAll {
                gen,
                document_generation,
                ..
            }
            | Job::Spellcheck {
                gen,
                document_generation,
                ..
            } => gen.is_current() && document_generation.is_current(),
            Job::Load { .. } => true,
        }
    }
}

/// A loaded file. `lossy` is true when invalid UTF-8 bytes were
/// replaced with U+FFFD instead of failing the load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadOutcome {
    pub text: String,
    pub lossy: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkerTarget {
    Find(LeafId, TabId),
    ReplaceAll(LeafId, TabId),
    Autofill(TabId),
    Preview(std::path::PathBuf),
    Spellcheck(TabId),
    Load(TabId),
    ExternalCheck,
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
    Spellcheck {
        generation: u64,
        document_revision: u64,
        tab_uid: TabId,
        outcome: Result<Vec<crate::spellcheck::SpellRange>, String>,
    },
    Load {
        uid: TabId,
        outcome: Result<LoadOutcome, String>,
    },
    ExternalCheck {
        /// Poll generation, so a result from an older snapshot cannot
        /// prompt for a change after a newer poll has been submitted.
        generation: u64,
        /// Paths whose mtime differs from the submitted snapshot,
        /// paired with the newly observed mtime.
        entries: Vec<(std::path::PathBuf, std::time::SystemTime)>,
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
            WorkerResult::Spellcheck { tab_uid, .. } => WorkerTarget::Spellcheck(*tab_uid),
            WorkerResult::Load { uid, .. } => WorkerTarget::Load(*uid),
            WorkerResult::ExternalCheck { .. } => WorkerTarget::ExternalCheck,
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
        // Coalesce by kind and destination: Find by leaf, Autofill and
        // Spellcheck by tab, and Preview by source path. Independent
        // destinations retain their pending jobs.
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

    pub fn pending_kinds(&self) -> Vec<JobKind> {
        self.state
            .lock()
            .unwrap()
            .iter()
            .map(|job| job.kind())
            .collect()
    }

    pub fn pending_preview_sources(&self) -> Vec<std::path::PathBuf> {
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
impl Default for JobQueue {
    fn default() -> Self {
        Self::new()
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
    // Enchant objects are worker-local and deliberately lazy: non-spell
    // jobs never initialize a broker or dictionary.
    let mut spellcheck = None;
    loop {
        let job = queue.take();
        // Stale by the time it was dequeued: discard without computing.
        if !job.is_current() {
            continue;
        }
        let result = run_job_with_spellcheck(job, &mut spellcheck);
        // The application owns the receiving main-context task. The worker
        // only sends plain data and never captures GTK or App objects.
        let _ = sender.unbounded_send(result);
    }
}

pub fn run_job(job: Job) -> WorkerResult {
    // Direct callers (not the long-lived worker loop) get a short-lived
    // adapter. The production loop above reuses one session across jobs.
    let mut spellcheck = None;
    run_job_with_spellcheck(job, &mut spellcheck)
}

fn run_job_with_spellcheck(
    job: Job,
    spellcheck: &mut Option<crate::spellcheck_native::EnchantSession>,
) -> WorkerResult {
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
        Job::Spellcheck {
            gen,
            document_generation,
            tab_uid,
            text,
            ..
        } => {
            let session =
                spellcheck.get_or_insert_with(crate::spellcheck_native::EnchantSession::new);
            let outcome = crate::spellcheck::find_misspellings(text.as_ref(), session);
            WorkerResult::Spellcheck {
                generation: gen.value,
                document_revision: document_generation.value,
                tab_uid,
                outcome,
            }
        }
        Job::ExternalCheck { gen, entries } => {
            let changed = entries
                .into_iter()
                .filter_map(|(path, last)| {
                    let current = crate::files::modified_time(&path).ok()?;
                    (current != last).then_some((path, current))
                })
                .collect();
            WorkerResult::ExternalCheck {
                generation: gen.value,
                entries: changed,
            }
        }
        Job::Load { uid, path } => WorkerResult::Load {
            uid,
            outcome: match crate::files::load(&path) {
                Ok(text) => Ok(LoadOutcome { text, lossy: false }),
                // Non-UTF-8 files still open (lossily); the app warns
                // the user and leaves the tab dirty so a save cannot
                // silently destroy the original bytes.
                Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                    crate::files::load_lossy(&path)
                        .map(|text| LoadOutcome { text, lossy: true })
                        .map_err(|e| e.to_string())
                }
                Err(e) => Err(e.to_string()),
            },
        },
    }
}

/// Append `re`'s matches in `haystack` to `matches` as char offsets,
/// rebased by `char_base` (the haystack's char offset in the document).
/// Byte offsets are converted incrementally, never rescanned per match.
fn collect_matches(
    matches: &mut Vec<(usize, usize)>,
    re: &regex::Regex,
    haystack: &str,
    char_base: usize,
) {
    let mut last_byte = 0usize;
    let mut char_off = char_base;
    for m in re.find_iter(haystack) {
        char_off += haystack[last_byte..m.start()].chars().count();
        let start = char_off;
        char_off += haystack[m.start()..m.end()].chars().count();
        matches.push((start, char_off));
        last_byte = m.end();
    }
}

/// Scan `text` for `search`, returning char-offset matches.
///
/// Multiline searches (see `find::is_multiline`) run over the whole
/// document, so `\n` matches line breaks and `^`/`$` anchor to line
/// boundaries via the `(?m)` flag. All other searches run line by line,
/// as VS Code does: `^`/`$` anchor to the line, and `.`, `\s`,
/// `[^...]` and `\W` cannot match the line break itself.
/// `text.split('\n')` keeps a final empty line after a trailing
/// newline, so `^` also matches there.
pub fn compute_find(text: &str, search: &Search) -> Result<Vec<(usize, usize)>, String> {
    let (re, multiline) = search.compile()?;
    let mut matches = Vec::new();
    if multiline {
        collect_matches(&mut matches, &re, text, 0);
    } else {
        let mut line_char_start = 0usize;
        for line in text.split('\n') {
            collect_matches(&mut matches, &re, line, line_char_start);
            line_char_start += line.chars().count() + 1; // + the '\n'
        }
    }
    Ok(matches)
}

/// Replace every match of `search` in `text` with `template`,
/// returning the whole new document. Regex-mode templates expand
/// `\n`/`\t`/`\\`, case ops and `$n`/`$&`; plain-mode templates are
/// inserted literally (see `find::expand_template`). Non-multiline
/// searches replace per line (so `^`/`$` hit every line and no match
/// crosses a line break); multiline searches replace over the whole
/// document.
pub fn compute_replace_all(text: &str, search: &Search, template: &str) -> Result<String, String> {
    let (re, multiline) = search.compile()?;
    let expand =
        |caps: &regex::Captures| crate::find::expand_template(template, caps, search.use_regex);
    if multiline {
        return Ok(re.replace_all(text, expand).into_owned());
    }
    let replaced: Vec<String> = text
        .split('\n')
        .map(|line| re.replace_all(line, &expand).into_owned())
        .collect();
    Ok(replaced.join("\n"))
}

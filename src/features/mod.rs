pub mod autofill;

/// Debounce for keystroke-driven worker jobs (auto-fill, preview, find).
pub const DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(300);

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// Generation-checked debounce timer shared by the feature controllers.
///
/// `schedule` arms a one-shot callback after `DEBOUNCE`; a newer
/// `schedule` or `invalidate` makes earlier timers no-ops, so only the
/// last request in a burst runs. The counter doubles as the job
/// generation for controllers that submit worker jobs: `next` bumps it
/// and returns the stamp a job should carry, and `is_current` rejects
/// stale results. Keeping both roles on one counter means a superseded
/// timer and a stale job are rejected by the same check.
#[derive(Clone, Default)]
pub struct Debouncer {
    counter: Arc<AtomicU64>,
}

impl Debouncer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Bump the counter and return the shared counter plus the new
    /// generation stamp.
    pub fn next(&self) -> (Arc<AtomicU64>, u64) {
        let generation = self.counter.fetch_add(1, Ordering::SeqCst) + 1;
        (self.counter.clone(), generation)
    }

    /// Invalidate any pending timer/job and return the new generation.
    pub fn invalidate(&self) -> u64 {
        self.next().1
    }

    /// The latest generation stamp.
    pub fn current(&self) -> u64 {
        self.counter.load(Ordering::SeqCst)
    }

    /// Whether `generation` is still the latest stamp.
    pub fn is_current(&self, generation: u64) -> bool {
        self.current() == generation
    }

    /// Arm `callback` to run after `DEBOUNCE` of quiet. A newer
    /// `schedule` or `invalidate` call before it fires cancels it.
    pub fn schedule<F>(&self, callback: F)
    where
        F: FnOnce() + 'static,
    {
        let (counter, generation) = self.next();
        glib::timeout_add_local_once(DEBOUNCE, move || {
            if counter.load(Ordering::SeqCst) == generation {
                callback();
            }
        });
    }
}

pub mod find;
pub mod preview;
pub mod spellcheck;

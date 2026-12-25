# TODO — initialxy-text

> **Current state:** everything except worker-thread offloading is
> implemented — tabs/splits, find & replace, auto-fill, Markdown
> preview, palette, JSON formatting, join/sort lines, set-language,
> line wrap, system GTK theme, pre-commit hook, and GitHub Actions
> CI. The only remaining work is the worker-offload program below.
> See `REQUIREMENTS.md` for the spec and `AGENTS.md` for how to work
> in this codebase.

## Goals

Two goals, both standing — the second is **additional**, not a
replacement for the first:

1. **Minimal, ultra-lightweight plain-text editor** (original goal,
   unchanged). Single machine, single crate, hotkeys + command
   palette only: no menus, sidebar, status bar, LSP, extensions, or
   background services. Low memory, fast startup, no heavy
   dependencies. Worker offloading must not change this: use
   `std::thread` + channels (and `gio` async where it already fits),
   not `rayon`/`tokio`/async runtimes, no persistent index or daemon,
   and no new heavyweight crates. A solution that makes the editor
   heavier to make it snappier is not acceptable.

2. **As snappy as possible — the GTK main thread must never block
   user interaction.** Typing, cursor movement, rendering, and GTK
   widget mutation happen on the main thread. Every secondary,
   non-interactive action — searching, indexing, parsing, file
   walking, file I/O, image decoding — must be offloaded to a worker
   thread, operating on owned snapshots of the data and posting
   results back to the main loop. Debouncing alone is not enough: a
   debounced full-document scan still freezes the UI when it fires.
   If a secondary action takes time proportional to document or
   directory size, it belongs off the main thread.

Within those constraints, a feature that blocks the main thread on
large inputs is not finished, even if it works on small ones.

## Architecture constraints for worker work

Decided design:

- **One worker thread**, fed by a `Mutex<VecDeque<Job>>` + `Condvar`
  queue (not `mpsc`): the main thread can replace a pending job of
  the same kind (coalescing — only the latest survives), and the
  worker sleeps on the condvar while idle. Queue bookkeeping is the
  only shared mutable state; document data is never shared.
- **Immutable snapshots via `Arc<str>`** (buffer text), plus owned
  `Send` data (pattern, path). No `RwLock` "live buffer" — a
  snapshot is stale by design, and the generation counter decides
  whether a result is still applicable.
- **No chunking, no priority queues.** Every job is short and
  bounded by design (see `REQUIREMENTS.md` §1); a job that looks
  long-running is redesigned away, not made interruptible.
- **Cancellation = generation check** before starting a job and
  again when applying its result on the main thread. Stale jobs are
  discarded, never computed/applied.

- `App` is `Rc<RefCell<App>>` behind `thread_local` storage and is
  `!Send`. GTK/GtkSourceView objects are main-thread-only. Workers
  therefore take **owned, `Send` snapshots** (`String`, pattern, path)
  and return plain data (match offsets, suggestion text, parsed event
  lists, file lists). GTK mutation happens only in a main-loop
  callback (`glib::MainContext::invoke` / `idle_add_local`).
- Reuse the existing generation-counter pattern (`autofill_gen`,
  `preview_gen`, `pending_k_gen`) to discard stale results: a result
  computed from an outdated snapshot must never be applied.
- No stored `SourceId`s; use `timeout_add_local_once` +
  generation counters (see AGENTS.md invariants).
- `cargo build --release` warning-free; `xvfb-run -a cargo test
  --release` passing. Interactive changes verified with `wtype` +
  screenshots per AGENTS.md.

## Baseline

No secondary process is offloaded today: no `std::thread::spawn`,
`rayon`, `tokio`, or `gio::Task` anywhere in `src/`. Only main-loop
deferral exists (300 ms debounces, 2 s poll, async file/choice
dialogs). All items below are currently synchronous on the main
thread.

## Work items

### W0 — Worker plumbing foundation

- [ ] `src/worker.rs`: one spawned thread + `Mutex<VecDeque<Job>>` /
      `Condvar` queue, coalescing by job kind; results posted back
      via `MainContext::invoke` through the existing `self_rc()`
      weak-reference pattern.
- [ ] Helper for "run `Fn(Snapshot) -> Result` off-thread, apply on
      main thread only if the generation is still current".
- Acceptance: a trivial job round-trips through the worker and the
  main loop without touching GTK objects off-thread; stale generations
  are dropped.

### P0 — Find / replace

Currently `refresh_find()` runs per keystroke in both find and
replace entries: regex compile + full-document copy + whole-buffer
scan, plus an O(n) `char_from_byte()` scan per match.

- [ ] Debounce find input; scan on a worker thread over a snapshot.
- [ ] Return char-offset matches computed in a single pass (no
      per-match `char_from_byte` rescans).
- [ ] Highlight only what changed instead of re-applying all tags on
      every `find_next`/`find_prev`.
- [ ] `replace_all` should not delete + re-insert the entire document
      (chunk it, or apply edits without a full-buffer rewrite).
- Acceptance: find in a large file (e.g. 1 MB+) does not freeze
  typing; a pathological regex cannot hang the UI thread.

### P1 — Auto-fill word index

`maybe_suggest()` copies the whole buffer and rebuilds a full word
frequency `HashMap` from scratch on every 300 ms debounce fire.

- [ ] Maintain an incremental word-frequency index (built on file
      load, updated on buffer changes) **or** scan a snapshot on a
      worker thread and return only the chosen suggestion.
- Acceptance: ghost suggestion cost is independent of re-scanning the
  whole document per suggestion.

### P1 — Markdown preview

`render()` parses the whole document with `pulldown-cmark` and
inserts per event on the main thread, and decodes local images
synchronously on every render.

- [ ] Parse on a worker thread into an intermediate representation;
      insert into the `GtkTextBuffer` on the main thread.
- [ ] Cache decoded image textures; decode misses off the main thread.
- Acceptance: editing a large Markdown file with a preview open keeps
  typing responsive; re-renders do not re-decode unchanged images.

### P2 — Async file open / save

`load_file` / `save_file` use blocking `std::fs::read_to_string` /
`write` on the main thread.

- [ ] Load via `gio::File::load_contents_async` (or worker thread);
      save via `replace_contents_async` (atomic, temp-file based).
- Acceptance: opening/saving a large or slow file does not freeze the
  UI; save is atomic (no partial file on crash).

### P2 — Startup cost

Startup reads and parses all 169 bundled `.lang` files eagerly
(the scheme-file/rescan half of this item is already gone with the
system-theme migration: scheme generation was deleted, not
optimized).

- [ ] Load language specs lazily (only the language actually used).
- Acceptance: startup time drops measurably; no eager parse of
  unused languages.

### P3 — Main-thread hygiene

- [ ] `refresh_leaf()` rebuilds the whole tab bar on every buffer
      change; rebuild only when dirty/active state actually changes.
- [ ] Replace O(n) `byte_from_char`/`char_from_byte` scans with
      single-pass conversions where used repeatedly
      (`replace_one`, `select_next_occurrence`).
- [ ] External-change reload inherits the async load from P2.

## Done criteria

All P0/P1 worker items: no `std::fs` blocking reads/writes or
full-document scans on the main thread in interactive paths (except
small config loads), and the 50 tests still passing. P2/P3 are
still open work but not part of the strict done criteria.

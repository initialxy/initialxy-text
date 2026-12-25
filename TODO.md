# TODO — initialxy-text

> **Current state:** everything is implemented except incremental
> find highlighting (the last P0 item below). Worker offloading is
> done for find, replace-all, auto-fill, preview parsing, and file
> open; saves are atomic (temp file + rename).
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
   `std::thread` worker with a Mutex queue (and `gio` async where it
   already fits),
   not `rayon`/`tokio`/async runtimes, no persistent index or daemon,
   and no new heavyweight crates. A solution that makes the editor
   heavier to make it snappier is not acceptable.

2. **As snappy as possible — the GTK main thread must never block
   user interaction.** Typing, cursor movement, rendering, and GTK
   widget mutation happen on the main thread. Every secondary,
   non-interactive action — searching, parsing, file I/O — must be
   offloaded to a worker thread, operating on owned snapshots of the
   data and posting results back to the main loop. Debouncing alone
   is not enough: a debounced full-document scan still freezes the
   UI when it fires. If a secondary action takes time proportional
   to document size, it belongs off the main thread.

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

W0 is done: one worker thread (`src/worker.rs`) and the find scan
run off-thread. Everything else below is still synchronous on the
main thread: auto-fill, Markdown preview, file open/save, and
startup language-spec loading. No `rayon`, `tokio`, or `gio::Task`
anywhere in `src/`.

## Work items

### W0 — Worker plumbing foundation (done)

- [x] `src/worker.rs`: one spawned thread + `Mutex<VecDeque<Job>>` /
      `Condvar` queue, coalescing by job kind; results posted back
      via `MainContext::invoke` through the existing `self_rc()`
      weak-reference pattern.
- [x] Generation-checked apply: stale jobs are discarded before
      computing and again on apply; `Arc<str>` snapshots.
- Acceptance met: find scans round-trip through the worker and the
  main loop without touching GTK objects off-thread.

### P0 — Find / replace (one item left)

- [x] Scan on a worker thread over an `Arc<str>` snapshot
      (`refresh_find` submits a `Job::Find`; coalescing replaces
      pending scans, generation discard drops stale results).
- [x] Char-offset matches computed in a single pass (no per-match
      `char_from_byte` rescans).
- [x] `replace_all` computes the new document off-thread and swaps
      it in as a single undo action.
- [ ] Highlight only what changed instead of re-applying all tags on
      every `find_next`/`find_prev`.
- Acceptance: find in a large file (e.g. 1 MB+) does not freeze
  typing; a pathological regex cannot hang the UI thread.

### P1 — Auto-fill word index (done: worker)

- [x] The word-frequency scan runs on the worker over an `Arc<str>`
      snapshot (`Job::Autofill` → `editor::suggest_suffix`); the main
      thread only inserts the returned suffix (`insert_ghost`).
      (An incremental index would avoid the snapshot entirely, but
      the worker version keeps the main thread free with far less
      risk; revisit only if profiling shows the snapshot copy
      itself matters.)

### P1 — Markdown preview (done)

- [x] `preview::parse` runs on the worker into `RenderOp` IR;
      `preview::apply` inserts into the `GtkTextBuffer` on the main
      thread (`Job::Preview`, coalesced, generation-checked).
- [x] Decoded image textures are cached by path + mtime on the
      preview tab; unchanged images are never re-decoded (decode
      itself stays on the main thread — GTK-adjacent, and the cache
      removes the repeated cost).

### P2 — Async file open / save (done)

- [x] Open via worker (`Job::Load`): the tab appears immediately and
      is filled in when the read returns; external-change reloads
      use the same path.
- [x] Save is atomic (sibling temp file + rename in
      `editor::save_file`) but deliberately stays synchronous: save
      is embedded in quit/close flows that must complete before
      proceeding, and a text-file write is sub-ms.

### P2 — Startup cost (done)

- [x] The eager `mgr.language()` loop in `install_language_specs`
      is gone: `LanguageManager` loads a spec on first lookup, so
      startup parses only the languages actually used (verified by
      the strengthened `language_specs_load` test).

### P3 — Main-thread hygiene (done)

- [x] `refresh_leaf()` skips the tab-bar rebuild when its signature
      (active index + per-tab title/dirty) is unchanged.
- [x] Single-pass `byte_range_from_chars` / `char_range_from_bytes`
      replace the repeated O(n) endpoint rescans in `replace_one`
      and `select_next_occurrence`.
- [x] External-change reload uses the async `Job::Load` path.

## Done criteria

All P0/P1 items, with no `std::fs` blocking reads or full-document
scans on the main thread in interactive paths (except small config
loads and atomic saves), and the 56 tests still passing. Only
incremental find highlighting remains.

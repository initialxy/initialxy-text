# TODO — initialxy-text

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

## Major work item — System GTK theme (supersedes bespoke design)

`ui_design_proposal/` is deleted. `DESIGN_SPEC.md` now requires
system-level GTK theming like gedit: no custom colors, no TOML
themes, no light/dark handling. Implementation (see
`DESIGN_SPEC.md` §4):

- [x] Remove `Theme`, TOML theme parsing, generated GtkSourceView
      schemes (`scheme_xml` / `write_scheme` / `load_schemes`), the
      `dark` flag, color-interpolating `apply_css`, and
      `Ctrl+K Ctrl+T`; use the default GtkSourceView scheme.
- [x] Strip color properties from preview tags and the ghost tag;
      CSS keeps layout/typography only (theme variables if a color
      is unavoidable).
- [x] Verify under light and dark system GTK themes.

## Next work items — editor features + commit hook

### 1. Zoom: verify, don't re-implement

Already present: `Ctrl+=` / `Ctrl++`, `Ctrl+-`, `Ctrl+0` in
`handle_key` (`src/app.rs:1821`), `set_zoom` clamps 8–32 px and
applies to editor (and preview at `zoom + 2`).

- [x] Verify interactively: `Ctrl++` (Shift+=) zooms in, `Ctrl+-`
      out, `Ctrl+0` resets, on the editor area at least.
- [x] Fix palette shortcut labels if they misstate the keys
      (currently `Ctrl+=`).

### 2. JSON / JSONL / YAML / TOML syntax highlighting

The `.lang` specs are already bundled (`json`, `yaml`, `toml` ids
in `data/language-specs/`, wired in `src/lang_specs.rs`) — only the
extension mapping is missing in `src/language.rs`.

- [x] Map `json`/`jsonl` → `json`, `yaml`/`yml` → `yaml`,
      `toml` → `toml` in `language_for_path`.
- [x] Add `language.rs` tests for the new extensions (incl.
      case-insensitivity and `.jsonl`).

### 3. Explicitly set language

No such command exists today; language is auto-detected on load
(`EditorTab::detect_language`).

- [x] Palette picker listing the supported languages (incl. the
      new ones from item 2); choosing one sets the focused editor's
      buffer language immediately.
- [x] Explicit choice overrides auto-detection for that tab and
      survives subsequent edits (detection only runs on load).
      Not persisted to disk.
- [x] Hotkey decision: palette-only initially; consider the VS Code
      chord `Ctrl+K M`.

### 4. JSON auto-format (JSON only)

No formatter exists. Use `serde_json` (adds only that crate; `serde`
is already a dependency).

- [x] Palette command (proposed hotkey `Shift+Alt+F`, VS Code's):
      parse the whole document and pretty-print with 2-space indent.
- [x] `.jsonl`: format each non-empty line independently.
- [x] Gate on language being `json`/`jsonl` (detected or explicitly
      set). Invalid JSON: leave the buffer untouched, no crash.
- [x] Single undo action; mark dirty on change.

### 5. Join lines

New edit command, VS Code-like:

- [x] For every line touched by the selection: trim each line, then
      join with a single space into one line, preserving the first
      line's leading indentation.
- [x] No selection: join the current line with the next line.
- [x] Single undo action; mark dirty. Palette command + proposed
      hotkey `Ctrl+J`.

### 6. Sort lines (ascending and descending)

Two separate commands, VS Code-like:

- [x] `Sort Lines Ascending` and `Sort Lines Descending`: sort the
      lines touched by the selection lexicographically (full line
      text, stable sort). No selection: no-op (decision to confirm).
- [x] Single undo action; mark dirty. Palette commands; hotkeys
      optional (VS Code has none by default).

### 7. Commit hook: rustfmt + Clippy + tests

Rust has both: **rustfmt** (auto-formatter, `cargo fmt`) and
**Clippy** (linter, `cargo clippy`) — both installed here
(rustfmt 1.11.0, clippy 0.1.100). Implemented: `.githooks/pre-commit`
plus a GitHub Actions workflow (`.github/workflows/ci.yml`, Arch
container) running the same checks with `--release` tests.

- [x] Versioned `.githooks/pre-commit` running, in order:
      `cargo fmt --all -- --check`,
      `cargo clippy --all-targets -- -D warnings` (matches the
      warning-free invariant), `xvfb-run -a cargo test` (debug for
      hook speed; `--release` run stays manual per AGENTS.md).
- [x] `chmod +x .githooks/pre-commit`; document one-time setup
      `git config core.hooksPath .githooks` in `AGENTS.md`.
- [x] Hook fails the commit on any check failure; no auto-fix
      inside the hook (use `--check`, fix locally).

### 8. Line wrap by default, configurable, toggleable

Currently `EditorTab::new` sets `WrapMode::None` (horizontal scroll
only, `src/editor.rs`); `EditorSettings` has only `ruler` and
`completion_min_length`.

- [x] Default to wrapping long lines (`WrapMode::WordChar`).
- [x] Configurable via `[editor] wrap = true/false` (default `true`)
      in the config file, applied on load and on config reload.
- [x] Palette command "View: Toggle Line Wrap" (proposed hotkey
      `Alt+Z`, VS Code's) switching between wrap and horizontal
      scroll for all open editors immediately; horizontal scrollbar
      only needed in the unwrapped state.

### 9. BUG: blank editor after moving a tab into a split pane

Repro (clean tabs):

1. Open two tabs in one pane (`Ctrl+N` twice).
2. `Ctrl+Shift+→` — move the active tab into a new right split.
3. Either `Ctrl+W` (close the moved tab) or `Ctrl+Shift+←`
   (move it back) — the editor area becomes completely blank.
4. After `Ctrl+W`, `Ctrl+O` shows the empty-tree hint
   ("Ctrl+O to open a file") as if no tabs remained.

Expected: closing the moved tab leaves the other tab visible;
moving it back restores a single pane with both tabs.

Suspected area (not yet diagnosed): `move_tab` /
`remove_tab_entry` / `rebuild_root` / `add_tab_to_leaf`
(`src/app.rs`) — ordering around `unparent()` + `rebuild_root()` +
`refresh_leaf()`, and closed-tab widgets never being removed from
the old `GtkStack`. Existing `move_tab_*` tests assert tree state
only, not widget mapping, so they miss this.

- [x] Reproduce, find the root cause, fix it.
- [x] Add regression tests asserting the remaining leaf's stack
      visible child and tree leaf count after move-then-close and
      move-then-move-back.

## Baseline (audit, 2025-12-25)

No secondary process is offloaded today: no `std::thread::spawn`,
`rayon`, `tokio`, or `gio::Task` anywhere in `src/`. Only main-loop
deferral exists (300 ms debounces, 2 s poll, async file/choice
dialogs). All items below are currently synchronous on the main
thread.

## Work items

### W0 — Worker plumbing foundation

- [ ] Minimal worker mechanism: spawn a thread, send owned jobs over a
      channel, post results back to the main loop. Prefer one shared
      worker / small pool over spawning a thread per keystroke.
- [ ] Helper for "run `Fn(Snapshot) -> Result` off-thread, apply on
      main thread only if the generation is still current".
- Acceptance: a trivial job round-trips through the worker and the
  main loop without touching GTK objects off-thread; stale generations
  are dropped.

### P0 — Quick Open file indexing (`src/app.rs:1385`, `1974`)

Currently `refresh_palette()` re-walks the whole cwd with `WalkDir`,
stats every file, and sorts all results on **every keystroke** in the
palette (and on `Ctrl+P`).

- [ ] Walk on a worker thread; filter/sort results on the main thread.
- [ ] Cache the file list; invalidate only when needed (e.g. on
      palette open or directory change), not per keystroke.
- [ ] Debounce palette input before dispatching a search.
- Acceptance: typing in Quick Open never blocks on directory walking;
  opening `Ctrl+P` in a tree containing `target/` stays responsive.

### P0 — Find / replace (`src/app.rs:1105`, `1200`, `1303`)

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

### P1 — Auto-fill word index (`src/editor.rs:172`, `228`)

`maybe_suggest()` copies the whole buffer and rebuilds a full word
frequency `HashMap` from scratch on every 300 ms debounce fire.

- [ ] Maintain an incremental word-frequency index (built on file
      load, updated on buffer changes) **or** scan a snapshot on a
      worker thread and return only the chosen suggestion.
- Acceptance: ghost suggestion cost is independent of re-scanning the
  whole document per suggestion.

### P1 — Markdown preview (`src/preview.rs:86`, `src/app.rs:1038`)

`render()` parses the whole document with `pulldown-cmark` and inserts
per event on the main thread, and decodes local images synchronously
on every render.

- [ ] Parse on a worker thread into an intermediate representation;
      insert into the `GtkTextBuffer` on the main thread.
- [ ] Cache decoded image textures; decode misses off the main thread.
- Acceptance: editing a large Markdown file with a preview open keeps
  typing responsive; re-renders do not re-decode unchanged images.

### P2 — Async file open / save (`src/editor.rs:242`, `250`)

`load_file` / `save_file` use blocking `std::fs::read_to_string` /
`write` on the main thread.

- [ ] Load via `gio::File::load_contents_async` (or worker thread);
      save via `replace_contents_async` (atomic, temp-file based).
- Acceptance: opening/saving a large or slow file does not freeze the
  UI; save is atomic (no partial file on crash).

### P2 — Startup cost (`src/main.rs:23`, `src/app.rs:358`)

Startup reads and parses all ~170 bundled `.lang` files eagerly, and
`load_schemes()` rewrites both scheme XML files + `force_rescan()`s
twice.

- [ ] Load language specs lazily (only the language actually used).
  (The scheme-file/rescan part is folded into the system-theme
  migration above: scheme generation is deleted, not optimized.)
- Acceptance: startup time drops measurably; no eager parse of
  unused languages.

### P3 — Main-thread hygiene

- [ ] `refresh_leaf()` (`src/app.rs:501`) rebuilds the whole tab bar
      on every buffer change; rebuild only when dirty/active state
      actually changes.
- [ ] Replace O(n) `byte_from_char`/`char_from_byte` scans
      (`src/app.rs:1990`) with single-pass conversions where used
      repeatedly (`replace_one`, `select_next_occurrence`).
- [ ] External-change reload (`src/app.rs:1061`) inherits the async
      load from P2.

## Done criteria for this TODO

System-theme migration, all feature items, and the commit hook
checked, plus all P0/P1 worker items: no `std::fs` blocking
reads/writes or full-document scans on the main thread in
interactive paths (except small config loads), and the 38+ tests
still passing.

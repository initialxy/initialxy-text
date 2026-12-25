# AGENTS.md — initialxy-text

Light, fast, minimal plain-text editor for Arch Linux. Rust + GTK4 +
GtkSourceView 5. Hotkeys + command palette only: no menus, sidebar,
status bar, LSP, or extensions. Single machine, no packaging goals.
Second, additional goal: the editing experience must be as snappy as
possible — never block the main thread on secondary work; offload it
to a single worker thread without adding weight (see Worker design
below).
Every job is short and bounded by design (one directory, one
snapshot, one selection): no recursive walks, no indexing, no
long-running work of any kind. If a job looks long-running, redesign
it away — do not chunk or prioritize it.

## Current state

All planned work is implemented: tabs/splits, find & replace,
auto-fill, Markdown preview, palette, JSON formatting, join/sort
lines, set-language, line wrap, system GTK theme, pre-commit hook,
GitHub Actions CI, and worker-thread offloading (find, replace-all,
auto-fill, preview parsing, and file open run on the single worker
thread; saves are atomic temp-file + rename). 57 tests passing,
zero compiler warnings. Fix history is in `git log`.

## Build / test

```sh
cargo build --release
xvfb-run -a cargo test --release   # 57 tests; GTK tests use #[gtk::test]
```

Interactive verification on the Wayland/Sway session (no `xdotool` —
X11 only; use `wtype` for keys and `grimshot` for screenshots):

```sh
setsid ./target/release/initialxy-text /tmp/test.rs >/tmp/app.log 2>&1 < /dev/null &
swaymsg '[app_id=org.initialxy.Text]' focus
wtype -M ctrl -k n -m ctrl          # hotkey
wtype -d 30 "text"                  # typing
grimshot save output                # screenshot; crop by swaymsg rect
```

Kill with `pkill -x initialxy-text` (never `pkill -f` — it matches
its own shell). The app id is `org.initialxy.Text`; config is
`~/.config/initialxy-text/initialxy-text.toml` (editor settings
only); bundled language
specs are extracted to `~/.cache/initialxy-text/language-specs/`.

## Architecture

Single crate. The pane tree, tab stacks, palette, find bar, and
key handling all live in `src/app.rs` (`App` behind
`Rc<RefCell<App>>`); `src/main.rs` is the entry point and installs
language specs; `src/config.rs` owns TOML editor settings only
(no themes — the app follows the system GTK theme per
`REQUIREMENTS.md` §3); `src/editor.rs` is one
`GtkSourceView` buffer/view plus ghost auto-fill; `src/preview.rs`
is the native Markdown preview; `src/find.rs` is regex scanning and
`$n` expansion; `src/language.rs` maps extensions/shebangs to
language ids; `src/lang_specs.rs` is generated from
`data/language-specs/`; `src/worker.rs` is the single background
worker thread.

### Worker design

One worker thread fed by a `Mutex<VecDeque<Job>>` + `Condvar`
queue (not `mpsc`): submitting a latest-wins job (Find, Autofill,
Preview) replaces any pending job of the same kind — only the
latest survives. Discrete actions (ReplaceAll, Load) are never
coalesced. Jobs take immutable `Arc<str>` snapshots plus owned
`Send` data (pattern, path); GTK objects are never touched
off-thread, and results post back via `MainContext::invoke` +
`deliver_worker_result`. Every job carries a generation
(`Arc<AtomicU64>`); stale jobs are discarded before computing and
again on apply. No chunking, no priority queues — jobs are short
and bounded by design; a job that looks long-running gets
redesigned away. Saves stay synchronous (quit/close flows must
complete before proceeding) but atomic (temp file + rename);
preview image decode stays on the main thread but is cached by
path + mtime.

## Invariants (learned the hard way — do not regress)

- **Capture-then-borrow.** Never hold a `RefCell` borrow across a
  call that can re-borrow it (signal handlers, `set_text`, timers).
  Capture ids/values first; use `try_borrow`/`try_borrow_mut` in
  handlers that can re-enter. Several `RefCell already borrowed`
  aborts came from this.
- **Wire UI after `set_self()`.** Closures capturing `Weak<App>`
  must be installed in `App::wire_ui()`, called from `ensure_window`
  after `set_self()` — handlers wired in `App::new` capture a dead
  weak reference and silently no-op.
- **Generation-counter timers, never stored `SourceId`s.**
  `SourceId::remove()` unwraps internally, so removing an
  already-fired timer aborts. Use `timeout_add_local_once` plus a
  generation counter (`autofill_gen`, `preview_gen`,
  `pending_k_gen`); stale timers check and bail.
- **Char offsets, not byte offsets, for buffer operations.**
  `iter_at_offset`/`place_cursor` take character offsets. Mixing in
  byte offsets sends the cursor lines away in files with non-ASCII
  text. (Ghost auto-fill bug.)
- **Reparenting moved tabs:** `GtkStack::add_named` does not
  reparent, and a stale visible flag suppresses re-mapping.
  `add_tab_to_leaf` unparents, cycles hide/show, then adds.
- **Language specs are bundled.** Arch's `gtksourceview5` ships no
  `.lang` files. `install_language_specs()` extracts
  `data/language-specs/` to the cache dir and sets the
  `LanguageManager` search path before any language lookup.
  Vendored files were patched for GtkSourceView 5 (chained `map-to`
  resolved to direct `def:*`; exotic character classes simplified;
  short `\x{..}` escapes normalized). TypeScript highlights as
  `js` — GtkSourceView 5 dropped cross-language define-regex refs.
- **No app-level theming.** Colors come from the system GTK theme;
  syntax highlighting uses GtkSourceView's built-in `Adwaita` /
  `Adwaita-dark` scheme by dark preference (`App::system_scheme`).
  App CSS is layout/typography only (GTK theme variables if a color
  is unavoidable); no generated schemes, no TOML themes.
- **Dialogs are native** (`gtk::AlertDialog` via `show_choice`).
  Do not hand-roll dialog windows. Button labels carry Alt
  mnemonics (`_Cancel`, `Do_n't Save`, `_Save`).
- **Short jobs only.** No recursive directory walks, no indexing,
  no background scans. Work is bounded by one directory listing,
  one document snapshot, or one selection; if a path scans more
  than that, redesign it (one level, selection-only, incremental)
  rather than offloading a long job. Secondary work goes to the
  single worker thread (Mutex queue, coalesced by job kind) as
  immutable `Arc<str>` snapshots; stale results are discarded by
  generation counter, never applied.
- **Ghost suggestions** insert real text with a tag and move the
  cursor back; `dismiss_ghost` deletes the range. Keep the
  `internal_cursor_move` guard so cursor moves don't re-trigger
  suggestion scheduling.

## Testing conventions

- Headless tests: `#[gtk::test]` for anything touching GTK
  (sourceview5 asserts main-thread use). Keep tests in the module
  under test.
- `cargo build --release` must stay warning-free.
- Interactive changes should be verified with `wtype` + screenshots
  (crop using the window rect from `swaymsg -t get_tree`).
- Pre-commit hook (`.githooks/pre-commit`): `cargo fmt --all --
  --check`, `cargo clippy --all-targets -- -D warnings`, then
  `xvfb-run -a cargo test` (debug). One-time setup per clone:
  `git config core.hooksPath .githooks`. The hook never auto-fixes.
  GitHub Actions CI (`.github/workflows/ci.yml`) runs the same
  checks in an Arch container, with `--release` tests.

## Documentation map

- `REQUIREMENTS.md` — functional spec, look-and-feel contract
  (system GTK theme only), hotkey table, decisions.
- `README.md` — user-facing summary.

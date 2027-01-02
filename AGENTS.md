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

The editor and internal modularization are implemented: tabs/splits,
external file drag-and-drop, find & replace, auto-fill, Markdown preview,
palette, JSON formatting, join/sort lines, set-language, line wrap, system
GTK theme, pre-commit hook, GitHub Actions CI, and worker-thread offloading.
Find, replace-all, auto-fill, spell checking, initial/live preview parsing,
file open, and external-change stats use the single worker thread; saves remain
atomic temp-file + rename and synchronous.
The refactor includes typed commands, workspace/view separation,
concrete feature controllers, pure text/parser boundaries, explicit
composition/worker routing, ReplaceAll snapshot validation, and
asynchronous initial preview rendering, a typed Markdown document model,
stable scroll anchors, layout-spaced rules, shared find-tag construction,
FontModel-driven font family/size and metrics, shared table styling,
reparent-integration coverage,
JSON/Ruby/C# lexical coverage, source-scoped preview scheduling, shared
preview color resolution, language-registry metadata, typed table links and
heading anchors, recursive quote containers, per-tab indentation detection,
and worker-backed en_US Markdown spell checking, plus VS Code-aligned
regex find/replace semantics (line anchors, multiline `\n` matching,
regex-only replacement escapes). Tests live in
`tests/` as integration tests against the library's public API (no
`#[cfg(test)]` code in `src/`). Tests pass with zero compiler warnings.
Fix history is in `git log`.

## Build / test

```sh
cargo build --release
xvfb-run -a cargo test --release   # GTK tests use #[gtk::test]
make appimage                      # dist/initialxy-text-<version>-<arch>.AppImage
```

The Arch CI container installs `enchant`, `hunspell`, and `hunspell-en_us`
so `enchant-sys` can find `enchant-2.pc` and the spellcheck tests have an
en_US dictionary.

`packaging/build-appimage.sh` bundles the release binary plus its
`ldd` closure, GTK/GLib and Enchant/Hunspell en_US runtime data, desktop file
and icon into an AppDir and packs it with `appimagetool` (self-bootstrapped into
`dist/.tools/`; `APPIMAGETOOL`/`PATCHELF` override). It ends with a
headless Xvfb smoke test. `dist/` is gitignored.

Interactive verification on the Wayland/Sway session (no `xdotool` —
X11 only; use `wtype` for keys and `grimshot` for screenshots). Sway is
a tiling WM and may force the application window to its tile size; make
the test window floating with **Super+Shift+Space** before resizing or
checking layout:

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
only); bundled language specs are synchronized to
`~/.cache/initialxy-text/language-specs/`; GtkSourceView loads each
language on first use.

## Architecture

Single crate with a library/binary split. `src/lib.rs` holds every
module and `install_language_specs()`; `src/main.rs` is only the thin
GTK composition root (`Composition` owns the one application window
without a process-global app pointer). `src/app.rs` coordinates window,
files, quit, and high-level actions through `App` behind
`Rc<RefCell<App>>`.

- `appearance.rs`: shared system dark-preference selection of the editor
  GtkSourceView scheme (built-in Adwaita/Adwaita-dark or a drop-in theme).
- `font.rs`: single font provider/model boundary for GNOME/GTK settings,
  fallback resolution, immutable typography snapshots, CSS/Pango application,
  and font-derived editor/preview/table metrics.
- `preview_style.rs`: shared preview surface/syntax color and semantic-style
  resolver for CSS, text tags, and backing painting; it is not an app theme.
  Horizontal rules prefer `def:thematic-break`, falling back to
  `def:comment`, then translucent `text`.
- `commands.rs`: typed actions and metadata.
- `keys.rs`: keyval-based hotkey/chord dispatch (layout-independent; matches
  the raw keyval, not the produced character).
- `workspace.rs`: pure pane/tree/tab identity; `tab.rs`: GTK-backed entries.
- `pane_view.rs`: panes, stacks, tab bars, and safe reparenting.
- `palette.rs`: reusable list-palette component and item providers.
- `features/`: concrete Find, Preview, Autofill, and Spellcheck controllers;
  no plugin trait or feature registry. Preview owns source-scoped request state and
  lazily shared preview/table CSS providers; Spellcheck owns per-tab debounce
  and generation state; the app coordinates tab loading/retry state.
- `editor.rs`: one `GtkSourceView` buffer/view, full-height ruler overlay,
  ghost/spellcheck integration, per-tab indentation, and document revisions
  for stale ReplaceAll and spellcheck rejection.
- `indent.rs`: pure bounded indentation detection and tabs/spaces editing
  policy.
- `spellcheck.rs`: pure Markdown prose extraction and misspelling ranges;
  `spellcheck_native.rs`: lazy worker-local Enchant adapter.
- `text.rs`: pure offsets, suggestions, line edits, and JSON formatting.
- `files.rs`: bounded directory listing and atomic file I/O boundary.
- `find.rs`: pure regex/search options, VS Code-style multiline
  detection (`^`/`$` line anchors, `\n` cross-line matches) and
  regex-only replacement expansion (`$n`, `\n`/`\t`, case ops).
- `find_tags.rs`: shared editor/preview find-tag construction with stable
  names and functional highlight colors.
- `document.rs`: pure typed Markdown blocks/inlines, stable IDs, and
  character source ranges.
- `preview.rs`: pure Markdown parsing into `Document`/`RenderBatch` and
  language-aware tokenization; `preview_view.rs`: GTK rendering, native
  decorations/tables/images, semantic tags with `FontModel`-driven font
  family/size and metrics, layout-spaced rules,
  loading state, scroll anchors, and classified link interactions shared
  by prose and tables (internal paths open in-app via a host-installed
  handler, web URLs via the system launcher, same-document anchors navigate
  locally, and both link kinds use the same hand-cursor hover path).
- `language.rs`: the shared language registry for display names, IDs,
  extensions, special filenames, shebangs, Markdown aliases, keyword lookup,
  and curated lexical rules; `lang_specs.rs` and `lang_keywords.rs` are
  generated from `data/language-specs/`.
- `worker.rs`: the single background worker and typed result targets.
- `config.rs`: TOML editor settings plus an optional `theme` name for
  drop-in editor style schemes (GTK chrome follows the system theme and
  syntax uses the built-in scheme unless a `themes/<name>-light.xml` /
  `<name>-dark.xml` file is installed, per `docs/REQUIREMENTS.md` §3).

### Worker design

One worker thread fed by a `Mutex<VecDeque<Job>>` + `Condvar`
queue (not `mpsc`): Find, Autofill, and Spellcheck are latest-wins within
their destination; Preview jobs coalesce only for the same source path, so
independent Markdown sources retain pending work; ExternalCheck is
latest-wins by kind (one global poll snapshot). Discrete actions
(ReplaceAll, Load) are never coalesced. ReplaceAll and Spellcheck jobs also
carry a document-revision generation: buffer edits invalidate pending work,
and stale results are rejected on apply. Enchant sessions are lazy and
worker-local. Jobs take immutable `Arc<str>` snapshots plus owned `Send` data (pattern, path); GTK objects are never touched
off-thread. Results are plain `Send` values sent through a futures channel
to an application-owned `MainContext::spawn_local` receiver; `WorkerTarget`
routes by tab/source identity before controller application.
Generation-tracked jobs carry an `Arc<AtomicU64>` generation; stale
jobs are discarded before computing and again on apply. Load is
discrete and has no generation. No chunking or priority queues — jobs
are short and bounded by design; a job that looks long-running gets
redesigned away. Initial preview parsing uses the same Preview job
path; new tabs have a loading state and are refreshed on activation or
focus if a superseding job leaves them pending. Saves stay synchronous
(quit/close flows must complete before proceeding) but atomic (temp
file + rename); preview image decode stays on the main thread but is
cached by path + mtime.

## Invariants (learned the hard way — do not regress)

- **Capture-then-borrow.** Never hold a `RefCell` borrow across a
  call that can re-borrow it (signal handlers, `set_text`, timers).
  Capture ids/values first; use `try_borrow`/`try_borrow_mut` in
  handlers that can re-enter. Several `RefCell already borrowed`
  aborts came from this.
- **Install the weak self before wiring.** `App::new` installs its
  application-scoped `Weak<App>` before any callbacks are wired;
  `Composition::ensure_window` then calls `wire_ui()`. Do not reintroduce
  a thread-local app/self registry or capture a dead weak reference.
- **Generation-counter timers, never stored `SourceId`s.**
  `SourceId::remove()` unwraps internally, so removing an
  already-fired timer aborts. Use `timeout_add_local_once` plus a
  generation counter (the concrete feature controllers plus
  `pending_k_gen`); stale timers check and bail.
- **Char offsets, not byte offsets, for buffer operations.**
  `iter_at_offset`/`place_cursor` take character offsets. Mixing in
  byte offsets sends the cursor lines away in files with non-ASCII
  text. (Ghost auto-fill bug.)
- **Reparenting moved tabs:** `GtkStack::add_named` does not
  reparent, and a stale visible flag suppresses re-mapping.
  `PaneView::add_tab` detaches the old stack, cycles hide/show, then adds.
  `PaneView::rebuild` detaches only leaves in the new tree; stale leaves
  are released with the old root pane.
- **Language specs are bundled.** Arch's `gtksourceview5` ships no
  `.lang` files. The 80-file bundle contains 67 visible specs and
  13 shared dependencies. `install_language_specs()` synchronizes
  `data/language-specs/` to the cache dir and sets the
  `LanguageManager` search path before any language lookup; parsing is
  lazy on first use. Vendored files were patched for GtkSourceView 5
  (chained `map-to` resolved to direct `def:*`; exotic character classes
  simplified; short `\x{..}` escapes normalized; JSON literals are
  self-contained; PHP identifier ranges simplified). TypeScript
  highlights as `js` — GtkSourceView 5 dropped cross-language
  define-regex refs.
- **No app-level theming.** GTK chrome colors come from the system GTK
  theme; syntax highlighting uses GtkSourceView's built-in `Adwaita` /
  `Adwaita-dark` scheme by dark preference (`appearance::system_scheme`),
  overridable only by drop-in `themes/<name>-light.xml` /
  `<name>-dark.xml` GtkSourceView schemes selected by the config `theme`
  name (partial overrides via `parent-scheme`). App chrome CSS is
  layout/typography only (GTK theme variables if a color is unavoidable);
  no generated schemes, no TOML theme palettes.
- **Dialogs are native** (`gtk::AlertDialog` via `show_choice` /
  `show_error`).
  Do not hand-roll dialog windows. Button labels carry Alt
  mnemonics (`_Cancel`, `Do_n't Save`, `_Save`).
- **Short jobs only.** No recursive directory walks, no indexing,
  no background scans. Work is bounded by one directory listing,
  one document snapshot, or one selection; if a path scans more
  than that, redesign it (one level, selection-only, incremental)
  rather than offloading a long job. Secondary work goes to the
  single worker thread (Mutex queue, coalesced by job kind and destination)
  as immutable `Arc<str>` snapshots; stale results are discarded by
  generation or document-revision counters, never applied.
- **Ghost suggestions** insert real text with a tag and move the
  cursor back; `dismiss_ghost` deletes the range. Keep the
  `internal_cursor_move` guard so cursor moves don't re-trigger
  suggestion scheduling.

## Testing conventions

- Tests live in `tests/`, one file per module under test (e.g.
  `tests/preview_view.rs`), as integration tests against the library's
  public API. No `#[cfg(test)]` code in `src/` — if a behavior is only
  reachable through a private helper, decide whether that helper is a
  genuine public entry point (promote it, as was done for the preview
  geometry/typography helpers, `worker` queue introspection, and the
  `App` action surface) or whether a different public entry point
  already covers the behavior (rewrite the test against it, as was done
  for `preview_style` scheme colors and `Palette` item/dir state).
  Private functions are implementation details and must not be tested
  directly. Headless tests: `#[gtk::test]` for anything touching GTK
  (sourceview5 asserts main-thread use).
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

- [docs/REQUIREMENTS.md](docs/REQUIREMENTS.md) — functional spec,
  look-and-feel contract (system GTK theme only), hotkey table, decisions.
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — module ownership,
  data/control flow, worker routing, and concurrency invariants.
- `README.md` — user-facing summary and contributor documentation links.

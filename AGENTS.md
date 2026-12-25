# AGENTS.md — initialxy-text

Light, fast, minimal plain-text editor for Arch Linux. Rust + GTK4 +
GtkSourceView 5. Hotkeys + command palette only: no menus, sidebar,
status bar, LSP, or extensions. Single machine, no packaging goals.
Second, additional goal: the editing experience must be as snappy as
possible — never block the main thread on secondary work; offload it
to worker threads without adding weight (see `TODO.md`).

## Current state

M1–M5 implemented; 49 tests passing, zero compiler warnings. The
system-theme migration and editor features (`TODO.md` items 1–6,
8, 9) are implemented, as is the pre-commit hook (`TODO.md` item 7)
and GitHub Actions CI (`.github/workflows/ci.yml`); worker offloading
is specified in `TODO.md` and not yet implemented. Recent fix history (palette
crash, ghost cursor jump, find-bar rebuild, native dialogs, bundled
language specs) is in `git log`.

## Build / test

```sh
cargo build --release
xvfb-run -a cargo test --release   # 49 tests; GTK tests use #[gtk::test]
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
`DESIGN_SPEC.md`); `src/editor.rs` is one
`GtkSourceView` buffer/view plus ghost auto-fill; `src/preview.rs`
is the native Markdown preview; `src/find.rs` is regex scanning and
`$n` expansion; `src/language.rs` maps extensions/shebangs to
language ids; `src/lang_specs.rs` is generated from
`data/language-specs/`.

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

- `REQUIREMENTS.md` — functional spec, hotkey table, decisions.
- `DESIGN_SPEC.md` — look-and-feel contract: system GTK theme only,
  no app-level theming (the bespoke `ui_design_proposal/` was deleted).
- `README.md` — user-facing summary.
- `TODO.md` — both goals, system-theme migration, worker-offload
  (W0–P3), new features, and the commit hook.

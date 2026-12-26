# TODO — Feature-module re-architecture (App → host + registered features)

Status: **PLAN ONLY — awaiting review. No implementation started.**
Baseline: `4c3d0cb` (66 tests green, clippy/fmt clean, pushed to `main`).

## Goal

`src/app.rs` is 3,341 lines: the pane tree, tab/file core, and four
unrelated features (find, palette, preview, autofill) all live in one
`App` struct, with feature state scattered across ~25 `App` fields and
feature logic interleaved in `handle_key`, `wire_editor`, and
`apply_worker_result`.

Re-architect to a host + registered-features model:

- `App` becomes the **host**: window/overlay, pane tree, tabs,
  file open/save/quit, external-change poll, CSS, key dispatch,
  worker-result routing, and the feature registry.
- Each feature is a self-contained module owning its widgets, state,
  generation counters, signal wiring, hotkeys, palette commands, and
  worker-result handling.
- `App` manages a **library of registered features** and dispatches
  to them through one trait. Adding a feature = one new module + one
  registration line; no edits to `App` internals.

## Non-goals

- No behavior change: hotkeys, find UX, palette modes, preview,
  ghost auto-fill, worker coalescing, and all invariants in
  `AGENTS.md` stay as-is.
- No dynamic/runtime plugin loading (no `.so`, no config-driven
  enable/disable). Registration is compile-time only.
- No new features. No theming/LSP/sidebar/status bar (still out of
  scope per `REQUIREMENTS.md`).
- Core file/tab/pane operations are **not** features — they are the
  host. Only add-on features plug in.

## Target layout

```
src/
  main.rs            entry, set_self, language-spec install
  app.rs             HOST ONLY: App, Tree, Leaf, TabEntry, files,
                     quit/close flows, key dispatch, worker routing,
                     CSS, external-change poll, registry accessors
  feature.rs         Feature trait + CommandDef + registry helpers
  features/
    mod.rs           register_all() -> Vec<Box<dyn Feature>>
    find.rs          FindFeature    (was: App find fields/methods)
    palette.rs       PaletteFeature (was: App palette fields/methods)
    preview.rs       PreviewFeature (was: open_preview/submit_preview)
    autofill.rs      AutofillFeature(was: schedule_autofill, ghost keys)
  editor.rs, find.rs, language.rs, config.rs, preview.rs, worker.rs
                     unchanged (pure logic / widgets, no App knowledge)
```

Estimated end state: `app.rs` ~1,600 lines (core + tests), features
~1,700 lines total, trait ~150 lines.

## The `Feature` trait (src/feature.rs)

Lean hook set — only what the four features actually need. Hooks
take `&App` for read/submit-style work and `&mut App` where host
state must change. Features never hold an `Rc<App>`; signal
handlers capture `Weak<App>` via the existing `self_rc()` pattern.

```rust
pub trait Feature {
    fn name(&self) -> &'static str;

    /// Widgets to add as overlay children (find bar, palette box).
    /// Default: none. Called once from App::new.
    fn overlay_widgets(&self) -> Vec<gtk::Widget> { vec![] }

    /// Install signal handlers. Called from App::wire_ui(), i.e.
    /// AFTER set_self(), so Weak<App> closures are live.
    fn wire(&mut self) {}

    /// Palette commands contributed. Ids are globally unique;
    /// the palette aggregates core commands + every feature's.
    fn commands(&self) -> Vec<CommandDef> { vec![] }

    /// Run a palette command by id. Return true if handled.
    fn run_command(&mut self, app: &mut App, id: &str) -> bool { let _ = (app, id); false }

    /// Key handling, in registration order. Return true if handled.
    fn handle_key(&mut self, app: &mut App, keyval: gdk::Key, state: ModifierType) -> bool { ... }

    /// Worker-result routing. Return true if claimed.
    fn handle_worker_result(&mut self, app: &mut App, result: WorkerResult) -> bool { ... }

    /// Buffer `changed` (dirty marking stays in the host's
    /// wire_editor; features only do their debounced work).
    fn on_buffer_changed(&self, app: &App, editor: &Rc<RefCell<EditorTab>>) {}

    /// Editor tab created; features install their own buffer/view
    /// handlers here (autofill's cursor-moved ghost dismissal).
    fn on_editor_created(&self, app: &App, editor: &Rc<RefCell<EditorTab>>) {}

    fn as_any(&self) -> &dyn Any { ... }          // typed access for tests
    fn as_any_mut(&mut self) -> &mut dyn Any { ... }
}

pub struct CommandDef { pub name: &'static str, pub id: &'static str, pub shortcut: &'static str }
```

### Registry storage

```rust
pub struct App {
    ...
    features: Rc<RefCell<Vec<Box<dyn Feature>>>>,
}
```

`Rc<RefCell<…>>` is deliberate: dispatch needs `&mut App` and a
mutable feature at the same time (impossible with a plain
`Vec<Box<dyn Feature>>` field borrow), and `wire()` closures need
to reach features through `Weak<App>` after `set_self()`. The
inner `RefCell` borrow is independent of the `&mut App` borrow, so
this preserves the capture-then-borrow invariant: closures still
use `try_borrow`/`try_borrow_mut`, and dispatch happens only while
the host's own borrow is the one held by the key/worker entry point.

`App::new` constructs the features, adds their `overlay_widgets()`
to the overlay, and stores them. `App::wire_ui()` iterates and
calls `wire()` on each. `App::all_commands()` = core `commands()`
(static) + every feature's `commands()`.

### Dispatch order (preserves today's precedence)

1. `Ctrl+K` chord state (host): second key resolves to a command
   id (`save_all`, `close_all_pane`, `focus_*`, `preview_side`)
   and goes through `run_command`. Unrecognized chord falls through.
2. `Ctrl+K` sets `pending_k`.
3. Features in registration order: **Autofill** (ghost Tab/Esc/
   dismiss-on-other-key), **Palette** (Esc gate while visible,
   `Ctrl+Shift+P` / `Ctrl+P` / `Ctrl+G`), **Find** (`Ctrl+F`/`H`,
   `Alt+R`/`C`/`W`), **Preview** (`Ctrl+Shift+V`).
4. Host hotkeys: `F11`, `Ctrl+Tab`/`PageUp`/`PageDown`,
   `Ctrl+1..9`, arrows (move tab), undo/redo, zoom, `Ctrl+Shift+K`,
   `Ctrl+Shift+V` handled in step 3 — everything else maps to
   `run_command` where a command already exists.
5. Printable insertion → Autofill schedule (via `&App` hook).

Worker delivery: `apply_worker_result` iterates features; first
claim wins. `Load` is claimed by no feature and stays in the host.
Generation counters move with their feature (`find_gen`/`replace_gen`
→ Find, `preview_gen` → Preview, `autofill_gen` → Autofill); stale
checks move with the handlers that own them.

### Feature inventory

| Feature | Owns | Commands | Hooks used |
|---|---|---|---|
| `FindFeature` | bar widgets, flags, matches/current, both gens, highlights, replace | `find`, `replace` | `overlay_widgets`, `wire`, `commands`, `run_command`, `handle_key`, `handle_worker_result` |
| `PaletteFeature` | blocker/box/entry/rows, `PaletteMode`, items, `quick_open_dir`, `list_dir_entries` | `go_to_line`, `quick_open`, `set_language` | `overlay_widgets`, `wire`, `commands`, `run_command`, `handle_key` |
| `PreviewFeature` | `preview_gen`, `open_preview`, `submit_preview_for`, debounce | `preview`, `preview_side` | `commands`, `run_command`, `handle_key`, `handle_worker_result`, `on_buffer_changed` |
| `AutofillFeature` | `autofill_gen`, debounce, ghost key handling | — | `handle_key`, `handle_worker_result`, `on_buffer_changed` (schedule), `on_editor_created` (cursor-moved) |

Palette pseudo-ids (`dir:`, `file:`, `lang:`, `goto`, `up:`) stay
inside `PaletteFeature`; real command ids delegate to
`App::run_command`, which tries features first, then host commands.
`PendingKind::OpenPreview` becomes `run_command("preview")`.

## Phases (each independently green: fmt + clippy + tests + smoke)

- **Phase 0 — baseline.** ✅ Done: quality-push commit `4c3d0cb` pushed.
- **Phase 1 — trait + registry plumbing, extract Find.**
  Add `feature.rs` + `features/mod.rs`; `App` gains the registry,
  `wire_ui`/`apply_worker_result`/`handle_key` dispatch through it;
  move all find state/methods to `features/find.rs`. Host keeps
  `open_find`/`close_find`/`refresh_find` only as one-line
  delegations during this phase if tests need them. Move the
  `find_next_moves_only_current_tag` test into `features/find.rs`.
- **Phase 2 — extract Palette.** Move palette widgets/state/modes
  to `features/palette.rs`; `all_commands()` aggregation live.
  Move `list_dir_entries` + its test there.
- **Phase 3 — extract Preview.** Move `open_preview` /
  `submit_preview_for` / debounce from `wire_editor` /
  `Load` handling to `features/preview.rs`.
- **Phase 4 — extract Autofill.** Move `schedule_autofill`, ghost
  keys, cursor-moved handler to `features/autofill.rs`.
- **Phase 5 — dispatch cleanup.** Chord → command ids; remove all
  remaining host delegations and dead helpers; `commands()` becomes
  host-only static list. Final `app.rs` audit: no feature state
  fields remain.
- **Phase 6 — docs + verification.** Update `AGENTS.md`
  architecture section (trait, registration, dispatch order);
  delete this file (fold into `AGENTS.md` if anything remains);
  full `cargo build --release` + `xvfb-run cargo test --release`
  + interactive smoke (find, palette, preview, ghost, splits).

## Risks / invariants (must not regress)

- **Capture-then-borrow**: feature signal closures use
  `Weak<App>` + `try_borrow(_mut)` exactly as today; no `RefCell`
  borrow is held across `set_text`, signal handlers, or timers.
- **Wire after `set_self()`**: `wire()` is only called from
  `App::wire_ui()`, never from `App::new`.
- **Generation-counter timers**: debounce timers capture cloned
  `Arc<AtomicU64>` counters owned by the feature; stale timers
  bail on mismatch. No stored `SourceId`s.
- **Char offsets, not byte offsets** for all buffer operations.
- **GtkStack reparenting** (`add_tab_to_leaf`) is host-only and
  untouched by this refactor.
- **Worker staleness**: generation checks stay in the feature
  handler that owns the counter; `deliver_worker_result` still
  uses `try_borrow_mut`.
- **No behavior drift**: every phase is verified by the existing
  66 tests plus a manual hotkey smoke; phases are separate commits
  so a regression can be bisected to one feature.

## Decisions to confirm (recommendations in brackets)

1. **Registry storage**: `Rc<RefCell<Vec<Box<dyn Feature>>>>`
   (needed for simultaneous `&mut App` + `&mut feature` dispatch)
   vs. concrete typed fields (no trait needed, but then it's not a
   plugin system). **[Registry.]**
2. **Host commands stay in `App`** (`new`/`open`/`save`/pane ops)
   vs. a `CoreFeature`. **[Stay in `App`.]**
3. **Compile-time registration only**, no dynamic loading or
   config toggles. **[Yes.]**
4. **Dispatch order** as listed above (Autofill → Palette → Find
   → Preview → host). **[Approve.]**
5. **Lean trait** (8 hooks + `as_any` for tests) — add
   `on_focus_changed`/`on_tab_closed` only if a phase proves it
   necessary. **[Lean.]**
6. **Branch strategy**: implement on `refactor/features` (one
   commit per phase), merge to `main` when Phase 6 is green, vs.
   committing phases directly to `main`. **[Branch.]**

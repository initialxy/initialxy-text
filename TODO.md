# TODO — Recommended internal modularization plan

Status: **STRUCTURAL REFACTOR COMPLETE — Phase 8 deferred; final interactive verification remains partial.**
Baseline: `e5d9129`; the working tree was clean when this plan was written.
Current branch: `refactor/internal-modules`.

## Goal

Reduce the responsibilities concentrated in `src/app.rs` by separating:

- application coordination from feature implementation;
- pane/tab models from GTK pane/tab views;
- commands and hotkeys from palette presentation;
- feature state, timers, and worker results from the host;
- pure text/search/preview logic from GTK and file I/O.

This is an **internal modularization plan**, not a plugin-system plan.

## Guiding decisions

1. Use concrete feature modules/controllers initially. Do **not** introduce a
   universal `Feature` trait or `Rc<RefCell<Vec<Box<dyn Feature>>>>` registry.
2. Use one typed `Action`/`CommandId` registry for command metadata, hotkeys,
   and palette commands. Do not retain parallel string-based dispatch.
3. Make the palette a reusable UI component with item providers. It is not a
   feature merely because it has state.
4. Separate the workspace/pane model from its GTK view and centralize tab
   identity/lookups.
5. Give find, preview, and autofill concrete controllers that own their state,
   generations, timers, and result handling. The host coordinates them.
6. Route worker results explicitly by target/type. Do not use registration
   order or “first claim wins” as the routing policy.
7. Structural phases should preserve behavior. Performance or behavior changes
   are separate follow-ups with their own tests and verification.

## Explicit non-goals

- No dynamic/runtime plugin loading or config-driven plugin enable/disable.
- No new editor features, theming system, LSP, sidebar, status bar, or other
  scope expansion.
- No wholesale replacement of GtkSourceView, GTK, the worker thread, or the
  existing undo model.
- No fixed line-count target for `app.rs`; the goal is clear ownership, not an
  arbitrary size.
- No behavior change during the structural refactor unless a phase explicitly
  calls it out and verifies it separately.

## Target responsibilities

The exact file names may be adjusted, but responsibilities should remain
clear:

```text
src/main.rs          process setup and application composition
src/app.rs           host coordination: window, files, quit, high-level actions
src/commands.rs      typed actions, command metadata, key/palette dispatch
src/workspace.rs     pane/tree model, tab identity, tab lookup
src/pane_view.rs     GTK panes, stacks, tab bars, reparenting
src/tab.rs           GTK-backed tab entries and typed tab variants
src/palette.rs       reusable list-palette component and item providers
src/features/mod.rs  concrete feature/controller collection
src/features/find.rs       FindController and FindBar
src/features/preview.rs    PreviewController
src/features/autofill.rs   AutofillController
src/editor.rs        EditorTab GTK integration
src/text.rs          pure text transformations and offset/range helpers
src/files.rs         file I/O boundary
src/find.rs          pure regex/search helpers and shared search options
src/preview.rs       pure Markdown parsing and typed render operations
src/preview_view.rs  GTK preview rendering, tags, and image decoding
src/worker.rs        worker transport and explicit result delivery
src/language.rs      curated language registry
src/config.rs        configuration schema and loading
```

A concrete `Features` collection is sufficient for now. A common trait should
only be reconsidered if a later, concrete need demonstrates that it removes
more complexity than it adds.

## Implementation status

- [x] Phase 0 automated baseline on the refactor branch (formatting,
  clippy, release build, and tests); interactive smoke checks are tracked in
  Phase 9.
- [x] Phases 1–2: typed commands/palette and workspace/pane/tab separation.
- [x] Phases 3–5: concrete Find, Preview, and Autofill controllers,
  including debounce/generation state and typed worker targets.
- [x] Phase 6: pure text helpers, filesystem boundary, language metadata,
  and pure-preview/GTK-view separation.
- [x] Phase 7: application-owned weak self references and explicit
  composition; no process-global `EDITOR_APP`/`SELF_WEAK`.
- [ ] Phase 8: performance/behavior follow-ups remain separate decisions;
  worker-offline operation is present and must remain present.
- [ ] Phase 9: architecture documentation and release checks are complete;
  the full interactive checklist below is not yet finished.

### Current verification state

- Automated checks pass: formatting, clippy with warnings denied, release
  build, and **80 release tests**.
- Interactive smoke checks completed: file opening; find/replace one/all;
  initial and live preview; autofill accept/dismiss; tabs/splits/last-tab
  close; Quick Open and the command palette.
- Interactive checks still to perform: regex/case/word toggles; every palette
  mode and keyboard chord; preview splitting/moving; stale autofill timers;
  close-all, quit, and dirty prompts; save/save-as/config reload and
  external-change handling.
- This plan is retained as the execution record.

## Execution phases

Each phase should be independently buildable and verified with formatting,
clippy, tests, and the relevant interactive smoke checks. Use a refactor
branch and one commit per phase; do not merge until the final verification.

### Phase 0 — Establish the baseline

- Confirm the branch and clean starting state.
- Run:
  - `cargo fmt --all -- --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo build --release`
  - `xvfb-run -a cargo test --release`
- Record the current interactive behavior for find/replace, palette modes,
  preview, autofill, tabs/splits, close/quit, and file opening/saving.

### Phase 1 — Typed commands and reusable palette

- Add `commands.rs` with typed `Action`/`CommandId` and command metadata.
- Make command metadata, keyboard dispatch, chord resolution, and palette
  command entries use the same action definitions.
- Replace dynamic palette string IDs with typed targets for actions, paths,
  directories, languages, and go-to-line.
- Extract the reusable list-palette component: widgets, filtering, selection,
  scrolling, and open/close behavior.
- Keep command, Quick Open, go-to-line, and language selection as providers;
  do not make `PaletteFeature` a trait-registered feature.
- Preserve current modal and chord precedence explicitly rather than relying
  on feature registration order.
- Add tests for action uniqueness/dispatch and palette/hotkey consistency;
  retain existing palette and keyboard regression tests.

### Phase 2 — Workspace model, pane view, and tab identity

- Separate the pane/tree model from GTK widgets.
- Introduce a typed tab ID and centralize tab lookup/indexing, replacing
  repeated full-tree scans where practical.
- Move `GtkPaned`, `GtkStack`, tab-bar construction, visibility, and
  reparenting into the pane view.
- Keep file/tab/pane operations as host/workspace responsibilities, not a
  `CoreFeature` plugin.
- Preserve split creation, tab moving, close-all, quit, and last-leaf merging
  behavior. Keep close/quit continuations host-local unless they obstruct the
  model/view boundary.
- Add pure model tests where possible and retain the existing GTK reparenting
  and mapping regressions.

### Phase 3 — Extract Find as a concrete controller

- Move find bar widgets, options, matches, current index, generations,
  highlighting, and replacement behavior into `FindController`/`FindBar`.
- Share search options and result types between the UI, pure find logic, and
  worker jobs.
- Give find results an explicit target and controller; do not route them
  through a generic first-claim feature hook.
- Move the find tests alongside the controller/pure search logic.
- Preserve current coalescing and replacement semantics initially. Changes to
  replacement matching or per-tab coalescing belong in a later follow-up.

### Phase 4 — Extract Preview as a concrete controller

- Move preview opening, source linking, debounce scheduling, generation state,
  and preview-result application into `PreviewController`.
- Keep Markdown parsing separate from GTK rendering and image loading.
- Use explicit source/preview identities internally without changing the
  existing visible deduplication behavior during this phase.
- Preserve the current initial-render behavior for now; moving initial parse
  work to the worker is a separate performance change.
- Retain preview parsing/rendering tests and add controller/result-routing
  coverage where it does not require GTK.

### Phase 5 — Extract Autofill as a concrete controller

- Move ghost key handling, debounce scheduling, generation state, and
  autofill-result application into `AutofillController`.
- Keep ghost text and cursor movement in the editor view, with the controller
  coordinating scheduling and stale-result rejection.
- Preserve focus rules, dismissal behavior, character offsets, and timer
  generation semantics.
- Move the relevant autofill tests with the controller/pure suggestion logic.

### Phase 6 — Separate supporting responsibilities

- Move generic character/byte range and pure line-editing helpers into
  `text.rs` where they are shared beyond `EditorTab`.
- Give file loading/saving/metadata a clear `files.rs` boundary; do not make a
  file operation mutate GTK state implicitly.
- Consolidate language metadata in `language.rs` rather than adding more
  scattered special cases.
- Keep preview parsing/render operations typed and separate from GTK apply
  logic.
- Configuration schema/default generation may be simplified with serde, but
  this is lower priority than the structural work.

### Phase 7 — Remove implicit ownership where practical

- Replace the remaining global `EDITOR_APP`/`SELF_WEAK` dependencies with
  explicit composition and application-scoped callbacks/dispatch where
  feasible.
- Do not introduce another global registry or another nested `RefCell` to
  solve feature dispatch.
- If global self references remain temporarily during extraction, preserve
  the existing initialization and capture-then-borrow rules; the final design
  should make initialization order explicit.

### Phase 8 — Separate behavioral/performance follow-ups

Evaluate these only after the structural refactor is green, and give each its
own decision and tests:

- coalescing worker jobs per tab/feature rather than globally by kind;
- parsing the initial preview on the worker;
- moving Quick Open directory listing, external-change metadata checks, and
  image decoding off the main thread;
- revisiting synchronous save behavior and its close/quit continuation
  semantics.

Do not silently bundle these changes into the no-behavior-change refactor.

### Phase 9 — Documentation and final verification

- Update `AGENTS.md` architecture documentation to describe the concrete
  modules and dispatch/ownership rules.
- Update user documentation only if behavior or usage changes.
- Fold this plan into the project documentation or remove it when complete.
- Run all release checks again and perform interactive smoke testing for:
  - find, replace one/all, regex/case/word toggles;
  - every palette mode, keyboard chords, and quick open;
  - preview initial/live rendering and splitting/moving;
  - autofill accept/dismiss and stale timers;
  - tabs, splits, close-all, quit, and dirty prompts;
  - open/save/save-as/config reload and external-change handling.

## Invariants to preserve throughout

- Capture values before borrowing; never hold a `RefCell` borrow across a
  call that can re-borrow it.
- Wire signal handlers only after the required application references exist;
  do not capture a dead weak reference.
- Use generation-counter timers, not stored `SourceId`s that may already have
  fired.
- Use character offsets for GTK buffer operations and byte offsets only for
  Rust string slicing.
- Preserve the tested `GtkStack` reparenting and visibility behavior.
- Keep language specs bundled and installed before language lookup.
- Keep dialogs native and retain system-GTK theming.
- Keep jobs short and bounded; use immutable snapshots and discard stale
  worker results.
- Do not add recursive walks, indexing, long-running background jobs,
  chunking, or priority queues.

## Definition of done

- `app.rs` coordinates the host and concrete controllers rather than owning
  feature-specific state and behavior.
- Commands and hotkeys share typed action definitions.
- Palette behavior is reusable and independent of individual features.
- Workspace model/view and tab identity are separated.
- Worker results have explicit routing and stale-result protection.
- No universal plugin/feature trait registry has been introduced.
- Formatting, clippy, release build, all tests, and interactive smoke checks
  pass without compiler warnings or behavior regressions.

# Architecture

`initialxy-text` is a single Rust crate (library + thin binary) with one GTK application window and
one background worker thread. The architecture deliberately separates
GTK ownership, pure text/model logic, concrete feature controllers, and
filesystem/worker boundaries.

The functional and look-and-feel contract is in
[REQUIREMENTS.md](REQUIREMENTS.md). Contributor-specific invariants and
commands are in [../AGENTS.md](../AGENTS.md).

## Design boundaries

- **GTK and application state stay on the main thread.** GTK objects are
  never captured by worker jobs. Main-thread code owns the `App`, tab
  buffers/views, pane widgets, dialogs, and configuration application.
- **Pure logic is independent of GTK.** Workspace tree algorithms, text
  transformations, regex/replacement helpers, Markdown parsing,
  indentation detection/editing, spellcheck prose tokenization, and
  configuration parsing can be tested without constructing widgets.
- **Feature controllers are concrete, not plugins.** Find, Preview,
  Autofill, and Spellcheck have their own controllers and generations. There is no universal
  `Feature` trait, runtime plug-in loader, or feature registry.
- **Secondary work is bounded.** The worker handles one document snapshot,
  one selection, or one file load at a time. There are no recursive walks,
  persistent indexes, chunking, priority queues, or async runtimes.
- **Saving is synchronous and atomic.** Close/quit continuations must be
  able to finish before proceeding. Saves use a sibling temporary file and
  rename rather than exposing a partially written destination.
- **The system GTK theme remains authoritative.** Application CSS is for
  layout and typography; syntax highlighting uses the built-in
  GtkSourceView schemes, overridable only by drop-in user style schemes
  (`[editor] theme = "..."` in the config, `themes/<name>-light.xml` /
  `<name>-dark.xml`, resolved by `appearance::scheme_for`). There is no
  generated theme or theme configuration system.

## Composition root and ownership

### `src/lib.rs` and `src/main.rs`

`src/lib.rs` is the library crate: every module plus
`install_language_specs()`. `src/main.rs` is only the thin binary: it
defines the `gtk::Application` (`org.initialxy.Text`) and the explicit
`Composition` root. `Composition` owns the single application window
through an `Rc<RefCell<Option<Rc<RefCell<App>>>>>`; activation and GTK
file-open callbacks reuse that window instead of creating process-global
application state.

`install_language_specs()` synchronizes the 80
bundled `.lang` files from `data/language-specs/` into the cache directory
and sets the `LanguageManager` search path before language lookup. Startup
does not eagerly parse them: `LanguageManager` loads each language on first
lookup and reuses it. The bundle has 67 visible specs and 13 hidden
shared dependencies. `App::new` also ensures installation, so tests that
construct an `App` directly get the same setup.

`build.rs` also generates pure keyword sets for Markdown fenced-code
highlighting from the same retained specs and their keyword dependencies.

### `src/app.rs`

`App` is the host coordinator. It owns the window, `Workspace`, the
`BTreeMap<TabId, TabEntry>` payload map, `PaneView`, configuration, `Palette`,
and the concrete Find, Preview, Autofill, and Spellcheck controllers. Find has one
`FindController` per `LeafId`, so each pane retains its own bar and query. It
also owns the single `Worker`, pending close/quit/save-as state, and timer
generations.

`App::new` constructs the widget overlay, starts the worker result receiver,
and installs the key, file-drop, close, and external-change handlers. The
`App` is shared as `Rc<RefCell<App>>`; each controller callback that needs
the host captures a `Weak<RefCell<App>>` rather than a strong reference.
`App::new` installs its weak self before `Composition::ensure_window` calls
`wire_ui()` to install the remaining UI callbacks. Font resolution and zoom
stepping/reset are delegated to `font.rs`: `App` owns one `FontProvider`, which
owns the live settings handles and current immutable `FontModel`. Config reloads,
system font changes, and zoom produce a new snapshot that `App` distributes to
editors, previews, and tables without performing typography calculations.

### State and widget ownership

| Type | Responsibility |
| --- | --- |
| `workspace::Workspace` | Pure `Tree`/`LeafState` model: leaves, tab order, active tab, focus, and ID allocation. |
| `tab::TabEntry` / `TabKind` | Stable `TabId` plus the GTK-backed payload: `Editor(Rc<RefCell<EditorTab>>)` or `Preview(Rc<RefCell<PreviewTab>>)`. |
| `pane_view::PaneView` / `LeafView` | `GtkPaned`, `GtkStack`, tab bars, per-leaf find-bar overlays over the stack only (below the tab bar, so the bar needs no tab-bar-height offset), leaf widget retention, and safe tab reparenting. |
| `editor::EditorTab` | One `GtkSourceView` buffer/view, path and dirty state, syntax/find/ghost/spellcheck tags, language override, per-tab indentation state, and document revision. |
| `preview_view::PreviewTab` | One read-only `GtkTextView`/`GtkTextBuffer`, source path, `loading: Cell<bool>`, find tags, link ranges and a host-installed classified-link handler, native table grids, local-image cache, quote/code/rule decoration ranges, layout-spaced rule tags, and source-ordered block-offset scroll anchors. |
| `app::App` | Coordinates all of the above; it is not a second model of tab or pane state. |

The workspace stores IDs and indices, while GTK payloads live in `tab.rs` and
the view modules. This keeps split/merge and navigation rules independently
testable without making `App` the owner of every widget operation.

## Module map

| Module | Technical responsibility |
| --- | --- |
| `src/appearance.rs` | Single owner for system dark-preference selection of the editor GtkSourceView scheme: drop-in `theme` scheme when installed, else built-in Adwaita/Adwaita-dark; owns the themes search-path install and rescan. |
| `src/font.rs` | Single font boundary: owns GNOME/GTK settings access and change subscriptions, resolves immutable `FontModel` snapshots with independent preview-prose and editor/code defaults (including optional config `font` and `monospace_font` overrides), and owns font roles, proportional zoom, CSS/Pango conversion, tag/table application, and font-derived metrics. No other module reads live font settings. |
| `src/commands.rs` | Typed `Action`, `CommandDef` metadata, `COMMANDS`, and typed `PaletteTarget` destinations. |
| `src/keys.rs` | Keyval-based hotkey/chord dispatch (matches the raw keyval, not the produced character, so hotkeys work on non-Latin layouts); `App::handle_key` delegates here. |
| `src/workspace.rs` | Pure binary pane tree, leaf/tab identity, split/merge, focus, and navigation calculations. |
| `src/tab.rs` | `TabId`, `TabEntry`, and editor/preview payload variants. |
| `src/pane_view.rs` | GTK pane/stack/tab-bar view, empty-workspace mounting, and structural reparenting safeguards. |
| `src/quick_start.rs` | Centered two-column empty-workspace guide with plain labels and native keycap widgets; it only displays existing bindings. |
| `src/palette.rs` | Reusable list palette, query/selection state, and command, Quick Open, go-to-line, and language providers. |
| `src/features/find.rs` | Find/replace bar, search options, match navigation, replacement actions, and find/replace generations. |
| `src/features/preview.rs` | Preview lookup/creation, one lazily initialized shared preview CSS provider and table-padding provider, source-scoped result application, debounce scheduling, and parse-job submission. |
| `src/features/autofill.rs` | Ghost-key handling, debounce scheduling, suggestion submission, and cursor/focus/generation validation. |
| `src/features/spellcheck.rs` | Per-tab debounce/submission state, revision validation, and worker-result application to editor underline tags. |
| `src/indent.rs` | Pure bounded document-prefix detection and tabs/spaces indentation policy; no GTK or global state. |
| `src/spellcheck.rs` | Pure Markdown prose extraction, exclusions, character ranges, and dictionary-independent misspelling checks. |
| `src/spellcheck_native.rs` | Worker-local lazy Enchant broker/dictionary adapter; no GTK or main-thread dictionary initialization. |
| `src/features/mod.rs` | Concrete feature module exports and the shared `Debouncer` (generation-checked `DEBOUNCE` timer used by Find, Preview, Autofill, and Spellcheck); no plug-in abstraction or registry. |
| `src/editor.rs` | Editor buffer/view, full-height ruler overlay, dirty/path state, ghost insertion, scheme-colored spellcheck underline tags, indentation application, character/byte conversion, and document revisions. |
| `src/text.rs` | Pure offset conversion, word suggestions, line edits, sorting, and JSON/JSONL formatting. |
| `src/find.rs` | Search options (`Search::compile`), VS Code-style multiline detection, regex construction with line anchors, and regex-only replacement expansion (`$n`, escapes, case ops). |
| `src/find_tags.rs` | Shared editor/preview `find-match` and `find-current` tag construction, preserving their existing functional colors. |
| `src/document.rs` | Pure typed `Document`/`Block`/`Inline` values, deterministic content-derived block IDs, character source ranges, and source-map conversion. |
| `src/preview.rs` | Pure `pulldown-cmark` parsing into `Document`, `RenderBatch`/`RenderOp` values (including source-ordered nested anchor blocks), and lightweight fenced-code highlighting; no GTK types. |
| `src/preview_view.rs` | Main-thread Markdown rendering, semantic tag construction, native decorations, links, table grids, image caching, and generation-safe scroll restoration. It consumes `FontModel` for family/size typography and font-derived line/table metrics. |
| `src/preview_style.rs` | Shared preview surface/syntax color and semantic-style resolver for CSS, text tags, and the backing painter; derives from the active editor scheme without defining an app theme. Horizontal-rule color prefers `def:thematic-break`, falling back to `def:comment`, then translucent `text`. |
| `src/files.rs` | Text loading (with a 32 MiB guard and a lossy UTF-8 fallback), lexical absolute/relative path helpers for Copy Path and Copy Relative Path, modification-time checks, one-level directory listing, and atomic saves with unique temp names and mode preservation. |
| `src/language.rs` | Shared language registry for display names, GtkSourceView IDs, extensions, special filenames, shebangs, Markdown aliases, keyword lookup, comment prefixes, and curated preview lexical metadata. |
| `src/lang_specs.rs`, `src/lang_keywords.rs`, `build.rs` | Generated embedded language specs and pure Markdown keyword sets from the retained bundled files. |
| `src/config.rs` | TOML parsing/loading for editor settings (including optional `font` and `monospace_font` descriptions, `theme`, indentation defaults, and `use_spell_check`); `themes_dir()` locates drop-in schemes. |
| `src/worker.rs` | Queue, worker loop, job/result types, computation entry points, targets, and generation checks. |

`RenderBatch` retains the flat `RenderOp` stream and the operation range
for each typed block. The main thread applies those operations in block
order, recording buffer start/end offsets for stable scroll anchors.
Tables remain structured in `RenderOp::Table` until the main thread
creates a native `GtkGrid` at a `GtkTextChildAnchor`. Cell labels wrap
and follow preview zoom; the grids scroll with the text view and are
detached before every refresh. Reparenting clears the old grid minimum
and uses a generation-checked short timeout to apply the new viewport
width, preventing a stale table from locking a split open. The scrolled
window allows a content minimum smaller than its child, and width
calculations use the smallest non-zero ancestor allocation so an
anchored table cannot inflate the outer preview. Code panels and rules
use the same allocated-width and GTK coordinate conversions. The preview
controller owns one shared display CSS provider and one shared table-padding
provider, with padding values supplied by `FontModel`; each tab retains both
without installing another display-wide stylesheet. GTK requires the table
provider on each label, while sharing the provider object keeps zoom updates
synchronized across preview tabs.
No browser engine or second parser is involved.

## Input and command flow

The window installs a capture-phase `EventControllerKey`; unhandled keys
continue to GTK widgets. Dispatch lives in `keys.rs` (`App::handle_key`
delegates), matching letters/digits on the raw keyval so hotkeys are
layout-independent; high-level commands go through the typed
`Action`/`COMMANDS` definitions rather than parallel string command
languages.

A capture-phase `GtkDropTarget` accepts `GdkFileList` and single-`GFile`
drops across the whole window, including editor and preview widgets.
`App::open_files` filters to local regular files and delegates each path to
`open_path`, so dropped files use the existing tab deduplication and
worker-backed loading. Other drag payloads, directories, and non-local URIs
are ignored; tab reordering remains keyboard/palette-driven.

The palette owns rows, filtering, selection, and Quick Open's current
one-directory location. It emits a `PaletteTarget`:

- `Action(Action)` for registry commands;
- `OpenPath(PathBuf)` for a file selected in Quick Open;
- `NavigateDir`/`ParentDir` for inserting a directory into the Quick Open
  path expression (only an explicit `cd` command rebases the directory);
- `SetLanguage(Option<String>)`, indentation policy/tab-size commands, and
  `GoToLine` for focused-editor actions. Editor Tab/Shift+Tab indentation
  runs only after ghost acceptance and palette navigation; Ctrl+Tab remains
  global tab cycling.

`App` executes the returned target. Thus palette activation and keyboard
dispatch share the same typed actions without making the palette depend on
the whole application. Copy Path and Copy Relative Path use this same action
path: `App` reads the focused editor or preview source path, obtains the
reference directory from `Palette::quick_open_dir()`, and delegates lexical
path conversion to `files::absolute_path`/`files::relative_path` before writing
to the GDK clipboard. Untitled buffers have no path and are no-ops; no
filesystem walk or worker job is involved.

Find/replace callbacks use `FindCallbacks` and carry their originating
`LeafId`; preview/autofill/spellcheck controllers expose narrow operations
to the host.
When a callback cannot borrow `App` because a GTK signal is already
re-entering, `defer_if_borrowed` retries delivery on the next GLib
idle turn instead of dropping the work.

## Workspace and view flow

1. `Workspace` changes the pure tree or leaf/tab state.
2. `App` updates the `tabs` payload map as needed.
3. `PaneView::rebuild` reconciles `GtkPaned` structure, retaining valid leaf
   containers and releasing stale ones.
4. `PaneView::refresh_leaf` updates tab titles, dirty markers, active pages,
   and callbacks using a signature to avoid unnecessary rebuilding.
5. Moving a tab detaches its old widget/stack parent, cycles visibility, and
   adds it to the destination stack. Focus and activation remain coordinated
   by `App` and `Workspace`.

These rules preserve GTK's reparenting and focus behavior; they are not
just cosmetic implementation details.

## Worker architecture

### Queue and thread

`Worker` owns one `std::thread::JoinHandle` and an `Arc<JobQueue>`. The queue
is a `Mutex<VecDeque<Job>>` plus `Condvar`; it is not an `mpsc` queue and no
async runtime is involved. The worker loop blocks on the condvar while idle,
checks whether a dequeued job is still current, computes a plain
`WorkerResult`, and sends it through a futures channel.

The application owns the receiving `MainContext::spawn_local` task. Worker
threads receive only owned/`Send` data, such as `Arc<str>` document
snapshots, paths, patterns, and IDs. GTK objects and `App` are never sent to
the worker.

### Job and result contracts

| Job | Input snapshot and identity | Computation | Result/application rule |
| --- | --- | --- | --- |
| `Find` | `Arc<str>`, `Search`, `LeafId`, `TabId`, generation | `compute_find` returns character-offset match ranges or a regex error; whole-document for multiline patterns, per line otherwise | Latest-wins Find within a leaf; result is routed to that leaf/tab and checked before highlighting. |
| `ReplaceAll` | `Arc<str>`, `Search`, template, `LeafId`, `TabId`, replacement generation, and document revision | `compute_replace_all` returns the complete replacement document or an error; per line for non-multiline searches, whole-document otherwise, with regex-only template expansion | Discrete job; apply only if both the replacement generation and editor revision are still current. |
| `Autofill` | `Arc<str>`, cursor character offset, minimum prefix length, `TabId`, generation | `text::suggest_suffix` returns an optional suffix | Latest-wins Autofill; result requires the same current generation, focused tab, and cursor. |
| `Preview` | `Arc<str>`, source path, generation | `preview::parse_document` plus `preview::render_batch` returns a `RenderBatch` | Latest-wins Preview for the same source; result is applied only to matching source previews with the current generation. |
| `Spellcheck` | `Arc<str>`, `TabId`, worker generation, and document revision | `spellcheck::find_misspellings` over Markdown prose with a worker-local Enchant session | Latest-wins Spellcheck per tab; both generations must remain current before underline ranges are applied. |
| `Load` | Path and `TabId` | `files::load` returns text or an I/O error, falling back to lossy decoding for non-UTF-8 files | Discrete job with no generation; result is routed to the requested tab. |
| `ExternalCheck` | Snapshot of `(path, last mtime)` pairs, generation | Stats each path; returns only paths whose mtime changed | Latest-wins by kind; result prompts Reload/Keep Editing for changed paths. |

`WorkerTarget` makes the destination explicit for every result: leaf and tab
IDs for Find and ReplaceAll, tab ID for Autofill, Spellcheck, and Load, and
source path for Preview. Delivery does not depend on controller registration
order or a first-claim callback.

Coalescing is intentionally **by job kind and destination**. A newly submitted
Find replaces only a pending Find for the same leaf; Finds in adjacent panes
survive together. Autofill is scoped by tab, while Preview coalesces only
with another Preview for the same source path; previews for different
sources survive together. Spellcheck coalesces only with another Spellcheck for
the same tab; running jobs cannot be cancelled. ReplaceAll and Load are
never coalesced; ExternalCheck coalesces only with another ExternalCheck
(the latest snapshot wins). Staleness is therefore enforced with generations
and revisions in addition to queue bookkeeping.

### Generations and revisions

`Generation` contains a submitted value and an `Arc<AtomicU64>` counter.
`Generation::is_current()` rejects a job after a newer generation is
submitted. The worker checks this before computing; controllers check it
again before applying the result.

ReplaceAll has two independent freshness checks:

- `FindController::replace_generation` changes when the find/replace entry or
  replacement options change, invalidating old replacement work.
- `EditorTab::revision` changes on buffer edits. The job carries the revision
  captured with its snapshot, and the result carries it back for comparison
  before the document is replaced.

This prevents a pending ReplaceAll from overwriting newer typing or applying
an obsolete replacement option set. Repeated ReplaceAll invocations use the
same generation invalidation rather than being silently coalesced.

Spellcheck has its own per-tab worker generation and also carries the editor
document revision. A newer request or any buffer revision change invalidates
the old job; the controller checks both values again before applying ranges.
This keeps underline tags tied to the exact immutable snapshot that produced
them, including edits, ghost acceptance, language changes, and tab closure.

### Result delivery

The worker sends `WorkerResult` values through the application-owned channel.
The main-context receiver calls `deliver_worker_result`, which routes by
`WorkerTarget` and applies the result through the relevant controller. The
host uses `Weak<RefCell<App>>` and `try_borrow_mut` where re-entry is
possible; a busy borrow is retried via `defer_if_borrowed` on the next
GLib idle turn instead of panicking or dropping the result silently. Spellcheck
results are plain character ranges and are applied only to the matching open
editor tab; dictionary failures clear markers without opening a dialog.

## Feature lifecycles

### Find and replace

Each leaf's find entry/option changes refresh that leaf's active editor or
preview through the worker, scanning document text (an unaccepted ghost
suggestion is excluded). `find::Search::compile` decides whether the
search is multiline (a literal newline or an unescaped `\n`/`\r`/`\W`
regex escape, as in VS Code): multiline searches scan the whole document
with `(?m)` line anchors, others scan line by line so `.`, `\s` and
negated classes cannot match the line break. Matches are stored as
character offsets, and next/previous navigation highlights via tags and
scrolls without moving the caret. Preview searches are read-only. Replace
one re-captures in the whole document so `^`/`$`/`\b` see the same
context the match was found with; Replace All submits a bounded
whole-document job and applies a current result as one
replacement/undo operation in the originating leaf. Replacement templates
expand escapes and `$` references only in regex mode. Document edits
(typing, paste, undo/redo, programmatic edits) invalidate the current
matches immediately via `schedule_find_for` in the editor `changed`
handler — only for the leaf whose active tab the edited editor is, and
only while its find bar is open — and re-run the search through a
300 ms generation-checked debounce (`FindController::schedule_refresh`),
so bursts of edits submit one worker job and stale offsets are never
navigated or replaced.

Every re-search enters through one policy gate,
`App::request_find_refresh(leaf_id, FindRefreshReason)`: query edits,
tab/pane changes, preview renders, and loads submit immediately,
while only `DocumentChanged` invalidates first and debounces. The
`changed` handler routes through `schedule_find_for`, which only
decides *which* leaf (the edited editor's, if it is its active tab);
the gate decides *how*. `refresh_find_for_leaf` is the single submit
path and enforces the open-bar guard. This is deliberately not an
event emitter: in a single-window `Rc<RefCell<App>>` app, direct typed
calls keep trigger sites grep-able and preserve the capture-then-borrow
and generation-timer invariants, while a pub/sub bus would hide them
and need subscription cleanup on leaf/tab close. The debounce timer
itself is the shared `features::Debouncer`, whose counter doubles as
the job generation for Preview, Autofill, and Spellcheck.

### Markdown preview

Opening a preview requires a saved Markdown source. `PreviewController`
creates an empty `PreviewTab` with `loading = true`; the app attaches the tab
and then submits an immutable `EditorTab::document_text()` snapshot. The
snapshot excludes an unaccepted ghost suffix, so suggestions are not rendered
as real document text.

The worker parses Markdown into a pure typed `Document`, then converts it
to a `RenderBatch` containing flat `RenderOp` values and per-block operation
ranges. `preview_view::apply` performs all GTK buffer/tag work on the main
thread, records derived block buffer offsets, and clears `loading`. Preview
requests and worker coalescing are scoped by source path. Scroll restoration
uses the visible block ID and intra-block character offset, with the old
offset fallback when no anchor survives; deferred restoration is invalidated
by newer renders or native user scrolling.

`RenderOp::Link` retains each destination and rendered character range;
an outer-container, capture-phase `GtkGestureClick` translates widget
coordinates (including the text view's top margin and scroll offset)
and hit-tests those ranges. `preview_view::classify_preview_link`
then classifies the destination against the source path: scheme-bearing
URLs (and `file:` URLs, which resolve to local paths) are `External`,
bare paths are `Internal` (resolved against the source directory, with
`#fragment`/`?query` stripped and `.`/`..` normalized lexically), and
bare `#fragment`/`?query` destinations are `Anchor`. `dispatch_preview_link`
handles `Anchor` targets locally through `PreviewTab::navigate_anchor` before
invoking the host handler. The app's `wire_preview_link` handler opens
`External` destinations asynchronously with `gtk::UriLauncher` (the default
browser for web URLs) and `Internal` paths as editor tabs via `App::open_path`;
it does not need a strong preview reference in its callback. Link ranges from
ordinary prose and typed table-cell inline metadata use this same dispatch;
heading slugs preserve duplicate-heading anchors. An `EventControllerMotion`
on the same container shows the hand ("pointer") cursor while hovering a link
range, restoring the
default cursor elsewhere. Visible preview find jobs are resubmitted
after a render replaces the buffer. While a new parse is pending, an
existing rendered preview remains visible.

Recursive blockquote containers and their stable IDs survive parsing and
rendering; `QuoteStart`/`QuoteEnd` operations let the main-thread decoration
layer paint depth-aware vertical bars using preview scheme and font metrics.
`anchor_blocks` is kept in source order (including nested children) so the
view's reverse containing-block search selects the innermost quote for scroll
restoration.

Live edits schedule a 300 ms debounced parse. Tab activation, focus, and
structural moves call `refresh_loading_preview`; if another Preview job
superseded the initial job, this submits a fresh generation rather than
leaving an empty loading tab indefinitely. Accepting or dismissing a ghost
also explicitly refreshes linked previews because changing only the ghost
tag does not emit the normal document-change signal.

Local images are decoded on the main thread and cached by path and
modification time. `ImageBlock` and `RenderOp::Image` carry both the URL and
alt metadata: alt text is not emitted as visible prose for a successful image,
but remains available for accessibility and failure placeholders.
`make_preview_image` uses `GtkPicture` with an aspect-ratio-preserving
allocation capped at 560 px. The renderer adds a trailing newline only when
the next `RenderOp` does not already start with one, keeping standalone parsed
image paragraph spacing symmetric while retaining line separation for
hand-built batches. Remote, missing, or undecodable images use placeholders; no
image fetch or GTK texture operation is moved to the worker.

### Markdown spell checking

`SpellcheckController` owns per-tab debounce timers, submitted revisions,
and worker generations. Loads, Save As language changes, explicit set-language
changes, and configuration reloads request an immediate check; buffer edits
use a 300 ms debounce. Requests carry an immutable `Arc<str>` snapshot and a
character-range result, never GTK objects. The worker lazily creates and
reuses one Enchant broker/dictionary session on its existing thread; pure
`src/spellcheck.rs` code extracts Markdown prose and excludes code, HTML,
image metadata, URLs/emails/autolinks, and link destinations while retaining
ordinary link labels.

The controller clears old markers when a new snapshot is pending, rejects
stale results by tab ID plus worker/document generations, and applies native
solid underline tags only on the main thread. The tag uses
`Pango.Underline.Single`; its independent `underline-rgba`
color is resolved from the active scheme (`def:error` first, with warning,
statement, and text fallbacks), never from a new app palette, and is refreshed
by `EditorTab::set_style_scheme`. `use_spell_check = false` or a
non-Markdown effective language invalidates work and clears markers; closing
a tab forgets its state. Dictionary initialization failures are retried on a
later request and do not produce modal errors. AppImage packaging relocates
Enchant with `INITXY_ENCHANT_PREFIX`/`enchant_set_prefix_dir` and bundles the
Hunspell provider plus en_US data; no second asynchronous checking engine is
introduced.

### Autofill

Typing schedules a 300 ms generation-checked timer. The timer submits a
snapshot and cursor position to the single worker. A current result for the
focused tab and cursor is inserted as a tagged ghost suffix, with the cursor
moved back to its original position.

`Tab` accepts the ghost, `Escape` dismisses it, and other unmodified keys
dismiss it before continuing normally. The `internal_cursor_move` guard keeps
programmatic cursor movement from scheduling another suggestion.

### Files, Quick Open, and external changes

File opening uses a discrete `Load` job over the path, then applies the text
on the main thread and initializes the editor/preview state. Saves use
`files::save_atomic` synchronously and refresh affected tabs/leaves after a
successful save. Close, Save As, and quit continuations retain their explicit
pending queues. Copy Path uses `files::absolute_path`; Copy Relative Path uses
`files::relative_path` with Quick Open's persistent reference directory (the
process cwd initially). Both commands also work from the command palette.

Quick Open lists exactly one directory with `files::list_dir_entries` and
filters entries by case-insensitive substring matching. Prefix matches are
ranked before substring-only matches; within each rank, directories (including
dot-directories) come before files, with each type sorted alphabetically
case-insensitively. Arrow-key selection is distinct
from the implicit first-row highlight: Tab inserts an explicitly selected or
empty-prefix highlighted row into the path, while Enter inserts directories and
opens files. With a nonempty prefix and no explicit selection, Tab completes
against one directory listing: a unique file is inserted in full, a unique
directory receives `/`, and multiple matches extend to their longest common
prefix. `cd` completion considers directories only. Mouse activation follows
the same rules, and directory rows never implicitly `cd`; only an explicit
`cd` command rebases the directory. Alt+BackSpace deletes the word behind the
cursor bash-style (`unix-word-rubout` via `Palette::delete_word_backward`):
one path segment with `/` as a word boundary, so repeated presses walk up
directories. Quick Open does not recursively scan a workspace. External-change checks stat mtimes
on the worker via `Job::ExternalCheck` and present native Reload/Keep Editing dialogs
where required.

## Main-thread invariants

The following rules are architectural constraints, not optional cleanup:

- **Capture, then borrow.** Never hold a `RefCell` borrow across a call that
  can re-borrow it (signals, `set_text`, timers, or dialogs). Capture IDs and
  values first; use `try_borrow`/`try_borrow_mut` in re-entrant handlers.
  Preview-local anchor dispatch must not capture a `PreviewTab` strongly from
  its own link handler.
- **Weak self before UI wiring.** `App::new` installs its weak self before
  `wire_ui` installs closures that capture it. Do not introduce a
  thread-local global application pointer.
- **Generation timers, not stored `SourceId`s.** One-shot timers capture a
  generation and bail when stale. Removing an already-fired `SourceId` can
  unwrap-fail.
- **Character offsets for GTK buffer operations.** `iter_at_offset`,
  `place_cursor`, match ranges, spellcheck ranges, and cursor positions use
  character offsets; convert to byte offsets only at string slicing boundaries.
- **Preserve GTK reparenting/focus safeguards.** Detach old parents before
  adding moved tabs, retain valid leaves during rebuilds, and avoid stale
  visible flags.
- **Keep worker payloads owned and `Send`.** Never capture GTK objects or
  mutable `App` state in a job. Enchant sessions remain worker-local and are
  created lazily; spellcheck jobs carry immutable text snapshots and IDs.
- **Keep jobs short and bounded.** If a proposed operation needs a recursive
  walk or persistent index, redesign the feature rather than chunking it.
- **Keep rendering and dialogs native/main-thread.** Image texture creation,
  GTK text-buffer application, and `gtk::AlertDialog` remain on the main
  thread.
- **Use display-line and allocated geometry.** Code panels and rules use
  GTK display-line locations and buffer/window/widget coordinate conversion;
  during reparenting, decorations and table sizing use the smallest non-zero
  ancestor allocation so stale child widths cannot inflate the outer preview.
  Scroll restoration remains generation-checked and bounded.

## Testing and validation

Tests live in `tests/`, one file per module, as integration tests
against the library's public API. There is no `#[cfg(test)]` code in
`src/`: a test that needs a private helper must either promote that
helper to a genuine public entry point or be rewritten against a
different public entry point. Anything touching GTK or GtkSourceView
uses `#[gtk::test]` and runs on the GTK main thread. The
current suite covers command metadata, workspace/view behavior, text and
offset helpers, regex/replacement, Markdown rendering, file helpers,
worker coalescing/targeting/staleness, ReplaceAll revisions, preview
loading/retry behavior, language-spec loading, editor/Markdown language
coverage, indentation policy/detection, Markdown prose exclusions, real
Enchant dictionary checks, and spellcheck debounce/staleness/tag application.
The suite includes narrow/wide
preview allocation, reparented link/table/selection integration, font
provider/model and multi-tab table zoom coverage, ruler geometry and font/zoom
tracking, strict JSON, case-sensitive Ruby,
C# verbatim strings, light/dark rendering, shared preview color resolution,
language-registry consistency, shared CSS provider coverage, and representative
GtkSourceView comparisons.

Use the repository checks before changing architecture:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo build --release
xvfb-run -a cargo test --release
```

The pre-commit hook runs formatting, Clippy, and debug tests; GitHub Actions
runs the release checks. Interactive GTK changes also need keyboard and
screenshot verification on the desktop session described in
[../AGENTS.md](../AGENTS.md).

## Related documentation

- [REQUIREMENTS.md](REQUIREMENTS.md) — user-facing behavior, hotkeys, and
  design decisions.
- [../AGENTS.md](../AGENTS.md) — contributor workflow, invariants, and
  interactive verification commands.
- [../README.md](../README.md) — build and user-facing overview.

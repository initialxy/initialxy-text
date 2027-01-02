# initialxy-text — requirements & design

Personal, single-machine (Arch Linux) plain-text editor. Extremely light,
fast, minimal UI. No release targets beyond "works on this box".

Status: **implemented and working** — tabs/splits, independent per-pane
find & replace, read-only preview find, auto-fill, Markdown preview with
native links, command palette, external file drag-and-drop, JSON formatting,
join/sort lines, set-language, line wrap, system GTK theme, and worker-thread
offloading (find, replace-all, auto-fill, spell checking, initial/live preview
parsing, file open, and external-change checks). ReplaceAll and spell-check
results are guarded against stale document snapshots, and initial previews use
a loading state. Per-tab indentation, Markdown quote containers, and shared
prose/table anchor navigation are implemented; pre-commit
hook and GitHub Actions CI in place.

## 1. Goals / non-goals

Goals:
- Startup in tens of ms, low idle memory (tens of MB, not hundreds).
- Plain text editing only. Tabs + split panes. Markdown preview.
- Syntax highlighting for a fixed, curated language set (about 80
  bundled specs, including shared dependencies). Word-based completion
  only. No language servers, no indexing, no navigation.
- Regex find & replace (default on), VS Code-style `$1` replacement.
- **Snappy: the GTK main thread must never block user interaction.**
  Secondary work (search, parsing, file loading) is offloaded to a
  single worker thread on owned snapshots — with a `std::thread`
  worker and a Mutex queue only, no async runtimes or persistent
  indexes (design detail in [AGENTS.md](../AGENTS.md)). Atomic saves remain
  synchronous so close/quit continuations can complete.
- **No long-running jobs, by design.** Every job in this app is
  short and bounded: one directory listing, one document snapshot,
  one selection. There is no recursive directory walking, no
  indexing, no background scanning of any kind — if a feature would
  need one, the feature is redesigned (one level, selection-only,
  incremental) instead of being made asynchronous. Offloading exists
  to keep *short* work off the main thread, not to make long work
  tolerable; chunking, priority queues, and progress reporting are
  therefore out of scope.
- **System-level GTK theming only, like gedit**: default colors and
  light/dark appearance come from the system GTK theme. No app-level
  theming and no light/dark toggle (§3); only the editor's syntax
  highlighting may be overridden with drop-in GtkSourceView schemes.
- Hotkeys + command palette only. No menu bar, no sidebar, no status bar.

Non-goals (explicitly out of scope):
- LSP / diagnostics / go-to-definition / auto-import / IntelliSense.
- Project/workspace explorer, file tree, terminal, debugger, git UI.
- Extensions/plugins, multi-user, cross-platform, packaging for others.
- Collaborative editing, cloud sync.
- App-level themes / light-dark mode; persistent indexes, daemons,
  recursive directory walks, or async runtimes (worker offloading
  stays `std::thread`-only).

## 2. Tech stack

| Layer | Choice | Why |
|---|---|---|
| Language | **Rust** (stable, 1.100) | Single fast binary, no runtime, good `regex` ecosystem. |
| GUI toolkit | **GTK4** via `gtk4` (gtk4-rs) | Native on Arch, Wayland+X11. No Electron/CEF. |
| Editor widget | **GtkSourceView 5** via `sourceview5` | Gives undo/redo, line numbers, bracket matching, and indent for free. Language definitions are **bundled** in `data/language-specs/` (Arch's `gtksourceview5` package ships none) and synchronized to the disk cache at startup; languages load on first use (§6). Auto-fill is our own debounced, frequency-ranked ghost-text suggestion (§6). |
| Markdown preview | **`pulldown-cmark`** → typed **`Document`/`RenderBatch`** → native **`GtkTextView`** + **`GtkGrid`** + decoration painter | Parse MD (GFM: tables, strikethrough, task lists, autolinks) into typed blocks, text-buffer tags, native table grids, and native code/rule decorations. No browser engine, no web process — preview costs almost no memory (§7). |
| Find/replace regex | **`regex`** crate | Linear-time, no backtracking. Supports capturing/named groups, alternation, character classes. No lookaround or backreferences (accepted limitation). Replacement expansion (`$1`, `${name}`, `$$`, `\n`/`\t`, case ops) implemented by us, VS Code-style and regex-mode only. |
| Spell checking | **Enchant 2 + Hunspell en_US** | Worker-local dictionary session over pure Markdown prose ranges; no second async engine or libspelling dependency. |
| Config | **TOML** (`toml` + `serde`) at `~/.config/initialxy-text/initialxy-text.toml` | One file, hand-edited; editor settings plus an optional editor theme name. See §4. |
| Misc | `dirs`, `serde_json` | Config paths; JSON pretty-printing. (Quick Open is a plain `read_dir` of one directory — no walking crate.) |

Rejected alternatives: Electron/Tauri+web UI (heavier, slower);
WebKitGTK for preview (a full browser engine, ~80–150 MB RAM even
for static HTML — defeats the lightness goal); egui/Iced (we'd
hand-roll undo, tabs, splits, highlighting, and a Markdown renderer);
Qt6/C++ (heavier, Rust/GTK bindings already present); Python+PySide
(interpreter startup/memory); tree-sitter (GtkSourceView's built-in
language specs cover the set; no incremental parsing needed).

Architecture (library + binary crate; host coordination is separate from
pure logic, GTK views, and concrete feature controllers):
```
lib.rs         library crate: all modules + language-spec installation
main.rs        explicit GTK composition root only
config.rs      TOML load, editor settings + theme name
commands.rs    typed actions and metadata
keys.rs        keyval-based hotkey/chord dispatch (layout-independent)
workspace.rs   pure pane/tree/tab identity; tab.rs owns GTK tab entries
pane_view.rs   GtkPaned/GtkStack/tab bars and safe reparenting
palette.rs     reusable list palette and item providers
app.rs         host coordination: files, quit, dialogs, high-level actions
editor.rs      GtkSourceView buffer/view, ruler, ghost/spellcheck tags, indentation state, and document revisions
indent.rs      pure bounded indentation detection and editing policy
spellcheck.rs  pure Markdown prose tokenization and misspelling ranges
spellcheck_native.rs worker-local Enchant session
features/      concrete Find, Preview, Autofill, and Spellcheck controllers
text.rs        pure offsets, suggestions, line edits, JSON formatting
files.rs       bounded directory listing and atomic file I/O
find.rs        find/replace regex scanning, VS Code-style multiline detection, $n expansion, search options
language.rs    extension/shebang → GtkSourceView language id
document.rs    pure typed Markdown blocks, inlines, IDs, and source ranges
preview.rs     pure pulldown-cmark events → Document and RenderBatch
preview_view.rs native GtkTextBuffer rendering, decorations, tables, images, and scroll anchors
preview_style.rs shared preview surface/syntax color and semantic-style resolution
worker.rs      single worker, typed targets, generation/revision checks, application-owned result channel
lang_specs.rs  generated: embedded language specs (see data/language-specs/)
lang_keywords.rs generated: pure keyword sets for Markdown code blocks
```

For module ownership, data/control flow, worker routing, and concurrency
invariants, see [ARCHITECTURE.md](ARCHITECTURE.md).

## 3. Look and feel — system GTK chrome, editor schemes

GTK chrome follows the system-level GTK theme, like gedit. Editor and
preview syntax colors use the editor scheme selected by the system
dark preference: GtkSourceView's built-in Adwaita/Adwaita-dark, or a
drop-in user scheme when configured (see below). The app supplies
layout and typography; there is no app-level theme or light/dark toggle.

- **No app-defined theme palette or generated schemes.** No `Theme` struct,
  TOML theme sections, or generated GtkSourceView style schemes. The one
  exception is drop-in user schemes: `[editor] theme = "my_theme"` selects
  `~/.config/initialxy-text/themes/my_theme-light.xml` /
  `my_theme-dark.xml` (plain GtkSourceView style schemes; use
  `parent-scheme="Adwaita"` / `"Adwaita-dark"` for partial overrides),
  falling back to the built-in scheme when a file is missing. Working
  templates live in `examples/sample_theme-light.xml` /
  `examples/sample_theme-dark.xml`. The
  variant follows the same system dark preference as the built-in
  schemes, and editor tabs re-apply the scheme on config reload
  (previews pick it up on their next render).
  `preview_style.rs` only centralizes derivation of preview surface and
  syntax colors from the active editor scheme for CSS, tags, and painting.
  GTK chrome uses theme variables; editor and preview syntax colors are read
  from that scheme. The shared `find_tags.rs` constructor preserves the
  existing find-match/find-current colors; changing those colors is a
  separate behavioral decision, not an app theme setting.
- **No app-level light/dark toggle.** The app has no separate theme
  switch or dark-mode setting. GTK follows the system theme
  automatically; changing the system theme changes the app. Syntax
  highlighting uses the editor scheme (built-in `Adwaita` /
  `Adwaita-dark`, or a configured drop-in theme) according to GTK's
  current color-scheme preference when editor settings are applied and
  when preview colors are resolved.
- **Default widgets, default styling.** Stock `gtk::Entry`,
  `gtk::Button`, `gtk::ToggleButton`, `gtk::AlertDialog`, etc.,
  with their system appearance. Application CSS sets layout, spacing, and
  scheme-derived preview styling; `FontModel` supplies font families and
  sizes. Preview CSS applies scheme-derived colors and semantic table-header weight, while font families,
  sizes, and font-derived metrics remain provider-owned.
- **Editor chrome is GtkSourceView's.** Default style scheme and
  buffer/view styling (line numbers, current line, bracket
  matching). Monospace with the optional `monospace_font` config description
  (family and optional size in points), overriding GNOME's
  `monospace-font-name`. Editor and inline/fenced preview code share this
  monospace role and its independent size. `Ctrl+=`/`-`/`0` zoom scales
  each font role proportionally; line spacing scales with that role's size.
  The shared font provider owns resolution and application. Ghost auto-fill
  text is dimmed only (reduced opacity, no custom hue).
- **Markdown preview** — prose uses the optional `font` config value,
  GNOME's `font-name`, then `system-ui`, with its own independent size
  fallback. The editor and inline/fenced code use `monospace_font`, GNOME's
  `monospace-font-name`, then the generic monospace fallback, with a separate
  size fallback. Neither configured family nor size affects the other role.
  Body text and fenced code each use a 1.65× line height based on their own
  role size, with font metrics compensating for their different families.
  Headings scale at 1.9/1.5/1.3/1.1× of the prose size, while inline and
  fenced code use the monospace size. Table text and padding use the prose
  size. Tables use native `GtkGrid` cells with wrapping, scheme-derived header
  and border styling, and padding proportional to the prose size. Inline code
  and code-panel backgrounds, table header backgrounds, and table borders
  use a 10% foreground tint; inline code text uses `def:statement`.
  Horizontal rules reserve symmetric layout spacing through a zoom-aware
  `rule` tag. Code panels and rules are painted by a native backing layer
  using the active GtkSourceView scheme; a rule uses the scheme's
  `def:thematic-break` foreground when defined, falling back to
  `def:comment` and then to `text` at 35% opacity, so a drop-in theme can
  recolor rules independently of comments. Their geometry follows display
  lines, scrolling, zoom, and the allocated pane width. Wrapped table
  cells and the scrolled window's content minimum keep narrow panes from being
  inflated by an anchored table.
- **Tabs, splits, palette, find bar** — default GTK surfaces and
  controls. Layout only: tab bar min-height 36 px, 4 px base
  spacing unit, palette rows 13 px, find bar top-right. The dirty
  indicator and active-tab marker use theme variables.
- **Dialogs** — native `gtk::AlertDialog` only.

## 4. Config

One TOML file: `~/.config/initialxy-text/initialxy-text.toml`. No UI.
Reloaded on startup (and automatically when the config file itself
is saved from an editor tab). Missing/invalid file: fall back to
defaults, warn, don't crash.

A fully commented sample explaining every field lives in
`examples/initialxy-text.toml`.

**Open the config file**: command palette → "Preferences: Open
Config File" opens it in a new editor tab (creating it from the
bundled defaults if it doesn't exist yet). No dedicated hotkey —
the palette is the entry point, as in VS Code.

The config holds **editor settings** in an `[editor]` table,
including an optional `theme` name selecting drop-in editor style
schemes from `~/.config/initialxy-text/themes/` (§3):

```toml
[editor]
# theme = "my_theme"   # themes/my_theme-light.xml / my_theme-dark.xml
# font = "Noto Sans 10"           # optional preview family and size in pt
# monospace_font = "JetBrains Mono 10"  # optional editor/code family and size
ruler = 120          # right-margin guide column; 0 disables it
completion_min_length = 3   # min prefix length for auto-fill
wrap = true          # wrap long lines (WordChar); false = horizontal scroll
use_spell_check = true  # en_US Markdown prose checking; false clears markers
default_indent_with_space = false  # false = tabs, true = spaces
default_tab_size = 2   # rendered tab width / Spaces-mode indent width
```

**Fonts**: `[editor] font` and `[editor] monospace_font` are optional
Pango-style descriptions such as `font = "Noto Sans 10"` and
`monospace_font = "JetBrains Mono 10"`. They directly override GNOME's
`font-name` and `monospace-font-name`; sizes are in points (pt), converted
to pixels using 1 pt = 96/72 px. The settings are independent: `font`
controls only Markdown Preview prose, while `monospace_font` controls the
editor and inline/fenced preview code. Each role uses configured size first,
then its corresponding GNOME size, then GTK's size and the default. If a
configured description omits its size, the corresponding system size remains
the fallback. Zoom is one proportional factor applied to each role's own
default, so it never makes either configured size override the other; `Ctrl+0`
restores both role defaults. Each resolved role retains the existing 8–32 px
clamp. `font.rs` resolves these inputs into one immutable font model;
config reloads, system font changes, and zoom update the snapshot distributed
to editors, previews, and tables. Config reloads preserve proportional zoom.

**Line wrap**: long lines wrap by default (`WrapMode::WordChar`);
`[editor] wrap = false` switches to horizontal scrolling instead.
A "View: Toggle Line Wrap" palette command (`Alt+Z`) switches
between the two for all open editors immediately.

**Right-margin ruler**: a faint, full-height vertical guide at the
configured column (default **120**), painted by a non-interactive
editor overlay after the text so it remains visible on empty rows.
It uses the active scheme's right-margin color — visual only:
no wrapping, no error highlighting, no enforcement. Positive values are
clamped to GtkSourceView's 1–1000 range; `0` disables the guide.
Changing `ruler` and saving the config file applies immediately to all
open editors. Font-size changes and zoom re-measure the guide against the
current text layout.

**Indentation**: `default_indent_with_space` defaults to `false` (literal
tabs), and `default_tab_size` defaults to `2`. In Tabs mode the tab size
changes only GtkSourceView's rendered tab stops; Tab inserts one `\t` and
Shift+Tab removes one leading tab. In Spaces mode the same value is the
actual number of spaces inserted or removed per level. Selections indent
whole lines, blank lines are left alone, existing tabs are never converted,
and edits do not align to the next tab stop. Unmodified editor Tab/Shift+Tab
is handled after ghost acceptance and palette navigation; Ctrl+Tab retains
its global tab-cycling meaning. Native GtkSourceView Enter auto-indent is
preserved.

Each open tab detects at most five useful samples from a bounded prefix
(16 KiB/200 lines), never rescanning the file per keystroke. For space-indented
samples, the inferred width is the GCD of their leading-space counts; mixed
tabs/spaces and ambiguous counts disable detection. Tabs do not reveal a
rendered width. Resolution is manual palette override > detected policy >
config default. The four palette commands are Indent with Tabs, Indent with Spaces, Set Tab Size to 2, and Set
Tab Size to 4. Detected/manual state is per open tab, survives config reloads,
and is released on close; nothing is persisted to disk or cached by path.

**Markdown spell checking**: `[editor] use_spell_check` defaults to `true`
and is the only global off switch. Markdown source editors check en_US prose
on open/load and after a 300 ms edit debounce on the existing worker. Fenced
and inline code, HTML, image alt metadata, URLs/email addresses, autolinks,
and link destinations are excluded; ordinary link labels remain prose.
Results are character ranges applied as native solid underline tags on the main
thread. The tag uses `Pango.Underline.Single` rather than a renderer-dependent
error underline. GtkTextTag's independent `underline-rgba` color comes from the
active syntax scheme: `def:error`, then `def:warning`, `def:statement`, and `text`
foregrounds (error/warning may also use their background). The text foreground
is not overridden, and a scheme/config reload updates the underline color. A
missing dictionary clears markers without a modal error. Setting
`use_spell_check = false`, changing to a non-Markdown language, or closing the
tab invalidates pending work and clears old markers. Suggestions/hover
popups are not part of this phase.

## 5. Tabs & split panes

- A pane is a leaf of a binary split tree built on `GtkPaned`
  (horizontal / vertical). Each leaf holds a tab stack.
- Tab bar is shown **only when the leaf has > 1 tab**.
- Each leaf owns its find bar, query, options, and match state. Searches
  in adjacent panes remain independent and can stay open simultaneously;
  moving or closing a leaf retains the state of the remaining leaves.
- **There is no "create empty pane" hotkey.** Splitting happens only
  by moving the current tab: `Ctrl+Alt+←` / `→` / `↑` / `↓` moves
  it into the pane on that side, creating a split in that direction
  if none exists (the tab leaves its old pane; if that empties the
  pane, the split merges). Moving a pane's only tab into a side with
  no existing pane is a no-op — create a new tab first (`Ctrl+N`)
  if you want a second pane. Palette commands "Move Tab to
  Left/Right/Up/Down Split" do the same. A tab can be a Markdown
  preview (§7); previews move like any other tab. Dragging tabs
  between panes is deferred (GTK4 drag on a custom tab bar +
  pane-tree reparenting is non-trivial); hotkeys + palette are the
  v1 mechanism.
- Closing the last tab of a leaf closes the leaf (merge the split). When
  the workspace is empty, a centered two-column quick-start guide reminds
  the user of the command palette, Quick Open, Markdown preview, new/close
  tab, and split-right bindings. It is informational and uses the existing
  hotkeys and palette; it adds no separate command dispatcher.
- Closing a dirty tab prompts (Save / Don't Save / Cancel) via a
  native dialog. `Ctrl+Q` / closing the window prompts for each
  dirty tab in turn; Cancel aborts the quit.
- No drag-and-drop tab reordering in v1 (hotkeys only).
- **External file drops**: dragging local file(s) anywhere in the window opens
  them through the same worker-backed load path as Ctrl+O. Multiple files are
  supported; directories and non-local URIs are ignored. This is separate from
  the deferred tab-reordering drag behavior above.
- **External changes**: mtimes are statted on the worker (2 s poll);
  if a file changes on disk while open, prompt
  and confirm — "Reload" (discards unsaved changes if the buffer is
  dirty, stated in the prompt) or "Keep Editing" (keep the buffer).
  Applies to editor tabs; preview tabs re-render from the source
  buffer, not the disk.

## 6. Syntax highlighting & auto-fill

The editor exposes 68 language entries with 67 unique GtkSourceView
language IDs; TypeScript shares JavaScript's `js` highlighter. Plain Text
is an additional picker choice. The authoritative list and all extension
aliases, special filenames, shebangs, and Markdown fence aliases are in
`LANGS` in `src/language.rs`, exposed publicly via `languages()`. It covers common programming, web, systems,
scientific, and configuration languages, including Python, JavaScript,
TypeScript, Java, C, C++, C#, Go, Rust, Shell, SQL, HTML, CSS, JSON,
YAML, TOML, Ruby, PHP, Swift, Kotlin, Lua, R, and many others.

**Language definitions are bundled**: Arch's `gtksourceview5`
package ships no `.lang` files at all, so 80 upstream specs (LGPL)
live in `data/language-specs/`, are embedded via `src/lang_specs.rs`,
and are synchronized to the disk cache at startup before the
`LanguageManager` search path is set; each language is parsed on first
lookup. The 80 files include hidden or
otherwise dependency-only specs needed by the supported languages;
they are not separate user-facing languages. The vendored files were
patched for GtkSourceView 5: chained `map-to` values resolved to
direct `def:*` ids, exotic character classes simplified for its regex
engine, short `\x{..}` escapes normalized, and incompatible PHP
identifier ranges simplified. Detection by file extension, special
filename, shebang fallback, else plain text. A palette command
("File: Set Language…") overrides detection for the focused tab (not
persisted).

Markdown fenced code blocks use the same language registry and aliases.
Keyword lookup and curated lexical metadata also resolve through this registry.
`build.rs` generates `src/lang_keywords.rs` from keyword/reserved-word
contexts in the retained specs (including shared keyword dependencies),
so the pure worker-thread preview scanner can highlight the supported
languages without touching GTK objects off the main thread. The scanner
consumes curated lexical metadata for comments, strings, keywords, and
numbers; it includes focused coverage for C/C++, SQL, Python, Rust,
JavaScript/TypeScript, Go, Java, Lua, Haskell, strict JSON, case-sensitive
Ruby, C# verbatim strings, and Unicode cases. It is
intentionally a lightweight subset, not a claim of full GtkSourceView
parity.

Auto-fill — word-based only, no language knowledge, VS Code-style
inline ghost suggestion. The word-frequency scan runs on the
worker thread over a snapshot; only the chosen suffix is inserted
on the main thread.
- **Debounced auto-trigger**: after each typed character, wait
  300 ms of no typing, then attempt a suggestion. Only on insertion
  keystrokes and only when the cursor sits at the end of a word
  (next character is a non-word character or end of line).
- **Ranking**: among words in the current buffer that start with the
  typed prefix, are longer than it, and match case-sensitively, pick
  the one with the **highest occurrence frequency** in the file;
  ties go to the earliest first occurrence. Min prefix length
  configurable via `[editor] completion_min_length` (default 3).
- The suggestion appears as **ghost text** after the cursor —
  faded, not yet part of the document (rendered via a non-undoable
  buffer insert with a dedicated tag). `Tab` accepts it (it becomes
  real text); `Esc` dismisses it, restoring the typed prefix. Any
  other key dismisses it and is then processed normally; with no
  suggestion showing, `Tab` behaves normally (indent). Cursor
  movement cancels a pending suggestion.
- One suggestion at a time, no cycling, no popup. This is the *only*
  completion. No snippets, no signature help.

## 7. Markdown preview

- `Ctrl+Shift+V` (or palette: "Markdown: Open Preview") opens a preview
  tab (titled `<filename> — Preview`) for the current `.md` file,
  linked to its source buffer. Re-opening for the same file focuses
  the existing preview tab instead of duplicating. `Ctrl+K V` opens
  the preview in a new right split instead of a tab.
- Preview tab is a normal tab: can be kept on top or moved to a
  split pane with the move hotkeys. Preview requires a saved file;
  on an untitled buffer, `Ctrl+Shift+V` asks to Save As first.
  Source and preview stay in sync: initial parsing and live re-render
  run on the worker, with a 300 ms debounce while typing (also on save).
  A new preview starts empty/loading and is refreshed on activation or
  focus if a superseding job leaves it pending. Refreshes and worker
  coalescing are scoped by source path, so editing one Markdown source
  does not cancel another source's preview. Scroll restoration preserves
  the visible typed block and intra-block offset across refreshes,
  including edits inserted above the viewport; newer user scrolling wins.
- Rendering: **native, no WebKit**. `pulldown-cmark` (GFM options)
  produces a pure typed `Document`; the worker converts it to a
  `RenderBatch` of flat operations plus per-block ranges. The main thread
  translates those operations into a `GtkTextBuffer` with text tags and
  native table/image children. Tags carry weight/size/family/line spacing;
  colors come from the system theme and the active editor GtkSourceView
  scheme (§3). This is a styled, proportional-font rendering
  (like VS Code's preview), **not** a monospace text dump:
  scaled/bold headings, bold/italic/strikethrough,
  indented/bulleted/numbered/task lists, recursive blockquote containers
  with vertical bars, horizontal rules, and clickable links: web URLs open
  in the default browser, while internal file paths (e.g. `../AGENTS.md`)
  open as editor tabs in the app. Prose and table-cell links share the same
  dispatch and hover/cursor state machine, and same-document `#heading`
  anchors use GitHub/VS Code-style slugs (including duplicates). Anchor
  targets are handled locally by the preview before the host link handler;
  hovering either kind of link shows the hand cursor.
  `Ctrl+F` searches the rendered preview text read-only; the
  replacement controls are hidden for preview tabs. Only code
  spans/blocks and tables use monospace (tables as aligned columns).
  **Local images are rendered inline** (embedded via `GtkTextChildAnchor` + `gdk::Texture` +
  `Picture::for_paintable`, capped at 560 px wide with their aspect ratio
  preserved): relative paths resolve against the Markdown file's directory.
  Alt text is available for accessibility and failure placeholders, but is not
  rendered as visible prose when an image renders. Standalone images reuse the
  paragraph's trailing separators rather than adding an extra blank line below.
  Remote `http(s)` images are **not** fetched — they render as a placeholder
  (`[image: alt text]`), as do missing or undecodable local files.
  Selection and copy work in the preview; it is read-only otherwise.
  Cost: one more `GtkTextView` in the same process — no browser
  engine, no extra process.
- **Only Markdown gets a preview.** HTML files are edited as source
  with syntax highlighting only — no HTML preview.
- Preview is not editable; `Ctrl+W` closes it, source buffer untouched.

## 8. Minimal UI & hotkeys

UI: window + (tab bar, only when > 1 tab in a pane) + editor/preview.
No menu bar, sidebar, or status bar. Everything is a hotkey or a
palette command. A slim find/replace bar appears only while searching.

Hotkeys follow VS Code's Linux defaults as closely as possible.
`Ctrl+K` is a chord prefix, as in VS Code: press `Ctrl+K`, release,
then the second key within 1 s. `Ctrl+Shift+P` toggles the command
palette (opens, or closes if already open).

| Action | Hotkey |
|---|---|
| New tab | `Ctrl+N` |
| Open file | `Ctrl+O` |
| Copy path / copy relative path | `Ctrl+Alt+C` / `Ctrl+Shift+Alt+C` |
| Save / Save As / Save all | `Ctrl+S` / `Ctrl+Shift+S` / `Ctrl+K` `Ctrl+S` |
| Close tab | `Ctrl+W` |
| Quit | `Ctrl+Q` |
| Next / previous tab | `Ctrl+Tab` / `Ctrl+Shift+Tab` (also `Ctrl+PgDn` / `Ctrl+PgUp`) |
| Jump to tab 1–9 | `Ctrl+1` … `Ctrl+9` |
| Focus pane left/right/up/down | `Ctrl+K` `Ctrl+←/→/↑/↓` |
| Move tab to left/right/up/down pane | `Ctrl+Alt+←/→/↑/↓` (creates a split in that direction if none exists) |
| Move / select by word | `Ctrl+←/→` / `Ctrl+Shift+←/→` (in the editor) |
| Close all tabs in pane | `Ctrl+K` `Ctrl+W` (closing the last tab auto-merges the split) |
| Undo / Redo | `Ctrl+Z` / `Ctrl+Y` (also `Ctrl+Shift+Z`) |
| Cut / Copy / Paste / Select all | `Ctrl+X` / `Ctrl+C` / `Ctrl+V` / `Ctrl+A` |
| Find / Replace | `Ctrl+F` / `Ctrl+H` |
| Find next / previous | `Enter` / `Shift+Enter` (in find bar) |
| Find entry → replace entry | `Tab` (in find bar, when the replace row is shown) |
| Replace one / Replace all | `Enter` (in replace entry) / `Ctrl+Alt+Enter` · `Ctrl+Shift+Enter` (either entry) |
| Go to line | `Ctrl+G` |
| Delete line | `Ctrl+Shift+K` |
| Move line up / down | `Alt+↑` / `Alt+↓` |
| Toggle comment | `Ctrl+/` |
| Select next occurrence | `Ctrl+D` |
| Auto-fill accept / dismiss | `Tab` / `Esc` (ghost suggestion, 300 ms debounce after typing) |
| Editor indentation / outdent | `Tab` / `Shift+Tab` (editor only, after ghost/palette handling) |
| Markdown preview / to the side | `Ctrl+Shift+V` / `Ctrl+K` `V` |
| Toggle line wrap | `Alt+Z` |
| Set language | palette: "File: Set Language…" |
| Format JSON document | `Shift+Alt+F` |
| Join lines | `Ctrl+J` |
| Sort lines ascending / descending | palette only |
| Zoom font in / out / reset | `Ctrl+=` (also `Ctrl++`) / `Ctrl+-` / `Ctrl+0` (also `Ctrl+Num0`) |
| Command palette | `Ctrl+Shift+P` |
| Open config file | palette → "Preferences: Open Config File" (no hotkey) |
| Quick open file | `Ctrl+P` |
| Delete word backward (Quick Open) | `Alt+BackSpace` (bash-style `unix-word-rubout`: one path segment, `/` as word boundary) |
| Fullscreen | `F11` |

`File: Copy Path` and `File: Copy Relative Path` are also available in the
command palette. They copy the focused editor's path or a Markdown preview's
source path; untitled buffers are no-ops.

Quick open (`Ctrl+P`) lists **one directory only** — like `ls -a`, never a
recursive walk. It includes dotfiles and hidden directories. Entries are
filtered by case-insensitive substring matching; prefix matches have priority
over substring-only matches. Within each priority group, directories come
before files, and directories and files are each sorted alphabetically
case-insensitively. The header shows the directory being listed. Typing a path
expression filters the final segment. Arrow keys explicitly select a row: Tab
inserts the selected item into the path, Enter inserts a directory or opens a
file, and clicking follows the same rules. Outside an explicit `cd` expression,
an empty final-segment prefix makes Tab/Enter use the highlighted row; with a
nonempty prefix and no explicit selection, Tab completes a unique file or
directory in full (adding `/` for a directory), or extends multiple matches
to their longest common prefix. `cd` completion considers directories only.
Directory rows never implicitly `cd` —
only an explicit `cd <dir>` command changes the base directory, and `..` is
inserted as a path expression rather than navigating implicitly. Copy Relative
Path uses that persistent directory as its reference (the process working
directory initially), and uses `..` for files outside it.
`Alt+BackSpace` deletes the word behind the cursor bash-style
(`unix-word-rubout`): one path segment, with `/` as a word boundary
and trailing whitespace discarded with the word, so repeated presses
walk up directories (`src/sub/` -> `src/` -> empty); a non-empty
selection is deleted as a whole instead.

Find bar toggles (also clickable small switches, keyboard-first):
regex `Alt+R` (default **on**), case-sensitive `Alt+C`, whole word `Alt+W`.

## 9. Find & replace

Regex engine: the **`regex`** crate. It supports capturing groups
(`(...)`), named groups (`(?P<name>...)`), alternation, and
character classes, and guarantees linear time (no backtracking, so
no pathological slowdowns). It does **not** support lookaround
(`(?=...)`, `(?!...)`, `(?<=...)`) or backreferences (`\1`) — an
accepted limitation: find/replace here is intentionally not
advanced. `$1` expansion is our own code either way.

- Regex **on by default** for the search pattern, toggleable (above).
  Plain-text mode when toggled off. Invalid regex: bar shows the
  error, no crash, last valid pattern retained for highlighting.
- **Line anchors and multiline, VS Code-style.** `^`/`$` always
  match the start/end of a *line* (so `^` → prefix inserts at every
  line start, `$` → suffix at every line end, including the final
  empty line after a trailing newline). A pattern is searched over
  the whole buffer only when it can cross lines — a literal newline
  or an unescaped `\n`, `\r`, or `\W` escape; otherwise each line
  is searched separately, so `.`, `\s`, `[^...]`, and `\W` never
  match the line break and `\s` alone does not cross lines (e.g.
  `^abcde\nfg` matches the two-line pair, `fg$` matches `fg` but
  not `fgh`). Search runs on the worker thread. Editing the document
  (typing, paste, undo/redo, programmatic edits) invalidates the
  current matches immediately and re-runs the search on the worker
  after a 300 ms debounce, so navigation and replace never act on
  pre-edit offsets. Matches
  highlighted, current match scrolled into view, count shown
  (`3/42`). `Enter`/`Shift+Enter` in the find entry walk matches;
  `Tab` moves to the replace entry, where plain `Enter` replaces
  the current match. The bar overlays only the editor stack (not
  the tab bar), with a uniform 12 px margin on all sides; the
  regex error line is left-aligned with the entries.
- **Replacement expansion is regex-mode only** (plain mode inserts
  the replacement literally), VS Code-style: `$1`–`$99`, `${1}`,
  `$0`/`$&` (whole match), named groups `$name` / `${name}`,
  `$$` = literal `$`, `\n` = newline, `\t` = tab, `\\` = one
  backslash (other `\x`, including `\r`, stay literal), and
  `\u`/`\U`/`\l`/`\L` case ops on the next `$` reference.
  Unknown group numbers/names expand to empty string.
- Find scans use document text, excluding an unaccepted ghost
  suggestion; replace dismisses a visible ghost first. Replace one
  replaces the current match and advances (on the refreshed match
  list); Replace all
  replaces every match in one undo step. Replace all also rejects stale
  worker results if the document or replacement options change while
  the job is pending. Both work in regex and plain modes. Find/replace
  operates independently on the active tab in each pane (no multi-file
  search — non-goal); Markdown previews support find only.

## 10. Decisions

- **Languages**: curated 80-spec bundle (67 visible specs plus
  shared dependencies); PHP retained with a GtkSourceView-compatible
  regex, and TypeScript aliases JavaScript (§6).
- **Regex engine**: `regex` crate (linear time, groups supported;
  no lookaround/backreferences — accepted, §9).
- **Preview refresh**: live, debounced 300 ms (§7).
- **Preview initial render**: worker parsing with an explicit loading state;
  activation/focus retries a preview left pending by a superseding job (§7).
- **ReplaceAll freshness**: document revisions and replacement-option
  generations prevent stale results from overwriting newer edits (§9).
- **Session restore**: none. Fresh start on each launch.
- **Hotkeys**: VS Code Linux defaults wherever they exist, including
  `Ctrl+K` chords (§8). `Ctrl+Shift+P` toggles the palette.
- **Auto-fill**: VS Code-style ghost suggestion, 300 ms debounce
  after typing, highest-frequency word with the same prefix,
  `Tab` accepts, `Esc` dismisses (§6).
- **Indentation**: per-tab detect/manual overrides over config defaults;
  native Enter auto-indent remains GtkSourceView's responsibility (§4).
- **Spell checking**: custom Enchant/Hunspell en_US prose ranges on the
  existing worker; `[editor] use_spell_check = false` is the global switch
  (§4). No second async engine, suggestions, or hover popup.
- **Markdown anchors and quotes**: typed table-cell links preserve their
  destinations, same-document heading slugs navigate locally, and recursive
  quote containers are painted by the preview decoration layer (§7).
- **Right-margin ruler**: default 120, `[editor] ruler` in the TOML
  config, `0` disables; a full-height overlay keeps it visible on empty rows (§4).
- **Tab moving**: `Ctrl+Alt+←/→/↑/↓` + palette commands; splits
  are created only by moving a tab (no empty-pane hotkeys);
  drag-and-drop deferred (§5).
- **Cargo.lock**: committed (binary app, reproducible builds).
- **External file changes**: prompt and confirm (Reload / Keep
  Editing) (§5).
- **Design defaults**: tab overflow scrolls horizontally; preview
  H2 weight 700; no "find in selection" scope.
- **System theme supersedes app theming**: no TOML themes, generated
  schemes, or light/dark toggle; GTK chrome follows the system theme and
  editor syntax uses built-in Adwaita/Adwaita-dark, overridable only by
  drop-in user style schemes (§3).
- **Snappy is an additional goal**: the main thread must never
  block on secondary work; offload with a single `std::thread`
  worker only — lightweight goal unchanged.

## 11. Dependencies

No action needed on this machine: `gtksourceview5` 5.22.1, `gtk4`
4.24.2, `rust`/`cargo` 1.100, `gcc`, Enchant 2, Hunspell, and the en_US
dictionary are installed and verified. The AppImage script bundles the
Enchant provider, its dependencies, en_US dictionary data, and ordering
file, and relocates Enchant with `enchant_set_prefix_dir`. No AUR
packages, no WebKit, and no libspelling dependency — language specs are
bundled in the repo and the preview is native.

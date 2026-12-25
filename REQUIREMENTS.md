# initialxy-text — requirements & design

Personal, single-machine (Arch Linux) plain-text editor. Extremely light,
fast, minimal UI. No upstream, no release targets beyond "works on this box".

Status: **M1–M5 implemented** (51 tests passing). The bespoke design
pass (`ui_design_proposal/`, deleted) is superseded: the look-and-feel
requirement is now system-level GTK theming only (see `DESIGN_SPEC.md`).
The editor features in `TODO.md` items 1–6, 8, 9 are implemented
(zoom, JSON/JSONL/YAML/TOML highlighting, set-language, JSON
formatting, join/sort lines, line wrap, split-pane blank fix) and
the system-theme migration are implemented (49 tests passing);
worker-thread offloading and the commit hook remain unimplemented
— the code still does synchronous main-thread secondary work. Git
initialized on `main`, no remote.

## 1. Goals / non-goals

Goals:
- Startup in tens of ms, low idle memory (tens of MB, not hundreds).
- Plain text editing only. Tabs + split panes. Markdown preview.
- Syntax highlighting for a fixed, small language set. Word-based
  completion only. No language servers, no indexing, no navigation.
- Regex find & replace (default on), VS Code-style `$1` replacement.
- **Snappy: the GTK main thread must never block user interaction.**
  Secondary work (search, indexing, parsing, file walking, I/O) is
  offloaded to worker threads on owned snapshots — with `std::thread`
  + channels only, no async runtimes or persistent indexes (see
  `TODO.md`).
- **System-level GTK theming only, like gedit**: default colors and
  light/dark appearance come from the system GTK theme. No app-level
  theming, no TOML theme keys, no light/dark toggle (see
  `DESIGN_SPEC.md`).
- Hotkeys + command palette only. No menu bar, no sidebar, no status bar.

Non-goals (explicitly out of scope):
- LSP / diagnostics / go-to-definition / auto-import / IntelliSense.
- Project/workspace explorer, file tree, terminal, debugger, git UI.
- Extensions/plugins, multi-user, cross-platform, packaging for others.
- Collaborative editing, cloud sync.
- App-level themes / light-dark mode; persistent indexes, daemons,
  or async runtimes (worker offloading stays `std::thread`-only).

## 2. Proposed tech stack

| Layer | Choice | Why |
|---|---|---|
| Language | **Rust** (stable, already installed: 1.100) | Single fast binary, no runtime, good `regex` ecosystem. |
| GUI toolkit | **GTK4** via `gtk4` (gtk4-rs) | Native on Arch, Wayland+X11, already installed. No Electron/CEF. |
| Editor widget | **GtkSourceView 5** via `sourceview5` | Gives undo/redo, line numbers, bracket matching, and indent for free. Language definitions are **bundled** in `data/language-specs/` (Arch's `gtksourceview5` package ships none) and extracted at startup (§5). Auto-fill is our own debounced, frequency-ranked ghost-text suggestion (§5). |
| Markdown preview | **`pulldown-cmark`** → native **`GtkTextView`** | Parse MD (GFM: tables, strikethrough, task lists, autolinks) into text-buffer tags. No browser engine, no web process — preview costs almost no memory (§6). |
| Find/replace regex | **`regex`** crate | Linear-time, no backtracking. Supports capturing/named groups, alternation, character classes. No lookaround or backreferences (accepted limitation). Replacement expansion (`$1`, `${name}`, `$$`) implemented by us. |
| Config | **TOML** (`toml` + `serde`) at `~/.config/initialxy-text/initialxy-text.toml` | One file, hand-edited; editor settings only (no themes). See §3. |
| Misc | `walkdir` (quick-open), `dirs`, `serde_json` (planned, JSON format) | File walking for Ctrl+P; config paths; JSON pretty-printing. |

Rejected alternatives:
- **Electron / Tauri+web UI**: heavier, slower startup, wrong direction.
- **WebKitGTK for preview**: a full browser engine (~138 MB installed on
  this box, separate web process, 80–150 MB RAM even for static HTML).
  Defeats the lightness goal; preview is native instead (§6).
- **egui / Iced (immediate-mode)**: we'd have to hand-roll undo, tabs,
  splits, highlighting, and a Markdown renderer. GtkSourceView already has all of it.
- **Qt6 / C++**: `QPlainTextEdit` is good, but Qt is heavier and Rust/GTK
  bindings are already present on this machine.
- **Python + PySide**: interpreter startup + memory cost; not "extremely light".
- **tree-sitter**: unnecessary — GtkSourceView's built-in language specs
  cover all 15 grammars; no incremental parsing needed for a plain editor.

Architecture (single crate; the pane tree, tab stacks, palette, and
key handling live in `app.rs` rather than separate modules):
```
main.rs            GTK app entry, window, language-spec extraction
config.rs          TOML load, editor settings only (theme/scheme
                   generation being removed — see §3, TODO.md)
editor.rs          one GtkSourceView buffer/view, language detection, auto-fill (ghost)
app.rs             pane tree (GtkPaned), tab stacks, palette, quick open,
                   find bar, hotkeys (§7), dialogs (theme application
                   being removed — see §3)
find.rs            find/replace regex scanning, $n expansion
language.rs        extension/shebang → GtkSourceView language id
preview.rs         pulldown-cmark events → GtkTextBuffer tags (native preview tab)
lang_specs.rs      generated: embedded language specs (see data/language-specs/)
```

## 3. System theme (was: theming)

**Target requirement** (see `DESIGN_SPEC.md`): the editor follows the
system-level GTK theme as much as possible, like gedit. There are no
app-level themes: no TOML `[theme.*]` keys, no generated
`GtkSourceStyleScheme`, no light/dark toggle, no `dark` flag. Colors,
borders, radii, and light/dark appearance come from the GTK theme;
the editor uses GtkSourceView's default style scheme. The current
code still implements the old TOML light/dark theming — removing it
is a tracked migration (`TODO.md`, "System GTK theme").

- One TOML file: `~/.config/initialxy-text/initialxy-text.toml`. No UI.
  Reloaded on startup (and automatically when the config file itself
  is saved from an editor tab). Missing/invalid file: fall back to
  defaults, warn, don't crash.
- **Open the config file**: command palette → "Preferences: Open
  Config File" opens `~/.config/initialxy-text/initialxy-text.toml` in a new editor tab
  (creating it from the bundled defaults if it doesn't exist yet).
  No dedicated hotkey — the palette is the entry point, as in VS Code.
- The config holds **editor settings only**, in an `[editor]` table
  (see right-margin ruler below). No theme keys.

Example:
```toml
[editor]
ruler = 120          # right-margin guide column; 0 disables it
completion_min_length = 3   # min prefix length for auto-fill
wrap = true          # wrap long lines (WordChar); false = horizontal scroll
```

**Line wrap** (planned, `TODO.md` item 8): long lines wrap by default
(`WrapMode::WordChar`); `[editor] wrap = false` switches to horizontal
scrolling instead. A "View: Toggle Line Wrap" palette command
(proposed hotkey `Alt+Z`) switches between the two for all open
editors immediately. Currently the editor is always unwrapped.

**Right-margin ruler**: a subtle vertical guide line at the configured
column (default **120**), drawn by GtkSourceView's right margin —
visual only: no wrapping, no error highlighting, no enforcement.
Changing `ruler` and saving the config file applies immediately to
all open editors. The guide is drawn by GtkSourceView's right
margin, in the system theme's colors.

## 4. Tabs & split panes (feature 2)

- A pane is a leaf of a binary split tree built on `GtkPaned`
  (horizontal / vertical). Each leaf holds a tab stack.
- Tab bar is shown **only when the leaf has > 1 tab** (feature 5).
- **There is no "create empty pane" hotkey.** Splitting happens only
  by moving the current tab: `Ctrl+Shift+←` / `→` / `↑` / `↓` moves
  it into the pane on that side, creating a split in that direction
  if none exists (the tab leaves its old pane; if that empties the
  pane, the split merges). Moving a pane's only tab into a side with
  no existing pane is a no-op — create a new tab first (`Ctrl+N`)
  if you want a second pane. Palette commands "Move Tab to
  Left/Right/Up/Down Split" do the same. A tab can be a Markdown
  preview (§6); previews move like any other tab. Dragging tabs
  between panes is deferred (GTK4 drag on a custom tab bar +
  pane-tree reparenting is non-trivial); hotkeys + palette are the
  v1 mechanism.
- Closing the last tab of a leaf closes the leaf (merge the split).
  Closing a dirty tab prompts (Save / Don't Save / Cancel) — via a small
  dialog, not a modal menu bar. `Ctrl+Q` / closing the window prompts
  for each dirty tab in turn; Cancel aborts the quit.
- No drag-and-drop tab reordering in v1 (hotkeys only, per feature 5);
  add later only if wanted.
- **External changes**: if a file changes on disk while open, prompt
  and confirm — "Reload" (discards unsaved changes if the buffer is
  dirty, stated in the prompt) or "Keep Editing" (keep the buffer).
  Applies to editor tabs; preview tabs re-render from the source
  buffer, not the disk.

## 5. Syntax highlighting & completion (feature 4)

Languages — top 10 from cross-referencing TIOBE (Dec 2026), GitHub
Octoverse 2025, and Stack Overflow Developer Survey 2026, adjusted per
owner decision: PHP dropped, Bash and Kotlin added (11 programming
languages):

| # | Language | # | Language |
|---|---|---|---|
| 1 | Python | 6 | C++ |
| 2 | JavaScript | 7 | C# |
| 3 | TypeScript | 8 | Go |
| 4 | Java | 9 | Rust |
| 5 | C | 10 | Bash |
| 11 | Kotlin | | |

Plus the requested extras: **HTML, SQL, XML**, and **Markdown** itself
(headings, bold/italic, code spans/blocks, links highlighted in the
source view). **Planned** (specs already bundled, extension mapping
pending — `TODO.md` item 2): **JSON, JSONL** (highlights as JSON),
**YAML**, and **TOML** — 18 languages in total. **Language definitions are bundled**: Arch's
`gtksourceview5` package ships no `.lang` files at all, so the 169
upstream specs (LGPL) live in `data/language-specs/`, are embedded
via `src/lang_specs.rs`, and are extracted to the cache dir at
startup before the `LanguageManager` search path is set. The vendored
files were patched for GtkSourceView 5: chained `map-to` values
resolved to direct `def:*` ids, exotic character classes simplified
for its regex engine, short `\x{..}` escapes normalized. 14 of the
15 ids load directly; **TypeScript falls back to the `js` language**
(`typescript.lang` uses cross-language define-regex references that
GtkSourceView 5 dropped). Detection by file extension, shebang
fallback, else plain text. (Kotlin and Bash were runners-up in the
surveys; owner chose them over PHP. R was the other runner-up and can
be added later — one line in the extension map.)

Auto-fill — word-based only, no language knowledge, VS Code-style
inline ghost suggestion. (Planned: the word index moves off the main
thread or becomes incremental — see `TODO.md` P1.)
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

## 6. Markdown preview (feature 3)

- `Ctrl+Shift+V` (or palette: "Markdown: Open Preview") opens a preview
  tab (titled `<filename> — Preview`) for the current `.md` file, linked
  to its source buffer. Re-opening for the same file focuses the
  existing preview tab instead of duplicating. `Ctrl+K V` opens the
  preview in a new right split instead of a tab.
- Preview tab is a normal tab: can be kept on top or moved to a split
  pane with the move hotkeys. Preview requires a saved file; on an
  untitled buffer, `Ctrl+Shift+V` asks to Save As first. Source and
  preview stay in sync: live
  re-render, debounced 300 ms while typing (also on save).
- Rendering: **native, no WebKit**. `pulldown-cmark` (GFM options)
  emits events that we translate into a `GtkTextBuffer` with text tags.
  Tags carry weight/size/family only; colors come from the system
  theme (`DESIGN_SPEC.md`). This is a styled, proportional-font
  rendering (like VS Code's preview), **not** a monospace text dump:
  scaled/bold headings,
  bold/italic/strikethrough, indented/bulleted/numbered/task lists,
  blockquote indent, horizontal rules, and clickable links (open in
  the default browser). Only code spans/blocks and tables use
  monospace (tables as aligned columns). **Local images are rendered
  inline** (embedded via `GtkTextChildAnchor` + `gdk::Texture` +
  `Image::from_paintable`, capped at 560 px wide): relative paths
  resolve against the Markdown file's directory. Remote `http(s)`
  images are **not** fetched — they render as a placeholder
  (`[image: alt text]`), as do missing or undecodable local files.
  Selection and copy work in the preview; it is read-only otherwise.
  Cost: one more `GtkTextView` in the same process — no browser
  engine, no extra process.
- **Only Markdown gets a preview.** HTML files are edited as source
  with syntax highlighting only — no HTML preview.
- Preview is not editable; `Ctrl+W` closes it, source buffer untouched.

## 7. Minimal UI & hotkeys (feature 5)

UI: window + (tab bar, only when > 1 tab in a pane) + editor/preview.
No menu bar, sidebar, or status bar. Everything is a hotkey or a palette
command. A slim find/replace bar appears only while searching.

Hotkeys follow VS Code's Linux defaults as closely as possible (the
owner uses both editors). `Ctrl+K` is a chord prefix, as in VS Code:
press `Ctrl+K`, release, then the second key within 1 s. `Ctrl+Shift+P`
toggles the command palette (opens, or closes if already open).

| Action | Hotkey |
|---|---|
| New tab | `Ctrl+N` |
| Open file | `Ctrl+O` |
| Save / Save As / Save all | `Ctrl+S` / `Ctrl+Shift+S` / `Ctrl+K` `Ctrl+S` |
| Close tab | `Ctrl+W` |
| Quit | `Ctrl+Q` |
| Next / previous tab | `Ctrl+Tab` / `Ctrl+Shift+Tab` (also `Ctrl+PgDn` / `Ctrl+PgUp`) |
| Jump to tab 1–9 | `Ctrl+1` … `Ctrl+9` |
| Focus pane left/right/up/down | `Ctrl+K` `Ctrl+←/→/↑/↓` |
| Move tab to left/right/up/down pane | `Ctrl+Shift+←/→/↑/↓` (creates a split in that direction if none exists) |
| Close all tabs in pane | `Ctrl+K` `Ctrl+W` (closing the last tab auto-merges the split) |
| Undo / Redo | `Ctrl+Z` / `Ctrl+Y` (also `Ctrl+Shift+Z`) |
| Cut / Copy / Paste / Select all | `Ctrl+X` / `Ctrl+C` / `Ctrl+V` / `Ctrl+A` |
| Find / Replace | `Ctrl+F` / `Ctrl+H` |
| Find next / previous | `Enter` / `Shift+Enter` (in find bar) |
| Replace one / Replace all | `Ctrl+Alt+Enter` / `Ctrl+Shift+Enter` (in replace bar) |
| Go to line | `Ctrl+G` |
| Delete line | `Ctrl+Shift+K` |
| Move line up / down | `Alt+↑` / `Alt+↓` |
| Toggle comment | `Ctrl+/` |
| Select next occurrence | `Ctrl+D` |
| Auto-fill accept / dismiss | `Tab` / `Esc` (ghost suggestion, 300 ms debounce after typing) |
| Markdown preview / to the side | `Ctrl+Shift+V` / `Ctrl+K` `V` |
| Toggle line wrap (planned) | `Alt+Z` (proposed) |
| Set language (planned) | palette only initially; `Ctrl+K` `M` under consideration |
| Format JSON document (planned) | `Shift+Alt+F` (proposed) |
| Join lines (planned) | `Ctrl+J` (proposed) |
| Sort lines ascending / descending (planned) | palette only initially |
| Zoom font in / out / reset | `Ctrl+=` (also `Ctrl++`) / `Ctrl+-` / `Ctrl+0` |
| (removed) Toggle light/dark | — system GTK theme only; no toggle (`TODO.md`) |
| Command palette | `Ctrl+Shift+P` |
| Open config file | palette → "Preferences: Open Config File" (no hotkey) |
| Quick open file | `Ctrl+P` |
| Fullscreen | `F11` |

Quick open searches the current directory recursively (hidden
directories and `.git` skipped), most-recent files first.

Find bar toggles (also clickable small switches, keyboard-first):
regex `Alt+R` (default **on**), case-sensitive `Alt+C`, whole word `Alt+W`.

## 8. Find & replace (feature 6)

Regex engine: the **`regex`** crate. It supports capturing groups
(`(...)`), named groups (`(?P<name>...`), alternation, and character
classes, and guarantees linear time (no backtracking, so no
pathological slowdowns). It does **not** support lookaround
(`(?=...)`, `(?!...)`, `(?<=...)`) or backreferences (`\1`) — an
accepted limitation: find/replace here is intentionally not advanced.
`$1` expansion is our own code either way.

- Regex **on by default** for the search pattern, toggleable (above).
  Plain-text mode when toggled off. (The replacement string always
  uses `$n` expansion in both modes.) Invalid regex: bar shows the error,
  no crash, last valid pattern retained for highlighting.
- Search scans the whole buffer with the `regex` crate (planned:
  scan off the main thread — see `TODO.md` P0). Matches
  highlighted, current match scrolled
  into view, count shown (`3/42`). `Enter`/`Shift+Enter` walk matches.
- Replacement expansion, VS Code-style: `$1`–`$9`, `${1}`, `$0` (whole
  match), named groups `$name` / `${name}`, `$$` = literal `$`.
  Unknown group numbers expand to empty string (VS Code behavior).
- Replace one replaces the current match and advances; Replace all
  replaces every match in one undo step. Both work in regex and plain
  modes. Find/replace operates on the focused editor tab only (no
  multi-file search — non-goal).

## 9. Decisions (resolved 2026-12-24)

1. **Languages**: PHP dropped; Bash and Kotlin added (§5). 11
   programming languages + HTML, SQL, XML, Markdown.
2. **Regex engine**: `regex` crate (linear time, groups supported;
   no lookaround/backreferences — accepted, §8).
3. **Preview refresh**: live, debounced 300 ms (§6).
4. **Session restore**: none. Fresh start on each launch.
5. **Hotkeys**: VS Code Linux defaults wherever they exist, including
   `Ctrl+K` chords (§7). `Ctrl+/` comment toggle and `Ctrl+D`
   select-next-occurrence are in v1 (they are VS Code defaults).
   `Ctrl+Shift+P` toggles the palette open/closed.
6. **Auto-fill**: VS Code-style ghost suggestion, 300 ms debounce
   after typing, highest-frequency word with the same prefix,
   `Tab` accepts, `Esc` dismisses (§5).
7. **Right-margin ruler**: default 120, `[editor] ruler` in the TOML
   config, `0` disables (§3). Palette command opens the config file.
8. **Tab moving**: `Ctrl+Shift+←/→/↑/↓` + palette commands; splits
   are created only by moving a tab (no empty-pane hotkeys);
   drag-and-drop deferred (§4).
9. **Cargo.lock**: committed (binary app, reproducible builds).
10. **External file changes**: prompt and confirm (Reload / Keep
    Editing) (§4).
11. **Design defaults**: tab overflow scrolls horizontally; preview
    H2 weight 700; no "find in selection" scope (DESIGN.md).
12. **System theme supersedes app theming** (2026-12-25): no TOML
    themes, no generated schemes, no light/dark toggle; follow the
    system GTK theme like gedit (`DESIGN_SPEC.md`). The bespoke
    `ui_design_proposal/` was deleted; its tokens are gone.
13. **Snappy is an additional goal** (2026-12-25): the main thread
    must never block on secondary work; offload with `std::thread`
    only — lightweight goal unchanged (`TODO.md`).
14. **New features** (2026-12-25): JSON/JSONL/YAML/TOML
    highlighting, explicit set-language, JSON formatting, join
    lines, sort lines asc/desc — all in `TODO.md`, not yet
    implemented. Zoom (`Ctrl+=`/`+`, `Ctrl+-`, `Ctrl+0`) already
    exists; verification only.
15. **Commit hook** (2026-12-25): rustfmt + Clippy + tests via a
    versioned pre-commit hook (`TODO.md` item 7).
16. **Line wrap** (2026-12-25): wrap long lines by default
    (`WordChar`), `[editor] wrap` config, toggle command
    (`Alt+Z` proposed) — `TODO.md` item 8, not yet implemented.

## 10. Dependencies

No action needed: `gtksourceview5` 5.22.1, `gtk4` 4.24.2, `rust`/
`cargo` 1.100, and `gcc` are already installed and verified
(`pkg-config --modversion gtksourceview-5` → 5.22.1). No AUR packages,
no WebKit — language specs are bundled in the repo and the preview
is native. (`gtksourceview4` / `webkit2gtk-4.1` are GTK3-era
packages that happen to be installed; they are not used.)

## 11. Milestones (all complete)

1. **M1 — core editor**: window, one GtkSourceView, open/save/new,
   highlighting for the 15 grammars, theme TOML + light/dark. ✓
2. **M2 — tabs & splits**: pane tree, tab stacks, hotkeys, dirty prompt,
   tab moving, external-change prompt. ✓
3. **M3 — find/replace + auto-fill**: regex bar, `$n` expansion,
   debounced frequency-ranked auto-fill, command palette + quick open. ✓
4. **M4 — Markdown preview**: native GtkTextView tab, live render. ✓
5. **M5 — polish**: zoom, fullscreen, go-to-line, config validation,
   README with install/usage. ✓
6. **Design pass** (superseded): look-and-feel implemented against
   the since-deleted `ui_design_proposal/`; replaced by the
   system-theme requirement in `DESIGN_SPEC.md`.
7. **Planned**: system-theme migration, worker offloading (W0–P3),
   and the new features + commit hook in `TODO.md`.

Tests: 38 headless tests (`xvfb-run -a cargo test`), plus interactive
Wayland verification with `wtype` + `grimshot`. See `AGENTS.md`.


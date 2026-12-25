# initialxy-text — requirements & design

Personal, single-machine (Arch Linux) plain-text editor. Extremely light,
fast, minimal UI. No upstream, no release targets beyond "works on this box".

Status: **implemented** — M1–M5 complete, plus a design pass against
`ui_design_proposal/` (see `DESIGN_SPEC.md`). 38 tests passing.
Git initialized on `main`, no remote.

## 1. Goals / non-goals

Goals:
- Startup in tens of ms, low idle memory (tens of MB, not hundreds).
- Plain text editing only. Tabs + split panes. Markdown preview.
- Syntax highlighting for a fixed, small language set. Word-based
  completion only. No language servers, no indexing, no navigation.
- Regex find & replace (default on), VS Code-style `$1` replacement.
- Config-file theming (light + dark), no theme UI.
- Hotkeys + command palette only. No menu bar, no sidebar, no status bar.

Non-goals (explicitly out of scope):
- LSP / diagnostics / go-to-definition / auto-import / IntelliSense.
- Project/workspace explorer, file tree, terminal, debugger, git UI.
- Extensions/plugins, multi-user, cross-platform, packaging for others.
- Collaborative editing, cloud sync.

## 2. Proposed tech stack

| Layer | Choice | Why |
|---|---|---|
| Language | **Rust** (stable, already installed: 1.100) | Single fast binary, no runtime, good `regex` ecosystem. |
| GUI toolkit | **GTK4** via `gtk4` (gtk4-rs) | Native on Arch, Wayland+X11, already installed. No Electron/CEF. |
| Editor widget | **GtkSourceView 5** via `sourceview5` | Gives undo/redo, line numbers, bracket matching, and indent for free. Language definitions are **bundled** in `data/language-specs/` (Arch's `gtksourceview5` package ships none) and extracted at startup (§5). Auto-fill is our own debounced, frequency-ranked ghost-text suggestion (§5). |
| Markdown preview | **`pulldown-cmark`** → native **`GtkTextView`** | Parse MD (GFM: tables, strikethrough, task lists, autolinks) into text-buffer tags. No browser engine, no web process — preview costs almost no memory (§6). |
| Find/replace regex | **`regex`** crate | Linear-time, no backtracking. Supports capturing/named groups, alternation, character classes. No lookaround or backreferences (accepted limitation). Replacement expansion (`$1`, `${name}`, `$$`) implemented by us. |
| Config | **TOML** (`toml` + `serde`) at `~/.config/initialxy-text/initialxy-text.toml` | One file, hand-edited. See §3. |
| Misc | `walkdir` (quick-open), `dirs` | File walking for Ctrl+P; config paths. |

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
config.rs          TOML load, theme → GtkSourceStyleScheme + preview tag colors
editor.rs          one GtkSourceView buffer/view, language detection, auto-fill (ghost)
app.rs             pane tree (GtkPaned), tab stacks, palette, quick open,
                   find bar, hotkeys (§7), dialogs, theme application
find.rs            find/replace regex scanning, $n expansion
language.rs        extension/shebang → GtkSourceView language id
preview.rs         pulldown-cmark events → GtkTextBuffer tags (native preview tab)
lang_specs.rs      generated: embedded language specs (see data/language-specs/)
```

## 3. Theming (feature 1)

- One TOML file: `~/.config/initialxy-text/initialxy-text.toml`. No UI. Reloaded on startup
  (and automatically when the config file itself is saved from an
  editor tab); `Ctrl+K` `Ctrl+T` toggles light/dark at runtime (and
  follows the system dark-mode preference at startup via GTK4
  `Settings`).
- **Open the config file**: command palette → "Preferences: Open
  Config File" opens `~/.config/initialxy-text/initialxy-text.toml` in a new editor tab
  (creating it from the bundled defaults if it doesn't exist yet).
  No dedicated hotkey — the palette is the entry point, as in VS Code.
- Editor settings live in an `[editor]` table (see right-margin ruler
  below); theme settings in `[theme.light]` / `[theme.dark]`.
- Per-theme keys: `background`, `foreground`, `caret`, `selection`,
  `current_line`, `gutter_background`, `gutter_foreground`, `muted`, `tab_bar`,
  `tab_active`, `tab_inactive`, `border`, `accent`, `dirty`, `card`,
  `input`, `hover`, `link`, plus syntax roles: `keyword`, `string`,
  `comment`, `number`, `type`, `function`, `operator`, `preprocessor`,
  `error`, `tag`, `attribute`, `markup_heading`, `markup_bold`,
  `markup_italic`.
- Implementation: generate a `GtkSourceStyleScheme` (XML) from the TOML
  at startup and apply it to every buffer; preview text tags use the same
  values so preview matches the editor. Fallback: bundled
  defaults if the file is missing/invalid (warn, don't crash).

Example:
```toml
[theme.light]
background = "#ffffff"
foreground = "#1f2328"
keyword = "#d73a49"
string = "#032f62"
comment = "#6a737d"   # italic
# ... etc

[theme.dark]
background = "#0d1117"
foreground = "#e6edf3"
keyword = "#ff7b72"
string = "#a5d6ff"
comment = "#8b949e"

[editor]
ruler = 120          # right-margin guide column; 0 disables it
completion_min_length = 3   # min prefix length for auto-fill
```

**Right-margin ruler**: a subtle vertical guide line at the configured
column (default **120**), drawn by GtkSourceView's right margin —
visual only: no wrapping, no error highlighting, no enforcement.
Changing `ruler` and saving the config file applies immediately to
all open editors. The guide is drawn by GtkSourceView's right
margin, colored with the theme's `muted`.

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
source view). **Language definitions are bundled**: Arch's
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
inline ghost suggestion:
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
  This is a styled, proportional-font rendering (like VS Code's
  preview), **not** a monospace text dump: scaled/bold headings,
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
| Toggle light/dark | `Ctrl+K` `Ctrl+T` (VS Code's theme chord; only two themes, so it toggles) |
| Command palette | `Ctrl+Shift+P` |
| Open config file | palette → "Preferences: Open Config File" (no hotkey) |
| Quick open file | `Ctrl+P` |
| Zoom font in / out / reset | `Ctrl+=` / `Ctrl+-` / `Ctrl+0` |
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
- Search scans the whole buffer with the `regex` crate. Matches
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
6. **Design pass**: look-and-feel implemented against
   `ui_design_proposal/` per `DESIGN_SPEC.md` (tokens, `def:*` scheme,
   tab bar, palette, find bar, native dialogs). ✓

Tests: 38 headless tests (`xvfb-run -a cargo test`), plus interactive
Wayland verification with `wtype` + `grimshot`. See `AGENTS.md`.


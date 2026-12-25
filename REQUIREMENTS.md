# text — requirements & design

Personal, single-machine (Arch Linux) plain-text editor. Extremely light,
fast, minimal UI. No upstream, no release targets beyond "works on this box".

Status: requirements draft, awaiting owner confirmation on open questions (§9).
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
| Editor widget | **GtkSourceView 5** via `sourceview5` | Gives undo/redo, line numbers, bracket matching, and indent for free. Ships language definitions for *every* required language (§5). Word completion is our own manual, vim-style state machine (§5), not its popup. |
| Markdown preview | **`pulldown-cmark`** → native **`GtkTextView`** | Parse MD (GFM: tables, strikethrough, task lists, autolinks) into text-buffer tags. No browser engine, no web process — preview costs almost no memory (§6). |
| Find/replace regex | **`regex`** crate | Linear-time, no backtracking. Supports capturing/named groups, alternation, character classes. No lookaround or backreferences (accepted limitation). Replacement expansion (`$1`, `${name}`, `$$`) implemented by us. |
| Config | **TOML** (`toml` + `serde`) at `~/.config/text/text.toml` | One file, hand-edited. See §3. |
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

Architecture sketch (single crate, modules, no workspace until needed):
```
main.rs            GTK app entry, window, pane tree root
config.rs          TOML load, theme → GtkSourceStyleScheme + CSS generation
editor.rs          one GtkSourceView buffer/view, language detection, completion
pane.rs            split tree (GtkPaned nodes) + tab stacks (leaves)
tabs.rs            Tab enum: Editor(path) | MarkdownPreview(path)
find.rs            find/replace bar, regex scanning, $n expansion
palette.rs         Ctrl+Shift+P command palette, Ctrl+P quick open
preview.rs         pulldown-cmark events → GtkTextBuffer tags (native preview tab)
keymap.rs          hotkey table (§7), single place to change bindings
```

## 3. Theming (feature 1)

- One TOML file: `~/.config/text/text.toml`. No UI. Reloaded on startup
  (and automatically when the config file itself is saved from an
  editor tab); `Ctrl+K` `Ctrl+T` toggles light/dark at runtime (and
  follows the system dark-mode preference at startup via GTK4
  `Settings`).
- **Open the config file**: command palette → "Preferences: Open
  Config File" opens `~/.config/text/text.toml` in a new editor tab
  (creating it from the bundled defaults if it doesn't exist yet).
  No dedicated hotkey — the palette is the entry point, as in VS Code.
- Editor settings live in an `[editor]` table (see right-margin ruler
  below); theme settings in `[theme.light]` / `[theme.dark]`.
- Per-theme keys: `background`, `foreground`, `caret`, `selection`,
  `current_line`, `gutter_background`, `gutter_foreground`, `tab_bar`,
  plus syntax roles: `keyword`, `string`, `comment`, `number`, `type`,
  `function`, `operator`, `preprocessor`, `error`, `tag`, `attribute`,
  `markup_heading`, `markup_bold`, `markup_italic`.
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
```

**Right-margin ruler**: a subtle vertical guide line at the configured
column (default **120**), drawn by GtkSourceView's right margin —
visual only: no wrapping, no error highlighting, no enforcement.
Changing `ruler` and saving the config file applies immediately to
all open editors. The guide uses the theme's `muted` color at low
opacity.

## 4. Tabs & split panes (feature 2)

- A pane is a leaf of a binary split tree built on `GtkPaned`
  (horizontal / vertical). Each leaf holds a tab stack.
- Tab bar is shown **only when the leaf has > 1 tab** (feature 5).
- `Ctrl+\` splits right, `Ctrl+K` `Ctrl+\` splits down: new leaf with a new
  empty tab, focused. Splitting keeps the original tab where it is.
- A tab can be a Markdown preview (§6); previews are ordinary tabs and
  can be split / moved like any other tab.
- Closing the last tab of a leaf closes the leaf (merge the split).
  Closing a dirty tab prompts (Save / Discard / Cancel) — via a small
  dialog, not a modal menu bar.
- No drag-and-drop tab reordering in v1 (hotkeys only, per feature 5);
  add later only if wanted.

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
source view). 14 of 15 have GtkSourceView 5 language specs installed
(verified in `libgedit-gtksourceview-300/language-specs/`:
`python.lang`, `javascript.lang`, `java.lang`, `c.lang`, `cpp.lang`,
`csharp.lang`, `go.lang`, `rust.lang`, `sh.lang` (Bash), `kotlin.lang`,
`html.lang`, `sql.lang`, `xml.lang`, `markdown.lang`). **Exception: no `typescript.lang` in
the v5 set** (the v4 set had one). Solution: bundle the upstream
TypeScript suite ourselves — all 10 inter-referencing files
(`typescript.lang`, `typescript-js-*`, `typescript-type-*`,
`typescript-jsx`), taken verbatim from GtkSourceView 4.8.4 (LGPL-2.1+,
headers preserved, see `data/language-specs/NOTICE.md`), embedded in
the binary and registered with the `GtkSourceLanguageManager` search
path at startup. Detection by file extension, shebang
fallback, else plain text. (Kotlin and Bash were runners-up in the
surveys; owner chose them over PHP. R was the other runner-up and can
be added later — one line in the extension map.)

Completion — word-based only, no language knowledge, **manual and
vim-style**:
- **Never auto-triggered.** Typing never pops anything up. Completion
  starts only on `Ctrl+N` (next) or `Ctrl+P` (previous).
- `Ctrl+N`: collect words in the current buffer that start with the
  word prefix before the cursor, longer than the prefix, deduplicated
  in order of first appearance. The first `Ctrl+N` inserts the first
  candidate inline, replacing the prefix; further `Ctrl+N` cycles to
  the next candidate, `Ctrl+P` cycles back. No popup — the candidate
  is written into the text, exactly like Vim's insert-mode `Ctrl-N`.
- `Ctrl+E` or `Esc` cancels and restores the original prefix.
  `Enter` accepts the current candidate. Any other key accepts the
  current candidate and resumes normal editing.
- Case-sensitive by default, min word length configurable (default 3).
  Implemented as a small state machine in `editor.rs`, not via
  GtkSourceView's completion popup. This is the *only* completion.
  No snippets, no signature help.

## 6. Markdown preview (feature 3)

- `Ctrl+Shift+V` (or palette: "Markdown: Open Preview") opens a preview
  tab for the current `.md` file, linked to its source buffer. Re-opening
  for the same file focuses the existing preview tab instead of duplicating.
- Preview tab is a normal tab: can be kept on top or moved to a split
  pane with the split hotkeys. Source and preview stay in sync: live
  re-render, debounced 300 ms while typing (also on save).
- Rendering: **native, no WebKit**. `pulldown-cmark` (GFM options)
  emits events that we translate into a `GtkTextBuffer` with text tags.
  This is a styled, proportional-font rendering (like VS Code's
  preview), **not** a monospace text dump: scaled/bold headings,
  bold/italic/strikethrough, indented/bulleted/numbered/task lists,
  blockquote indent, horizontal rules, and clickable links (open in
  the default browser). Only code spans/blocks and tables use
  monospace (tables as aligned columns). **Local images are rendered
  inline** (embedded via `GtkTextChildAnchor` + `GdkPixbuf`): relative
  paths resolve against the Markdown file's directory, and images are
  downscaled to fit the preview width. Remote `http(s)` images are
  **not** fetched — they render as a placeholder (`[image: alt text]`),
  as do missing or undecodable local files. Selection and copy work in
  the preview; it is read-only otherwise. Cost: one more `GtkTextView`
  in the same process — no browser engine, no extra process.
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
| Split right / down | `Ctrl+\` / `Ctrl+K` `Ctrl+\` |
| Focus pane left/right/up/down | `Ctrl+K` `Ctrl+←/→/↑/↓` |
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
| Completion next / prev / cancel / accept | `Ctrl+N` / `Ctrl+P` / `Ctrl+E` or `Esc` / `Enter` (manual only, never auto-triggered) |
| Markdown preview | `Ctrl+Shift+V` |
| Toggle light/dark | `Ctrl+K` `Ctrl+T` (VS Code's theme chord; only two themes, so it toggles) |
| Command palette | `Ctrl+Shift+P` |
| Open config file | palette → "Preferences: Open Config File" (no hotkey) |
| Quick open file | `Ctrl+P` (when not in a completion popup) |
| Zoom font in / out / reset | `Ctrl+=` / `Ctrl+-` / `Ctrl+0` |
| Fullscreen | `F11` |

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

- Regex **on by default** in both find and replace, toggleable (above).
  Plain-text mode when toggled off. Invalid regex: bar shows the error,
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
6. **Completion**: manual, vim-style inline cycling (`Ctrl+N`/`Ctrl+P`
   insert candidates into the text; `Ctrl+E`/`Esc` cancel; `Enter`
   accepts). Never auto-triggered, no popup (§5).
7. **Right-margin ruler**: default 120, `[editor] ruler` in the TOML
   config, `0` disables (§3). Palette command opens the config file.

## 10. Packages to install (owner action)

Already present: `gtk4`, `rust`/`cargo`, `gcc`, `base-devel` assumed.
No AUR packages needed. Please run:

```sh
sudo pacman -S gtksourceview5 libgedit-gtksourceview
```

(`gtksourceview5` = GtkSourceView 5 for GTK4; `libgedit-gtksourceview`
provides the language specs it highlights with — already installed on
this machine. No WebKit package is
needed — the preview is native. The already-installed `gtksourceview4`
/ `webkit2gtk-4.1` are the GTK3-era versions and are not used. No AUR
packages are needed.)

Then I can scaffold the crate and verify `pkg-config --modversion
gtksourceview-5` before writing code.

## 11. Milestones

1. **M1 — core editor**: window, one GtkSourceView, open/save/new,
   highlighting for the 15 grammars, theme TOML + light/dark.
2. **M2 — tabs & splits**: pane tree, tab stacks, hotkeys, dirty prompt.
3. **M3 — find/replace + completion**: regex bar, `$n` expansion,
   word completion, command palette + quick open.
4. **M4 — Markdown preview**: native GtkTextView tab, live render.
5. **M5 — polish**: zoom, fullscreen, go-to-line, config validation,
   README with install/usage. Manual smoke test on this machine.

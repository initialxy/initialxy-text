# initialxy-text

[![CI](https://github.com/initialxy/initialxy-text/actions/workflows/ci.yml/badge.svg)](https://github.com/initialxy/initialxy-text/actions/workflows/ci.yml)

<p align="center">
  <img src="assets/icon.svg" alt="initialxy-text app icon" width="128" height="128">
</p>

A plain-text editor for the AI era, built around Markdown with
native preview in split panes. It is minimal, light, and fast, using
as little system resource as possible so it can sit beside a local AI
model that already consumes most of it.
Keyboard-first and command-palette-driven, with bash-like quick open,
minimal dependencies, and a single background worker thread keeping the main
thread snappy. No menus, no sidebar, no LSP, no WebKit, no status bar.
Less is more.

![Demo](demo.png)

## Human Says

I built this as my personal text editor. It is a text editor of one person, by one person, for one person. It does **exactly** what I want and **nothing more**. This is **not** meant for general use.

## Build

All dependencies are already installed on this machine
(`gtksourceview5` 5.22.1, `gtk4` 4.24.2, Rust 1.100):

```sh
cargo run --release
# or open files:
cargo run --release -- file.md file.rs
```

Tests (headless):

```sh
xvfb-run -a cargo test --release
```

## AppImage

A self-contained AppImage (bundled GTK4/GtkSourceView, no system
install needed) is built with:

```sh
make appimage
# or directly:
./packaging/build-appimage.sh
```

Output: `dist/initialxy-text-<version>-<arch>.AppImage`. The script
builds the release binary, assembles an AppDir with the `ldd`
dependency closure plus GTK/GLib and Enchant/Hunspell en_US runtime data,
and packs it with `appimagetool` (downloaded and cached under `dist/.tools/`
on first use; `APPIMAGETOOL`/`PATCHELF` env vars override). It finishes with a
headless smoke test that the AppImage launches under Xvfb. Run the
result with `./dist/initialxy-text-*.AppImage`.

Config: `~/.config/initialxy-text/initialxy-text.toml` (editor
settings — optional `font` and `monospace_font` descriptions with family
and optional size in points (pt), ruler, auto-fill threshold, line wrap,
`use_spell_check`, indentation defaults, per-tab detection/overrides, and
an optional `theme` name selecting drop-in editor style schemes from
`~/.config/initialxy-text/themes/`; copyable templates are in
`examples/`). For example, `font = "Noto Sans 10"` and
`monospace_font = "JetBrains Mono 10"` override GNOME's `font-name` and
`monospace-font-name`. `font` controls only Markdown Preview prose;
`monospace_font` controls the editor and inline/fenced preview code. Their
family and size fallbacks are independent, while zoom scales both roles
proportionally. Font resolution, family/size typography, and font-derived
metrics are centralized in `font.rs` through a shared provider/model snapshot. Open it
from the command palette: `Ctrl+Shift+P` → "Preferences: Open Config File".
Saving the config file applies it immediately.

## Usage

- `Ctrl+N` new tab · `Ctrl+O` open · `Ctrl+S` save · `Ctrl+W` close tab · `Ctrl+Q` quit
- Drag local files into the window to open them; multiple files are supported
- `Ctrl+Shift+P` command palette · `Ctrl+P` quick open · `Ctrl+G` go to line
- `Ctrl+Alt+C` copy path · `Ctrl+Shift+Alt+C` copy relative path (relative to Quick Open's current `cd` directory, or the process cwd)
- `Ctrl+F` find · `Ctrl+H` replace (independent per pane; regex on by default with VS Code-style `^`/`$` line anchors and `\n` cross-line matches; `Alt+R`/`Alt+C`/`Alt+W` toggles; `Enter` in the find entry finds next, `Tab` moves to the replace entry where `Enter` replaces one, `Ctrl+Alt+Enter` replace one, `Ctrl+Shift+Enter` replace all; preview find is read-only)
- `Ctrl+Shift+V` Markdown preview · `Ctrl+K V` preview in a right split
- `Ctrl+Alt+←/→/↑/↓` move the current tab into a split pane
- `Ctrl+←/→` move by word · `Ctrl+Shift+←/→` select by word
- `Ctrl+Tab` / `Ctrl+1`–`9` switch tabs · `Ctrl+K Ctrl+←/→/↑/↓` focus panes
- `F11` fullscreen · `Ctrl+=`/`Ctrl++`/`Ctrl+-`/`Ctrl+0` (also `Ctrl+Num0`) zoom (editor and preview)
- `Ctrl+/` toggle comment · `Ctrl+D` select next occurrence · `Ctrl+Shift+K` delete line
- In an editor, `Tab` / `Shift+Tab` indent or outdent; the palette offers
  Indent with Tabs/Spaces and tab sizes 2/4. `Ctrl+Tab` still switches tabs

Markdown preview parsing, including the initial render, runs on the worker.
The native preview uses typed document rendering, continuous code panels
and rules, native tables/images, source-scoped refreshes, and stable scroll
anchors. Blockquotes have native container spacing and vertical bars;
prose and table-cell links share one dispatcher and hover/cursor path;
same-document fragment links are handled locally by the preview. A newly
opened preview has a loading state and refreshes if activation finds it
still pending. Preview surface and syntax colors are
resolved by `preview_style.rs` from the same editor scheme; this is not an
additional application theme.

Syntax highlighting for a curated set of common programming, web,
systems, scientific, and configuration languages. The editor and
Markdown fenced-code preview share the language registry in
`src/language.rs`, including aliases, special filenames, shebangs, generated
keywords, and lexical metadata; TypeScript files highlight as JavaScript. The
80-file bundle (67 visible specs plus shared dependencies) is
in `data/language-specs/` (Arch's `gtksourceview5` ships none). At
startup the specs are synchronized to the disk cache; GtkSourceView
loads each language on first use. Editor highlighting uses GtkSourceView;
preview tokenization is a lightweight language-aware subset, not a claim of
full GtkSourceView parity. Focused coverage includes strict JSON,
case-sensitive Ruby keywords, and C# verbatim strings.

Auto-fill shows a ghost suggestion after 300 ms of typing — `Tab`
accepts, `Esc` dismisses. Long lines wrap by default (configurable,
`Alt+Z` toggle); the command palette also offers set-language,
JSON formatting, join lines, and sort lines.

Markdown source editors use en_US spell checking by default. Checks run
on the existing worker after loads and debounced edits, excluding code,
URLs, and link destinations. The solid underline uses the active syntax
scheme's error color without changing the text foreground. Set
`[editor] use_spell_check = false` to disable checking and clear markers.
Indentation defaults are
`default_indent_with_space = false` (tabs) and `default_tab_size = 2`;
detection and palette overrides live only for the open tab.

## License

MIT — see [LICENSE](LICENSE). Free to use, copy, modify, and
distribute, with the copyright and permission notice retained.

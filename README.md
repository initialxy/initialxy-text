# initialxy-text

Extremely light, fast, minimal plain-text editor for Arch Linux.
Hotkeys + command palette only. No menus, no sidebar, no LSP, no
status bar. Follows the system GTK theme (no built-in themes, no
light/dark toggle) and keeps the main thread free of secondary work
via worker threads.

See [REQUIREMENTS.md](REQUIREMENTS.md) for the full spec and hotkey
table, [DESIGN_SPEC.md](DESIGN_SPEC.md) for the look-and-feel
contract, [TODO.md](TODO.md) for planned work, and [AGENTS.md](AGENTS.md)
for architecture and contributor notes.

## Build

All dependencies are already installed on this machine
(`gtksourceview5` 5.22.1, `gtk4` 4.24.2, Rust 1.100):

```sh
cargo run --release
# or open files:
cargo run --release -- file.md file.rs
```

Tests (headless, 38):

```sh
xvfb-run -a cargo test --release
```

Config: `~/.config/initialxy-text/initialxy-text.toml` (editor
settings only — ruler, auto-fill threshold, line wrap; no theme
keys). Open it
from the command palette: `Ctrl+Shift+P` →
"Preferences: Open Config File". Saving the config file applies it
immediately. (The current build still has the old TOML light/dark
theming; removing it is tracked in [TODO.md](TODO.md).)

## Usage

- `Ctrl+N` new tab · `Ctrl+O` open · `Ctrl+S` save · `Ctrl+W` close tab · `Ctrl+Q` quit
- `Ctrl+Shift+P` command palette · `Ctrl+P` quick open · `Ctrl+G` go to line
- `Ctrl+F` find · `Ctrl+H` replace (regex on by default; `Alt+R`/`Alt+C`/`Alt+W` toggles; `Ctrl+Alt+Enter` replace one, `Ctrl+Shift+Enter` replace all)
- `Ctrl+Shift+V` Markdown preview · `Ctrl+K V` preview in a right split
- `Ctrl+Shift+←/→/↑/↓` move the current tab into a split pane
- `Ctrl+Tab` / `Ctrl+1`–`9` switch tabs · `Ctrl+K Ctrl+←/→/↑/↓` focus panes
- `F11` fullscreen · `Ctrl+=`/`Ctrl++`/`Ctrl+-`/`Ctrl+0` zoom (editor text)
- `Ctrl+/` toggle comment · `Ctrl+D` select next occurrence · `Ctrl+Shift+K` delete line

Syntax highlighting for 15 languages (Python, JavaScript, TypeScript,
Java, C, C++, C#, Go, Rust, Bash, Kotlin, HTML, SQL, XML, Markdown);
JSON, JSONL, YAML, and TOML are planned (specs already bundled).
Language specs are bundled in `data/language-specs/` (Arch's
`gtksourceview5` ships none) and extracted at startup; TypeScript
files highlight as JavaScript. Auto-fill shows a ghost suggestion
after 300 ms of typing — `Tab` accepts, `Esc` dismisses.

Planned (see [TODO.md](TODO.md)): line wrap by default (configurable,
`Alt+Z` toggle), explicit set-language command, JSON formatting,
join lines, sort lines ascending/descending, and worker-thread
offloading of search/indexing/preview work.

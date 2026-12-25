# initialxy-text

Extremely light, fast, minimal plain-text editor for Arch Linux.
Hotkeys + command palette only. No menus, no sidebar, no LSP.

See [REQUIREMENTS.md](REQUIREMENTS.md) for the full spec, tech-stack
rationale, and hotkey table.

## Build

All dependencies are already installed on this machine
(`gtksourceview5` 5.22.1, `gtk4`, Rust 1.100 — see REQUIREMENTS.md §10):

```sh
cargo run --release
# or open files:
cargo run --release -- file.md file.rs
```

Config: `~/.config/initialxy-text/initialxy-text.toml` (light/dark themes; see REQUIREMENTS.md §3).
Open it from the command palette: `Ctrl+Shift+P` → "Preferences: Open Config File".

## Usage

- `Ctrl+N` new tab · `Ctrl+O` open · `Ctrl+S` save · `Ctrl+W` close tab · `Ctrl+Q` quit
- `Ctrl+Shift+P` command palette · `Ctrl+P` quick open · `Ctrl+F` find · `Ctrl+H` replace
- `Ctrl+Shift+V` Markdown preview · `Ctrl+K V` preview in a right split
- `Ctrl+Shift+←/→/↑/↓` move the current tab into a split pane
- `Ctrl+K Ctrl+T` toggle light/dark · `F11` fullscreen · `Ctrl+=`/`Ctrl+-`/`Ctrl+0` zoom

Syntax highlighting for 15 languages (Python, JS, TS, Java, C, C++, C#, Go,
Rust, Bash, Kotlin, HTML, SQL, XML, Markdown). Auto-fill shows a ghost
suggestion after 300 ms of typing — `Tab` accepts, `Esc` dismisses.

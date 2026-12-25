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
```

Config: `~/.config/initialxy-text/initialxy-text.toml` (light/dark themes; see REQUIREMENTS.md §3).

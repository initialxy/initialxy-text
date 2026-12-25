# text

Extremely light, fast, minimal plain-text editor for Arch Linux.
Hotkeys + command palette only. No menus, no sidebar, no LSP.

See [REQUIREMENTS.md](REQUIREMENTS.md) for the full spec, tech-stack
rationale, hotkey table, and open questions.

## Build (once deps are installed)

```sh
sudo pacman -S gtksourceview5 webkitgtk-6.0
cargo run --release
```

Config: `~/.config/text/text.toml` (light/dark themes; see REQUIREMENTS.md §3).

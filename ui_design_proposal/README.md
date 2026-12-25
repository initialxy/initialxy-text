# UI design proposal

Rough frontend proposal for `initialxy-text` (see `../REQUIREMENTS.md` for the
functional spec). Static HTML/CSS mockups — open them in any browser.

> **Status:** implemented against this proposal per `../DESIGN_SPEC.md`,
> with three owner-directed divergences: the title drag area was
> removed (window goes straight to the tab bar), dialogs are native
> `gtk::AlertDialog`s instead of custom cards, and the find bar uses
> system-themed entries/buttons with square `ToggleButton`s.
> `../DESIGN_SPEC.md` is the implementation contract; this folder is
> the original intent.

```sh
xdg-open ui_design_proposal/index.html
# or serve: python3 -m http.server -d ui_design_proposal 8000
```

## Screens

| # | Screen | Shows |
|---|---|---|
| 01 | `screens/01-single-tab.html` | One file: no tab bar, gutter, current line |
| 02 | `screens/02-multiple-tabs.html` | Tab bar, dirty dot, active underline |
| 03 | `screens/03-split-panes.html` | Split leaf with its own tab stack |
| 04 | `screens/04-markdown-preview.html` | Source + native styled preview, inline local image, table, task list |
| 05 | `screens/05-command-palette.html` | `Ctrl+Shift+P` palette overlay |
| 06 | `screens/06-find-replace.html` | Floating find bar, regex on, `3 / 42` |
| 07 | `screens/07-completion.html` | Auto-fill ghost suggestion (Tab accepts, Esc dismisses) |
| 08 | `screens/08-light-dark.html` | Light vs dark, same layout, one TOML |
| 09 | `screens/09-dirty-dialog.html` | Save / Don't Save / Cancel |

## Files

- `DESIGN.md` — principles, layout, typography, color tokens,
  component inventory, open design questions.
- `assets/editor.css` — shared mockup styles; the token names/values
  here are the reference for the TOML theme (§3 of REQUIREMENTS.md).
- `index.html` — hub linking all screens.

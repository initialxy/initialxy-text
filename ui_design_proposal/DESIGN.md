# UI design proposal — `text`

Rough, opinionated, deliberately minimal. Mockups in `screens/` are
static HTML/CSS (shared tokens in `assets/editor.css`) — they show
layout and look-and-feel, not behavior. The real UI is GTK4 /
GtkSourceView 5; these screens map 1:1 onto those widgets.

## Principles

1. **Nothing but the text.** No menu bar, sidebar, status bar, or
   toolbar. The window is a drag area + (tab bar, only when > 1 tab)
   + editor/preview.
2. **Hotkeys and the palette are the interface.** Every action is
   reachable from §7 of `REQUIREMENTS.md`; mouse support is a courtesy
   (click tabs, drag splitters, click links), never required.
3. **One palette, two modes.** Light and dark come from the same
   `~/.config/text/text.toml` keys (§3 of REQUIREMENTS.md). Preview
   and editor share tokens so a split source/preview view never clashes.
4. **No chrome motion.** No animations. Fast and quiet beats pretty.
5. **Density over whitespace.** 13 px editor font, 36 px tab bar,
   34 px title drag area. The app should feel like a terminal, not a
   website.

## Layout

```
┌─────────────────────────────────────────────────┐
│ drag area (window controls only)                │
├─────────────────────────────────────────────────┤ ← tab bar, ONLY if >1 tab
│ tab   tab ●   tab                               │
├────┬────────────────────────────────────────────┤
│ ## │ code …                                     │ ← gutter + editor
│    │                                            │
└────┴────────────────────────────────────────────┘
```

Splits are a binary tree of `GtkPaned` leaves (screen 03). Each leaf
is an independent tab stack; a leaf with one tab shows no tab bar.
Closing the last tab of a leaf merges the split. The find/replace bar
is a floating card docked top-right (screen 06); the palette is a
centered overlay (screen 05); completion has no UI widget at all —
the candidate is written inline (screen 07). The only dialog is the
dirty-tab prompt (09).

## Typography

| Surface | Font | Size |
|---|---|---|
| Editor (source) | Monospace stack: JetBrains Mono, ui-monospace, Menlo, Consolas | 13 px, 1.55 line height |
| Preview | System sans (proportional) | 15 px body, H1 28 px, H2 21 px |
| Preview code / tables | Monospace | 88% of body |
| UI chrome (tabs, palette) | System sans | 13 px |

`Ctrl+=` / `Ctrl+-` / `Ctrl+0` scale the editor font (and preview body
proportionally). No serif anywhere.

## Color tokens

GitHub-inspired defaults, overridable per theme in TOML. These are the
exact values the mockups use; `assets/editor.css` is the reference
implementation of the token names.

| Token | Light | Dark | Used for |
|---|---|---|---|
| `background` | `#ffffff` | `#0d1117` | editor, preview, window |
| `foreground` | `#1f2328` | `#e6edf3` | text |
| `muted` / gutter | `#9aa4b2` | `#6e7681` | line numbers, hints |
| `current_line` | `rgba(31,35,40,.05)` | `rgba(110,118,129,.12)` | cursor line |
| `selection` | `rgba(47,129,247,.25)` | `rgba(56,139,253,.35)` | selection |
| `tab_bar` | `#f6f8fa` | `#010409` | tab strip background |
| `accent` | `#0969da` | `#1f6feb` | active tab underline, palette selection |
| `keyword` | `#d73a49` | `#ff7b72` | keywords |
| `string` | `#032f62` | `#a5d6ff` | strings |
| `comment` | `#6a737d` (italic) | `#8b949e` (italic) | comments |
| `number` | `#005cc5` | `#79c0ff` | numbers |
| `type` | `#6f42c1` | `#ffa657` | types, Markdown headings |
| `function` | `#8250df` | `#d2a8ff` | function names |
| `link` | `#0969da` | `#58a6ff` | preview links |
| `dirty` | `#9a6700` | `#d29922` | unsaved-tab dot |

Core tokens only — the full per-theme key list (`caret`,
`preprocessor`, `error`, `tag`, `attribute`, `markup_*`, …) is in
REQUIREMENTS.md §3.

## Components

- **Tab**: filename only (no icons, no folder paths). Active tab gets
  an accent underline; dirty tabs get an amber dot instead of the ×.
  Tabs move between panes with `Ctrl+Shift+←/→/↑/↓` (or palette) —
  moving is the only way a split is created; drag between panes is
  deferred in v1.
- **Gutter**: right-aligned line numbers, current line bold. No
  fold markers, no breakpoint column — not an IDE.
- **Right-margin ruler**: one subtle vertical guide line at the
  configured column (default 120, `[editor] ruler` in the TOML),
  drawn in the `muted` color at low opacity. Visual only — no
  wrapping, no error highlighting.
- **Split divider**: 4 px, `border` color, accent on hover.
- **Find bar**: two inputs (find / replace), match count `3 / 42`,
  prev/next arrows, toggle chips (`.*` regex on, `Aa` case, `ab`
  whole word), Replace / Replace All. Invalid regex keeps the last
  valid pattern highlighted and shows the error inline.
- **Palette**: single input + grouped list (Commands, Recent files),
  selected row filled with accent. `Ctrl+Shift+P` toggles it.
- **Completion**: no popup at all. Vim-style inline cycling: `Ctrl+N`
  writes the next buffer word into the text (the inserted suffix is
  briefly shown in the accent color in mockups only), `Ctrl+P` steps
  back, `Ctrl+E`/`Esc` restores the typed prefix, `Enter` accepts.
  Never auto-triggered while typing.
- **Preview**: proportional text, scaled headings, blockquote left
  rule, aligned monospace tables, local images inline (downscaled),
  remote images as `[image: alt]` placeholders. Read-only; selection
  and copy still work.
- **Dirty dialog**: 360 px card, Save / Don't Save / Cancel, default
  focus on Save.

## States worth mocking later

- Empty window (no tabs): centered hint text `Ctrl+O to open a file`
  — the only "empty state" the app ever shows.
- Invalid regex in find bar (red-tinted input + error line).
- Preview for a file with no local images (all placeholders).
- Zoomed editor (font 16–18 px) — tab bar and gutter must not wrap.

## Resolved design defaults

1. Tab overflow: scroll horizontally (never shrink text).
2. Preview heading weight: 700 everywhere, H1 and H2 alike.
3. Find bar: no "in selection" scope in v1.

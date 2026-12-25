# initialxy-text — Design Specification

Implementation contract for look and feel. Source of truth for intent:
`ui_design_proposal/DESIGN.md` + `ui_design_proposal/assets/editor.css`
(mockups, screens 01–09). This file turns those mockups into exact
tokens, scales, and per-component rules for the GTK4 implementation.
**No styling change should be made that is not traceable to a token or
rule below.**

## 1. Token system

All colors live in `Theme` (`src/config.rs`), one per TOML key. Every
surface renders from tokens only — no hard-coded hex in `apply_css`,
`make_tags`, or scheme generation. Alpha-bearing tokens stay alpha;
they are never flattened to hex (see §6, bug 2).

### 1.1 Core tokens (both themes)

| Token | Light | Dark | Used for |
|---|---|---|---|
| `background` | `#ffffff` | `#0d1117` | editor, preview, window |
| `foreground` | `#1f2328` | `#e6edf3` | text |
| `muted` | `#656d76` | `#8b949e` | hints, ghost, secondary text |
| `gutter_foreground` | `#9aa4b2` | `#6e7681` | line numbers |
| `gutter_background` | `#ffffff` | `#0d1117` | gutter |
| `border` | `#d1d9e0` | `#30363d` | all 1 px separators, card/input borders, split divider |
| `tab_bar` | `#f6f8fa` | `#010409` | tab strip background |
| `tab_active` | `#ffffff` | `#0d1117` | active tab background |
| `tab_inactive` | `#f6f8fa` | `#010409` | inactive tab background |
| `accent` | `#0969da` | `#1f6feb` | active-tab underline, palette selection, toggle-on border, focus ring |
| `card` | `#ffffff` | `#161b22` | palette, find bar, dialog surfaces |
| `input` | `#ffffff` | `#0d1117` | entry backgrounds inside cards |
| `hover` | `rgba(31,35,40,.06)` | `rgba(110,118,129,.15)` | hover fills, code chip backgrounds, `th` background |
| `current_line` | `rgba(31,35,40,.05)` | `rgba(110,118,129,.12)` | cursor line |
| `selection` | `rgba(47,129,247,.25)` | `rgba(56,139,253,.35)` | text selection, find-match background |
| `caret` | `#1f2328` | `#e6edf3` | text cursor |
| `dirty` | `#9a6700` | `#d29922` | unsaved-tab dot |
| `error` | `#d73a49` | `#ff7b72` | find error text, invalid input |
| `link` | `#0969da` | `#58a6ff` | preview links, `def:markup-link` |

### 1.2 Syntax tokens (scheme generation)

| Theme key | Light | Dark | GtkSourceView style id |
|---|---|---|---|
| `keyword` | `#d73a49` | `#ff7b72` | `def:keyword`, `def:statement` |
| `string` | `#032f62` | `#a5d6ff` | `def:string` |
| `comment` | `#6a737d` | `#8b949e` | `def:comment` (italic) |
| `number` | `#005cc5` | `#79c0ff` | `def:constant`, `def:number` |
| `type` | `#6f42c1` | `#ffa657` | `def:type` |
| `function` | `#8250df` | `#d2a8ff` | `def:function` |
| `operator` | `#d73a49` | `#79c0ff` | `def:operator` |
| `preprocessor` | `#d73a49` | `#ff7b72` | `def:preprocessor` |
| `tag` | `#22863a` | `#7ee787` | `def:tag`, `def:link-symbol` |
| `link` | `#0969da` | `#58a6ff` | `def:markup-link`, `def:link-destination`, preview links |
| `attribute` | `#005cc5` | `#79c0ff` | `def:attribute` |
| `identifier` | `foreground` | `foreground` | `def:identifier` |
| `markup_heading` | `#6f42c1` | `#ffa657` | `def:markup-heading`, preview headings |
| `markup_bold` | `#1f2328` | `#e6edf3` | `def:markup-bold` |
| `markup_italic` | `#1f2328` | `#e6edf3` | `def:markup-italic` |

**Rule:** scheme styles must use the hierarchical `def:*` ids above.
Bare names (`keyword`, `string`…) never match a language definition —
this is why highlighting currently renders flat. Also emit
`def:preproc`, `def:error`, `def:symbol`, `def:annotation`,
`def:escape`, `def:header`, `def:markup-list`, `def:bracket-match`,
`def:search-match`, `def:spellcheck-error`, `def:diff-line` from the
nearest matching token.

### 1.3 Preview tokens

Preview reuses core tokens: body `foreground`/`background`; headings
`markup_heading` weight 700; links `link` (`#0969da` / `#58a6ff`);
quotes `muted` (a 3 px `border` left rule is not expressible with
`GtkTextTag`s, so quotes render as indented muted text); inline code /
code blocks / table headers: `hover` background, monospace; tables
render as aligned text columns (cell borders are not expressible
with `GtkTextTag`s).

## 2. Typography

| Surface | Font stack | Size | Line height | Weight |
|---|---|---|---|---|
| Editor | `JetBrains Mono, ui-monospace, Menlo, Consolas, monospace` | 13 px base (`zoom`) | 1.55 | 400 (keywords 700) |
| Preview body | system sans (`system-ui, sans-serif`) | 15 px (scales with zoom) | 1.6 | 400 |
| Preview H1 / H2 / H3 / H4 | system sans | 28 / 21 / 17 / 15 px | — | 700 all |
| Preview code, tables | monospace stack | 88% of body (≈13 px) | 1.5 | 400 |
| UI chrome (tabs, palette, find) | system sans | 13 px | 1.4 | 400 (active tab 500) |
| Small (counts, toggle chips, kbd hints) | system sans | 11–12 px | — | 400 |

Rules: no serif anywhere. `Ctrl+=` / `Ctrl+-` / `Ctrl+0` scale the
editor font; preview body scales proportionally (`zoom + 2`).

## 3. Spacing scale

Base unit **4 px**. All paddings, gaps, and margins use these steps
only — no ad-hoc values:

`4 · 6 · 8 · 10 · 12 · 14 · 16 · 18 · 24 · 28 · 36`

| Context | Value |
|---|---|
| Card padding (palette, find bar, dialog) | 8 px (find/palette), 18 px (dialog) |
| Row gap inside cards | 6 px |
| Tab horizontal padding | 14 px, gap between label and × 7 px |
| Editor text inset | 10 px top/bottom, 12 px left, 16 px right |
| Gutter padding | 10 px vertical, 10 px right, 16 px left |
| Preview padding | 28 px top, 36 px sides, 32 px bottom |
| Palette row padding | 8 px vertical, 10 px horizontal |
| Find bar offset from top-right | 12 px all sides |

## 4. Sizing

| Element | Size |
|---|---|
| Tab bar | min-height 36 px, 1 px bottom `border` (no title/drag bar — the window goes straight to the tab bar) |
| Split divider | 4 px, `border`, accent on hover |
| Gutter | min-width 52 px, right-aligned numbers |
| Palette | 620 px wide (90% max), rows max-height 320 px scroll |
| Find bar | 470 px wide max |
| Dialog | native `gtk::AlertDialog` (system-sized, system-themed) |
| Corner radii | inputs/chips 5–6 px · cards 8–10 px · window 10 px |
| Shadows | card: `0 8px 24px rgba(0,0,0,.35)`; palette/dialog: `0 20px 50px rgba(0,0,0,.5)` |
| Dirty dot | 8 px circle |
| Window controls | Sway/WM handles these; do not draw our own |

## 5. Component rules (per screen)

- **01 Single tab** — No tab bar when a leaf has ≤ 1 tab. Gutter +
  editor only. Current line highlighted, current line number bold.
- **02 Multiple tabs** — Tab: filename only, muted when inactive,
  `foreground` + `tab_active` bg + 2 px inset `accent` underline when
  active; 1 px right `border` separator; dirty → amber `dirty` dot
  **replaces** the × (× returns on hover for clean tabs). Tabs scroll
  horizontally, never shrink text.
- **03 Split panes** — Each leaf is an independent tab stack (own tab
  bar, same rules). `GtkPaned` divider 4 px `border`, accent on hover.
  Closing the last tab of a leaf merges the split.
- **04 Markdown preview** — Proportional sans, heading scale §2,
  blockquote 14 px left pad + 3 px `border` rule + `muted` text,
  tables with 1 px `border` cells (6 px vertical / 12 px horizontal
  padding, header `hover` fill), inline code `hover` chip, code block
  `hover` fill with 12/14 px padding, task lists ☑/☐, images inline
  (max 560 px wide, 6 px radius), remote images as `[image: alt]`.
- **05 Palette** — Dim blocker `rgba(0,0,0,.45)`; centered card;
  input 15 px, bottom `border` only; rows 13 px, selected row filled
  `accent` with white text; kbd hint right-aligned `muted` (white at
  80% on selection); group headers 11 px uppercase `muted`.
- **06 Find/replace** — Floating card top-right; two system-themed
  inputs; count `n / total` 12 px `muted` (placeholder "No results",
  fixed 78 px width so the bar never resizes); prev/next + Replace /
  Replace All buttons; toggle chips `.*` / `Aa` / `ab` are square
  30 px `ToggleButton`s — on-state: `accent` border + `hover` fill +
  `foreground` text; invalid regex: `error` text inline (row hidden
  otherwise), last valid pattern stays highlighted.
- **07 Auto-fill** — Ghost suffix in `muted` at 70% opacity, no popup.
- **08 Light/dark** — Same layout; every surface from §1 tokens.
  Preview and editor share the palette.
- **09 Dirty dialog** — native `gtk::AlertDialog`; order Cancel /
  Don't Save / **Save** (Save is the default button).

## 6. Known gaps (resolved in the design implementation)

All items below were implemented against this spec:

1. Scheme rewritten with hierarchical `def:*` ids; selection /
   current-line keep alpha via `#rrggbbaa` (GtkSourceView rejects
   `rgba()` in scheme attributes).
2. `Theme` extended with `border`, `accent`, `dirty`, `card`,
   `input`, `hover`, `link`, `tab_active`/`tab_inactive`.
3. ~~34 px `HeaderBar` drag area~~ — removed at the owner's request;
   the window goes straight to the tab bar.
4. Tab bar restyled: separators, accent underline, amber dirty dot
   replacing × on dirty tabs.
5. Palette rows: accent selection, group headers, kbd hints,
   dim blocker.
6. Find-bar chips with `.on` state; error styling; dialogs switched
   to native `gtk::AlertDialog`.
7. Preview: 640 px max width, 36/28 px padding, `hover` code chips,
   `link` colors. (Blockquote rules / table borders are not
   expressible with `GtkTextTag`s — text-only rendering remains.)
8. Editor font stack + 1.55 line height via pixels above/below.
9. Ghost text at 70% opacity.

Remaining known limitations:

- **Language specs are bundled** (`data/language-specs/`, extracted
  to the cache dir at startup): Arch's `gtksourceview5` package
  ships no `.lang` files. Chained `map-to` values were resolved to
  direct `def:*` ids and exotic character classes simplified for
  GtkSourceView 5's regex engine.
- **TypeScript highlights as JavaScript**: GtkSourceView 5 dropped
  cross-language define-regex references, so `typescript.lang`
  cannot load; `.ts/.tsx` map to the `js` language.

## 7. Implementation status

All steps implemented (commits `2dae625` and follow-ups). The
implementation then diverged from this spec in three owner-directed
ways: the drag area was removed, dialogs became native
`gtk::AlertDialog`s, and the find bar moved to system-themed
entries/buttons with square `ToggleButton`s. This section is kept
as the record of the order used.

# initialxy-text — Design Specification

Look and feel: **comply with the system-level GTK theme as much as
possible, like gedit.** The app supplies layout and typography only;
colors, borders, radii, shadows, and light/dark appearance come from
the user's GTK theme. There is no app-level theming.

The previous bespoke design (`ui_design_proposal/`, token tables,
light/dark themes) is deleted and superseded by this file.

## 1. Principles

- **No custom colors.** No hard-coded hex or `rgba()` values in Rust
  code, CSS, or generated files. No `Theme` struct, no TOML theme
  sections, no generated GtkSourceView style schemes.
- **No light/dark handling.** The app does not track, toggle, or
  react to dark mode (`Ctrl+K Ctrl+T` and the `dark` flag go away).
  GTK follows the system theme automatically; changing the system
  theme changes the app.
- **Default widgets, default styling.** Use stock `gtk::Entry`,
  `gtk::Button`, `gtk::ToggleButton`, `gtk::AlertDialog`, etc., with
  their system appearance. Custom CSS may set layout, spacing, and
  font size/weight only; when a color is unavoidable, use a GTK theme
  variable (`@theme_fg_color`, `@accent_bg_color`, `@warning_color`,
  …), never a literal.
- **Editor chrome is GtkSourceView's.** Use the default style scheme
  and default buffer/view styling (line numbers, current line,
  bracket matching). Syntax highlighting colors come from that
  scheme, not from the app.

## 2. Surfaces

- **Editor** — default `GtkSourceView` styling; monospace, 13 px
  base (zoomable with `Ctrl+=`/`-`/`0`), line height 1.55, long
  lines wrap by default (`WordChar`, toggleable — see
  `REQUIREMENTS.md` §3). Ghost
  auto-fill text is dimmed only (reduced opacity, no custom hue).
- **Markdown preview** — default `GtkTextView` colors. Tags carry
  weight, size, and family only (headings 28/21/17/15 px bold, body
  15 px, code/tables monospace); no foreground/background colors.
- **Tabs, splits, palette, find bar** — default GTK surfaces and
  controls. Layout only: tab bar min-height 36 px, 4 px base spacing
  unit, palette rows 13 px, find bar top-right. The dirty indicator
  and active-tab marker use theme variables, not fixed colors.
- **Dialogs** — native `gtk::AlertDialog` only (already the case).

## 3. Retained non-visual rules

- Bundled language specs (`data/language-specs/`) stay: Arch's
  `gtksourceview5` ships none. TypeScript still highlights as JS.
- Config, if kept, holds only editor settings (ruler,
  `completion_min_length`, `wrap`) — no theme keys.

## 4. Migration checklist (done)

- [x] Delete `Theme`, TOML theme parsing, `scheme_xml` /
      `write_scheme` / `load_schemes`, and generated scheme files.
- [x] Remove the `dark` flag, `apply_css` color interpolation, and
      the `Ctrl+K Ctrl+T` toggle; use GtkSourceView's built-in
      `Adwaita` / `Adwaita-dark` scheme by dark preference.
- [x] Strip color properties from preview tags and the ghost tag.
- [x] Verify under both a light and a dark system GTK theme that the
      app follows the system with no app-side change.

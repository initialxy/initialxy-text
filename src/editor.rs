use crate::config::Config;
use crate::language;
use crate::text;
pub use crate::text::{byte_range_from_chars, char_range_from_bytes};
use glib::prelude::*;
use gtk4 as gtk;
use sourceview5::prelude::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::SystemTime;

pub struct Ghost {
    /// Char offset of the cursor before the ghost suffix was inserted.
    pub start: usize,
    /// Char offset just after the inserted suffix.
    pub end: usize,
}

const RULER_ALPHA: f32 = 0.22;
/// GtkSourceView's right-margin-position property accepts 1 through 1000.
const GTK_MAX_RULER_COLUMN: u32 = 1000;

/// X coordinate of a ruler column in the editor view's widget coordinates.
///
/// GtkSourceView measures its native right margin with a layout containing
/// that many underscores. Reusing the same measurement keeps the overlay
/// aligned with tabs, line numbers, zoom, and horizontal scrolling.
pub fn ruler_column_x(view: &sourceview5::View, column: u32) -> Option<i32> {
    if column == 0 || column > GTK_MAX_RULER_COLUMN {
        return None;
    }
    let layout = view.create_pango_layout(Some(&"_".repeat(column as usize)));
    let width = (layout.size().0 + pango::SCALE - 1) / pango::SCALE;
    let buffer_x = width + view.left_margin();
    Some(
        view.buffer_to_window_coords(gtk::TextWindowType::Widget, buffer_x, 0)
            .0,
    )
}

#[allow(deprecated)]
fn ruler_color(view: &sourceview5::View) -> gtk::gdk::RGBA {
    let scheme_color = view
        .buffer()
        .downcast_ref::<sourceview5::Buffer>()
        .and_then(|buffer| buffer.style_scheme())
        .and_then(|scheme| scheme.style("right-margin"))
        .and_then(|style| style.foreground())
        .and_then(|value| gtk::gdk::RGBA::parse(&value).ok());
    let color = scheme_color.unwrap_or_else(|| view.style_context().color());
    gtk::gdk::RGBA::new(color.red(), color.green(), color.blue(), RULER_ALPHA)
}

/// Resolve the spellcheck underline from the active syntax scheme. The
/// dedicated error style is preferred; the other styles keep drop-in
/// schemes without one usable while retaining a scheme-derived fallback.
fn spellcheck_scheme_color(scheme: &sourceview5::StyleScheme) -> Option<gtk::gdk::RGBA> {
    ["def:error", "def:warning", "def:statement", "text"]
        .into_iter()
        .find_map(|id| {
            let style = scheme.style(id)?;
            let value = match id {
                "def:error" | "def:warning" => style.foreground().or_else(|| style.background()),
                _ => style.foreground(),
            };
            value.and_then(|value| gtk::gdk::RGBA::parse(&value).ok())
        })
}

/// Move the cursor by one word while extending the selection.
///
/// This operates on GTK handles so callers can release an editor
/// `RefCell` borrow before cursor-moved callbacks run.
pub(crate) fn select_word_in_view(
    view: &sourceview5::View,
    buffer: &sourceview5::Buffer,
    direction: i32,
) {
    view.emit_move_cursor(gtk::MovementStep::Words, direction, true);
    let mut insert = buffer.iter_at_mark(&buffer.get_insert());
    view.scroll_to_iter(&mut insert, 0.25, false, 0.0, 0.0);
}

pub struct EditorTab {
    pub buffer: sourceview5::Buffer,
    pub view: sourceview5::View,
    /// Full-height ruler painted above the text, including empty rows.
    pub ruler: gtk::DrawingArea,
    pub scrolled: gtk::ScrolledWindow,
    /// Outer overlay containing the scrolled editor and the ruler.
    pub container: gtk::Overlay,
    pub path: Option<PathBuf>,
    pub dirty: bool,
    /// Monotonically increasing buffer-text revision for stale worker results.
    revision: Arc<AtomicU64>,
    pub ghost: Option<Ghost>,
    pub last_mtime: Option<SystemTime>,
    pub ghost_tag: gtk::TextTag,
    pub find_tag: gtk::TextTag,
    pub current_tag: gtk::TextTag,
    /// Native underline used only for current en_US misspelling ranges.
    /// Its independent RGBA color comes from the active syntax scheme;
    /// the tag does not override the text foreground.
    pub spellcheck_tag: gtk::TextTag,
    /// Set while programmatic edits (`set_text`, ghost insert/dismiss,
    /// line edits) run, so the buffer `changed` handler does not mark
    /// the tab dirty for edits the app itself made. Private: only
    /// `EditorTab` methods may open/close the suppression window.
    suppress_dirty: bool,
    /// Set when the app is about to move the cursor programmatically (ghost insert).
    pub internal_cursor_move: bool,
    /// Explicit language override from the set-language picker; when
    /// set, it wins over extension/shebang detection until changed.
    pub language_override: Option<String>,
    /// Indentation defaults, bounded detection, and manual overrides are
    /// owned by this open tab only; closing the tab releases all three.
    pub indentation: crate::indent::IndentState,
}

impl EditorTab {
    pub fn new(cfg: &Config, scheme: Option<&sourceview5::StyleScheme>) -> Self {
        let buffer = sourceview5::Buffer::new(None);
        let revision = Arc::new(AtomicU64::new(0));
        let revision_for_changed = revision.clone();
        buffer.connect_changed(move |_| {
            revision_for_changed.fetch_add(1, Ordering::SeqCst);
        });
        // Ghost suggestion: italic only — colors come from the system
        // GTK theme (docs/REQUIREMENTS.md §3).
        let ghost_tag = buffer
            .create_tag(Some("ghost"), &[("style", &pango::Style::Italic)])
            .unwrap_or_else(|| gtk::TextTag::new(Some("ghost")));
        // Find highlights share the editor/preview tag contract. The
        // helper intentionally retains the existing functional colors.
        let (find_tag, current_tag) =
            crate::find_tags::create(buffer.upcast_ref::<gtk::TextBuffer>());
        let spellcheck_tag = buffer
            .create_tag(
                Some("spellcheck"),
                &[
                    ("underline", &pango::Underline::Single),
                    ("underline-set", &true),
                ],
            )
            .unwrap_or_else(|| gtk::TextTag::new(Some("spellcheck")));
        buffer.set_highlight_syntax(true);
        buffer.set_highlight_matching_brackets(true);
        // Editor GtkSourceView scheme for the system dark preference
        // (built-in Adwaita / Adwaita-dark, or a drop-in theme);
        // see appearance::system_scheme().
        if let Some(s) = scheme {
            buffer.set_style_scheme(Some(s));
        }

        let view = sourceview5::View::with_buffer(&buffer);
        // FontProvider applies the resolved family, size, and monospace
        // behavior; the editor does not select fonts independently.
        view.add_css_class("editor-view");
        view.set_show_line_numbers(true);
        view.set_highlight_current_line(true);
        view.set_auto_indent(true);
        view.set_indent_on_tab(true);
        view.set_smart_backspace(true);
        // Ruler/wrap come from apply_settings(cfg) below (single place).
        view.set_left_margin(8);
        view.set_right_margin(8);
        view.set_top_margin(6);
        view.set_bottom_margin(6);
        view.set_pixels_above_lines(2);
        view.set_pixels_below_lines(2);
        // GtkSourceView 5.22 paints its native margin before the text
        // background, so empty rows can lose the guide. Paint our own
        // non-interactive line after the text instead. The native margin
        // position is retained as the shared column measurement state, but
        // native painting is disabled to avoid drawing it twice.
        let ruler = gtk::DrawingArea::new();
        ruler.set_can_target(false);
        ruler.set_focusable(false);
        ruler.set_hexpand(true);
        ruler.set_vexpand(true);
        ruler.set_halign(gtk::Align::Fill);
        ruler.set_valign(gtk::Align::Fill);
        ruler.set_content_width(1);
        ruler.set_content_height(1);
        let draw_view = view.downgrade();
        ruler.set_draw_func(move |area, cr, width, height| {
            if !area.is_visible() {
                return;
            }
            let Some(view) = draw_view.upgrade() else {
                return;
            };
            let column = view.right_margin_position();
            let Some(x) = ruler_column_x(&view, column) else {
                return;
            };
            let origin_x = view
                .compute_bounds(area)
                .map(|bounds| bounds.x().round() as i32)
                .unwrap_or(0);
            let x = x + origin_x;
            if x < 0 || x >= width {
                return;
            }
            let color = ruler_color(&view);
            cr.set_source_rgba(
                color.red() as f64,
                color.green() as f64,
                color.blue() as f64,
                color.alpha() as f64,
            );
            cr.rectangle(x as f64, 0.0, 1.0, height as f64);
            let _ = cr.fill();
        });
        let scrolled = gtk::ScrolledWindow::builder()
            .child(&view)
            .vexpand(true)
            .hexpand(true)
            .hscrollbar_policy(if cfg.editor.wrap {
                gtk::PolicyType::Never
            } else {
                gtk::PolicyType::Automatic
            })
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .build();
        let container = gtk::Overlay::new();
        container.set_child(Some(&scrolled));
        container.add_overlay(&ruler);
        container.set_hexpand(true);
        container.set_vexpand(true);
        let scroll_ruler = ruler.downgrade();
        scrolled.hadjustment().connect_value_changed(move |_| {
            if let Some(ruler) = scroll_ruler.upgrade() {
                ruler.queue_draw();
            }
        });
        let scroll_ruler = ruler.downgrade();
        scrolled.hadjustment().connect_changed(move |_| {
            if let Some(ruler) = scroll_ruler.upgrade() {
                ruler.queue_draw();
            }
        });
        let buffer_ruler = ruler.downgrade();
        buffer.connect_changed(move |_| {
            if let Some(ruler) = buffer_ruler.upgrade() {
                ruler.queue_draw();
            }
        });
        let mut tab = Self {
            buffer,
            view,
            ruler,
            scrolled,
            container,
            path: None,
            dirty: false,
            revision,
            ghost: None,
            last_mtime: None,
            ghost_tag,
            find_tag,
            current_tag,
            spellcheck_tag,
            suppress_dirty: false,
            internal_cursor_move: false,
            language_override: None,
            indentation: crate::indent::IndentState::new(crate::indent::IndentPolicy::new(
                if cfg.editor.default_indent_with_space {
                    crate::indent::IndentUnit::Spaces
                } else {
                    crate::indent::IndentUnit::Tabs
                },
                cfg.editor.default_tab_size,
            )),
        };
        tab.apply_settings(cfg);
        tab
    }

    pub fn title(&self) -> String {
        match &self.path {
            Some(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "untitled".into()),
            None => "Untitled".into(),
        }
    }

    /// Raw buffer text, *including* any unaccepted ghost suffix. Use
    /// this only for cursor-level work (autofill, formatting, saving)
    /// where the ghost is part of the visible buffer. For worker
    /// snapshots use `feature_snapshot`.
    pub fn text(&self) -> String {
        let start = self.buffer.start_iter();
        let end = self.buffer.end_iter();
        self.buffer.text(&start, &end, false).to_string()
    }

    pub fn document_revision(&self) -> u64 {
        self.revision.load(Ordering::SeqCst)
    }

    pub fn document_revision_counter(&self) -> Arc<AtomicU64> {
        self.revision.clone()
    }

    fn apply_spellcheck_color(&self) {
        let color = self
            .buffer
            .style_scheme()
            .and_then(|scheme| spellcheck_scheme_color(&scheme));
        self.spellcheck_tag
            .set_property("underline-rgba", color.as_ref());
        self.spellcheck_tag
            .set_property("underline-rgba-set", color.is_some());
    }

    /// Change the syntax scheme and keep scheme-derived editor decorations
    /// synchronized with it.
    pub fn set_style_scheme(&self, scheme: Option<&sourceview5::StyleScheme>) {
        self.buffer.set_style_scheme(scheme);
        self.apply_spellcheck_color();
    }

    pub fn clear_spellcheck(&self) {
        self.buffer.remove_tag(
            &self.spellcheck_tag,
            &self.buffer.start_iter(),
            &self.buffer.end_iter(),
        );
    }

    /// Apply worker-computed character ranges on the GTK main thread.
    /// Out-of-date or out-of-bounds ranges are safely clamped/ignored.
    pub fn set_spellcheck_ranges(&self, ranges: &[crate::spellcheck::SpellRange]) {
        self.clear_spellcheck();
        let char_count = self.buffer.char_count().max(0) as usize;
        for range in ranges {
            let start = range.start.min(char_count);
            let end = range.end.min(char_count);
            if start >= end {
                continue;
            }
            self.buffer.apply_tag(
                &self.spellcheck_tag,
                &self.buffer.iter_at_offset(start as i32),
                &self.buffer.iter_at_offset(end as i32),
            );
        }
    }

    /// The real document text, excluding an unaccepted ghost suffix:
    /// a ghost is a suggestion, not document text. Worker snapshots
    /// must not see text that only exists as a suggestion.
    pub fn document_text(&self) -> String {
        let text = self.text();
        let Some(ghost) = self.ghost.as_ref() else {
            return text;
        };
        let (start, end) = byte_range_from_chars(&text, ghost.start, ghost.end);
        let mut document = String::with_capacity(text.len() - (end - start));
        document.push_str(&text[..start]);
        document.push_str(&text[end..]);
        document
    }

    /// The snapshot handed to the worker for find / replace-all /
    /// preview / spellcheck: the real document, ghost excluded.
    /// Named for its intent so callers do not have to remember that
    /// `text()` would wrongly include a suggestion.
    pub fn feature_snapshot(&self) -> String {
        self.document_text()
    }

    pub fn set_text(&mut self, text: &str) {
        self.suppress_dirty = true;
        self.buffer.set_text(text);
        self.clear_spellcheck();
        self.suppress_dirty = false;
        // `dirty` is the only dirty representation; the buffer's
        // `modified` flag is never read, so it is not mirrored.
        self.dirty = false;
        self.detect_language();
        // `set_text` is a document replacement boundary (load/reload or a
        // deliberate whole-buffer operation), not a keystroke path. Detection
        // is bounded and manual overrides remain intact.
        self.indentation.detect(text);
        self.apply_indentation();
    }

    pub fn detect_language(&self) {
        let id = self
            .language_override
            .as_deref()
            .or_else(|| language::detect_language(self.path.as_deref(), &self.text()));
        match id.and_then(|id| sourceview5::LanguageManager::default().language(id)) {
            Some(lang) => self.buffer.set_language(Some(&lang)),
            None => self.buffer.set_language(None),
        }
    }

    /// Set an explicit language (set-language picker); `None` or an
    /// unknown id clears highlighting. Persists across edits and
    /// file loads until changed.
    pub fn set_language(&mut self, id: Option<&str>) {
        self.language_override = id.map(str::to_string);
        self.clear_spellcheck();
        self.detect_language();
    }

    /// Single mutator for dirty state. The buffer's `modified` flag
    /// is never read by any code, so only `dirty` is kept.
    /// Whether a programmatic edit is in progress (see the field).
    pub fn suppressing_dirty(&self) -> bool {
        self.suppress_dirty
    }

    pub fn mark_dirty(&mut self, dirty: bool) {
        self.dirty = dirty;
    }

    /// Apply editor settings (ruler, wrap, indentation) from config.
    /// Colors come from the system GTK theme; nothing theme-related lives here.
    pub fn apply_settings(&mut self, cfg: &Config) {
        let ruler = cfg.editor.ruler;
        let enabled = ruler > 0;
        // Keep positive values within GtkSourceView's property range;
        // zero remains the explicit disable value.
        let column = ruler.clamp(1, GTK_MAX_RULER_COLUMN);
        self.ruler.set_visible(enabled);
        // The overlay is painted after the text; do not also paint the
        // native margin underneath it.
        self.view.set_show_right_margin(false);
        if enabled {
            self.view.set_right_margin_position(column);
        }
        self.ruler.queue_draw();
        self.set_wrap(cfg.editor.wrap);
        if !cfg.editor.use_spell_check {
            self.clear_spellcheck();
        }
        self.apply_spellcheck_color();
        self.indentation
            .set_defaults(crate::indent::IndentPolicy::new(
                if cfg.editor.default_indent_with_space {
                    crate::indent::IndentUnit::Spaces
                } else {
                    crate::indent::IndentUnit::Tabs
                },
                cfg.editor.default_tab_size,
            ));
        self.apply_indentation();
    }

    fn apply_indentation(&self) {
        let policy = self.indentation.resolve();
        self.view
            .set_insert_spaces_instead_of_tabs(policy.unit == crate::indent::IndentUnit::Spaces);
        self.view.set_tab_width(policy.tab_size);
        self.view
            .set_indent_width(policy.tab_size.min(i32::MAX as u32) as i32);
    }

    pub fn indentation_policy(&self) -> crate::indent::IndentPolicy {
        self.indentation.resolve()
    }

    pub fn set_indent_unit(&mut self, unit: crate::indent::IndentUnit) {
        self.indentation.set_unit(unit);
        self.apply_indentation();
    }

    pub fn set_tab_size(&mut self, tab_size: u32) {
        self.indentation.set_tab_size(tab_size);
        self.apply_indentation();
    }

    /// Insert one indentation unit at the cursor, or indent whole selected
    /// lines. Shift+Tab always outdents whole lines (including the cursor
    /// line when there is no selection).
    pub fn tab(&mut self, unindent: bool) {
        if !unindent && self.buffer.selection_bounds().is_none() {
            let policy = self.indentation.resolve();
            let cursor = self.cursor_offset();
            self.buffer.begin_user_action();
            self.buffer.insert(
                &mut self.buffer.iter_at_offset(cursor as i32),
                &policy.prefix(1),
            );
            self.buffer.end_user_action();
            self.mark_dirty(true);
            return;
        }
        let policy = self.indentation.resolve();
        let (start, end) = self.line_range();
        let mut lines = self.read_lines(start, end);
        let before = lines.clone();
        crate::indent::indent_lines(&mut lines, policy, unindent);
        if lines != before {
            self.replace_lines(start, end, &lines.join("\n"));
        }
    }

    /// Wrap long lines (WordChar) or scroll horizontally.
    pub fn set_wrap(&self, wrap: bool) {
        self.view.set_wrap_mode(if wrap {
            gtk::WrapMode::WordChar
        } else {
            gtk::WrapMode::None
        });
        self.scrolled.set_hscrollbar_policy(if wrap {
            gtk::PolicyType::Never
        } else {
            gtk::PolicyType::Automatic
        });
        self.ruler.queue_draw();
    }

    pub fn apply_font(&self, model: &crate::font::FontModel) {
        model.apply_editor(&self.view);
        // App::apply_css has changed the font; re-measure on the next draw.
        self.ruler.queue_draw();
    }

    pub fn cursor_offset(&self) -> usize {
        self.buffer
            .iter_at_mark(&self.buffer.get_insert())
            .offset()
            .max(0) as usize
    }

    pub fn place_cursor(&self, offset: usize) {
        let iter = self.buffer.iter_at_offset(offset as i32);
        self.buffer.place_cursor(&iter);
    }

    /// Move by one word while extending the selection. Using Gtk's
    /// word-movement operation keeps this consistent with the editor's
    /// existing Ctrl+Left/Right navigation, including Unicode text.
    pub fn select_word(&self, direction: i32) {
        select_word_in_view(&self.view, &self.buffer, direction);
    }

    /// Line range covered by the current selection, or the cursor line
    /// alone when there is no selection. A selection ending at column 0
    /// of a line does not include that line.
    fn line_range(&self) -> (usize, usize) {
        if let Some((start, end)) = self.buffer.selection_bounds() {
            let end_line = if end.line_offset() == 0 && end.line() > start.line() {
                end.line() - 1
            } else {
                end.line()
            };
            (start.line().max(0) as usize, end_line.max(0) as usize)
        } else {
            let line = self
                .buffer
                .iter_at_mark(&self.buffer.get_insert())
                .line()
                .max(0) as usize;
            (line, line)
        }
    }

    /// Read the text of lines `start..=end` (no line terminators).
    fn read_lines(&self, start: usize, end: usize) -> Vec<String> {
        (start..=end)
            .filter_map(|line| {
                let iter = self.buffer.iter_at_line(line as i32)?;
                let next = self
                    .buffer
                    .iter_at_line(line as i32 + 1)
                    .unwrap_or_else(|| self.buffer.end_iter());
                let text = self.buffer.text(&iter, &next, true).to_string();
                Some(text.strip_suffix('\n').unwrap_or(&text).to_string())
            })
            .collect()
    }

    /// Replace lines `start..=end` with `replacement` (no trailing newline
    /// handling: a newline is re-added when a following line exists).
    /// One user action; cursor lands at the end of the replacement.
    fn replace_lines(&mut self, start: usize, end: usize, replacement: &str) {
        let last = (self.buffer.line_count() - 1).max(0) as usize;
        let mut del_start = self.buffer.iter_at_line(start as i32).unwrap();
        let mut del_end = self
            .buffer
            .iter_at_line(end as i32 + 1)
            .unwrap_or_else(|| self.buffer.end_iter());
        let keep_newline = end < last;
        self.suppress_dirty = true;
        self.buffer.begin_user_action();
        self.buffer.delete(&mut del_start, &mut del_end);
        let mut at = self.buffer.iter_at_line(start as i32).unwrap();
        if keep_newline {
            self.buffer.insert(&mut at, &format!("{replacement}\n"));
        } else {
            self.buffer.insert(&mut at, replacement);
        }
        self.buffer.end_user_action();
        self.suppress_dirty = false;
        self.internal_cursor_move = true;
        self.place_cursor(
            self.buffer
                .iter_at_line(start as i32)
                .unwrap()
                .offset()
                .max(0) as usize
                + replacement.chars().count(),
        );
        self.internal_cursor_move = false;
        self.mark_dirty(true);
    }

    /// Join the selected lines (or the current line with the next one)
    /// into one line: each line trimmed, joined with a single space,
    /// first line's indent preserved.
    pub fn join_lines(&mut self) {
        let (start, mut end) = self.line_range();
        if end == start && end + 1 < self.buffer.line_count().max(0) as usize {
            end += 1;
        }
        if end == start {
            return;
        }
        let lines = self.read_lines(start, end);
        let Some(joined) = text::join_lines(&lines) else {
            return;
        };
        self.replace_lines(start, end, &joined);
    }

    /// Stable lexicographic sort of the selected lines (current line
    /// alone when there is no selection, i.e. a no-op).
    pub fn sort_lines(&mut self, ascending: bool) {
        let (start, end) = self.line_range();
        if end == start {
            return;
        }
        let mut lines = self.read_lines(start, end);
        text::sort_lines(&mut lines, ascending);
        self.replace_lines(start, end, &lines.join("\n"));
    }

    /// Delete the cursor's line (including its terminator, when one
    /// follows). One user action.
    pub fn delete_line(&mut self) {
        let iter = self.buffer.iter_at_mark(&self.buffer.get_insert());
        let line = iter.line();
        let mut start = self.buffer.iter_at_line(line).unwrap();
        let mut end = if line + 1 < self.buffer.line_count() {
            self.buffer.iter_at_line(line + 1).unwrap()
        } else {
            self.buffer.end_iter()
        };
        self.buffer.begin_user_action();
        self.buffer.delete(&mut start, &mut end);
        self.buffer.end_user_action();
        self.mark_dirty(true);
    }

    /// Swap the cursor's line with its neighbour (`delta` = -1 up, +1
    /// down). No-op at the first/last line.
    pub fn move_line(&mut self, delta: i32) {
        let iter = self.buffer.iter_at_mark(&self.buffer.get_insert());
        let line = iter.line();
        let target = line + delta;
        if target < 0 || target >= self.buffer.line_count() {
            return;
        }
        let (start, end) = if delta < 0 {
            (line - 1, line)
        } else {
            (line, line + 1)
        };
        let mut lines = self.read_lines(start as usize, end as usize);
        lines.swap(0, 1);
        self.replace_lines(start as usize, end as usize, &lines.join("\n"));
    }

    /// Toggle comment markers on the selected lines (cursor line when
    /// there is no selection): uncomment when every line already
    /// starts with the prefix, comment otherwise.
    pub fn toggle_comment(&mut self) {
        let (start_line, end_line) = if let Some((bs, be)) = self.buffer.selection_bounds() {
            (bs.line(), be.line())
        } else {
            let iter = self.buffer.iter_at_mark(&self.buffer.get_insert());
            (iter.line(), iter.line())
        };
        let prefix = self.comment_prefix();
        let mut all_commented = true;
        for line in start_line..=end_line {
            if let Some(iter) = self.buffer.iter_at_line(line) {
                let line_text = self.buffer.text(
                    &iter,
                    &self
                        .buffer
                        .iter_at_line(line + 1)
                        .unwrap_or_else(|| self.buffer.end_iter()),
                    true,
                );
                if !line_text.trim_start().starts_with(&prefix) {
                    all_commented = false;
                }
            }
        }
        for line in (start_line..=end_line).rev() {
            if let Some(iter) = self.buffer.iter_at_line(line) {
                let line_end = self
                    .buffer
                    .iter_at_line(line + 1)
                    .unwrap_or_else(|| self.buffer.end_iter());
                let line_text = self.buffer.text(&iter, &line_end, true);
                if all_commented {
                    if let Some(pos) = line_text.find(&prefix) {
                        // Char offsets (iter_at_line_offset), not bytes.
                        let char_pos = line_text[..pos].chars().count() as i32;
                        let mut del_start =
                            self.buffer.iter_at_line_offset(line, char_pos).unwrap();
                        let mut del_end = self
                            .buffer
                            .iter_at_line_offset(line, char_pos + prefix.chars().count() as i32)
                            .unwrap();
                        self.buffer.delete(&mut del_start, &mut del_end);
                    }
                } else {
                    let indent = line_text.chars().take_while(|c| c.is_whitespace()).count() as i32;
                    let mut at = self.buffer.iter_at_line_offset(line, indent).unwrap();
                    self.buffer.insert(&mut at, &prefix);
                }
            }
        }
        self.mark_dirty(true);
    }

    fn comment_prefix(&self) -> String {
        let lang = self
            .buffer
            .language()
            .map(|l| l.id().to_string())
            .unwrap_or_default();
        language::comment_prefix(&lang).into()
    }

    /// Select the next occurrence of the current selection, or of the
    /// word before the cursor; wraps to the first occurrence.
    pub fn select_next_occurrence(&mut self) {
        let (start_char, end_char) = if let Some((s, e)) = self.buffer.selection_bounds() {
            (s.offset().max(0) as usize, e.offset().max(0) as usize)
        } else {
            let iter = self.buffer.iter_at_mark(&self.buffer.get_insert());
            let line_start = self.buffer.iter_at_line_offset(iter.line(), 0).unwrap();
            let line_end = self
                .buffer
                .iter_at_line_offset(iter.line(), iter.line_offset())
                .unwrap();
            let text = self.buffer.text(&line_start, &line_end, true);
            let word: String = text
                .chars()
                .rev()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            if word.is_empty() {
                return;
            }
            (
                (iter.offset() - word.chars().count() as i32).max(0) as usize,
                iter.offset().max(0) as usize,
            )
        };
        let text = self.text();
        let (ba, bb) = byte_range_from_chars(&text, start_char, end_char);
        let needle = &text[ba..bb];
        if needle.is_empty() {
            return;
        }
        let search_from = bb.min(text.len());
        let found = text[search_from..]
            .find(needle)
            .map(|i| (search_from + i, search_from + i + needle.len()))
            .or_else(|| text[..ba].rfind(needle).map(|i| (i, i + needle.len())));
        if let Some((fa, fb)) = found {
            let (ca, cb) = char_range_from_bytes(&text, fa, fb);
            let s = self.buffer.iter_at_offset(ca as i32);
            let mut e = self.buffer.iter_at_offset(cb as i32);
            self.buffer.select_range(&s, &e);
            self.view.scroll_to_iter(&mut e, 0.25, false, 0.0, 0.0);
        }
    }

    /// Pretty-print JSON (2-space indent); `.jsonl` files format one
    /// object per line. Invalid JSON leaves the buffer untouched.
    /// Returns true when formatting was applied (or already formatted).
    pub fn format_json(&mut self) -> bool {
        let text = self.text();
        let is_jsonl = self
            .path
            .as_deref()
            .and_then(|p| p.extension())
            .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"));
        let Some(formatted) = text::format_json(&text, is_jsonl) else {
            return false;
        };
        if formatted == text {
            return true;
        }
        self.suppress_dirty = true;
        self.buffer.begin_user_action();
        let mut start = self.buffer.start_iter();
        let mut end = self.buffer.end_iter();
        self.buffer.delete(&mut start, &mut end);
        let mut at = self.buffer.start_iter();
        self.buffer.insert(&mut at, &formatted);
        self.buffer.end_user_action();
        self.suppress_dirty = false;
        self.internal_cursor_move = true;
        self.place_cursor(0);
        self.internal_cursor_move = false;
        self.mark_dirty(true);
        true
    }

    // ---- ghost (auto-fill) ----

    pub fn dismiss_ghost(&mut self) {
        if let Some(g) = self.ghost.take() {
            let mut start = self.buffer.iter_at_offset(g.start as i32);
            let mut end = self.buffer.iter_at_offset(g.end as i32);
            self.suppress_dirty = true;
            self.buffer.delete(&mut start, &mut end);
            self.suppress_dirty = false;
            self.internal_cursor_move = true;
            self.place_cursor(g.start);
            self.internal_cursor_move = false;
        }
    }

    /// Accept ghost: keep inserted suffix, drop the ghost tag, mark dirty.
    pub fn accept_ghost(&mut self) {
        if let Some(g) = self.ghost.take() {
            // Accepting removes the ghost tag without a buffer `changed`
            // signal, but it does change the real document snapshot.
            self.revision.fetch_add(1, Ordering::SeqCst);
            let start = self.buffer.iter_at_offset(g.start as i32);
            let end = self.buffer.iter_at_offset(g.end as i32);
            self.buffer.remove_tag(&self.ghost_tag, &start, &end);
            self.internal_cursor_move = true;
            self.place_cursor(g.end);
            self.internal_cursor_move = false;
            self.mark_dirty(true);
        }
    }

    /// Insert a computed ghost suggestion at `cursor` (char offset).
    /// Callers compute the suffix with `text::suggest_suffix` (the
    /// worker path does this off-thread; tests compose the same two
    /// steps directly).
    pub fn insert_ghost(&mut self, cursor: usize, suffix: &str) -> bool {
        if self.ghost.is_some() || suffix.is_empty() {
            return false;
        }
        self.suppress_dirty = true;
        self.buffer.begin_user_action();
        self.buffer
            .insert(&mut self.buffer.iter_at_offset(cursor as i32), suffix);
        self.buffer.end_user_action();
        let s = self.buffer.iter_at_offset(cursor as i32);
        let e = self
            .buffer
            .iter_at_offset(cursor as i32 + suffix.chars().count() as i32);
        self.buffer.apply_tag(&self.ghost_tag, &s, &e);
        self.suppress_dirty = false;
        self.internal_cursor_move = true;
        self.place_cursor(cursor);
        self.internal_cursor_move = false;
        self.ghost = Some(Ghost {
            start: cursor,
            end: cursor + suffix.chars().count(),
        });
        true
    }
}

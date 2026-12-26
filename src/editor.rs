use crate::config::Config;
use crate::language;
use crate::text;
pub use crate::text::{byte_range_from_chars, char_range_from_bytes};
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

pub struct EditorTab {
    pub buffer: sourceview5::Buffer,
    pub view: sourceview5::View,
    pub scrolled: gtk::ScrolledWindow,
    pub path: Option<PathBuf>,
    pub dirty: bool,
    /// Monotonically increasing buffer-text revision for stale worker results.
    revision: Arc<AtomicU64>,
    pub ghost: Option<Ghost>,
    pub last_mtime: Option<SystemTime>,
    pub ghost_tag: gtk::TextTag,
    pub find_tag: gtk::TextTag,
    pub current_tag: gtk::TextTag,
    pub suppress_dirty: bool,
    /// Set when the app is about to move the cursor programmatically (ghost insert).
    pub internal_cursor_move: bool,
    /// Explicit language override from the set-language picker; when
    /// set, it wins over extension/shebang detection until changed.
    pub language_override: Option<String>,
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
        buffer.set_highlight_syntax(true);
        buffer.set_highlight_matching_brackets(true);
        // Built-in GtkSourceView scheme matching the system dark
        // preference (Adwaita / Adwaita-dark); see appearance::system_scheme().
        if let Some(s) = scheme {
            buffer.set_style_scheme(Some(s));
        }

        let view = sourceview5::View::with_buffer(&buffer);
        view.add_css_class("editor-view");
        view.set_show_line_numbers(true);
        view.set_highlight_current_line(true);
        view.set_monospace(true);
        view.set_auto_indent(true);
        view.set_indent_on_tab(true);
        view.set_insert_spaces_instead_of_tabs(true);
        view.set_tab_width(4);
        view.set_indent_width(4);
        view.set_smart_backspace(true);
        // Ruler/wrap come from apply_settings(cfg) below (single place).
        view.set_left_margin(8);
        view.set_right_margin(8);
        view.set_top_margin(6);
        view.set_bottom_margin(6);
        view.set_pixels_above_lines(2);
        view.set_pixels_below_lines(2);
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
        let mut tab = Self {
            buffer,
            view,
            scrolled,
            path: None,
            dirty: false,
            revision,
            ghost: None,
            last_mtime: None,
            ghost_tag,
            find_tag,
            current_tag,
            suppress_dirty: false,
            internal_cursor_move: false,
            language_override: None,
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

    /// The real document text, excluding an unaccepted ghost suffix.
    /// Preview snapshots must not render text that only exists as a
    /// suggestion in the buffer.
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

    pub fn set_text(&mut self, text: &str) {
        self.suppress_dirty = true;
        self.buffer.set_text(text);
        self.suppress_dirty = false;
        self.buffer.set_modified(false);
        self.dirty = false;
        self.detect_language();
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
        self.detect_language();
    }

    pub fn mark_dirty(&mut self, dirty: bool) {
        self.dirty = dirty;
        self.buffer.set_modified(dirty);
    }

    /// Apply editor settings (ruler, wrap) from config. Colors come
    /// from the system GTK theme; nothing theme-related lives here.
    pub fn apply_settings(&mut self, cfg: &Config) {
        self.view.set_show_right_margin(cfg.editor.ruler > 0);
        self.view.set_right_margin_position(cfg.editor.ruler);
        self.set_wrap(cfg.editor.wrap);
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
    }

    pub fn apply_font(&self, size: f64) {
        // Font size comes from the app-wide CSS provider (.editor-view);
        // line height 1.55 is split evenly above/below each line.
        let pad = (size * 0.275).round() as i32;
        self.view.set_pixels_above_lines(pad);
        self.view.set_pixels_below_lines(pad);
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
            let start = self.buffer.iter_at_offset(g.start as i32);
            let end = self.buffer.iter_at_offset(g.end as i32);
            self.buffer.remove_tag(&self.ghost_tag, &start, &end);
            self.internal_cursor_move = true;
            self.place_cursor(g.end);
            self.internal_cursor_move = false;
            self.mark_dirty(true);
        }
    }

    /// Compute + show a suggestion (test-only wrapper; the app path
    /// uses `suggest_suffix` + `insert_ghost` via the worker).
    #[cfg(test)]
    pub fn maybe_suggest(&mut self, min_length: usize) -> bool {
        if self.ghost.is_some() {
            return false;
        }
        let text = self.text();
        let cursor = self.cursor_offset();
        let Some(suffix) = text::suggest_suffix(&text, cursor, min_length) else {
            return false;
        };
        self.insert_ghost(cursor, &suffix)
    }

    /// Insert a computed ghost suggestion at `cursor` (char offset).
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

#[cfg(test)]
mod tests {
    use super::*;
    fn tab_with(text: &str) -> EditorTab {
        let mut tab = EditorTab::new(&Config::default(), None);
        tab.set_text(text);
        tab
    }
    #[gtk::test]
    fn suggest_picks_most_frequent() {
        // "function" appears twice, "format" once; typing "fun" should
        // complete to "function".
        let mut tab = tab_with("function function format fun");
        tab.place_cursor(tab.text().len());
        assert!(tab.maybe_suggest(3), "expected a suggestion");
        assert!(
            tab.text().ends_with("function"),
            "ghost should complete to function: {}",
            tab.text()
        );
        assert!(tab.ghost.is_some());
    }
    #[gtk::test]
    fn suggest_respects_min_length() {
        let mut tab = tab_with("hello he");
        tab.place_cursor(tab.text().len());
        assert!(!tab.maybe_suggest(3), "prefix 'he' shorter than min_length");
        assert!(tab.ghost.is_none());
    }
    #[gtk::test]
    fn no_suggest_mid_word() {
        // Cursor inside a word: no suggestion.
        let mut tab = tab_with("function funx");
        tab.place_cursor(8); // inside "function"
        assert!(!tab.maybe_suggest(3));
    }
    #[gtk::test]
    fn document_text_omits_unaccepted_ghost() {
        let mut tab = tab_with("variable variable var");
        tab.place_cursor(tab.text().len());
        assert!(tab.maybe_suggest(3));
        assert_eq!(tab.text(), "variable variable variable");
        assert_eq!(tab.document_text(), "variable variable var");
        tab.accept_ghost();
        assert_eq!(tab.document_text(), "variable variable variable");
    }

    #[gtk::test]
    fn dismiss_restores_text_and_accept_keeps() {
        let mut tab = tab_with("variable variable var");
        tab.place_cursor(tab.text().len());
        assert!(tab.maybe_suggest(3));
        tab.dismiss_ghost();
        assert_eq!(
            tab.text(),
            "variable variable var",
            "dismiss must remove the ghost suffix"
        );
        assert!(tab.ghost.is_none());
        assert!(tab.maybe_suggest(3));
        tab.accept_ghost();
        assert_eq!(tab.text(), "variable variable variable");
        assert!(tab.ghost.is_none());
        assert!(tab.dirty, "accepting marks dirty");
    }
    #[gtk::test]
    fn no_suggestion_when_nothing_longer_matches() {
        let mut tab = tab_with("unique xyz");
        tab.place_cursor(tab.text().len());
        assert!(!tab.maybe_suggest(3), "no longer word with prefix 'xyz'");
        // Prefix equal to a full word: nothing longer exists.
        let mut tab = tab_with("word word");
        tab.place_cursor(tab.text().len());
        assert!(!tab.maybe_suggest(3));
    }
    #[gtk::test]
    fn join_lines_no_selection_joins_with_next() {
        let mut tab = tab_with("    hello\nworld\nnext\n");
        tab.place_cursor(0);
        tab.join_lines();
        assert_eq!(tab.text(), "    hello world\nnext\n");
        assert!(tab.dirty);
    }
    #[gtk::test]
    fn join_lines_selection_trims_and_preserves_indent() {
        let mut tab = tab_with("  one  \n  two\n\tthree\nfour\n");
        let s = tab.buffer.iter_at_offset(0);
        let e = tab
            .buffer
            .iter_at_offset("  one  \n  two\n\tthree\n".chars().count() as i32);
        tab.buffer.select_range(&s, &e);
        tab.join_lines();
        assert_eq!(tab.text(), "  one two three\nfour\n");
    }
    #[gtk::test]
    fn join_lines_last_line_is_noop() {
        let mut tab = tab_with("only");
        tab.place_cursor(0);
        tab.join_lines();
        assert_eq!(tab.text(), "only");
        assert!(!tab.dirty);
    }
    #[gtk::test]
    fn sort_lines_ascending_and_descending() {
        let mut tab = tab_with("banana\napple\ncherry\n");
        let s = tab.buffer.iter_at_offset(0);
        let e = tab.buffer.end_iter();
        tab.buffer.select_range(&s, &e);
        tab.sort_lines(true);
        assert_eq!(tab.text(), "apple\nbanana\ncherry\n");
        let s = tab.buffer.iter_at_offset(0);
        let e = tab.buffer.end_iter();
        tab.buffer.select_range(&s, &e);
        tab.sort_lines(false);
        assert_eq!(tab.text(), "cherry\nbanana\napple\n");
    }
    #[gtk::test]
    fn format_json_pretty_prints() {
        let mut tab = tab_with("{\"b\":1,\"a\":[1,2]}");
        assert!(tab.format_json());
        // Keys are sorted (serde_json::Value uses a BTreeMap).
        assert_eq!(
            tab.text(),
            "{\n  \"a\": [\n    1,\n    2\n  ],\n  \"b\": 1\n}"
        );
        assert!(tab.dirty);
    }
    #[gtk::test]
    fn format_json_invalid_leaves_buffer_untouched() {
        let mut tab = tab_with("{not json");
        assert!(!tab.format_json());
        assert_eq!(tab.text(), "{not json");
        assert!(!tab.dirty);
    }
    #[gtk::test]
    fn format_jsonl_formats_each_line() {
        let mut tab = tab_with("{\"a\":1}\n{\"b\":2}\n");
        tab.path = Some(PathBuf::from("data.jsonl"));
        assert!(tab.format_json());
        assert_eq!(tab.text(), "{\n  \"a\": 1\n}\n{\n  \"b\": 2\n}\n");
        let mut bad = tab_with("{\"a\":1}\nnope\n");
        bad.path = Some(PathBuf::from("data.jsonl"));
        assert!(!bad.format_json());
        assert_eq!(bad.text(), "{\"a\":1}\nnope\n");
    }
    #[gtk::test]
    fn json_syntax_highlighting_loads() {
        crate::install_language_specs();
        let scheme = sourceview5::StyleSchemeManager::default().scheme("Adwaita-dark");
        let mut tab = EditorTab::new(&Config::default(), scheme.as_ref());
        tab.path = Some(PathBuf::from("highlight.json"));
        tab.set_text(r#"{"key": "value", "enabled": true, "nothing": null, "count": 42}"#);

        let language = tab.buffer.language().expect("JSON language must load");
        assert_eq!(language.id(), "json");
        let styles = language.style_ids();
        for style in [
            "json:keyname",
            "json:string",
            "json:boolean",
            "json:null-value",
            "json:decimal",
        ] {
            assert!(
                styles.iter().any(|id| id.as_str() == style),
                "missing JSON style {style}: {styles:?}"
            );
        }

        // A failed language load still returns a Language object, but has
        // no styles or context classes. Check the parser as well as the ID.
        tab.buffer
            .ensure_highlight(&tab.buffer.start_iter(), &tab.buffer.end_iter());
        let text = tab.text();
        for needle in ["\"key\"", "\"value\""] {
            let iter = tab
                .buffer
                .iter_at_offset(text.find(needle).unwrap() as i32 + 1);
            let classes = tab.buffer.context_classes_at_iter(&iter);
            assert!(
                classes.iter().any(|class| class.as_str() == "string"),
                "JSON strings were not parsed for {needle}: {classes:?}"
            );
        }
    }

    #[gtk::test]
    fn javascript_and_php_syntax_highlighting_load() {
        crate::install_language_specs();
        let scheme = sourceview5::StyleSchemeManager::default().scheme("Adwaita-dark");
        for (path, id, text, required_styles) in [
            (
                "highlight.js",
                "js",
                "const message = \"hello\";",
                &["js:keyword", "js:string", "js:boolean", "js:null-value"][..],
            ),
            (
                "highlight.php",
                "php",
                "<?php echo \"hello\";",
                &["php:keyword", "php:string", "php:boolean", "php:null-value"][..],
            ),
        ] {
            let mut tab = EditorTab::new(&Config::default(), scheme.as_ref());
            tab.path = Some(PathBuf::from(path));
            tab.set_text(text);
            let language = tab
                .buffer
                .language()
                .unwrap_or_else(|| panic!("{id} language must load"));
            assert_eq!(language.id(), id);
            let styles = language.style_ids();
            for style in required_styles {
                assert!(
                    styles.iter().any(|candidate| candidate.as_str() == *style),
                    "missing {id} style {style}: {styles:?}"
                );
            }
            tab.buffer
                .ensure_highlight(&tab.buffer.start_iter(), &tab.buffer.end_iter());
            let string_start = text.find("\"hello\"").unwrap() as i32 + 1;
            let classes = tab
                .buffer
                .context_classes_at_iter(&tab.buffer.iter_at_offset(string_start));
            assert!(
                classes.iter().any(|class| class.as_str() == "string"),
                "{id} strings were not parsed: {classes:?}"
            );
        }
    }

    #[gtk::test]
    fn language_override_persists_across_edits() {
        let mut tab = tab_with("fn main() {}");
        tab.set_language(Some("rust"));
        assert_eq!(tab.language_override.as_deref(), Some("rust"));
        tab.set_text("changed");
        assert_eq!(
            tab.language_override.as_deref(),
            Some("rust"),
            "override survives set_text"
        );
        tab.set_language(None);
        assert_eq!(tab.language_override, None);
    }
    #[test]
    fn suggest_suffix_pure() {
        // Worker path: pure fn over a snapshot, no GTK.
        let text = "function function format fun";
        assert_eq!(
            text::suggest_suffix(text, text.chars().count(), 3),
            Some("ction".to_string())
        );
        assert_eq!(
            text::suggest_suffix("hello he", 8, 3),
            None,
            "below min_length"
        );
        assert_eq!(
            text::suggest_suffix("function funx", 8, 3),
            None,
            "mid-word"
        );
        // Tie on frequency: earliest occurrence wins.
        assert_eq!(
            text::suggest_suffix("apple apply ap", 14, 2),
            Some("ple".to_string())
        );
        // Non-ASCII prefix counts chars, not bytes.
        assert_eq!(
            text::suggest_suffix("héllo hé", 8, 2),
            Some("llo".to_string())
        );
    }
    #[test]
    fn char_byte_range_round_trip() {
        let text = "héllo héllo";
        assert_eq!(byte_range_from_chars(text, 0, 5), (0, 6));
        assert_eq!(byte_range_from_chars(text, 6, 11), (7, 13));
        assert_eq!(char_range_from_bytes(text, 0, 6), (0, 5));
        assert_eq!(char_range_from_bytes(text, 7, 13), (6, 11));
        assert_eq!(byte_range_from_chars(text, 11, 11), (13, 13));
    }
    #[gtk::test]
    fn delete_line_removes_cursor_line() {
        let mut tab = tab_with("one\ntwo\nthree\n");
        tab.place_cursor(4); // start of "two"
        tab.delete_line();
        assert_eq!(tab.text(), "one\nthree\n");
        assert!(tab.dirty);
    }
    #[gtk::test]
    fn move_line_swaps_with_neighbour() {
        let mut tab = tab_with("one\ntwo\nthree\n");
        tab.place_cursor(4);
        tab.move_line(-1);
        assert_eq!(tab.text(), "two\none\nthree\n");
        tab.place_cursor(0); // back on "two"
        tab.move_line(1);
        assert_eq!(tab.text(), "one\ntwo\nthree\n");
        tab.place_cursor(0);
        tab.move_line(-1);
        assert_eq!(tab.text(), "one\ntwo\nthree\n", "top line: no-op");
    }
    #[gtk::test]
    fn toggle_comment_round_trips() {
        let mut tab = tab_with("let x = 1;\nlet y = 2;\n");
        tab.place_cursor(0);
        tab.toggle_comment();
        assert_eq!(tab.text(), "// let x = 1;\nlet y = 2;\n");
        tab.toggle_comment();
        assert_eq!(tab.text(), "let x = 1;\nlet y = 2;\n");
    }
    #[gtk::test]
    fn select_next_occurrence_advances_and_wraps() {
        let mut tab = tab_with("foo bar foo baz foo");
        tab.place_cursor(3); // end of first "foo"
        tab.select_next_occurrence();
        let (s, e) = tab.buffer.selection_bounds().unwrap();
        assert_eq!((s.offset(), e.offset()), (8, 11));
        tab.select_next_occurrence();
        let (s, e) = tab.buffer.selection_bounds().unwrap();
        assert_eq!((s.offset(), e.offset()), (16, 19));
        tab.select_next_occurrence();
        let (s, e) = tab.buffer.selection_bounds().unwrap();
        assert_eq!(
            (s.offset(), e.offset()),
            (8, 11),
            "wraps to previous occurrence"
        );
        tab.select_next_occurrence();
        let (s, e) = tab.buffer.selection_bounds().unwrap();
        assert_eq!((s.offset(), e.offset()), (16, 19), "forward again");
    }
    #[gtk::test]
    fn tie_breaks_to_earliest_occurrence() {
        let mut tab = tab_with("apple apply ap");
        tab.place_cursor(tab.text().len());
        assert!(tab.maybe_suggest(2));
        assert!(
            tab.text().ends_with("apple"),
            "earliest of equal-frequency candidates wins: {}",
            tab.text()
        );
    }

    /// Compare representative lexical contexts where GtkSourceView exposes
    /// context classes. This is coverage, not a claim of full parity.
    #[gtk::test]
    fn representative_gtk_and_preview_language_cases() {
        crate::install_language_specs();
        let scheme = sourceview5::StyleSchemeManager::default().scheme("Adwaita-dark");
        for (path, fence, source, token, editor_class, preview_tag) in [
            (
                "sample.rs",
                "rust",
                "let x = \"text\"; // comment\n",
                "text",
                "string",
                "hl-string",
            ),
            (
                "sample.py",
                "python",
                "# comment\n\"text\"\n",
                "comment",
                "comment",
                "hl-comment",
            ),
            (
                "sample.java",
                "java",
                "class Example { String s = \"raw\"; }\n",
                "raw",
                "string",
                "hl-string",
            ),
            (
                "sample.lua",
                "lua",
                "--[[ long ]]\n",
                "long",
                "comment",
                "hl-comment",
            ),
            (
                "sample.sql",
                "sql",
                "SELECT 'x';\n",
                "x",
                "string",
                "hl-string",
            ),
        ] {
            let mut tab = EditorTab::new(&Config::default(), scheme.as_ref());
            tab.path = Some(PathBuf::from(path));
            tab.set_text(source);
            tab.buffer
                .ensure_highlight(&tab.buffer.start_iter(), &tab.buffer.end_iter());
            let offset = source.find(token).expect("test token") as i32;
            let classes = tab
                .buffer
                .context_classes_at_iter(&tab.buffer.iter_at_offset(offset));
            assert!(
                classes.iter().any(|class| class.as_str() == editor_class),
                "{path}: GtkSourceView classes for {token:?} were {classes:?}"
            );

            let ops = crate::preview::parse(&format!("```{fence}\n{source}```\n"));
            let has_preview_tag = ops.iter().any(|op| match op {
                crate::preview::RenderOp::Text { text, tags }
                | crate::preview::RenderOp::Link { text, tags, .. } => {
                    text.contains(token) && tags.iter().any(|tag| tag == preview_tag)
                }
                _ => false,
            });
            assert!(
                has_preview_tag,
                "{path}: preview did not tag {token:?} as {preview_tag}: {ops:?}"
            );
        }
    }
}

use crate::config::Config;
use crate::language;
use gtk4 as gtk;
use sourceview5::prelude::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::SystemTime;

pub struct Ghost {
    /// Char offset of the cursor before the ghost suffix was inserted.
    pub start: usize,
    /// Byte offset after the inserted suffix.
    pub end: usize,
}

pub struct EditorTab {
    pub buffer: sourceview5::Buffer,
    pub view: sourceview5::View,
    pub scrolled: gtk::ScrolledWindow,
    pub path: Option<PathBuf>,
    pub dirty: bool,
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
        // Ghost suggestion: italic only — colors come from the system
        // GTK theme (REQUIREMENTS.md §3).
        let ghost_tag = buffer
            .create_tag(Some("ghost"), &[("style", &pango::Style::Italic)])
            .unwrap_or_else(|| gtk::TextTag::new(Some("ghost")));
        // Find highlights: named CSS colors (functional, not theme).
        let find_tag = buffer
            .create_tag(Some("find-match"), &[("background", &"dodgerblue")])
            .unwrap_or_else(|| gtk::TextTag::new(Some("find-match")));
        let current_tag = buffer
            .create_tag(Some("find-current"), &[("background", &"orange")])
            .unwrap_or_else(|| gtk::TextTag::new(Some("find-current")));
        buffer.set_highlight_syntax(true);
        buffer.set_highlight_matching_brackets(true);
        // Built-in GtkSourceView scheme matching the system dark
        // preference (Adwaita / Adwaita-dark); see App::system_scheme().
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
        view.set_show_right_margin(cfg.editor.ruler > 0);
        view.set_right_margin_position(cfg.editor.ruler);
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
        let indent_len = lines
            .first()
            .map(|l| l.len() - l.trim_start().len())
            .unwrap_or(0);
        let indent = &lines.first().map(|l| &l[..indent_len]).unwrap_or("");
        let joined: Vec<&str> = lines
            .iter()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .collect();
        if joined.is_empty() {
            return;
        }
        self.replace_lines(start, end, &format!("{indent}{}", joined.join(" ")));
    }

    /// Stable lexicographic sort of the selected lines (current line
    /// alone when there is no selection, i.e. a no-op).
    pub fn sort_lines(&mut self, ascending: bool) {
        let (start, end) = self.line_range();
        if end == start {
            return;
        }
        let mut lines = self.read_lines(start, end);
        if ascending {
            lines.sort();
        } else {
            lines.sort_by(|a, b| b.cmp(a));
        }
        self.replace_lines(start, end, &lines.join("\n"));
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
        let formatted = if is_jsonl {
            let mut out = Vec::new();
            for line in text.lines() {
                if line.trim().is_empty() {
                    continue;
                }
                match serde_json::from_str::<serde_json::Value>(line) {
                    Ok(v) => out.push(serde_json::to_string_pretty(&v).unwrap_or_default()),
                    Err(_) => return false,
                }
            }
            let mut joined = out.join("\n");
            if text.ends_with('\n') {
                joined.push('\n');
            }
            joined
        } else {
            match serde_json::from_str::<serde_json::Value>(&text) {
                Ok(v) => {
                    let mut s = serde_json::to_string_pretty(&v).unwrap_or_default();
                    if text.ends_with('\n') {
                        s.push('\n');
                    }
                    s
                }
                Err(_) => return false,
            }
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
        let Some(suffix) = suggest_suffix(&text, cursor, min_length) else {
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

/// Pure suggestion computation over a text snapshot: the ghost suffix
/// for the word ending at char offset `cursor`, or `None`. Runs on
/// the worker thread; the main thread only inserts the result.
/// Char offset for buffer operations (iter_at_offset/place_cursor
/// take character offsets); byte offset only for string slicing.
/// Mixing them up made the ghost land lines away in files with
/// any non-ASCII text before the cursor.
pub fn suggest_suffix(text: &str, cursor: usize, min_length: usize) -> Option<String> {
    let cursor_byte = text
        .char_indices()
        .nth(cursor)
        .map(|(b, _)| b)
        .unwrap_or(text.len());
    // Prefix: word chars immediately before cursor.
    let before = &text[..cursor_byte];
    let prefix_start = before
        .rfind(|c: char| !is_word_char(c))
        .map(|i| i + 1)
        .unwrap_or(0);
    let prefix = &before[prefix_start..];
    if prefix.len() < min_length || prefix.is_empty() {
        return None;
    }
    // Cursor must sit at end of a word.
    if let Some(next) = text[cursor_byte..].chars().next() {
        if is_word_char(next) {
            return None;
        }
    }
    let mut counts: HashMap<&str, (usize, usize)> = HashMap::new(); // word -> (count, first byte idx)
    for (w, idx) in word_spans(text) {
        let e = counts.entry(w).or_insert((0, idx));
        e.0 += 1;
    }
    let best = counts
        .iter()
        .filter(|(w, _)| w.len() > prefix.len() && w.starts_with(prefix))
        .max_by(|a, b| a.1 .0.cmp(&b.1 .0).then(b.1 .1.cmp(&a.1 .1))) // highest count, earliest first
        .map(|(w, _)| w.to_string());
    let word = best?;
    Some(word[prefix.len()..].to_string())
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// (word, byte offset) for every word in text.
fn word_spans(text: &str) -> Vec<(&str, usize)> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (i, c) in text.char_indices() {
        if is_word_char(c) {
            if start.is_none() {
                start = Some(i);
            }
        } else if let Some(s) = start.take() {
            out.push((&text[s..i], s));
        }
    }
    if let Some(s) = start {
        out.push((&text[s..], s));
    }
    out
}

pub fn save_file(tab: &mut EditorTab) -> std::io::Result<()> {
    let Some(path) = tab.path.clone() else {
        return Err(std::io::Error::other("no path"));
    };
    // Atomic: write a sibling temp file, then rename over the target,
    // so a crash mid-save never leaves a partial file. (Kept
    // synchronous on the main thread: save is embedded in quit/close
    // flows that must complete before proceeding, and a text-file
    // write is sub-ms; opening is the off-thread path.)
    let tmp = path.with_file_name(format!(
        "{}.tmp",
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "untitled".into())
    ));
    let result = std::fs::write(&tmp, tab.text()).and_then(|()| std::fs::rename(&tmp, &path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result?;
    tab.last_mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    tab.mark_dirty(false);
    Ok(())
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
}

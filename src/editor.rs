use crate::config::{Config, Theme};
use crate::language;
use glib::prelude::*;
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
}

impl EditorTab {
    pub fn new(cfg: &Config, dark: bool, scheme: Option<&sourceview5::StyleScheme>) -> Self {
        let buffer = sourceview5::Buffer::new(None);
        let ghost_tag = buffer.create_tag(Some("ghost"), &[("foreground-rgba", &ghost_rgba(&crate::config::Theme::dark().muted)), ("foreground-set", &true)]).unwrap_or_else(|| gtk::TextTag::new(Some("ghost")));
        // Tag colors are re-applied on theme change via apply_theme().
        let find_tag = buffer.create_tag(Some("find-match"), &[("background", &"#2f81f7")]).unwrap_or_else(|| gtk::TextTag::new(Some("find-match")));
        let current_tag = buffer.create_tag(Some("find-current"), &[("background", &"#f0883e")]).unwrap_or_else(|| gtk::TextTag::new(Some("find-current")));
        buffer.set_highlight_syntax(true);
        buffer.set_highlight_matching_brackets(true);
        if let Some(s) = scheme { buffer.set_style_scheme(Some(s)); }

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
        view.set_wrap_mode(gtk::WrapMode::None);
        let _ = dark;
        let scrolled = gtk::ScrolledWindow::builder()
            .child(&view).vexpand(true).hexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .build();
        let mut tab = Self {
            buffer, view, scrolled, path: None, dirty: false, ghost: None,
            last_mtime: None, ghost_tag, find_tag, current_tag,
            suppress_dirty: false, internal_cursor_move: false,
        };
        tab.apply_theme(cfg, dark);
        tab
    }

    pub fn title(&self) -> String {
        match &self.path {
            Some(p) => p.file_name().map(|n| n.to_string_lossy().into_owned())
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
        if let Some(id) = language::detect_language(self.path.as_deref(), &self.text()) {
            if let Some(lang) = sourceview5::LanguageManager::default().language(id) {
                self.buffer.set_language(Some(&lang));
            }
        } else {
            self.buffer.set_language(None);
        }
    }

    pub fn mark_dirty(&mut self, dirty: bool) {
        self.dirty = dirty;
        self.buffer.set_modified(dirty);
    }

    pub fn apply_theme(&mut self, cfg: &Config, dark: bool) {
        let theme: &Theme = if dark { &cfg.dark } else { &cfg.light };
        // Ghost tag: muted at 70% opacity (DESIGN_SPEC.md §5).
        self.ghost_tag.set_property("foreground-rgba", &ghost_rgba(&theme.muted));
        self.view.set_show_right_margin(cfg.editor.ruler > 0);
        self.view.set_right_margin_position(cfg.editor.ruler);
    }

    pub fn apply_font(&self, size: f64) {
        // Font size comes from the app-wide CSS provider (.editor-view);
        // line height 1.55 is split evenly above/below each line.
        let pad = (size * 0.275).round() as i32;
        self.view.set_pixels_above_lines(pad);
        self.view.set_pixels_below_lines(pad);
    }

    pub fn cursor_offset(&self) -> usize {
        self.buffer.iter_at_mark(&self.buffer.get_insert()).offset().max(0) as usize
    }

    pub fn place_cursor(&self, offset: usize) {
        let iter = self.buffer.iter_at_offset(offset as i32);
        self.buffer.place_cursor(&iter);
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

    /// Compute + show a suggestion. Returns true if one was shown.
    /// Called from the 300 ms debounce timer in app.rs.
    pub fn maybe_suggest(&mut self, min_length: usize) -> bool {
        if self.ghost.is_some() { return false; }
        let text = self.text();
        // Char offset for buffer operations (iter_at_offset/place_cursor
        // take character offsets); byte offset only for string slicing.
        // Mixing them up made the ghost land lines away in files with
        // any non-ASCII text before the cursor.
        let cursor = self.cursor_offset();
        let cursor_byte = text.char_indices().nth(cursor).map(|(b, _)| b).unwrap_or(text.len());
        // Prefix: word chars immediately before cursor.
        let before = &text[..cursor_byte];
        let prefix_start = before.rfind(|c: char| !is_word_char(c)).map(|i| i + 1).unwrap_or(0);
        let prefix = &before[prefix_start..];
        if prefix.len() < min_length || prefix.is_empty() { return false; }
        // Cursor must sit at end of a word.
        if let Some(next) = text[cursor_byte..].chars().next() {
            if is_word_char(next) { return false; }
        }
        let mut counts: HashMap<&str, (usize, usize)> = HashMap::new(); // word -> (count, first byte idx)
        for (w, idx) in word_spans(&text) {
            let e = counts.entry(w).or_insert((0, idx));
            e.0 += 1;
        }
        let best = counts.iter()
            .filter(|(w, _)| w.len() > prefix.len() && w.starts_with(prefix))
            .max_by(|a, b| a.1 .0.cmp(&b.1 .0).then(b.1 .1.cmp(&a.1 .1))) // highest count, earliest first
            .map(|(w, _)| w.to_string());
        let Some(word) = best else { return false };
        let suffix = word[prefix.len()..].to_string();
        self.suppress_dirty = true;
        self.buffer.begin_user_action();
        self.buffer.insert(&mut self.buffer.iter_at_offset(cursor as i32), &suffix);
        self.buffer.end_user_action();
        let s = self.buffer.iter_at_offset(cursor as i32);
        let e = self.buffer.iter_at_offset(cursor as i32 + suffix.chars().count() as i32);
        self.buffer.apply_tag(&self.ghost_tag, &s, &e);
        self.suppress_dirty = false;
        self.internal_cursor_move = true;
        self.place_cursor(cursor);
        self.internal_cursor_move = false;
        self.ghost = Some(Ghost { start: cursor, end: cursor + suffix.chars().count() });
        true
    }
}

/// Muted color at 70% alpha for ghost (auto-fill) text.
fn ghost_rgba(hex: &str) -> gtk::gdk::RGBA {
    match gtk::gdk::RGBA::parse(hex) {
        Ok(rgba) => gtk::gdk::RGBA::new(rgba.red(), rgba.green(), rgba.blue(), 0.7),
        Err(_) => gtk::gdk::RGBA::new(0.5, 0.5, 0.5, 0.7),
    }
}

fn is_word_char(c: char) -> bool { c.is_alphanumeric() || c == '_' }

/// (word, byte offset) for every word in text.
fn word_spans(text: &str) -> Vec<(&str, usize)> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (i, c) in text.char_indices() {
        if is_word_char(c) {
            if start.is_none() { start = Some(i); }
        } else if let Some(s) = start.take() {
            out.push((&text[s..i], s));
        }
    }
    if let Some(s) = start { out.push((&text[s..], s)); }
    out
}

pub fn load_file(tab: &mut EditorTab, path: &std::path::Path) -> std::io::Result<()> {
    let text = std::fs::read_to_string(path)?;
    tab.path = Some(path.to_path_buf());
    tab.set_text(&text);
    tab.last_mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    Ok(())
}

pub fn save_file(tab: &mut EditorTab) -> std::io::Result<()> {
    let Some(path) = tab.path.clone() else { return Err(std::io::Error::new(std::io::ErrorKind::Other, "no path")); };
    std::fs::write(&path, tab.text())?;
    tab.last_mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    tab.mark_dirty(false);
    Ok(())
}


#[cfg(test)]
mod tests {
    use super::*;
    fn tab_with(text: &str) -> EditorTab {
        let mut tab = EditorTab::new(&Config::default(), true, None);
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
        assert!(tab.text().ends_with("function"), "ghost should complete to function: {}", tab.text());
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
        assert_eq!(tab.text(), "variable variable var", "dismiss must remove the ghost suffix");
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
    fn tie_breaks_to_earliest_occurrence() {
        let mut tab = tab_with("apple apply ap");
        tab.place_cursor(tab.text().len());
        assert!(tab.maybe_suggest(2));
        assert!(tab.text().ends_with("apple"), "earliest of equal-frequency candidates wins: {}", tab.text());
    }
}

//! Pure text transformations and offset/range helpers.
//!
//! These functions operate on immutable strings or owned line vectors. GTK
//! buffers, cursor state, and dirty flags stay in `EditorTab`.

use std::collections::HashMap;

/// Byte offsets for a character-offset range in one pass.
pub fn byte_range_from_chars(text: &str, start_char: usize, end_char: usize) -> (usize, usize) {
    let mut start_byte = text.len();
    let mut end_byte = text.len();
    let mut found_start = false;
    for (char_idx, (byte_idx, _)) in text.char_indices().enumerate() {
        if char_idx == start_char {
            start_byte = byte_idx;
            found_start = true;
        }
        if char_idx == end_char {
            end_byte = byte_idx;
            break;
        }
    }
    if !found_start && start_char > 0 {
        start_byte = text.len();
    }
    (start_byte, end_byte)
}

/// Character offsets for a byte-offset range in one pass.
pub fn char_range_from_bytes(text: &str, start_byte: usize, end_byte: usize) -> (usize, usize) {
    let mut start_char = 0usize;
    let mut end_char = 0usize;
    for (byte_idx, _) in text.char_indices() {
        if byte_idx == start_byte {
            start_char = end_char;
        }
        if byte_idx >= end_byte {
            break;
        }
        end_char += 1;
    }
    (start_char, end_char)
}

/// Compute the ghost suffix for the word ending at `cursor` (a character
/// offset), or `None` when no bounded suggestion is available.
pub fn suggest_suffix(text: &str, cursor: usize, min_length: usize) -> Option<String> {
    let cursor_byte = text
        .char_indices()
        .nth(cursor)
        .map(|(b, _)| b)
        .unwrap_or(text.len());
    let before = &text[..cursor_byte];
    let prefix_start = before
        .rfind(|c: char| !is_word_char(c))
        .map(|i| i + 1)
        .unwrap_or(0);
    let prefix = &before[prefix_start..];
    if prefix.chars().count() < min_length || prefix.is_empty() {
        return None;
    }
    if let Some(next) = text[cursor_byte..].chars().next() {
        if is_word_char(next) {
            return None;
        }
    }
    let mut counts: HashMap<&str, (usize, usize)> = HashMap::new();
    for (word, idx) in word_spans(text) {
        let entry = counts.entry(word).or_insert((0, idx));
        entry.0 += 1;
    }
    let best = counts
        .iter()
        .filter(|(word, _)| word.len() > prefix.len() && word.starts_with(prefix))
        .max_by(|a, b| a.1 .0.cmp(&b.1 .0).then(b.1 .1.cmp(&a.1 .1)))
        .map(|(word, _)| word.to_string());
    let word = best?;
    Some(word[prefix.len()..].to_string())
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `(word, byte offset)` for every word in text.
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

/// Join non-empty trimmed lines with one space, preserving the first line's
/// indentation. `None` means there is nothing to replace.
pub fn join_lines(lines: &[String]) -> Option<String> {
    let indent_len = lines
        .first()
        .map(|line| line.len() - line.trim_start().len())
        .unwrap_or(0);
    let indent = lines.first().map(|line| &line[..indent_len]).unwrap_or("");
    let joined: Vec<&str> = lines
        .iter()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
        .collect();
    if joined.is_empty() {
        return None;
    }
    Some(format!("{indent}{}", joined.join(" ")))
}

/// Stable lexicographic line sort.
pub fn sort_lines(lines: &mut [String], ascending: bool) {
    if ascending {
        lines.sort();
    } else {
        lines.sort_by(|a, b| b.cmp(a));
    }
}

/// Format JSON or JSONL without touching a GTK buffer. `None` means invalid
/// input; `Some` includes the original trailing-newline convention.
pub fn format_json(text: &str, is_jsonl: bool) -> Option<String> {
    if is_jsonl {
        let mut out = Vec::new();
        for line in text.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let value = serde_json::from_str::<serde_json::Value>(line).ok()?;
            out.push(serde_json::to_string_pretty(&value).unwrap_or_default());
        }
        let mut joined = out.join("\n");
        if text.ends_with('\n') {
            joined.push('\n');
        }
        Some(joined)
    } else {
        let value = serde_json::from_str::<serde_json::Value>(text).ok()?;
        let mut formatted = serde_json::to_string_pretty(&value).unwrap_or_default();
        if text.ends_with('\n') {
            formatted.push('\n');
        }
        Some(formatted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_round_trip_non_ascii() {
        let text = "aé🙂z";
        let (start, end) = byte_range_from_chars(text, 1, 3);
        assert_eq!(&text[start..end], "é🙂");
        assert_eq!(char_range_from_bytes(text, start, end), (1, 3));
    }

    #[test]
    fn line_helpers_preserve_existing_semantics() {
        let lines = vec!["  one".into(), " two ".into(), "   ".into()];
        assert_eq!(join_lines(&lines).as_deref(), Some("  one two"));
        let mut sorted = vec!["b".into(), "a".into()];
        sort_lines(&mut sorted, true);
        assert_eq!(sorted, vec!["a", "b"]);
    }

    #[test]
    fn json_format_is_pure_and_validates() {
        assert_eq!(
            format_json("{\"a\":1}", false).as_deref(),
            Some("{\n  \"a\": 1\n}")
        );
        assert!(format_json("not json", false).is_none());
        assert_eq!(
            format_json("{\"a\":1}\n", true).as_deref(),
            Some("{\n  \"a\": 1\n}\n")
        );
    }
}

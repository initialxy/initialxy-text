//! Regex find/replace helpers and their shared search-options contract.
//! Pure logic — unit-tested; the GTK bar lives in `features::find`.

use regex::Regex;

#[derive(Clone, Debug)]
pub struct Search {
    pub pattern: String,
    pub use_regex: bool,
    pub case: bool,
    pub word: bool,
}

/// Build a Regex from user input.
/// * regex mode: pattern used as-is; plain mode: escaped.
/// * case-insensitive: `(?i)` prefix (skipped if pattern already starts with it).
/// * whole word: wrapped in `\b(?:...)\b`.
pub fn build_regex(
    pattern: &str,
    use_regex: bool,
    case_sensitive: bool,
    whole_word: bool,
) -> Result<Regex, String> {
    if pattern.is_empty() {
        return Err("empty pattern".into());
    }
    let mut p = if use_regex {
        pattern.to_string()
    } else {
        regex::escape(pattern)
    };
    if whole_word {
        p = format!(r"\b(?:{p})\b");
    }
    if !case_sensitive && !p.starts_with("(?i)") {
        p = format!("(?i){p}");
    }
    Regex::new(&p).map_err(|e| e.to_string())
}

/// Expand `$1`–`$9`, `${1}`, `${name}`, `$name`, `$0`, `$$` against captures.
/// Unknown group numbers/names expand to empty (VS Code behaviour).
pub fn expand_replacement(template: &str, caps: &regex::Captures) -> String {
    let mut out = String::new();
    let chars: Vec<char> = template.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '$' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        // `$$` -> literal $
        if i + 1 < chars.len() && chars[i + 1] == '$' {
            out.push('$');
            i += 2;
            continue;
        }
        // `${...}`
        if i + 1 < chars.len() && chars[i + 1] == '{' {
            if let Some(close) = chars[i + 2..].iter().position(|&c| c == '}') {
                let name: String = chars[i + 2..i + 2 + close].iter().collect();
                out.push_str(&capture_value(caps, &name));
                i += 2 + close + 1;
                continue;
            }
            out.push('$');
            i += 1;
            continue; // unterminated: literal
        }
        // `$name` (letter/underscore start) or `$digit`
        if i + 1 < chars.len() && (chars[i + 1].is_ascii_digit()) {
            let d = chars[i + 1].to_string();
            out.push_str(&capture_value(caps, &d));
            i += 2;
            continue;
        }
        if i + 1 < chars.len() && (chars[i + 1].is_ascii_alphabetic() || chars[i + 1] == '_') {
            let mut j = i + 1;
            while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            let name: String = chars[i + 1..j].iter().collect();
            out.push_str(&capture_value(caps, &name));
            i = j;
            continue;
        }
        out.push('$');
        i += 1;
    }
    out
}

/// Expand a replacement template for a plain (non-regex) match: `$0`
/// is the matched text itself, every other group is empty.
/// Used by Replace One, whose match range is already known.
pub fn expand_literal(template: &str, matched: &str) -> String {
    let re = Regex::new("(?s).*").unwrap(); // no capture group: $0 only
    match re.captures(matched) {
        Some(caps) => expand_replacement(template, &caps),
        None => template.to_string(),
    }
}

fn capture_value(caps: &regex::Captures, key: &str) -> String {
    if let Ok(n) = key.parse::<usize>() {
        caps.get(n).map(|m| m.as_str()).unwrap_or("").to_string()
    } else {
        caps.name(key).map(|m| m.as_str()).unwrap_or("").to_string()
    }
}

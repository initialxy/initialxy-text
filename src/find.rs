//! Regex find/replace helpers: pattern building and VS Code-style `$n` expansion.
//! Pure logic — unit-tested; the GTK bar lives in app.rs.

use regex::Regex;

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

fn capture_value(caps: &regex::Captures, key: &str) -> String {
    if let Ok(n) = key.parse::<usize>() {
        caps.get(n).map(|m| m.as_str()).unwrap_or("").to_string()
    } else {
        caps.name(key).map(|m| m.as_str()).unwrap_or("").to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numbered_and_whole() {
        let re = Regex::new(r"(\w+)@(\w+)").unwrap();
        let caps = re.captures("a@b").unwrap();
        assert_eq!(expand_replacement("$2@$1", &caps), "b@a");
        assert_eq!(expand_replacement("$0", &caps), "a@b");
        assert_eq!(expand_replacement("${1}!", &caps), "a!");
        assert_eq!(expand_replacement("$$1", &caps), "$1");
        assert_eq!(expand_replacement("$9", &caps), ""); // unknown -> empty
    }
    #[test]
    fn named() {
        let re = Regex::new(r"(?P<user>\w+)@(?P<host>\w+)").unwrap();
        let caps = re.captures("a@b").unwrap();
        assert_eq!(expand_replacement("$host/$user", &caps), "b/a");
        assert_eq!(expand_replacement("${host}", &caps), "b");
    }
    #[test]
    fn build_plain_and_flags() {
        assert!(build_regex("a.b", false, true, false)
            .unwrap()
            .is_match("a.b"));
        assert!(!build_regex("a.b", false, true, false)
            .unwrap()
            .is_match("axb"));
        assert!(build_regex("A", true, false, false).unwrap().is_match("a"));
        assert!(build_regex("cat", true, true, true)
            .unwrap()
            .is_match(" cat "));
        assert!(!build_regex("cat", true, true, true)
            .unwrap()
            .is_match("cats"));
        assert!(build_regex("(", true, true, false).is_err());
    }
    #[test]
    fn build_edge_cases() {
        assert!(
            build_regex("", true, true, false).is_err(),
            "empty pattern rejected"
        );
        assert!(build_regex("", false, true, false).is_err());
        // Plain mode escapes regex metacharacters.
        let re = build_regex("a*b+c?", false, true, false).unwrap();
        assert!(re.is_match("a*b+c?"));
        assert!(!re.is_match("aaabc"));
        // Case-insensitive + whole word combined.
        let re = build_regex("Cat", true, false, true).unwrap();
        assert!(re.is_match("the CAT sat"));
        assert!(!re.is_match("catalog"));
        // Regex mode keeps user groups; whole-word wraps non-capturing.
        let re = build_regex(r"(\d+)", true, true, true).unwrap();
        let caps = re.captures("x 42 y").unwrap();
        assert_eq!(&caps[1], "42");
    }
    #[test]
    fn expand_edge_cases() {
        let re = Regex::new(r"(?P<w>\w+)-(\d+)").unwrap();
        let caps = re.captures("abc-42").unwrap();
        // $ followed by nothing / space is literal.
        assert_eq!(expand_replacement("price: $", &caps), "price: $");
        assert_eq!(expand_replacement("$ ", &caps), "$ ");
        // Unterminated ${ is literal.
        assert_eq!(expand_replacement("${w", &caps), "${w");
        // $1x: single digit then literal x (VS Code takes one digit).
        assert_eq!(expand_replacement("$1x", &caps), "abcx");
        // Unknown named group -> empty.
        assert_eq!(expand_replacement("${nope}", &caps), "");
        // $$ collapses, then $2 still expands.
        assert_eq!(expand_replacement("$$$2", &caps), "$42");
        // Empty template / no dollars.
        assert_eq!(expand_replacement("", &caps), "");
        assert_eq!(expand_replacement("plain", &caps), "plain");
        // ${2} braced numeric.
        assert_eq!(expand_replacement("${2}", &caps), "42");
    }
}

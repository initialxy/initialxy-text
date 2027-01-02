//! Regex find/replace helpers and their shared search-options contract.
//! Pure logic — unit-tested; the GTK bar lives in `features::find`.
//!
//! Search/replace semantics follow VS Code's editor find widget
//! (`textModelSearch.ts` / `findModel.ts` / `replacePattern.ts`):
//! * `^`/`$` always anchor to the start/end of a *line*.
//! * A regex is searched over the whole document only when it is
//!   "multiline" — it contains a literal newline or a `\n`, `\r` or
//!   `\W` escape (see `is_multiline`). Otherwise each line is searched
//!   separately, so `.`, `\s`, `[^...]` and `\W` never match the line
//!   break itself and `\s` alone does not cross lines.
//! * Replacement escapes (`\n`, `\t`, `\\`, `\u`/`\U`/`\l`/`\L`
//!   case ops, `$n`/`$&`) are expanded only in regex mode; in plain
//!   mode the replacement is inserted literally.

use regex::Regex;

#[derive(Clone, Debug)]
pub struct Search {
    pub pattern: String,
    pub use_regex: bool,
    pub case: bool,
    pub word: bool,
}

impl Search {
    /// Compile this search into a `Regex` plus its multiline flag
    /// (see `is_multiline`). Callers use the flag to choose between
    /// whole-document and per-line scanning/replacing.
    pub fn compile(&self) -> Result<(Regex, bool), String> {
        let re = build_regex(&self.pattern, self.use_regex, self.case, self.word)?;
        Ok((re, is_multiline(&self.pattern, self.use_regex)))
    }
}

/// Whether `pattern` is a multiline search in VS Code's sense: it can
/// match across line breaks, so it must be searched over the whole
/// document instead of line by line.
///
/// Regex mode: a literal newline, or an unescaped `\n`, `\r` or `\W`
/// escape anywhere in the pattern (VS Code's `isMultilineRegexSource`).
/// An escaped backslash (`\\n`) does not count, and neither does `\s`
/// — VS Code deliberately does not let `\s` cross lines.
/// Plain mode: the pattern contains a literal newline.
pub fn is_multiline(pattern: &str, use_regex: bool) -> bool {
    if !use_regex {
        return pattern.contains('\n');
    }
    let mut chars = pattern.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\n' => return true,
            '\\' => {
                // Consume the escaped char: only `\n`, `\r` and `\W`
                // trigger multiline mode; `\\n` is a literal `\` + `n`.
                if matches!(chars.next(), Some('n' | 'r' | 'W')) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// Build a Regex from user input.
/// * regex mode: pattern used as-is; plain mode: escaped.
/// * case-insensitive: `(?i)` prefix (skipped if pattern already starts with it).
/// * whole word: wrapped in `\b(?:...)\b`.
/// * multiline (`(?m)`) is always enabled so `^`/`$` anchor to line
///   boundaries. This is harmless for the line-by-line paths (a single
///   line has only one start/end) and required for whole-document
///   multiline searches; an explicit `(?-m)` in the pattern still wins
///   for the rest of that pattern.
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
    regex::RegexBuilder::new(&p)
        .multi_line(true)
        .build()
        .map_err(|e| e.to_string())
}

/// Expand a replacement `template` against `caps`: regex mode expands
/// escapes and `$` references (see `expand_replacement`); plain mode
/// inserts the template literally, exactly as VS Code's static
/// replacement. This is the single place that decides which mode a
/// replacement is in.
pub fn expand_template(template: &str, caps: &regex::Captures, use_regex: bool) -> String {
    if use_regex {
        expand_replacement(template, caps)
    } else {
        template.to_string()
    }
}

/// Expand a regex-mode replacement template against `caps`, following
/// VS Code's `parseReplaceString`:
/// * `\n` => newline, `\t` => tab, `\\` => a single backslash.
///   Any other `\x` (including `\r`) stays as the two literal chars.
/// * `\u`/`\l` change the case of the first char of the next `$`
///   reference, `\U`/`\L` change the case of all its chars; ops stack
///   and are dropped if no `$` reference follows.
/// * `$$` => literal `$`; `$&` and `$0` => the whole match; `$n`/`$nn`
///   => capture group `n` (two digits are taken greedily when a second
///   digit follows, falling back to group `n`'s first digit plus the
///   second digit as literal text when the two-digit group does not
///   exist, mirroring VS Code's `_substitute`).
/// * `${n}`, `${name}` and `$name` are accepted as extensions beyond
///   VS Code (which leaves them literal).
/// * Unknown group numbers/names expand to empty, `$` before any other
///   char is literal, and a trailing backslash is literal.
///
/// Callers must only use this in regex mode; use `expand_template` to
/// pick the expansion by mode.
pub fn expand_replacement(template: &str, caps: &regex::Captures) -> String {
    let chars: Vec<char> = template.chars().collect();
    let mut out = String::new();
    let mut case_ops: Vec<char> = Vec::new();
    // Append a substituted group, applying any pending case ops and
    // consuming them.
    let emit = |value: String, out: &mut String, case_ops: &mut Vec<char>| {
        out.push_str(&apply_case_ops(&value, case_ops));
        case_ops.clear();
    };
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' => {
                if i + 1 >= chars.len() {
                    out.push('\\'); // trailing backslash: literal
                    i += 1;
                    continue;
                }
                match chars[i + 1] {
                    '\\' => out.push('\\'),
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'u' | 'U' | 'l' | 'L' => case_ops.push(chars[i + 1]),
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
                i += 2;
            }
            '$' => {
                if i + 1 >= chars.len() {
                    out.push('$');
                    i += 1;
                    continue;
                }
                match chars[i + 1] {
                    '$' => {
                        out.push('$');
                        i += 2;
                    }
                    '&' => {
                        emit(group_value(caps, 0), &mut out, &mut case_ops);
                        i += 2;
                    }
                    '{' => {
                        if let Some(close) = chars[i + 2..].iter().position(|&c| c == '}') {
                            let name: String = chars[i + 2..i + 2 + close].iter().collect();
                            let value = if let Ok(n) = name.parse::<usize>() {
                                group_value(caps, n)
                            } else {
                                caps.name(&name)
                                    .map(|m| m.as_str())
                                    .unwrap_or("")
                                    .to_string()
                            };
                            emit(value, &mut out, &mut case_ops);
                            i += 2 + close + 1;
                        } else {
                            out.push('$'); // unterminated: literal
                            i += 1;
                        }
                    }
                    c if c.is_ascii_digit() => {
                        let first = c.to_digit(10).unwrap_or(0) as usize;
                        // `$nn`: take the second digit greedily.
                        if i + 2 < chars.len() && chars[i + 2].is_ascii_digit() {
                            let second = chars[i + 2].to_digit(10).unwrap_or(0) as usize;
                            let value = if let Some(v) = caps.get(first * 10 + second) {
                                v.as_str().to_string()
                            } else if let Some(v) = caps.get(first) {
                                format!("{}{}", v.as_str(), chars[i + 2])
                            } else {
                                String::new()
                            };
                            emit(value, &mut out, &mut case_ops);
                            i += 3;
                        } else {
                            emit(group_value(caps, first), &mut out, &mut case_ops);
                            i += 2;
                        }
                    }
                    c if c.is_ascii_alphabetic() || c == '_' => {
                        let mut j = i + 1;
                        while j < chars.len()
                            && (chars[j].is_ascii_alphanumeric() || chars[j] == '_')
                        {
                            j += 1;
                        }
                        let name: String = chars[i + 1..j].iter().collect();
                        let value = caps
                            .name(&name)
                            .map(|m| m.as_str())
                            .unwrap_or("")
                            .to_string();
                        emit(value, &mut out, &mut case_ops);
                        i = j;
                    }
                    _ => {
                        out.push('$');
                        i += 1;
                    }
                }
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

fn group_value(caps: &regex::Captures, n: usize) -> String {
    caps.get(n).map(|m| m.as_str()).unwrap_or("").to_string()
}

/// Apply stacked `\u`/`\U`/`\l`/`\L` ops to a substituted group, in
/// order: `u`/`l` affect one char and advance, `U`/`L` affect every
/// remaining char. Once the ops run out, the rest is copied verbatim.
fn apply_case_ops(value: &str, ops: &[char]) -> String {
    if ops.is_empty() {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len());
    let mut ops = ops.iter().copied().peekable();
    for ch in value.chars() {
        match ops.peek() {
            Some('U') => out.extend(ch.to_uppercase()),
            Some('L') => out.extend(ch.to_lowercase()),
            Some('u') => {
                ops.next();
                out.extend(ch.to_uppercase());
            }
            Some('l') => {
                ops.next();
                out.extend(ch.to_lowercase());
            }
            _ => out.push(ch),
        }
    }
    out
}

/// Append `re`'s matches in `haystack` to `matches` as char offsets,
/// rebased by `char_base` (the haystack's char offset in the document).
/// Byte offsets are converted incrementally, never rescanned per match.
fn collect_matches(
    matches: &mut Vec<(usize, usize)>,
    re: &regex::Regex,
    haystack: &str,
    char_base: usize,
) {
    let mut last_byte = 0usize;
    let mut char_off = char_base;
    for m in re.find_iter(haystack) {
        char_off += haystack[last_byte..m.start()].chars().count();
        let start = char_off;
        char_off += haystack[m.start()..m.end()].chars().count();
        matches.push((start, char_off));
        last_byte = m.end();
    }
}

/// Scan `text` for `search`, returning char-offset matches.
///
/// Multiline searches (see `find::is_multiline`) run over the whole
/// document, so `\n` matches line breaks and `^`/`$` anchor to line
/// boundaries via the `(?m)` flag. All other searches run line by line,
/// as VS Code does: `^`/`$` anchor to the line, and `.`, `\s`,
/// `[^...]` and `\W` cannot match the line break itself.
/// `text.split('\n')` keeps a final empty line after a trailing
/// newline, so `^` also matches there.
pub fn compute_find(text: &str, search: &Search) -> Result<Vec<(usize, usize)>, String> {
    let (re, multiline) = search.compile()?;
    let mut matches = Vec::new();
    if multiline {
        collect_matches(&mut matches, &re, text, 0);
    } else {
        let mut line_char_start = 0usize;
        for line in text.split('\n') {
            collect_matches(&mut matches, &re, line, line_char_start);
            line_char_start += line.chars().count() + 1; // + the '\n'
        }
    }
    Ok(matches)
}

/// Replace every match of `search` in `text` with `template`,
/// returning the whole new document. Regex-mode templates expand
/// `\n`/`\t`/`\\`, case ops and `$n`/`$&`; plain-mode templates are
/// inserted literally (see `find::expand_template`). Non-multiline
/// searches replace per line (so `^`/`$` hit every line and no match
/// crosses a line break); multiline searches replace over the whole
/// document.
pub fn compute_replace_all(text: &str, search: &Search, template: &str) -> Result<String, String> {
    let (re, multiline) = search.compile()?;
    let expand = |caps: &regex::Captures| expand_template(template, caps, search.use_regex);
    if multiline {
        return Ok(re.replace_all(text, expand).into_owned());
    }
    let replaced: Vec<String> = text
        .split('\n')
        .map(|line| re.replace_all(line, &expand).into_owned())
        .collect();
    Ok(replaced.join("\n"))
}

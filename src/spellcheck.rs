//! Pure Markdown prose extraction and misspelling-range computation.
//!
//! This module has no GTK or Enchant dependency. The worker owns the native
//! dictionary adapter; tests can provide a small fake implementation of
//! [`SpellDictionary`]. All ranges are character offsets, matching GTK text
//! buffers rather than UTF-8 byte offsets.

use crate::document::SourceMap;
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};
use regex::Regex;
use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpellRange {
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProseWord {
    pub text: String,
    pub range: SpellRange,
}

/// The dictionary boundary used by the pure checker. `Ok(true)` means the
/// word is correct; an unavailable dictionary is reported as an error so the
/// caller can clear markers without inventing spelling results.
pub trait SpellDictionary {
    fn is_correct(&mut self, word: &str) -> Result<bool, String>;
}

/// Extract prose words from Markdown while excluding non-prose constructs.
/// Link labels remain prose, but link destinations, code, HTML, image alt
/// metadata, autolinks, raw URLs, and email addresses do not.
pub fn prose_words(markdown: &str) -> Vec<ProseWord> {
    // Smart punctuation is intentionally not enabled here: ordinary text
    // events then retain their exact source ranges. Synthesized events are
    // still handled conservatively by the fallback mapper below.
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_HEADING_ATTRIBUTES;
    let non_prose = Regex::new(
        r#"(?i)(?:[a-z][a-z0-9+.-]*://|mailto:|www\.)[^\s<>()\[\]{}\"']+|[^\s@]+@[^\s@]+\.[^\s@]+"#,
    )
    .expect("the built-in URL/email regex is valid");
    let source_map = SourceMap::new(markdown);
    let parser = Parser::new_ext(markdown, options).into_offset_iter();
    let mut words = Vec::new();
    let mut code_depth = 0usize;
    let mut html_depth = 0usize;
    let mut image_depth = 0usize;
    let mut skip_link_depth = 0usize;

    for (event, range) in parser {
        match event {
            Event::Start(Tag::CodeBlock(_)) => code_depth += 1,
            Event::End(TagEnd::CodeBlock) => {
                code_depth = code_depth.saturating_sub(1);
            }
            Event::Start(Tag::HtmlBlock) => html_depth += 1,
            Event::End(TagEnd::HtmlBlock) => {
                html_depth = html_depth.saturating_sub(1);
            }
            Event::Start(Tag::Image { .. }) => image_depth += 1,
            Event::End(TagEnd::Image) => {
                image_depth = image_depth.saturating_sub(1);
            }
            Event::Start(Tag::Link { link_type, .. }) => {
                if matches!(link_type, LinkType::Autolink | LinkType::Email) {
                    skip_link_depth += 1;
                }
            }
            Event::End(TagEnd::Link) => {
                // Link labels are checked, but an autolink's text is just its
                // destination. Nested links are not valid Markdown, so a
                // single depth counter is sufficient for this exclusion.
                skip_link_depth = skip_link_depth.saturating_sub(1);
            }
            Event::Text(text)
                if code_depth == 0
                    && html_depth == 0
                    && image_depth == 0
                    && skip_link_depth == 0 =>
            {
                append_event_words(
                    markdown,
                    &source_map,
                    text.as_ref(),
                    range,
                    &non_prose,
                    &mut words,
                );
            }
            // Event::Code, HTML, inline math, and all other non-text events
            // are deliberately ignored.
            _ => {}
        }
    }

    words.sort_by_key(|word| (word.range.start, word.range.end));
    words.dedup_by(|a, b| a.range == b.range);
    words
}

/// Check all extracted prose words and return only misspelled character
/// ranges. Dictionary failures are returned rather than silently marking the
/// whole document.
pub fn find_misspellings<D: SpellDictionary + ?Sized>(
    markdown: &str,
    dictionary: &mut D,
) -> Result<Vec<SpellRange>, String> {
    let mut misspellings = Vec::new();
    for word in prose_words(markdown) {
        if !dictionary.is_correct(&word.text)? {
            misspellings.push(word.range);
        }
    }
    Ok(misspellings)
}

#[derive(Debug)]
struct Token {
    text: String,
    char_start: usize,
    char_end: usize,
}

fn append_event_words(
    markdown: &str,
    source_map: &SourceMap<'_>,
    text: &str,
    range: Range<usize>,
    non_prose: &Regex,
    output: &mut Vec<ProseWord>,
) {
    let source = &markdown[range.clone()];
    let base = source_map.range(range.clone());
    let tokens = tokenize(text, non_prose);
    if source == text {
        output.extend(tokens.into_iter().map(|token| ProseWord {
            text: token.text,
            range: SpellRange {
                start: base.start + token.char_start,
                end: base.start + token.char_end,
            },
        }));
        return;
    }

    // Pulldown-cmark synthesizes text for entities, escapes, and similar
    // constructs. Usually those events contain no words. If a word is
    // present verbatim in the source, map its byte range back to characters;
    // otherwise skip it rather than guessing and marking Markdown syntax.
    let mut search_from = 0usize;
    for token in tokens {
        let Some(relative) = source[search_from..].find(&token.text) else {
            continue;
        };
        let token_len = token.text.len();
        let byte_start = range.start + search_from + relative;
        let byte_end = byte_start + token_len;
        let mapped = source_map.range(byte_start..byte_end);
        if mapped.start >= base.start && mapped.end <= base.end {
            output.push(ProseWord {
                text: token.text,
                range: SpellRange {
                    start: mapped.start,
                    end: mapped.end,
                },
            });
        }
        search_from += relative + token_len;
    }
}

fn tokenize(text: &str, non_prose: &Regex) -> Vec<Token> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let excluded: Vec<Range<usize>> = non_prose
        .find_iter(text)
        .map(|found| found.start()..found.end())
        .collect();
    let mut exclusion = 0usize;
    let mut tokens = Vec::new();
    let mut index = 0usize;
    while index < chars.len() {
        if !chars[index].1.is_alphabetic() {
            index += 1;
            continue;
        }
        let start = index;
        index += 1;
        while index < chars.len() {
            let ch = chars[index].1;
            if ch.is_alphabetic() {
                index += 1;
                continue;
            }
            let connector = matches!(ch, '\'' | '’' | '-');
            if connector
                && index + 1 < chars.len()
                && chars[index - 1].1.is_alphabetic()
                && chars[index + 1].1.is_alphabetic()
            {
                index += 1;
                continue;
            }
            break;
        }
        let end_byte = chars
            .get(index)
            .map(|(byte, _)| *byte)
            .unwrap_or(text.len());
        let byte_start = chars[start].0;
        while exclusion < excluded.len() && excluded[exclusion].end <= byte_start {
            exclusion += 1;
        }
        let overlaps_non_prose = exclusion < excluded.len()
            && byte_start < excluded[exclusion].end
            && excluded[exclusion].start < end_byte;
        if !overlaps_non_prose {
            tokens.push(Token {
                text: text[byte_start..end_byte].to_string(),
                char_start: start,
                char_end: index,
            });
        }
    }
    tokens
}

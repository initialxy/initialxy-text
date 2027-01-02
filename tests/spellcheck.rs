use initialxy_text::spellcheck::{find_misspellings, prose_words, SpellDictionary, SpellRange};
use std::collections::HashSet;

fn char_slice(text: &str, range: SpellRange) -> String {
    text.chars()
        .skip(range.start)
        .take(range.end - range.start)
        .collect()
}

#[test]
fn markdown_prose_excludes_code_destinations_and_metadata() {
    let markdown = concat!(
        "# Hello mispeling\n\n",
        "[good label](https://example.com/destination) `inlinebad`\n\n",
        "```rust\nfencedbad\n```\n\n",
        "> quotedwrong\n\n",
        "| cellwrong | [linkwrong](https://example.com/other) |\n",
        "| --- | --- |\n",
        "| othervalue | x |\n",
        "![imagebad](image.png)\n",
    );
    let words = prose_words(markdown);
    let texts: Vec<&str> = words.iter().map(|word| word.text.as_str()).collect();
    for expected in [
        "Hello",
        "mispeling",
        "good",
        "label",
        "quotedwrong",
        "cellwrong",
        "linkwrong",
        "othervalue",
    ] {
        assert!(texts.contains(&expected), "missing {expected}: {texts:?}");
    }
    for forbidden in [
        "rust",
        "fencedbad",
        "inlinebad",
        "destination",
        "example",
        "com",
        "imagebad",
        "image",
        "png",
    ] {
        assert!(
            !texts.contains(&forbidden),
            "unexpected {forbidden}: {texts:?}"
        );
    }
}

#[test]
fn raw_urls_email_and_entities_are_not_spellcheck_prose() {
    let words = prose_words(
        "https://example.com file:///tmp/hidden mailto:foo@example.com badwrong foo@example.com good &amp; mispeling",
    );
    let texts: Vec<&str> = words.iter().map(|word| word.text.as_str()).collect();
    assert!(texts.contains(&"badwrong"), "{texts:?}");
    assert!(texts.contains(&"good"), "{texts:?}");
    assert!(texts.contains(&"mispeling"), "{texts:?}");
    for forbidden in [
        "https", "example", "com", "file", "tmp", "hidden", "mailto", "foo", "amp",
    ] {
        assert!(
            !texts.contains(&forbidden),
            "unexpected {forbidden}: {texts:?}"
        );
    }
}

#[test]
fn ranges_are_character_offsets_for_unicode() {
    let markdown = "héllo mispeling🙂";
    let words = prose_words(markdown);
    let word = words
        .iter()
        .find(|word| word.text == "mispeling")
        .expect("misspelled word");
    assert_eq!(char_slice(markdown, word.range), "mispeling");
    assert_eq!(word.range.start, "héllo ".chars().count());

    let markdown = "🙂 mispeling héllo";
    let words = prose_words(markdown);
    let word = words
        .iter()
        .find(|word| word.text == "mispeling")
        .expect("misspelled word");
    assert_eq!(char_slice(markdown, word.range), "mispeling");
}

struct FakeDictionary {
    bad: HashSet<String>,
}

impl SpellDictionary for FakeDictionary {
    fn is_correct(&mut self, word: &str) -> Result<bool, String> {
        Ok(!self.bad.contains(word))
    }
}

#[test]
fn fake_dictionary_returns_only_misspelled_ranges() {
    let markdown = "good mispeling `badwrong` good";
    let mut dictionary = FakeDictionary {
        bad: ["mispeling".into(), "badwrong".into()]
            .into_iter()
            .collect(),
    };
    let ranges = find_misspellings(markdown, &mut dictionary).unwrap();
    assert_eq!(ranges.len(), 1);
    assert_eq!(char_slice(markdown, ranges[0]), "mispeling");
}

struct FailingDictionary;

impl SpellDictionary for FailingDictionary {
    fn is_correct(&mut self, _word: &str) -> Result<bool, String> {
        Err("dictionary unavailable".into())
    }
}

#[test]
fn dictionary_errors_are_not_silently_converted_to_markers() {
    assert!(find_misspellings("word", &mut FailingDictionary).is_err());
}

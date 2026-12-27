use initialxy_text::find::{build_regex, expand_literal, expand_replacement};
use regex::Regex;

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
fn build_regex_cases() {
    // (pattern, use_regex, case_sensitive, whole_word, text, matches?)
    for (pattern, use_regex, case, word, text, matches) in [
        ("a.b", false, true, false, "a.b", true),
        ("a.b", false, true, false, "axb", false), // plain mode escapes
        ("a*b+c?", false, true, false, "a*b+c?", true),
        ("a*b+c?", false, true, false, "aaabc", false),
        ("A", true, false, false, "a", true), // case-insensitive
        ("cat", true, true, true, " cat ", true),
        ("cat", true, true, true, "cats", false), // whole word
        ("Cat", true, false, true, "the CAT sat", true),
        ("Cat", true, false, true, "catalog", false),
    ] {
        let re = build_regex(pattern, use_regex, case, word).unwrap();
        assert_eq!(re.is_match(text), matches, "{pattern:?} vs {text:?}");
    }
    // Empty pattern and invalid regex are rejected in both modes.
    assert!(build_regex("", true, true, false).is_err());
    assert!(build_regex("", false, true, false).is_err());
    assert!(build_regex("(", true, true, false).is_err());
    // Regex mode keeps user groups; whole-word wraps non-capturing.
    let re = build_regex(r"(\d+)", true, true, true).unwrap();
    assert_eq!(&re.captures("x 42 y").unwrap()[1], "42");
}
#[test]
fn expand_literal_uses_whole_match_only() {
    assert_eq!(expand_literal("<$0>", "foo"), "<foo>");
    assert_eq!(expand_literal("$1", "foo"), "", "no groups in plain mode");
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

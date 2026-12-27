use initialxy_text::find::{
    build_regex, expand_replacement, expand_template, is_multiline, Search,
};
use regex::Regex;

#[test]
fn numbered_and_whole() {
    let re = Regex::new(r"(\w+)@(\w+)").unwrap();
    let caps = re.captures("a@b").unwrap();
    assert_eq!(expand_replacement("$2@$1", &caps), "b@a");
    assert_eq!(expand_replacement("$0", &caps), "a@b");
    assert_eq!(expand_replacement("$&", &caps), "a@b");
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
    // `^`/`$` anchor to line boundaries, not just the document edges.
    assert!(build_regex(r"^abc", true, true, false)
        .unwrap()
        .is_match("x\nabc"));
    assert!(!build_regex(r"^abc", true, true, false)
        .unwrap()
        .is_match("xabc"));
    assert!(build_regex(r"fg$", true, true, false)
        .unwrap()
        .is_match("fg\ngh"));
    assert!(!build_regex(r"fg$", true, true, false)
        .unwrap()
        .is_match("fgh"));
}
#[test]
fn is_multiline_detection() {
    // VS Code's isMultilineRegexSource: literal newline, or `\n`/`\r`/`\W`.
    assert!(is_multiline("a\nb", true));
    assert!(is_multiline(r"abcde\nfg", true));
    assert!(is_multiline(r"a\rb", true));
    assert!(is_multiline(r"a\Wb", true));
    assert!(is_multiline(r"[\n]", true));
    // `\s` alone does not trigger multiline mode in VS Code.
    assert!(!is_multiline(r"a\s+b", true));
    assert!(!is_multiline(r"abc", true));
    // An escaped backslash does not make the following `n` an escape.
    assert!(!is_multiline(r"\\n", true));
    assert!(!is_multiline(r"\\W", true));
    // Plain mode: only a literal newline counts, not the two chars `\n`.
    assert!(is_multiline("a\nb", false));
    assert!(!is_multiline(r"a\nb", false));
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
    // $1x: single digit then literal x.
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
    // `$12` with only two groups falls back to group 1 + literal `2`.
    assert_eq!(expand_replacement("$12", &caps), "abc2");
}
#[test]
fn expand_two_digit_group() {
    let re = Regex::new(r"(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)(k)(l)").unwrap();
    let caps = re.captures("abcdefghijkl").unwrap();
    assert_eq!(expand_replacement("$12", &caps), "l");
    assert_eq!(expand_replacement("$10", &caps), "j");
}
#[test]
fn expand_escapes() {
    let re = Regex::new(r"(\w+)").unwrap();
    let caps = re.captures("foo").unwrap();
    // \n / \t insert a real newline / tab; \\ inserts one backslash.
    assert_eq!(expand_replacement(r"a\nb\tc\\d", &caps), "a\nb\tc\\d");
    assert_eq!(expand_replacement(r"\n$1", &caps), "\nfoo");
    // Everything else stays literal: VS Code does not expand \r.
    assert_eq!(expand_replacement(r"\r", &caps), r"\r");
    assert_eq!(expand_replacement(r"\d", &caps), r"\d");
    // A trailing backslash is literal.
    assert_eq!(expand_replacement(r"end\", &caps), r"end\");
}
#[test]
fn compile_and_expand_template_pick_the_mode() {
    // `compile` reports multiline-ness from the pattern itself, and
    // `expand_template` expands only in regex mode.
    let multiline = Search {
        pattern: r"^abcde\nfg".into(),
        use_regex: true,
        case: true,
        word: false,
    };
    let (re, is_multiline) = multiline.compile().unwrap();
    assert!(is_multiline);
    assert!(re.is_match("zzz\nabcde\nfg"));
    let single_line = Search {
        pattern: "abc".into(),
        use_regex: false,
        case: true,
        word: false,
    };
    assert!(!single_line.compile().unwrap().1);
    assert!(Search {
        pattern: "(".into(),
        use_regex: true,
        case: true,
        word: false,
    }
    .compile()
    .is_err());
    let caps = Regex::new(r"(\w+)").unwrap().captures("foo").unwrap();
    assert_eq!(expand_template(r"$1\n", &caps, true), "foo\n");
    assert_eq!(expand_template(r"$1\n", &caps, false), r"$1\n");
}
#[test]
fn expand_case_ops() {
    let re = Regex::new(r"(\w+)").unwrap();
    let caps = re.captures("hello").unwrap();
    assert_eq!(expand_replacement(r"\u$1", &caps), "Hello");
    assert_eq!(expand_replacement(r"\U$1", &caps), "HELLO");
    assert_eq!(expand_replacement(r"\l$1", &caps), "hello");
    assert_eq!(expand_replacement(r"\L$1", &caps), "hello");
    // Stacked ops: first two chars upper-cased, the rest untouched.
    assert_eq!(expand_replacement(r"\u\u$1", &caps), "HEllo");
    // Ops apply to $0 too, and are dropped when no $ reference follows.
    assert_eq!(expand_replacement(r"\u$0", &caps), "Hello");
    assert_eq!(expand_replacement(r"\u", &caps), "");
    assert_eq!(expand_replacement(r"pre \u post", &caps), "pre  post");
}

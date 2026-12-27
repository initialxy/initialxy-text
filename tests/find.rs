use initialxy_text::find::{
    build_regex, expand_replacement, expand_template, is_multiline, Search,
};
use regex::Regex;

#[test]
fn expand_replacement_cases() {
    // (pattern, input, template, expected)
    for (pattern, input, template, expected) in [
        // Numbered and whole-match references.
        (r"(\w+)@(\w+)", "a@b", "$2@$1", "b@a"),
        (r"(\w+)@(\w+)", "a@b", "$0", "a@b"),
        (r"(\w+)@(\w+)", "a@b", "$&", "a@b"),
        (r"(\w+)@(\w+)", "a@b", "${1}!", "a!"),
        (r"(\w+)@(\w+)", "a@b", "$$1", "$1"),
        (r"(\w+)@(\w+)", "a@b", "$9", ""), // unknown -> empty
        // Named references.
        (r"(?P<user>\w+)@(?P<host>\w+)", "a@b", "$host/$user", "b/a"),
        (r"(?P<user>\w+)@(?P<host>\w+)", "a@b", "${host}", "b"),
        // Literal dollars, unterminated braces, and fallbacks.
        (r"(?P<w>\w+)-(\d+)", "abc-42", "price: $", "price: $"),
        (r"(?P<w>\w+)-(\d+)", "abc-42", "$ ", "$ "),
        (r"(?P<w>\w+)-(\d+)", "abc-42", "${w", "${w"),
        (r"(?P<w>\w+)-(\d+)", "abc-42", "$1x", "abcx"),
        (r"(?P<w>\w+)-(\d+)", "abc-42", "${nope}", ""), // unknown name
        (r"(?P<w>\w+)-(\d+)", "abc-42", "$$$2", "$42"),
        (r"(?P<w>\w+)-(\d+)", "abc-42", "", ""),
        (r"(?P<w>\w+)-(\d+)", "abc-42", "plain", "plain"),
        (r"(?P<w>\w+)-(\d+)", "abc-42", "${2}", "42"),
        // `$12` with only two groups falls back to group 1 + literal `2`.
        (r"(?P<w>\w+)-(\d+)", "abc-42", "$12", "abc2"),
        // Two-digit groups when enough groups exist.
        (
            r"(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)(k)(l)",
            "abcdefghijkl",
            "$12",
            "l",
        ),
        (
            r"(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)(k)(l)",
            "abcdefghijkl",
            "$10",
            "j",
        ),
        // Escape sequences: \n / \t / \\ expand, everything else stays literal.
        (r"(\w+)", "foo", r"a\nb\tc\\d", "a\nb\tc\\d"),
        (r"(\w+)", "foo", r"\n$1", "\nfoo"),
        (r"(\w+)", "foo", r"\r", r"\r"),
        (r"(\w+)", "foo", r"\d", r"\d"),
        (r"(\w+)", "foo", r"end\", r"end\"),
        // Case operations, including stacked ops and dropped ops.
        (r"(\w+)", "hello", r"\u$1", "Hello"),
        (r"(\w+)", "hello", r"\U$1", "HELLO"),
        (r"(\w+)", "hello", r"\l$1", "hello"),
        (r"(\w+)", "hello", r"\L$1", "hello"),
        (r"(\w+)", "hello", r"\u\u$1", "HEllo"),
        (r"(\w+)", "hello", r"\u$0", "Hello"),
        (r"(\w+)", "hello", r"\u", ""),
        (r"(\w+)", "hello", r"pre \u post", "pre  post"),
    ] {
        let caps = Regex::new(pattern).unwrap().captures(input).unwrap();
        assert_eq!(
            expand_replacement(template, &caps),
            expected,
            "{pattern:?} on {input:?} with {template:?}"
        );
    }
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

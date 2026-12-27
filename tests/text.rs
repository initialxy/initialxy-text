use initialxy_text::text::{
    byte_range_from_chars, char_range_from_bytes, format_json, join_lines, sort_lines,
};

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
fn json_format_preserves_key_order() {
    // Without serde_json's preserve_order feature, Value::Object is a
    // BTreeMap and pretty-printing sorts keys alphabetically.
    assert_eq!(
        format_json(r#"{"zebra": 1, "apple": 2, "mango": {"b": 1, "a": 2}}"#, false)
            .as_deref(),
        Some(
            "{\n  \"zebra\": 1,\n  \"apple\": 2,\n  \"mango\": {\n    \"b\": 1,\n    \"a\": 2\n  }\n}"
        )
    );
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

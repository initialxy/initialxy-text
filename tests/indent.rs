use initialxy_text::indent::{
    detect_indentation, indent_line, indent_lines, IndentDetection, IndentPolicy, IndentState,
    IndentUnit,
};

#[test]
fn detection_is_bounded_and_deterministic() {
    assert_eq!(detect_indentation(""), None);
    assert_eq!(detect_indentation("plain\ntext\n"), None);
    assert_eq!(
        detect_indentation("\tone\n\t\ttwo\n"),
        Some(IndentDetection {
            unit: Some(IndentUnit::Tabs),
            tab_size: None,
        })
    );
    assert_eq!(
        detect_indentation("  one\n    two\n      three\n"),
        Some(IndentDetection {
            unit: Some(IndentUnit::Spaces),
            tab_size: Some(2),
        })
    );
    assert_eq!(
        detect_indentation("    one\n        two\n"),
        Some(IndentDetection {
            unit: Some(IndentUnit::Spaces),
            tab_size: Some(4),
        })
    );
    assert_eq!(detect_indentation("  one\n\ttwo\n"), None);
    assert_eq!(detect_indentation(" \tone\n"), None);
    assert_eq!(detect_indentation("  one\n   two\n"), None);

    // Only the first five useful samples participate, even if a later
    // sample would change the detected unit.
    let mut text = "  one\n  two\n  three\n  four\n  five\n".to_string();
    text.push_str("\t-six\n");
    assert_eq!(
        detect_indentation(&text),
        Some(IndentDetection {
            unit: Some(IndentUnit::Spaces),
            tab_size: Some(2),
        })
    );
}

#[test]
fn resolution_preserves_field_level_overrides() {
    let mut state = IndentState::new(IndentPolicy::new(IndentUnit::Tabs, 2));
    state.detected = Some(IndentDetection {
        unit: Some(IndentUnit::Spaces),
        tab_size: Some(4),
    });
    assert_eq!(state.resolve(), IndentPolicy::new(IndentUnit::Spaces, 4));

    state.manual.tab_size = Some(8);
    assert_eq!(state.resolve(), IndentPolicy::new(IndentUnit::Spaces, 8));
    state.manual.unit = Some(IndentUnit::Tabs);
    assert_eq!(state.resolve(), IndentPolicy::new(IndentUnit::Tabs, 8));

    state.set_defaults(IndentPolicy::new(IndentUnit::Spaces, 3));
    assert_eq!(state.resolve(), IndentPolicy::new(IndentUnit::Tabs, 8));
    let fresh = IndentState::new(state.defaults);
    assert_eq!(fresh.resolve(), IndentPolicy::new(IndentUnit::Spaces, 3));
}

#[test]
fn tabs_and_spaces_have_exact_editing_semantics() {
    let tabs = IndentPolicy::new(IndentUnit::Tabs, 4);
    assert_eq!(tabs.prefix(3), "\t\t\t");
    assert_eq!(indent_line("value", tabs, false), "\tvalue");
    assert_eq!(indent_line("\tvalue", tabs, true), "value");
    assert_eq!(indent_line("\t\tvalue", tabs, true), "\tvalue");
    assert_eq!(indent_line("  value", tabs, true), "  value");

    let spaces = IndentPolicy::new(IndentUnit::Spaces, 4);
    assert_eq!(spaces.prefix(2), "        ");
    assert_eq!(indent_line("value", spaces, false), "    value");
    assert_eq!(indent_line("    value", spaces, true), "value");
    assert_eq!(indent_line("  value", spaces, true), "value");
    assert_eq!(indent_line("\tvalue", spaces, true), "\tvalue");
    assert_eq!(indent_line("   ", spaces, false), "   ");

    let mut lines = vec!["one".to_string(), "\ttwo".to_string(), String::new()];
    indent_lines(&mut lines, tabs, false);
    assert_eq!(lines, ["\tone", "\t\ttwo", ""]);
    indent_lines(&mut lines, tabs, true);
    assert_eq!(lines, ["one", "\ttwo", ""]);
}

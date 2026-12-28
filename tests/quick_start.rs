use gtk::prelude::*;
use gtk4 as gtk;
use initialxy_text::quick_start;

fn collect_labels(widget: &gtk::Widget, labels: &mut Vec<String>) {
    if let Ok(label) = widget.clone().downcast::<gtk::Label>() {
        labels.push(label.text().to_string());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        collect_labels(&current, labels);
        child = current.next_sibling();
    }
}

#[gtk::test]
fn guide_has_two_columns_and_the_main_shortcuts() {
    let grid = quick_start::new();
    assert_eq!(grid.halign(), gtk::Align::Center);
    assert_eq!(grid.valign(), gtk::Align::Center);
    assert!(grid.is_column_homogeneous());

    for row in 0..3 {
        for column in 0..2 {
            assert!(
                grid.child_at(column, row).is_some(),
                "missing guide cell at column {column}, row {row}"
            );
        }
    }
    assert!(grid.child_at(2, 0).is_none());

    let expected_order = [
        "Command Palette",
        "Quick Open",
        "Markdown Preview",
        "Split Right",
        "New Tab",
        "Close Tab",
    ];
    for (index, expected) in expected_order.into_iter().enumerate() {
        let cell = grid
            .child_at((index % 2) as i32, (index / 2) as i32)
            .expect("guide cell exists");
        let mut cell_labels = Vec::new();
        collect_labels(&cell, &mut cell_labels);
        assert_eq!(
            cell_labels.first().map(String::as_str),
            Some(expected),
            "wrong command at row-major position {index}"
        );
    }

    let mut labels = Vec::new();
    collect_labels(grid.upcast_ref(), &mut labels);
    for expected in ["Ctrl", "Shift", "P", "V", "N", "W", "Alt", "→"] {
        assert!(
            labels.iter().any(|label| label == expected),
            "missing guide text {expected:?}"
        );
    }
    assert!(labels.iter().any(|label| label == "+"));
}

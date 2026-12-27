use initialxy_text::tab::TabId;
use initialxy_text::workspace::{Dir, Workspace};

#[test]
fn new_pane_takes_mean_weight_preserving_existing_ratios() {
    let mut ws = Workspace::new();
    let a = ws.create_leaf();
    ws.attach_root(a);
    let b = ws.create_leaf();
    ws.split_leaf(a, b, true, false);
    assert!((ws.leaf_weight(a) - 1.0).abs() < 1e-9);
    assert!((ws.leaf_weight(b) - 1.0).abs() < 1e-9);
    // Drag the divider to 25% / 75%.
    ws.apply_split_fraction(&[a], &[b], 0.25);
    assert!((ws.leaf_weight(a) - 0.5).abs() < 1e-9);
    assert!((ws.leaf_weight(b) - 1.5).abs() < 1e-9);
    // A third pane takes the mean weight: 1/3 of the total,
    // existing panes scale to 2/3 of their previous shares.
    let c = ws.create_leaf();
    ws.weights.insert(c, ws.new_leaf_weight());
    let total: f64 = [a, b, c].iter().map(|id| ws.leaf_weight(*id)).sum();
    assert!((ws.leaf_weight(a) / total - 1.0 / 6.0).abs() < 1e-9);
    assert!((ws.leaf_weight(b) / total - 0.5).abs() < 1e-9);
    assert!((ws.leaf_weight(c) / total - 1.0 / 3.0).abs() < 1e-9);
}

#[test]
fn split_and_collapse_preserve_leaf_order() {
    let mut workspace = Workspace::new();
    let first = workspace.create_leaf();
    workspace.attach_root(first);
    let second = workspace.create_leaf();
    assert!(workspace.split_leaf(first, second, true, false));
    assert_eq!(workspace.all_leaves(), vec![first, second]);
    workspace.add_tab(first, TabId(1));
    workspace.add_tab(second, TabId(2));
    assert_eq!(workspace.remove_tab(TabId(1)), Some(first));
    assert!(workspace.remove_leaf_if_empty(first));
    assert_eq!(workspace.all_leaves(), vec![second]);
}

#[test]
fn neighbor_uses_normalized_pane_rects() {
    let mut workspace = Workspace::new();
    let first = workspace.create_leaf();
    workspace.attach_root(first);
    let second = workspace.create_leaf();
    workspace.split_leaf(first, second, true, false);
    assert_eq!(workspace.neighbor_leaf(first, Dir::Right), Some(second));
    assert_eq!(workspace.neighbor_leaf(second, Dir::Left), Some(first));
}

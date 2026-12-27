use gtk::prelude::*;
use gtk4 as gtk;
use initialxy_text::pane_view::LeafView;

#[gtk::test]
fn leaf_view_builds_expected_chrome() {
    let view = LeafView::new();
    assert!(view.container.parent().is_none());
    assert!(view.tabbar.parent().is_some());
    assert!(view.stack.parent().is_some());
}

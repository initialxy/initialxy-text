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

#[gtk::test]
fn find_bar_overlays_stack_not_tab_bar() {
    let view = LeafView::new();
    let find = gtk::Box::new(gtk::Orientation::Vertical, 0);
    view.add_find_bar(find.upcast_ref());
    // The find bar sits over the stack only, so its top margin is
    // measured from the stack, not from above the tab bar.
    assert!(find.parent().is_some_and(
        |parent| parent.as_ptr() == view.stack_overlay.upcast_ref::<gtk::Widget>().as_ptr()
    ));
}

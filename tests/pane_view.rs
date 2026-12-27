use gtk::prelude::*;
use gtk4 as gtk;
use initialxy_text::pane_view::{LeafView, PaneView};
use initialxy_text::workspace::Workspace;
use std::rc::Rc;

#[gtk::test]
fn leaf_view_builds_expected_chrome() {
    let view = LeafView::new();
    assert!(view.container.parent().is_none());
    assert!(view.tabbar.parent().is_some());
    assert!(view.stack.parent().is_some());
}

#[gtk::test]
fn empty_workspace_shows_command_palette_hint() {
    let root_holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let mut view = PaneView::new(root_holder.clone());
    view.rebuild(
        &Workspace::new(),
        Rc::new(|_, _, _| {}),
        Rc::new(|_, _| 0.5),
    );
    let hint = root_holder
        .first_child()
        .and_then(|child| child.downcast::<gtk::Label>().ok())
        .expect("empty workspace shows a hint label");
    assert_eq!(hint.text(), "Ctrl+Shift+P to search for the next action");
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

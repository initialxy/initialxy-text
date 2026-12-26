//! GTK view for the pure workspace model.
//!
//! `LeafView` owns only widgets and tab-bar rendering signatures. Tab order
//! and active indices remain in `workspace::Workspace`.

use crate::tab::{TabEntry, TabId};
use crate::workspace::{LeafId, Tree, Workspace};
use gtk::prelude::*;
use gtk4 as gtk;
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;

pub type TabCallback = Rc<dyn Fn(LeafId, usize)>;

pub struct LeafView {
    pub container: gtk::Box,
    pub tabbar: gtk::Box,
    pub stack: gtk::Stack,
    pub tab_sig: Option<(usize, Vec<(String, bool)>)>,
}

impl LeafView {
    fn new() -> Self {
        let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let tabbar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        tabbar.add_css_class("tabbar");
        let stack = gtk::Stack::new();
        container.append(&tabbar);
        container.append(&stack);
        Self {
            container,
            tabbar,
            stack,
            tab_sig: None,
        }
    }
}

pub struct PaneView {
    pub root_holder: gtk::Box,
    leaves: BTreeMap<LeafId, LeafView>,
}

impl PaneView {
    pub fn new(root_holder: gtk::Box) -> Self {
        Self {
            root_holder,
            leaves: BTreeMap::new(),
        }
    }

    pub fn ensure_leaf(&mut self, id: LeafId) {
        self.leaves.entry(id).or_insert_with(LeafView::new);
    }

    #[cfg(test)]
    pub fn leaf_view(&self, id: LeafId) -> Option<&LeafView> {
        self.leaves.get(&id)
    }

    /// Rebuild the pane hierarchy while retaining each leaf's existing
    /// containers. This is called only for structural changes.
    pub fn rebuild(&mut self, workspace: &Workspace) {
        for id in workspace.leaves.keys() {
            self.ensure_leaf(*id);
        }
        let valid: HashSet<LeafId> = workspace.leaves.keys().copied().collect();
        // Detach only leaves in the new tree. Stale leaf containers are
        // released with the old root pane, as in the original safeguard;
        // eagerly detaching them can leave GtkPaned with a nil focus child.
        for (id, leaf) in &self.leaves {
            if valid.contains(id) {
                detach_container(leaf.container.upcast_ref());
            }
        }
        while let Some(child) = self.root_holder.first_child() {
            self.root_holder.remove(&child);
        }
        self.leaves.retain(|id, _| valid.contains(id));

        if matches!(workspace.tree, Tree::Empty) {
            let hint = gtk::Label::new(Some("Ctrl+O to open a file"));
            hint.set_halign(gtk::Align::Center);
            hint.set_valign(gtk::Align::Center);
            hint.set_margin_top(36);
            self.root_holder.append(&hint);
            return;
        }
        let widget = build_tree_widget(&workspace.tree, &self.leaves);
        self.root_holder.append(&widget);
    }

    /// Attach a tab widget to a leaf stack, including the existing safeguards
    /// for moving a widget between GtkStack instances.
    pub fn add_tab(&mut self, leaf_id: LeafId, entry: &TabEntry) {
        self.ensure_leaf(leaf_id);
        let leaf = self.leaves.get_mut(&leaf_id).expect("leaf view exists");
        let widget = entry.widget();
        let name = format!("tab-{}", entry.uid);
        if let Some(parent) = widget.parent() {
            if let Some(stack) = parent.downcast_ref::<gtk::Stack>() {
                stack.remove(&widget);
            } else {
                widget.unparent();
            }
        }
        leaf.stack.add_named(&widget, Some(&name));
        leaf.stack.set_visible_child_name(&name);
        widget.set_visible(false);
        widget.set_visible(true);
        widget.queue_resize();
    }

    pub fn remove_tab(&mut self, leaf_id: LeafId, entry: &TabEntry) {
        if let Some(leaf) = self.leaves.get(&leaf_id) {
            leaf.stack.remove(&entry.widget());
        }
    }

    /// Refresh one leaf's tab bar and visible stack page. Callbacks are
    /// supplied by the host so this view does not depend on `App`.
    pub fn refresh_leaf(
        &mut self,
        workspace: &Workspace,
        tabs: &BTreeMap<TabId, TabEntry>,
        leaf_id: LeafId,
        activate: TabCallback,
        close: TabCallback,
    ) {
        let Some(leaf_state) = workspace.leaf(leaf_id).cloned() else {
            return;
        };
        self.ensure_leaf(leaf_id);
        let signature = (
            leaf_state.active,
            leaf_state
                .tabs
                .iter()
                .filter_map(|id| tabs.get(id))
                .map(|tab| (tab.title(), tab.is_dirty()))
                .collect::<Vec<_>>(),
        );
        let leaf = self.leaves.get_mut(&leaf_id).expect("leaf view exists");
        if leaf.tab_sig.as_ref() == Some(&signature) {
            if let Some(tab_id) = leaf_state.active_tab() {
                leaf.stack.set_visible_child_name(&format!("tab-{tab_id}"));
            }
            return;
        }
        leaf.tab_sig = Some(signature);
        while let Some(child) = leaf.tabbar.first_child() {
            leaf.tabbar.remove(&child);
        }
        if leaf_state.tabs.len() <= 1 {
            leaf.tabbar.set_visible(false);
        } else {
            leaf.tabbar.set_visible(true);
            for (index, tab_id) in leaf_state.tabs.iter().enumerate() {
                let Some(tab) = tabs.get(tab_id) else {
                    continue;
                };
                let tab_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                tab_box.add_css_class("tab");
                if index == leaf_state.active {
                    tab_box.add_css_class("active");
                }
                let button = gtk::Button::with_label(&tab.title());
                button.set_hexpand(true);
                let activate_for_tab = activate.clone();
                button.connect_clicked(move |_| activate_for_tab(leaf_id, index));
                tab_box.append(&button);
                if tab.is_dirty() {
                    let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                    dot.add_css_class("dirty-dot");
                    dot.set_size_request(8, 8);
                    dot.set_valign(gtk::Align::Center);
                    tab_box.append(&dot);
                } else {
                    let close_button = gtk::Button::with_label("×");
                    close_button.add_css_class("tab-close");
                    let close_for_tab = close.clone();
                    close_button.connect_clicked(move |_| close_for_tab(leaf_id, index));
                    tab_box.append(&close_button);
                }
                leaf.tabbar.append(&tab_box);
            }
        }
        if let Some(tab_id) = leaf_state.active_tab() {
            leaf.stack.set_visible_child_name(&format!("tab-{tab_id}"));
        }
    }
}

fn detach_container(container: &gtk::Widget) {
    let Some(parent) = container.parent() else {
        return;
    };
    if let Some(paned) = parent.downcast_ref::<gtk::Paned>() {
        if paned
            .start_child()
            .is_some_and(|child| child.as_ptr() == container.as_ptr())
        {
            paned.set_start_child(None::<&gtk::Widget>);
        } else if paned
            .end_child()
            .is_some_and(|child| child.as_ptr() == container.as_ptr())
        {
            paned.set_end_child(None::<&gtk::Widget>);
        }
    } else if let Some(box_) = parent.downcast_ref::<gtk::Box>() {
        box_.remove(container);
    } else {
        container.unparent();
    }
}

fn build_tree_widget(tree: &Tree, leaves: &BTreeMap<LeafId, LeafView>) -> gtk::Widget {
    match tree {
        Tree::Empty => gtk::Box::new(gtk::Orientation::Vertical, 0).upcast(),
        Tree::Leaf(id) => leaves
            .get(id)
            .expect("leaf view exists")
            .container
            .clone()
            .upcast(),
        Tree::Split {
            horizontal,
            first,
            second,
        } => {
            let paned = gtk::Paned::new(if *horizontal {
                gtk::Orientation::Horizontal
            } else {
                gtk::Orientation::Vertical
            });
            paned.set_start_child(Some(&build_tree_widget(first, leaves)));
            paned.set_end_child(Some(&build_tree_widget(second, leaves)));
            paned.set_resize_start_child(true);
            paned.set_resize_end_child(true);
            paned.set_shrink_start_child(false);
            paned.set_shrink_end_child(false);
            paned.upcast()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gtk::test]
    fn leaf_view_builds_expected_chrome() {
        let view = LeafView::new();
        assert!(view.container.parent().is_none());
        assert!(view.tabbar.parent().is_some());
        assert!(view.stack.parent().is_some());
    }
}

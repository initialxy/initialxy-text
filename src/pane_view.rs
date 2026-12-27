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

/// A divider was dragged: the first/second subtree leaf ids and the
/// first subtree's new share of the paned allocation.
pub type PanedResizeCallback = Rc<dyn Fn(Vec<LeafId>, Vec<LeafId>, f64)>;

/// Current share of a split's allocation belonging to its first
/// subtree, read live from the workspace weights so a drag is not
/// overridden when the window later resizes.
pub type PanedFractionCallback = Rc<dyn Fn(&[LeafId], &[LeafId]) -> f64>;

pub struct LeafView {
    /// Tab bar above the stack overlay; the leaf's root widget.
    pub container: gtk::Box,
    /// Overlay over the stack only (not the tab bar), hosting one
    /// find bar per leaf. This is what lets adjacent panes keep
    /// independent, simultaneously visible searches without the
    /// find bar needing a tab-bar-height top offset: its margins
    /// are uniform whether or not a tab bar is shown above it.
    pub stack_overlay: gtk::Overlay,
    pub tabbar: gtk::Box,
    pub stack: gtk::Stack,
    pub tab_sig: Option<(usize, Vec<(String, bool)>)>,
}

impl LeafView {
    pub fn new() -> Self {
        let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let tabbar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        tabbar.add_css_class("tabbar");
        let stack = gtk::Stack::new();
        let stack_overlay = gtk::Overlay::new();
        stack_overlay.set_child(Some(&stack));
        container.append(&tabbar);
        container.append(&stack_overlay);
        Self {
            container,
            stack_overlay,
            tabbar,
            stack,
            tab_sig: None,
        }
    }

    pub fn add_find_bar(&self, find: &gtk::Widget) {
        self.stack_overlay.add_overlay(find);
    }
}
impl Default for LeafView {
    fn default() -> Self {
        Self::new()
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
        self.leaves.entry(id).or_default();
    }

    pub fn leaf_view(&self, id: LeafId) -> Option<&LeafView> {
        self.leaves.get(&id)
    }

    /// Rebuild the pane hierarchy while retaining each leaf's existing
    /// containers. This is called only for structural changes. Paned
    /// positions are applied from the workspace's leaf weights once
    /// the new hierarchy has an allocation; dragging a divider reports
    /// back through `on_resize` so the weights follow the drag.
    pub fn rebuild(
        &mut self,
        workspace: &Workspace,
        on_resize: PanedResizeCallback,
        fraction_for: PanedFractionCallback,
    ) {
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
            let hint = gtk::Label::new(Some("Ctrl+Shift+P to search for the next action"));
            hint.set_halign(gtk::Align::Center);
            hint.set_valign(gtk::Align::Center);
            hint.set_margin_top(36);
            self.root_holder.append(&hint);
            return;
        }
        let widget = build_tree_widget(&workspace.tree, &self.leaves, &on_resize, &fraction_for);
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
        entry.sync_preview_tables();
    }

    pub fn remove_tab(&mut self, leaf_id: LeafId, entry: &TabEntry) {
        if let Some(leaf) = self.leaves.get(&leaf_id) {
            leaf.stack.remove(&entry.widget());
        }
    }

    pub fn add_find_bar(&self, leaf_id: LeafId, find: &gtk::Widget) {
        if let Some(leaf) = self.leaves.get(&leaf_id) {
            leaf.add_find_bar(find);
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
                button.set_has_frame(false);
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
                    close_button.set_has_frame(false);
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

fn tree_leaves(tree: &Tree) -> Vec<LeafId> {
    match tree {
        Tree::Empty => Vec::new(),
        Tree::Leaf(id) => vec![*id],
        Tree::Split { first, second, .. } => {
            let mut leaves = tree_leaves(first);
            leaves.extend(tree_leaves(second));
            leaves
        }
    }
}

fn build_tree_widget(
    tree: &Tree,
    leaves: &BTreeMap<LeafId, LeafView>,
    on_resize: &PanedResizeCallback,
    fraction_for: &PanedFractionCallback,
) -> gtk::Widget {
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
            paned.set_start_child(Some(&build_tree_widget(
                first,
                leaves,
                on_resize,
                fraction_for,
            )));
            paned.set_end_child(Some(&build_tree_widget(
                second,
                leaves,
                on_resize,
                fraction_for,
            )));
            paned.set_resize_start_child(true);
            paned.set_resize_end_child(true);
            // Shrink must stay enabled: with it off, GTK resets the
            // position to the start child's natural width on every
            // allocation, fighting set_position.
            paned.set_shrink_start_child(true);
            paned.set_shrink_end_child(true);
            // The tick callback owns the divider position: it
            // applies the weight fraction whenever the paned's size
            // changes. GTK 4.12 dropped allocation notifications
            // and `map` fires before the final size is known, hence
            // the tick. Drags are recorded from position notifies,
            // but only from the second consecutive deviating
            // notify: a layout reset produces exactly one, a drag
            // many.
            let horizontal = *horizontal;
            let first_leaves = tree_leaves(first);
            let second_leaves = tree_leaves(second);
            let last_size = std::rc::Rc::new(std::cell::Cell::new((0, 0)));
            let last_applied = std::rc::Rc::new(std::cell::Cell::new(-1));
            let deviating = std::rc::Rc::new(std::cell::Cell::new(false));
            let tick_fraction_for = fraction_for.clone();
            let tick_first_leaves = first_leaves.clone();
            let tick_second_leaves = second_leaves.clone();
            let last_size_for_tick = last_size.clone();
            let last_applied_for_tick = last_applied.clone();
            let deviating_for_tick = deviating.clone();
            paned.add_tick_callback(move |paned, _clock| {
                let size = (paned.width(), paned.height());
                if size.0 > 0 && size != last_size_for_tick.get() {
                    last_size_for_tick.set(size);
                    let total = if horizontal {
                        paned.width()
                    } else {
                        paned.height()
                    };
                    if total > 0 {
                        let new_pos = (tick_fraction_for(&tick_first_leaves, &tick_second_leaves)
                            * total as f64) as i32;
                        // Record before setting so the resulting
                        // notify reads as our own apply.
                        last_applied_for_tick.set(new_pos);
                        deviating_for_tick.set(false);
                        paned.set_position(new_pos);
                    }
                }
                glib::ControlFlow::Continue
            });
            let on_resize = on_resize.clone();
            let first_leaves = first_leaves.clone();
            let second_leaves = second_leaves.clone();
            let last_applied_for_notify = last_applied.clone();
            let deviating_for_notify = deviating.clone();
            paned.connect_position_notify(move |paned| {
                let pos = paned.position();
                if pos == last_applied_for_notify.get() {
                    deviating_for_notify.set(false);
                    return;
                }
                if deviating_for_notify.get() {
                    let total = if horizontal {
                        paned.width()
                    } else {
                        paned.height()
                    };
                    if total > 0 {
                        on_resize(
                            first_leaves.clone(),
                            second_leaves.clone(),
                            pos as f64 / total as f64,
                        );
                    }
                } else {
                    deviating_for_notify.set(true);
                }
            });
            paned.upcast()
        }
    }
}

//! Pure workspace/pane model.
//!
//! GTK widgets and tab payloads live in `pane_view` and `tab`. This module
//! stores only IDs and indices, making split/merge and navigation logic
//! independently testable.

use crate::tab::TabId;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LeafId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tree {
    Empty,
    Leaf(LeafId),
    Split {
        horizontal: bool,
        first: Box<Tree>,
        second: Box<Tree>,
    },
}

impl Tree {
    fn collect_leaves(&self, out: &mut Vec<LeafId>) {
        match self {
            Tree::Empty => {}
            Tree::Leaf(id) => out.push(*id),
            Tree::Split { first, second, .. } => {
                first.collect_leaves(out);
                second.collect_leaves(out);
            }
        }
    }

    fn contains_leaf(&self, id: LeafId) -> bool {
        match self {
            Tree::Empty => false,
            Tree::Leaf(candidate) => *candidate == id,
            Tree::Split { first, second, .. } => {
                first.contains_leaf(id) || second.contains_leaf(id)
            }
        }
    }

    fn split_leaf(
        &mut self,
        id: LeafId,
        new_id: LeafId,
        horizontal: bool,
        new_first: bool,
    ) -> bool {
        match self {
            Tree::Leaf(candidate) if *candidate == id => {
                let old = std::mem::replace(self, Tree::Empty);
                *self = if new_first {
                    Tree::Split {
                        horizontal,
                        first: Box::new(Tree::Leaf(new_id)),
                        second: Box::new(old),
                    }
                } else {
                    Tree::Split {
                        horizontal,
                        first: Box::new(old),
                        second: Box::new(Tree::Leaf(new_id)),
                    }
                };
                true
            }
            Tree::Split { first, second, .. } => {
                first.split_leaf(id, new_id, horizontal, new_first)
                    || second.split_leaf(id, new_id, horizontal, new_first)
            }
            _ => false,
        }
    }

    fn remove_leaf(&mut self, id: LeafId) -> bool {
        match self {
            Tree::Leaf(candidate) if *candidate == id => {
                *self = Tree::Empty;
                true
            }
            Tree::Split { first, second, .. } => {
                if first.remove_leaf(id) {
                    if matches!(**first, Tree::Empty) {
                        *self = std::mem::replace(second.as_mut(), Tree::Empty);
                    }
                    return true;
                }
                if second.remove_leaf(id) {
                    if matches!(**second, Tree::Empty) {
                        *self = std::mem::replace(first.as_mut(), Tree::Empty);
                    }
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    fn rects(&self, x: f64, y: f64, w: f64, h: f64, out: &mut Vec<(LeafId, Rect)>) {
        match self {
            Tree::Empty => {}
            Tree::Leaf(id) => out.push((*id, (x, y, w, h))),
            Tree::Split {
                horizontal,
                first,
                second,
            } => {
                if *horizontal {
                    first.rects(x, y, w / 2.0, h, out);
                    second.rects(x + w / 2.0, y, w / 2.0, h, out);
                } else {
                    first.rects(x, y, w, h / 2.0, out);
                    second.rects(x, y + h / 2.0, w, h / 2.0, out);
                }
            }
        }
    }
}

pub type Rect = (f64, f64, f64, f64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeafState {
    pub id: LeafId,
    pub tabs: Vec<TabId>,
    pub active: usize,
}

impl LeafState {
    fn new(id: LeafId) -> Self {
        Self {
            id,
            tabs: Vec::new(),
            active: 0,
        }
    }

    pub fn active_tab(&self) -> Option<TabId> {
        self.tabs.get(self.active).copied()
    }
}

pub struct Workspace {
    pub tree: Tree,
    pub leaves: BTreeMap<LeafId, LeafState>,
    pub focused_leaf: Option<LeafId>,
    /// Relative pane weights: a leaf's share of its parent paned is
    /// its weight over the sum of sibling-subtree weights. A new pane
    /// takes the mean weight, i.e. 1/(n+1) of the total, while
    /// existing panes keep their relative proportions.
    pub weights: BTreeMap<LeafId, f64>,
    next_leaf_id: u64,
    next_tab_id: u64,
}

impl Workspace {
    pub fn new() -> Self {
        Self {
            tree: Tree::Empty,
            leaves: BTreeMap::new(),
            focused_leaf: None,
            weights: BTreeMap::new(),
            next_leaf_id: 1,
            next_tab_id: 1,
        }
    }

    pub fn allocate_tab_id(&mut self) -> TabId {
        let id = TabId(self.next_tab_id);
        self.next_tab_id += 1;
        id
    }

    pub fn create_leaf(&mut self) -> LeafId {
        let id = LeafId(self.next_leaf_id);
        self.next_leaf_id += 1;
        self.leaves.insert(id, LeafState::new(id));
        self.weights.insert(id, 1.0);
        id
    }

    pub fn leaf_weight(&self, id: LeafId) -> f64 {
        self.weights.get(&id).copied().unwrap_or(1.0)
    }

    /// Weight of a new pane: the mean of the existing leaves' weights,
    /// so it takes 1/(n+1) of the total while existing panes scale by
    /// n/(n+1) and keep their relative proportions.
    pub fn new_leaf_weight(&self) -> f64 {
        if self.weights.is_empty() {
            return 1.0;
        }
        self.weights.values().sum::<f64>() / self.weights.len() as f64
    }

    /// Rescale the weights of two sibling subtrees so the first takes
    /// `fraction` of their combined weight, preserving each subtree's
    /// internal ratios. Used when a divider is dragged.
    pub fn apply_split_fraction(&mut self, first: &[LeafId], second: &[LeafId], fraction: f64) {
        if !(0.0..1.0).contains(&fraction) {
            return;
        }
        let s1: f64 = first.iter().map(|id| self.leaf_weight(*id)).sum();
        let s2: f64 = second.iter().map(|id| self.leaf_weight(*id)).sum();
        if s1 <= 0.0 || s2 <= 0.0 {
            return;
        }
        let total = s1 + s2;
        for id in first {
            self.weights
                .insert(*id, self.leaf_weight(*id) * (fraction * total / s1));
        }
        for id in second {
            self.weights
                .insert(*id, self.leaf_weight(*id) * ((1.0 - fraction) * total / s2));
        }
    }

    pub fn attach_root(&mut self, id: LeafId) {
        self.tree = Tree::Leaf(id);
        self.focused_leaf = Some(id);
    }

    pub fn all_leaves(&self) -> Vec<LeafId> {
        let mut leaves = Vec::new();
        self.tree.collect_leaves(&mut leaves);
        leaves
    }

    pub fn leaf(&self, id: LeafId) -> Option<&LeafState> {
        self.leaves.get(&id)
    }

    pub fn leaf_mut(&mut self, id: LeafId) -> Option<&mut LeafState> {
        self.leaves.get_mut(&id)
    }

    pub fn focused_leaf_state(&self) -> Option<&LeafState> {
        self.focused_leaf.and_then(|id| self.leaf(id))
    }

    pub fn active_tab(&self, id: LeafId) -> Option<TabId> {
        self.leaf(id).and_then(LeafState::active_tab)
    }

    pub fn add_tab(&mut self, leaf_id: LeafId, tab_id: TabId) -> bool {
        let Some(leaf) = self.leaf_mut(leaf_id) else {
            return false;
        };
        leaf.tabs.push(tab_id);
        leaf.active = leaf.tabs.len() - 1;
        true
    }

    pub fn set_active(&mut self, leaf_id: LeafId, index: usize) -> bool {
        let Some(leaf) = self.leaf_mut(leaf_id) else {
            return false;
        };
        leaf.active = index.min(leaf.tabs.len().saturating_sub(1));
        true
    }

    /// Remove a tab from its leaf and return the leaf ID. Empty leaves are
    /// collapsed separately so moving a tab can control when that happens.
    pub fn remove_tab(&mut self, tab_id: TabId) -> Option<LeafId> {
        let leaf_id = self
            .leaves
            .iter()
            .find_map(|(id, leaf)| leaf.tabs.contains(&tab_id).then_some(*id))?;
        let leaf = self.leaf_mut(leaf_id)?;
        let position = leaf
            .tabs
            .iter()
            .position(|candidate| *candidate == tab_id)?;
        leaf.tabs.remove(position);
        if leaf.active >= leaf.tabs.len() {
            leaf.active = leaf.tabs.len().saturating_sub(1);
        }
        Some(leaf_id)
    }

    pub fn remove_leaf_if_empty(&mut self, leaf_id: LeafId) -> bool {
        if !self.leaf(leaf_id).is_some_and(|leaf| leaf.tabs.is_empty()) {
            return false;
        }
        if self.tree.contains_leaf(leaf_id) {
            self.tree.remove_leaf(leaf_id);
        }
        self.weights.remove(&leaf_id);
        self.leaves.remove(&leaf_id);
        if self.focused_leaf == Some(leaf_id) {
            self.focused_leaf = self.all_leaves().first().copied();
        }
        true
    }

    pub fn split_leaf(
        &mut self,
        leaf_id: LeafId,
        new_leaf: LeafId,
        horizontal: bool,
        new_first: bool,
    ) -> bool {
        self.tree
            .split_leaf(leaf_id, new_leaf, horizontal, new_first)
    }

    pub fn tab_location(&self, tab_id: TabId) -> Option<(LeafId, usize)> {
        self.all_leaves().into_iter().find_map(|leaf_id| {
            self.leaf(leaf_id).and_then(|leaf| {
                leaf.tabs
                    .iter()
                    .position(|candidate| *candidate == tab_id)
                    .map(|index| (leaf_id, index))
            })
        })
    }

    pub fn rects(&self) -> Vec<(LeafId, Rect)> {
        let mut rects = Vec::new();
        self.tree.rects(0.0, 0.0, 1.0, 1.0, &mut rects);
        rects
    }

    pub fn neighbor_leaf(&self, from: LeafId, dir: Dir) -> Option<LeafId> {
        let rects = self.rects();
        let (_, (x, y, w, h)) = rects.iter().find(|(id, _)| *id == from)?;
        let (x, y, w, h) = (*x, *y, *w, *h);
        let mut best: Option<(f64, LeafId)> = None;
        for (id, (ox, oy, ow, oh)) in rects {
            if id == from {
                continue;
            }
            let (gap, overlap) = match dir {
                Dir::Right => (ox - (x + w), overlap_1d(y, h, oy, oh)),
                Dir::Left => (x - (ox + ow), overlap_1d(y, h, oy, oh)),
                Dir::Down => (oy - (y + h), overlap_1d(x, w, ox, ow)),
                Dir::Up => (y - (oy + oh), overlap_1d(x, w, ox, ow)),
            };
            if gap >= -0.001 && overlap > 0.0 {
                let score = gap - overlap * 0.001;
                if best.map(|(current, _)| score < current).unwrap_or(true) {
                    best = Some((score, id));
                }
            }
        }
        best.map(|(_, id)| id)
    }
}

fn overlap_1d(a: f64, alen: f64, b: f64, blen: f64) -> f64 {
    (a + alen).min(b + blen) - a.max(b)
}

#[cfg(test)]
mod tests {
    use super::*;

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
}

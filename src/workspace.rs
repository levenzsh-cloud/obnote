//! Workspace layout tree: recursive splits of tab groups (leaves),
//! mirroring Obsidian's WorkspaceSplit / WorkspaceTabs / WorkspaceLeaf model.
//! Serializable so the layout survives restarts (workspace.json).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Per-tab view mode (Obsidian reading / live preview / source),
/// persisted inside the leaf in workspace.json. A tab with no entry
/// (legacy workspace.json, or a tab restored before this field
/// existed) falls back to the settings default mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TabMode {
    Reading,
    LivePreview,
    Source,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SplitDir {
    /// Children side by side (split right).
    Vertical,
    /// Children stacked (split down).
    Horizontal,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Leaf {
    pub id: u64,
    pub tabs: Vec<String>,
    pub active: usize,
    #[serde(default)]
    pub graph: bool,
    /// Pinned tab rel paths (Obsidian 锁定): opening a note never
    /// replaces a pinned tab, and close-others/right keeps them.
    #[serde(default)]
    pub pinned: Vec<String>,
    /// Linked leaf id (Obsidian 关联标签页): links opened from the
    /// linked leaf navigate this leaf instead.
    #[serde(default)]
    pub linked: Option<u64>,
    /// Per-tab view mode keyed by tab rel path. Keyed by rel (not a
    /// parallel Vec) so tab reorder/close/insert can never desync
    /// modes from tabs; stale keys are pruned on persist. Missing
    /// key = settings default mode (legacy workspace compat).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub modes: BTreeMap<String, TabMode>,
}

impl Leaf {
    pub fn new(id: u64, tabs: Vec<String>) -> Self {
        Leaf {
            id,
            tabs,
            active: 0,
            graph: false,
            pinned: Vec::new(),
            linked: None,
            modes: BTreeMap::new(),
        }
    }

    pub fn active_tab(&self) -> Option<&str> {
        self.tabs.get(self.active).map(|s| s.as_str())
    }

    /// Mode recorded for tab `rel`, if any (None = settings default).
    pub fn tab_mode(&self, rel: &str) -> Option<TabMode> {
        self.modes.get(rel).copied()
    }

    pub fn active_mode(&self) -> Option<TabMode> {
        self.active_tab().and_then(|rel| self.tab_mode(rel))
    }

    pub fn set_tab_mode(&mut self, rel: &str, mode: TabMode) {
        if self.tabs.iter().any(|t| t == rel) {
            self.modes.insert(rel.to_string(), mode);
        }
    }

    pub fn set_active_mode(&mut self, mode: TabMode) {
        if let Some(rel) = self.active_tab().map(|s| s.to_string()) {
            self.modes.insert(rel, mode);
        }
    }

    /// Rename a tab rel everywhere it is keyed (tabs/pinned/modes).
    pub fn rename_tab(&mut self, old: &str, new: &str) {
        for tab in self.tabs.iter_mut() {
            if tab == old {
                *tab = new.to_string();
            }
        }
        for pin in self.pinned.iter_mut() {
            if pin == old {
                *pin = new.to_string();
            }
        }
        if let Some(mode) = self.modes.remove(old) {
            self.modes.insert(new.to_string(), mode);
        }
    }

    /// Drop mode entries whose tab no longer exists in this leaf
    /// (direct `tabs.retain` call sites rely on this at persist).
    pub fn prune_modes(&mut self) {
        let tabs = &self.tabs;
        self.modes.retain(|rel, _| tabs.iter().any(|t| t == rel));
    }

    /// Open `rel` in this leaf: focus existing tab (keeping its
    /// mode) or append a new tab with `new_tab_mode`.
    pub fn open(&mut self, rel: &str, new_tab_mode: TabMode) {
        if let Some(pos) = self.tabs.iter().position(|p| p == rel) {
            self.active = pos;
        } else {
            self.tabs.push(rel.to_string());
            self.modes.insert(rel.to_string(), new_tab_mode);
            self.active = self.tabs.len() - 1;
        }
        self.graph = false;
    }

    /// Close tab `index`, keeping the active tab identity stable:
    /// closing a tab before the active one shifts `active` down,
    /// closing the active tab activates its right neighbour (or the
    /// new last tab). Closing the only tab leaves an empty leaf
    /// (Obsidian empty state). Returns the removed rel, if any.
    pub fn close_tab(&mut self, index: usize) -> Option<String> {
        if index >= self.tabs.len() {
            return None;
        }
        let removed = self.tabs.remove(index);
        self.pinned.retain(|t| t != &removed);
        // A closed tab's mode dies with it: reopening is a new tab
        // and takes the settings default again.
        self.prune_modes();
        if self.tabs.is_empty() {
            self.active = 0;
        } else if index < self.active {
            self.active -= 1;
        } else if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
        Some(removed)
    }

    pub fn is_pinned(&self, rel: &str) -> bool {
        self.pinned.iter().any(|p| p == rel)
    }

    pub fn toggle_pin(&mut self, rel: &str) -> bool {
        if let Some(pos) = self.pinned.iter().position(|p| p == rel) {
            self.pinned.remove(pos);
            false
        } else {
            self.pinned.push(rel.to_string());
            true
        }
    }

    fn fix_active(&mut self, kept_active_rel: Option<String>) {
        if let Some(rel) = kept_active_rel {
            if let Some(pos) = self.tabs.iter().position(|t| t == &rel) {
                self.active = pos;
                return;
            }
        }
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len().saturating_sub(1);
        }
    }

    /// Close every tab except `keep` and pinned tabs. Returns removed.
    pub fn close_others(&mut self, keep: usize) -> Vec<String> {
        let Some(keep_rel) = self.tabs.get(keep).cloned() else {
            return Vec::new();
        };
        let active_rel = self.active_tab().map(|s| s.to_string());
        let pinned = self.pinned.clone();
        let mut removed = Vec::new();
        self.tabs.retain(|t| {
            let keep_it = t == &keep_rel || pinned.contains(t);
            if !keep_it {
                removed.push(t.clone());
            }
            keep_it
        });
        self.fix_active(active_rel.filter(|r| self.tabs.contains(r)));
        self.prune_modes();
        removed
    }

    /// Close tabs right of `index` (pinned tabs survive). Returns removed.
    pub fn close_right(&mut self, index: usize) -> Vec<String> {
        let active_rel = self.active_tab().map(|s| s.to_string());
        let mut removed = Vec::new();
        let mut kept = Vec::new();
        let pinned = self.pinned.clone();
        for (i, t) in self.tabs.drain(..).enumerate() {
            if i <= index || pinned.contains(&t) {
                kept.push(t);
            } else {
                removed.push(t);
            }
        }
        self.tabs = kept;
        self.fix_active(active_rel.filter(|r| self.tabs.contains(r)));
        self.prune_modes();
        removed
    }

    /// Close all non-pinned tabs. Returns removed.
    pub fn close_all(&mut self) -> Vec<String> {
        let active_rel = self.active_tab().map(|s| s.to_string());
        let pinned = self.pinned.clone();
        let mut removed = Vec::new();
        self.tabs.retain(|t| {
            let keep_it = pinned.contains(t);
            if !keep_it {
                removed.push(t.clone());
            }
            keep_it
        });
        self.fix_active(active_rel.filter(|r| self.tabs.contains(r)));
        self.prune_modes();
        removed
    }

    /// Move tab `from` to position `to` (drag reorder), keeping the
    /// active tab identity stable.
    pub fn move_tab(&mut self, from: usize, to: usize) -> bool {
        if from >= self.tabs.len() || to >= self.tabs.len() || from == to {
            return false;
        }
        let active_rel = self.active_tab().map(|s| s.to_string());
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.fix_active(active_rel);
        true
    }
}

/// How a note opens (Obsidian): plain click reuses the current tab,
/// Ctrl/Cmd+click / middle-click opens a new tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenMode {
    Current,
    NewTab,
}

/// What opening `rel` in one leaf should do (pure policy, unit-tested).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenOutcome {
    /// Already a tab here: just activate it.
    Focus(usize),
    /// Replace the active tab in place (unpinned current tab).
    Replace(usize),
    /// Append a fresh tab (pinned active, new-tab mode, empty leaf).
    Append,
}

pub fn open_policy(leaf: &Leaf, rel: &str, mode: OpenMode) -> OpenOutcome {
    if let Some(pos) = leaf.tabs.iter().position(|t| t == rel) {
        return OpenOutcome::Focus(pos);
    }
    match mode {
        OpenMode::NewTab => OpenOutcome::Append,
        OpenMode::Current => match leaf.active_tab() {
            Some(active) if !leaf.is_pinned(active) => OpenOutcome::Replace(leaf.active),
            _ => OpenOutcome::Append,
        },
    }
}

impl Leaf {
    /// Apply `open_policy`. Returns the previous active rel when it
    /// changed (for history recording). Mode semantics (per-tab):
    /// focusing an existing tab keeps its mode; replacing the active
    /// tab in place keeps that tab's mode (same tab, new note);
    /// appending a fresh tab records `new_tab_mode` (the caller
    /// passes the settings default).
    pub fn open_with(
        &mut self,
        rel: &str,
        mode: OpenMode,
        new_tab_mode: TabMode,
    ) -> Option<String> {
        let prev = self.active_tab().map(|s| s.to_string());
        match open_policy(self, rel, mode) {
            OpenOutcome::Focus(pos) => self.active = pos,
            OpenOutcome::Replace(pos) => {
                let old = std::mem::replace(&mut self.tabs[pos], rel.to_string());
                self.pinned.retain(|t| t != &old);
                if let Some(m) = self.modes.remove(&old) {
                    self.modes.insert(rel.to_string(), m);
                }
                self.active = pos;
            }
            OpenOutcome::Append => {
                self.tabs.push(rel.to_string());
                self.modes.insert(rel.to_string(), new_tab_mode);
                self.active = self.tabs.len() - 1;
            }
        }
        self.graph = false;
        prev.filter(|p| p != rel)
    }
}

/// Per-leaf navigation history (Obsidian back/forward). `back` /
/// `forward` hold rel paths, most recent last.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NavHistory {
    pub back: Vec<String>,
    pub forward: Vec<String>,
}

impl NavHistory {
    /// Record a fresh navigation from `from` to `to`: pushes `from`
    /// on the back stack and clears forward (browser semantics).
    pub fn record(&mut self, from: &str, to: &str) {
        if from == to || from.is_empty() {
            return;
        }
        if self.back.last().map(|s| s.as_str()) != Some(from) {
            self.back.push(from.to_string());
        }
        if self.back.len() > 100 {
            self.back.remove(0);
        }
        self.forward.clear();
    }
    /// Cap both stacks (most recent kept); applied on load/save so
    /// a hand-edited or long-lived workspace.json stays bounded.
    pub fn truncate(&mut self) {
        const CAP: usize = 100;
        if self.back.len() > CAP {
            self.back.drain(..self.back.len() - CAP);
        }
        if self.forward.len() > CAP {
            self.forward.drain(..self.forward.len() - CAP);
        }
    }
    pub fn can_back(&self) -> bool {
        !self.back.is_empty()
    }
    pub fn can_forward(&self) -> bool {
        !self.forward.is_empty()
    }
    /// Pop the back target; `current` moves onto the forward stack.
    pub fn go_back(&mut self, current: &str) -> Option<String> {
        let target = self.back.pop()?;
        if !current.is_empty() && current != target {
            self.forward.push(current.to_string());
        }
        Some(target)
    }
    pub fn go_forward(&mut self, current: &str) -> Option<String> {
        let target = self.forward.pop()?;
        if !current.is_empty() && current != target {
            self.back.push(current.to_string());
        }
        Some(target)
    }
    /// Rename/delete maintenance.
    pub fn rename(&mut self, old: &str, new: &str) {
        for stack in [&mut self.back, &mut self.forward] {
            for entry in stack.iter_mut() {
                if entry == old {
                    *entry = new.to_string();
                }
            }
        }
    }
    pub fn remove(&mut self, rel: &str) {
        self.back.retain(|r| r != rel);
        self.forward.retain(|r| r != rel);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Node {
    Leaf(Leaf),
    Split {
        id: u64,
        dir: SplitDir,
        /// Fraction of space given to child `a` (0.15..=0.85).
        ratio: f32,
        a: Box<Node>,
        b: Box<Node>,
    },
}

pub const MIN_RATIO: f32 = 0.15;
pub const MAX_RATIO: f32 = 0.85;

pub fn clamp_ratio(r: f32) -> f32 {
    r.clamp(MIN_RATIO, MAX_RATIO)
}

impl Node {
    pub fn leaf_ids(&self, out: &mut Vec<u64>) {
        match self {
            Node::Leaf(l) => out.push(l.id),
            Node::Split { a, b, .. } => {
                a.leaf_ids(out);
                b.leaf_ids(out);
            }
        }
    }

    pub fn first_leaf_id(&self) -> u64 {
        match self {
            Node::Leaf(l) => l.id,
            Node::Split { a, .. } => a.first_leaf_id(),
        }
    }

    pub fn leaf(&self, id: u64) -> Option<&Leaf> {
        match self {
            Node::Leaf(l) if l.id == id => Some(l),
            Node::Leaf(_) => None,
            Node::Split { a, b, .. } => a.leaf(id).or_else(|| b.leaf(id)),
        }
    }

    pub fn leaf_mut(&mut self, id: u64) -> Option<&mut Leaf> {
        match self {
            Node::Leaf(l) if l.id == id => Some(l),
            Node::Leaf(_) => None,
            Node::Split { a, b, .. } => a.leaf_mut(id).or_else(|| b.leaf_mut(id)),
        }
    }

    pub fn max_id(&self) -> u64 {
        match self {
            Node::Leaf(l) => l.id,
            Node::Split { id, a, b, .. } => (*id).max(a.max_id()).max(b.max_id()),
        }
    }

    /// Split leaf `target` in `dir`; the new leaf opens `tab` (usually the
    /// note currently shown). Returns the new leaf id, or None if not found.
    pub fn split_leaf(
        &mut self,
        target: u64,
        dir: SplitDir,
        tab: Option<String>,
        next_id: &mut u64,
    ) -> Option<u64> {
        match self {
            Node::Leaf(l) if l.id == target => {
                let split_id = *next_id;
                *next_id += 1;
                let new_leaf_id = *next_id;
                *next_id += 1;
                let old = std::mem::replace(self, Node::Leaf(Leaf::new(u64::MAX, Vec::new())));
                let new_tabs = tab.into_iter().collect();
                *self = Node::Split {
                    id: split_id,
                    dir,
                    ratio: 0.5,
                    a: Box::new(old),
                    b: Box::new(Node::Leaf(Leaf::new(new_leaf_id, new_tabs))),
                };
                Some(new_leaf_id)
            }
            Node::Leaf(_) => None,
            Node::Split { a, b, .. } => a
                .split_leaf(target, dir, tab.clone(), next_id)
                .or_else(|| b.split_leaf(target, dir, tab, next_id)),
        }
    }

    /// Like split_leaf, but `before` puts the new leaf first
    /// (drop on the left/top edge of a leaf).
    pub fn split_leaf_side(
        &mut self,
        target: u64,
        dir: SplitDir,
        tab: Option<String>,
        before: bool,
        next_id: &mut u64,
    ) -> Option<u64> {
        if !before {
            return self.split_leaf(target, dir, tab, next_id);
        }
        match self {
            Node::Leaf(l) if l.id == target => {
                let split_id = *next_id;
                *next_id += 1;
                let new_leaf_id = *next_id;
                *next_id += 1;
                let old = std::mem::replace(self, Node::Leaf(Leaf::new(u64::MAX, Vec::new())));
                let new_tabs = tab.into_iter().collect();
                *self = Node::Split {
                    id: split_id,
                    dir,
                    ratio: 0.5,
                    a: Box::new(Node::Leaf(Leaf::new(new_leaf_id, new_tabs))),
                    b: Box::new(old),
                };
                Some(new_leaf_id)
            }
            Node::Leaf(_) => None,
            Node::Split { a, b, .. } => a
                .split_leaf_side(target, dir, tab.clone(), before, next_id)
                .or_else(|| b.split_leaf_side(target, dir, tab, before, next_id)),
        }
    }

    /// Close leaf `target`, collapsing its parent split into the sibling.
    /// Returns false when `target` is the only leaf (never close the last).
    pub fn close_leaf(&mut self, target: u64) -> bool {
        let mut ids = Vec::new();
        self.leaf_ids(&mut ids);
        if ids.len() <= 1 || !ids.contains(&target) {
            return false;
        }
        fn remove(node: &mut Node, target: u64) -> bool {
            match node {
                Node::Leaf(_) => false,
                Node::Split { a, b, .. } => {
                    let a_is = matches!(&**a, Node::Leaf(l) if l.id == target);
                    let b_is = matches!(&**b, Node::Leaf(l) if l.id == target);
                    if a_is || b_is {
                        let sibling = if a_is {
                            std::mem::replace(&mut **b, Node::Leaf(Leaf::new(0, Vec::new())))
                        } else {
                            std::mem::replace(&mut **a, Node::Leaf(Leaf::new(0, Vec::new())))
                        };
                        *node = sibling;
                        true
                    } else {
                        remove(a, target) || remove(b, target)
                    }
                }
            }
        }
        remove(self, target)
    }

    pub fn set_ratio(&mut self, split_id: u64, ratio: f32) -> bool {
        match self {
            Node::Leaf(_) => false,
            Node::Split {
                id, ratio: r, a, b, ..
            } => {
                if *id == split_id {
                    *r = clamp_ratio(ratio);
                    true
                } else {
                    a.set_ratio(split_id, ratio) || b.set_ratio(split_id, ratio)
                }
            }
        }
    }

    /// Drop tabs that no longer exist in the vault; fix active indices.
    pub fn retain_tabs(&mut self, exists: &dyn Fn(&str) -> bool) {
        match self {
            Node::Leaf(l) => {
                l.tabs.retain(|t| exists(t));
                l.pinned.retain(|t| exists(t));
                l.prune_modes();
                if l.active >= l.tabs.len() {
                    l.active = l.tabs.len().saturating_sub(1);
                }
            }
            Node::Split { a, b, .. } => {
                a.retain_tabs(exists);
                b.retain_tabs(exists);
            }
        }
    }

    /// Rename a tab rel in every leaf (tabs/pinned/modes).
    pub fn rename_tab(&mut self, old: &str, new: &str) {
        match self {
            Node::Leaf(l) => l.rename_tab(old, new),
            Node::Split { a, b, .. } => {
                a.rename_tab(old, new);
                b.rename_tab(old, new);
            }
        }
    }

    /// Prune stale per-tab mode keys in every leaf (run before
    /// persisting so direct `tabs.retain` sites cannot leak modes).
    pub fn prune_tab_modes(&mut self) {
        match self {
            Node::Leaf(l) => l.prune_modes(),
            Node::Split { a, b, .. } => {
                a.prune_tab_modes();
                b.prune_tab_modes();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> Node {
        Node::Leaf(Leaf::new(1, vec!["a.md".into(), "b.md".into()]))
    }

    #[test]
    fn split_right_then_down_and_close_collapses() {
        let mut tree = root();
        let mut next = 2;
        let right = tree
            .split_leaf(1, SplitDir::Vertical, Some("a.md".into()), &mut next)
            .unwrap();
        let mut ids = Vec::new();
        tree.leaf_ids(&mut ids);
        assert_eq!(ids.len(), 2);
        assert_eq!(tree.leaf(right).unwrap().active_tab(), Some("a.md"));

        let down = tree
            .split_leaf(right, SplitDir::Horizontal, Some("b.md".into()), &mut next)
            .unwrap();
        ids.clear();
        tree.leaf_ids(&mut ids);
        assert_eq!(ids.len(), 3);

        assert!(tree.close_leaf(down));
        ids.clear();
        tree.leaf_ids(&mut ids);
        assert_eq!(ids.len(), 2);
        assert!(tree.close_leaf(right));
        assert!(matches!(tree, Node::Leaf(_)));
        // Last leaf never closes.
        assert!(!tree.close_leaf(1));
    }

    #[test]
    fn layout_serialization_round_trip() {
        let mut tree = root();
        let mut next = 2;
        tree.split_leaf(1, SplitDir::Vertical, Some("b.md".into()), &mut next);
        if let Node::Split { id, .. } = &tree {
            let id = *id;
            assert!(tree.set_ratio(id, 0.95)); // clamped
        }
        let json = serde_json::to_string(&tree).unwrap();
        let back: Node = serde_json::from_str(&json).unwrap();
        assert_eq!(tree, back);
        if let Node::Split { ratio, .. } = back {
            assert_eq!(ratio, MAX_RATIO);
        } else {
            panic!("expected split");
        }
    }

    #[test]
    fn close_others_right_all_keep_pinned() {
        let mut leaf = Leaf::new(
            1,
            vec!["a.md".into(), "b.md".into(), "c.md".into(), "d.md".into()],
        );
        leaf.active = 2;
        assert!(leaf.toggle_pin("a.md"));
        // Close others from c: a (pinned) + c survive, active stays c.
        let removed = leaf.close_others(2);
        assert_eq!(removed, vec!["b.md".to_string(), "d.md".to_string()]);
        assert_eq!(leaf.tabs, vec!["a.md".to_string(), "c.md".to_string()]);
        assert_eq!(leaf.active_tab(), Some("c.md"));

        let mut leaf = Leaf::new(
            1,
            vec!["a.md".into(), "b.md".into(), "c.md".into(), "d.md".into()],
        );
        leaf.toggle_pin("d.md");
        leaf.active = 3;
        let removed = leaf.close_right(0);
        assert_eq!(removed, vec!["b.md".to_string(), "c.md".to_string()]);
        assert_eq!(leaf.tabs, vec!["a.md".to_string(), "d.md".to_string()]);
        assert_eq!(leaf.active_tab(), Some("d.md"));
        let removed = leaf.close_all();
        assert_eq!(removed, vec!["a.md".to_string()]);
        assert_eq!(leaf.tabs, vec!["d.md".to_string()]);
        assert!(!leaf.toggle_pin("d.md"));
    }

    #[test]
    fn move_tab_reorders_and_keeps_active() {
        let mut leaf = Leaf::new(1, vec!["a.md".into(), "b.md".into(), "c.md".into()]);
        leaf.active = 0;
        assert!(leaf.move_tab(0, 2));
        assert_eq!(
            leaf.tabs,
            vec!["b.md".to_string(), "c.md".to_string(), "a.md".to_string()]
        );
        assert_eq!(leaf.active_tab(), Some("a.md"));
        assert!(!leaf.move_tab(0, 0));
        assert!(!leaf.move_tab(9, 0));
    }

    #[test]
    fn close_tab_keeps_active_identity_and_allows_empty() {
        // Closing before active: same note stays active.
        let mut leaf = Leaf::new(1, vec!["a.md".into(), "b.md".into(), "c.md".into()]);
        leaf.active = 2;
        assert_eq!(leaf.close_tab(0).as_deref(), Some("a.md"));
        assert_eq!(leaf.active_tab(), Some("c.md"));
        // Closing active middle: right neighbour activates.
        let mut leaf = Leaf::new(1, vec!["a.md".into(), "b.md".into(), "c.md".into()]);
        leaf.active = 1;
        leaf.close_tab(1);
        assert_eq!(leaf.active_tab(), Some("c.md"));
        // Closing active last: new last activates, no out-of-range.
        let mut leaf = Leaf::new(1, vec!["a.md".into(), "b.md".into()]);
        leaf.active = 1;
        leaf.close_tab(1);
        assert_eq!(leaf.active_tab(), Some("a.md"));
        // Closing the only tab: empty leaf, active clamped.
        let mut leaf = Leaf::new(1, vec!["a.md".into()]);
        leaf.toggle_pin("a.md");
        assert_eq!(leaf.close_tab(0).as_deref(), Some("a.md"));
        assert!(leaf.tabs.is_empty() && leaf.pinned.is_empty());
        assert_eq!(leaf.active, 0);
        assert_eq!(leaf.active_tab(), None);
        assert_eq!(leaf.close_tab(0), None);
    }

    #[test]
    fn split_leaf_side_before_puts_new_leaf_first() {
        let mut tree = root();
        let mut next = 2;
        let new_id = tree
            .split_leaf_side(1, SplitDir::Vertical, Some("b.md".into()), true, &mut next)
            .unwrap();
        assert_eq!(tree.first_leaf_id(), new_id);
        assert_eq!(tree.leaf(new_id).unwrap().active_tab(), Some("b.md"));
    }
    #[test]
    fn open_policy_replaces_unpinned_focuses_existing() {
        let mut leaf = Leaf::new(1, vec!["a.md".into(), "b.md".into()]);
        leaf.active = 0;
        // Plain click replaces the current (unpinned) tab.
        assert_eq!(
            open_policy(&leaf, "c.md", OpenMode::Current),
            OpenOutcome::Replace(0)
        );
        assert_eq!(
            leaf.open_with("c.md", OpenMode::Current, TabMode::LivePreview)
                .as_deref(),
            Some("a.md")
        );
        assert_eq!(leaf.tabs, vec!["c.md".to_string(), "b.md".to_string()]);
        assert_eq!(leaf.active_tab(), Some("c.md"));
        // Already open here: focus, never duplicate (both modes).
        assert_eq!(
            open_policy(&leaf, "b.md", OpenMode::Current),
            OpenOutcome::Focus(1)
        );
        assert_eq!(
            open_policy(&leaf, "b.md", OpenMode::NewTab),
            OpenOutcome::Focus(1)
        );
        leaf.open_with("b.md", OpenMode::NewTab, TabMode::LivePreview);
        assert_eq!(leaf.tabs.len(), 2);
        assert_eq!(leaf.active_tab(), Some("b.md"));
        // Ctrl/middle click appends.
        assert_eq!(
            open_policy(&leaf, "d.md", OpenMode::NewTab),
            OpenOutcome::Append
        );
        leaf.open_with("d.md", OpenMode::NewTab, TabMode::LivePreview);
        assert_eq!(leaf.tabs.len(), 3);
        // Pinned active tab is never replaced.
        leaf.toggle_pin("d.md");
        assert_eq!(
            open_policy(&leaf, "e.md", OpenMode::Current),
            OpenOutcome::Append
        );
        leaf.open_with("e.md", OpenMode::Current, TabMode::LivePreview);
        assert_eq!(leaf.active_tab(), Some("e.md"));
        assert!(leaf.tabs.contains(&"d.md".to_string()));
        // Empty leaf appends.
        let mut empty = Leaf::new(2, vec![]);
        assert_eq!(
            open_policy(&empty, "x.md", OpenMode::Current),
            OpenOutcome::Append
        );
        empty.open_with("x.md", OpenMode::Current, TabMode::LivePreview);
        assert_eq!(empty.active_tab(), Some("x.md"));
    }

    #[test]
    fn nav_history_back_forward_and_branch() {
        let mut h = NavHistory::default();
        assert!(!h.can_back() && !h.can_forward());
        h.record("a.md", "b.md");
        h.record("b.md", "c.md");
        assert!(h.can_back());
        assert_eq!(h.go_back("c.md").as_deref(), Some("b.md"));
        assert_eq!(h.go_back("b.md").as_deref(), Some("a.md"));
        assert_eq!(h.go_back("a.md"), None);
        assert!(h.can_forward());
        assert_eq!(h.go_forward("a.md").as_deref(), Some("b.md"));
        // Fresh navigation clears the forward stack.
        h.record("b.md", "z.md");
        assert!(!h.can_forward());
        assert_eq!(h.go_back("z.md").as_deref(), Some("b.md"));
        // Same-note record is a no-op; rename/remove maintain stacks.
        h.record("b.md", "b.md");
        h.rename("b.md", "b2.md");
        assert_eq!(h.back.last().map(|s| s.as_str()), Some("a.md"));
        h.remove("a.md");
        assert!(h.back.is_empty());
    }
    #[test]
    fn per_tab_modes_are_independent_and_round_trip() {
        let mut leaf = Leaf::new(1, vec!["a.md".into(), "b.md".into()]);
        leaf.set_tab_mode("a.md", TabMode::Source);
        leaf.set_tab_mode("b.md", TabMode::Reading);
        leaf.active = 0;
        assert_eq!(leaf.active_mode(), Some(TabMode::Source));
        leaf.active = 1;
        assert_eq!(leaf.active_mode(), Some(TabMode::Reading));
        // Serialization round trip keeps each tab's mode.
        let json = serde_json::to_string(&Node::Leaf(leaf.clone())).unwrap();
        assert!(json.contains("\"a.md\":\"source\""));
        assert!(json.contains("\"b.md\":\"reading\""));
        let back: Node = serde_json::from_str(&json).unwrap();
        assert_eq!(back, Node::Leaf(leaf));
        // Legacy workspace.json without `modes` parses, mode = None
        // (caller falls back to the settings default).
        let legacy = r#"{"kind":"leaf","id":1,"tabs":["a.md"],"active":0}"#;
        let node: Node = serde_json::from_str(legacy).unwrap();
        assert_eq!(node.leaf(1).unwrap().active_mode(), None);
        // Unknown future fields are ignored, known modes kept.
        let future = r#"{"kind":"leaf","id":1,"tabs":["a.md"],"active":0,"modes":{"a.md":"live-preview"},"zzz":1}"#;
        let node: Node = serde_json::from_str(future).unwrap();
        assert_eq!(
            node.leaf(1).unwrap().active_mode(),
            Some(TabMode::LivePreview)
        );
    }

    #[test]
    fn per_tab_mode_open_close_rename_semantics() {
        let mut leaf = Leaf::new(1, vec!["a.md".into()]);
        leaf.set_active_mode(TabMode::Source);
        // Append (new tab) records the caller's default mode.
        leaf.open_with("b.md", OpenMode::NewTab, TabMode::Reading);
        assert_eq!(leaf.tab_mode("b.md"), Some(TabMode::Reading));
        assert_eq!(leaf.tab_mode("a.md"), Some(TabMode::Source));
        // Focus existing keeps its mode, ignores the default.
        leaf.open_with("a.md", OpenMode::Current, TabMode::Reading);
        assert_eq!(leaf.active_mode(), Some(TabMode::Source));
        // Replace in place: same tab keeps its mode for the new note.
        leaf.open_with("c.md", OpenMode::Current, TabMode::Reading);
        assert_eq!(leaf.active_tab(), Some("c.md"));
        assert_eq!(leaf.tab_mode("c.md"), Some(TabMode::Source));
        assert_eq!(leaf.tab_mode("a.md"), None);
        // Rename moves the mode key with the tab.
        leaf.rename_tab("c.md", "c2.md");
        assert_eq!(leaf.tab_mode("c2.md"), Some(TabMode::Source));
        // Closing a tab drops its mode; reopening takes the default.
        let pos = leaf.tabs.iter().position(|t| t == "c2.md").unwrap();
        leaf.close_tab(pos);
        assert_eq!(leaf.tab_mode("c2.md"), None);
        leaf.open_with("c2.md", OpenMode::NewTab, TabMode::LivePreview);
        assert_eq!(leaf.tab_mode("c2.md"), Some(TabMode::LivePreview));
        // Reorder keeps modes attached to their tabs.
        leaf.move_tab(0, 1);
        assert_eq!(leaf.tab_mode("b.md"), Some(TabMode::Reading));
        // Pruning removes stale keys from direct tabs.retain sites.
        leaf.tabs.retain(|t| t != "b.md");
        leaf.prune_modes();
        assert_eq!(leaf.tab_mode("b.md"), None);
    }
}

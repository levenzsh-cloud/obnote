//! Workspace layout tree: recursive splits of tab groups (leaves),
//! mirroring Obsidian's WorkspaceSplit / WorkspaceTabs / WorkspaceLeaf model.
//! Serializable so the layout survives restarts (workspace.json).

use serde::{Deserialize, Serialize};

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
}

impl Leaf {
    pub fn new(id: u64, tabs: Vec<String>) -> Self {
        Leaf {
            id,
            tabs,
            active: 0,
            graph: false,
        }
    }

    pub fn active_tab(&self) -> Option<&str> {
        self.tabs.get(self.active).map(|s| s.as_str())
    }

    /// Open `rel` in this leaf: focus existing tab or append a new one.
    pub fn open(&mut self, rel: &str) {
        if let Some(pos) = self.tabs.iter().position(|p| p == rel) {
            self.active = pos;
        } else {
            self.tabs.push(rel.to_string());
            self.active = self.tabs.len() - 1;
        }
        self.graph = false;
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
                let old = std::mem::replace(
                    self,
                    Node::Leaf(Leaf::new(u64::MAX, Vec::new())),
                );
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
                id,
                ratio: r,
                a,
                b,
                ..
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
}

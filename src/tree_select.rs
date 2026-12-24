//! File-tree selection model + drag-move planning (pure, unit-tested).
//!
//! Mirrors Obsidian's file explorer: plain click selects one item
//! (and opens files), Cmd/Ctrl+click toggles, Shift+click selects
//! the visible range from the anchor, arrow keys move a cursor row
//! (Shift extends the range). Dragging selected items onto a folder
//! moves them; illegal targets (itself, its own subtree, the folder
//! it already lives in) are rejected here so the UI only renders
//! the verdict.

use std::collections::HashSet;

use crate::vault::TreeNode;

/// One visible row of the flattened tree (render order).
#[derive(Debug, Clone, PartialEq)]
pub struct TreeRow {
    pub rel: String,
    pub is_dir: bool,
    pub depth: usize,
}

/// Flatten the (already sorted) tree to visible rows, mirroring
/// `render_tree_nodes`: collapsed folders hide their children,
/// attachments hide unless `show_attachments`.
pub fn flatten_visible(
    nodes: &[TreeNode],
    collapsed: &HashSet<String>,
    show_attachments: bool,
) -> Vec<TreeRow> {
    fn walk(
        nodes: &[TreeNode],
        depth: usize,
        collapsed: &HashSet<String>,
        show_attachments: bool,
        out: &mut Vec<TreeRow>,
    ) {
        for node in nodes {
            if node.is_dir {
                out.push(TreeRow {
                    rel: node.rel_path.clone(),
                    is_dir: true,
                    depth,
                });
                if !collapsed.contains(&node.rel_path) {
                    walk(&node.children, depth + 1, collapsed, show_attachments, out);
                }
            } else {
                let is_note = node.rel_path.ends_with(".md");
                let is_base = node.rel_path.ends_with(".base");
                if !is_note && !is_base && !show_attachments {
                    continue;
                }
                out.push(TreeRow {
                    rel: node.rel_path.clone(),
                    is_dir: false,
                    depth,
                });
            }
        }
    }
    let mut out = Vec::new();
    walk(nodes, 0, collapsed, show_attachments, &mut out);
    out
}

/// Parent folder of a rel path ("" = vault root).
pub fn parent_dir(rel: &str) -> &str {
    match rel.rsplit_once('/') {
        Some((dir, _)) => dir,
        None => "",
    }
}

pub fn base_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

/// True when `rel` is `dir` itself or lives inside it.
pub fn is_within(rel: &str, dir: &str) -> bool {
    !dir.is_empty() && (rel == dir || rel.starts_with(&format!("{dir}/")))
}

/// Selection state: the selected set plus the range anchor and the
/// keyboard cursor row. Anchor/cursor are rel paths so they survive
/// re-sorts and collapse changes; stale entries are pruned against
/// the visible rows (or the whole tree) by the caller.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TreeSelection {
    pub selected: HashSet<String>,
    pub anchor: Option<String>,
    pub cursor: Option<String>,
}

impl TreeSelection {
    pub fn is_selected(&self, rel: &str) -> bool {
        self.selected.contains(rel)
    }

    pub fn len(&self) -> usize {
        self.selected.len()
    }

    pub fn clear(&mut self) {
        self.selected.clear();
        self.anchor = None;
        self.cursor = None;
    }

    /// Plain click / keyboard landing: select exactly `rel`.
    pub fn select_single(&mut self, rel: &str) {
        self.selected.clear();
        self.selected.insert(rel.to_string());
        self.anchor = Some(rel.to_string());
        self.cursor = Some(rel.to_string());
    }

    /// Cmd/Ctrl+click: toggle `rel` in the set. The anchor and
    /// cursor move to `rel` either way (Obsidian), so a following
    /// Shift+click ranges from here.
    pub fn toggle(&mut self, rel: &str) {
        if !self.selected.remove(rel) {
            self.selected.insert(rel.to_string());
        }
        self.anchor = Some(rel.to_string());
        self.cursor = Some(rel.to_string());
    }

    /// Shift+click: replace the selection with the visible range
    /// anchor..=`rel` (either direction). The anchor stays put so
    /// repeated Shift+clicks re-range from the same origin. With no
    /// usable anchor this degrades to a single select.
    pub fn select_range(&mut self, visible: &[TreeRow], rel: &str) {
        let anchor = self.anchor.clone();
        let (Some(a), Some(b)) = (
            anchor
                .as_deref()
                .and_then(|a| visible.iter().position(|r| r.rel == a)),
            visible.iter().position(|r| r.rel == rel),
        ) else {
            self.select_single(rel);
            return;
        };
        let (lo, hi) = (a.min(b), a.max(b));
        self.selected = visible[lo..=hi].iter().map(|r| r.rel.clone()).collect();
        self.cursor = Some(rel.to_string());
    }

    /// Arrow-key move over visible rows. Without `extend` the
    /// selection follows the cursor (single select); with `extend`
    /// (Shift+arrow) the range anchor..=cursor is selected. Returns
    /// the new cursor row index (for scroll-into-view), or None when
    /// there is nowhere to move.
    pub fn move_cursor(&mut self, visible: &[TreeRow], delta: i32, extend: bool) -> Option<usize> {
        if visible.is_empty() {
            return None;
        }
        let cur = self
            .cursor
            .as_deref()
            .and_then(|c| visible.iter().position(|r| r.rel == c));
        let next = match cur {
            Some(i) => (i as i32 + delta).clamp(0, visible.len() as i32 - 1) as usize,
            None if delta >= 0 => 0,
            None => visible.len() - 1,
        };
        let rel = visible[next].rel.clone();
        if extend {
            if self.anchor.is_none() {
                self.anchor = Some(rel.clone());
            }
            self.select_range(visible, &rel);
        } else {
            self.select_single(&rel);
        }
        Some(next)
    }

    /// Drop selected/anchor/cursor entries that no longer exist.
    pub fn retain_existing(&mut self, exists: &dyn Fn(&str) -> bool) {
        self.selected.retain(|rel| exists(rel));
        if self.anchor.as_deref().map(|a| !exists(a)).unwrap_or(false) {
            self.anchor = None;
        }
        if self.cursor.as_deref().map(|c| !exists(c)).unwrap_or(false) {
            self.cursor = None;
        }
    }

    /// Remap rels after a rename/move (prefix-aware for folders).
    pub fn remap_prefix(&mut self, old: &str, new: &str) {
        let remap = |rel: &str| -> String {
            if rel == old {
                new.to_string()
            } else if let Some(rest) = rel.strip_prefix(&format!("{old}/")) {
                format!("{new}/{rest}")
            } else {
                rel.to_string()
            }
        };
        self.selected = self.selected.iter().map(|r| remap(r)).collect();
        self.anchor = self.anchor.as_deref().map(remap);
        self.cursor = self.cursor.as_deref().map(remap);
    }

    /// Selected rels in visible-row order (batch ops run in the
    /// order the user sees them); selected-but-hidden items (inside
    /// a collapsed folder) keep a stable name order at the end.
    pub fn ordered(&self, visible: &[TreeRow]) -> Vec<String> {
        let mut out: Vec<String> = visible
            .iter()
            .filter(|r| self.selected.contains(&r.rel))
            .map(|r| r.rel.clone())
            .collect();
        let mut hidden: Vec<String> = self
            .selected
            .iter()
            .filter(|rel| !out.contains(rel))
            .cloned()
            .collect();
        hidden.sort();
        out.append(&mut hidden);
        out
    }
}

/// Drop sources already covered by a selected ancestor folder, so a
/// batch move/delete never processes a child twice. Input order is
/// preserved for the survivors.
pub fn normalize_sources(sources: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for src in sources {
        if out.iter().any(|kept| is_within(src, kept) && src != kept) {
            continue;
        }
        out.retain(|kept| !(is_within(kept, src) && kept != src));
        if !out.contains(src) {
            out.push(src.clone());
        }
    }
    out
}

/// Why a drop onto `target_dir` is refused (for status feedback).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropReject {
    /// Folder dropped onto itself or into its own subtree.
    IntoOwnSubtree,
    /// Everything already lives in the target folder.
    AlreadyThere,
    /// Two sources would land on the same destination name.
    NameClash,
}

/// Plan moving `sources` into `target_dir` ("" = vault root).
/// Returns (source, destination) pairs for the items that actually
/// move; items already in the target folder are skipped. Refuses
/// the whole drop when any source is the target or an ancestor of
/// it, when nothing would move, or when destinations collide.
pub fn plan_move(
    sources: &[String],
    target_dir: &str,
) -> Result<Vec<(String, String)>, DropReject> {
    let sources = normalize_sources(sources);
    if sources.is_empty() {
        return Err(DropReject::AlreadyThere);
    }
    for src in &sources {
        if is_within(target_dir, src) {
            return Err(DropReject::IntoOwnSubtree);
        }
    }
    let mut moves: Vec<(String, String)> = Vec::new();
    for src in &sources {
        if parent_dir(src) == target_dir {
            continue; // already there: no-op for this item
        }
        let dst = if target_dir.is_empty() {
            base_name(src).to_string()
        } else {
            format!("{target_dir}/{}", base_name(src))
        };
        if moves.iter().any(|(_, d)| d == &dst) {
            return Err(DropReject::NameClash);
        }
        moves.push((src.clone(), dst));
    }
    if moves.is_empty() {
        return Err(DropReject::AlreadyThere);
    }
    Ok(moves)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<TreeRow> {
        // 项目/ (a, b), 知识库/ (c), 根.md — render order.
        vec![
            TreeRow {
                rel: "项目".into(),
                is_dir: true,
                depth: 0,
            },
            TreeRow {
                rel: "项目/a.md".into(),
                is_dir: false,
                depth: 1,
            },
            TreeRow {
                rel: "项目/b.md".into(),
                is_dir: false,
                depth: 1,
            },
            TreeRow {
                rel: "知识库".into(),
                is_dir: true,
                depth: 0,
            },
            TreeRow {
                rel: "知识库/c.md".into(),
                is_dir: false,
                depth: 1,
            },
            TreeRow {
                rel: "根.md".into(),
                is_dir: false,
                depth: 0,
            },
        ]
    }

    #[test]
    fn toggle_adds_and_removes() {
        let mut sel = TreeSelection::default();
        sel.select_single("项目/a.md");
        sel.toggle("项目/b.md");
        assert_eq!(sel.len(), 2);
        assert!(sel.is_selected("项目/a.md") && sel.is_selected("项目/b.md"));
        assert_eq!(sel.anchor.as_deref(), Some("项目/b.md"));
        sel.toggle("项目/a.md");
        assert_eq!(sel.len(), 1);
        assert!(!sel.is_selected("项目/a.md"));
        // Toggling the last one off empties the set but keeps cursor.
        sel.toggle("项目/b.md");
        assert_eq!(sel.len(), 0);
        assert_eq!(sel.cursor.as_deref(), Some("项目/b.md"));
    }

    #[test]
    fn range_select_both_directions_anchor_stays() {
        let visible = rows();
        let mut sel = TreeSelection::default();
        sel.select_single("项目/b.md");
        sel.select_range(&visible, "根.md");
        assert_eq!(
            sel.ordered(&visible),
            vec!["项目/b.md", "知识库", "知识库/c.md", "根.md"]
        );
        assert_eq!(sel.anchor.as_deref(), Some("项目/b.md"));
        assert_eq!(sel.cursor.as_deref(), Some("根.md"));
        // Re-range upwards from the same anchor.
        sel.select_range(&visible, "项目");
        assert_eq!(
            sel.ordered(&visible),
            vec!["项目", "项目/a.md", "项目/b.md"]
        );
        // No anchor: degrades to single select.
        let mut sel = TreeSelection::default();
        sel.select_range(&visible, "根.md");
        assert_eq!(sel.ordered(&visible), vec!["根.md"]);
        // Anchor hidden by collapse: also single.
        let mut sel = TreeSelection::default();
        sel.select_single("项目/a.md");
        let collapsed: HashSet<String> = ["项目".to_string()].into_iter().collect();
        let tree = vec![TreeNode {
            name: "项目".into(),
            rel_path: "项目".into(),
            is_dir: true,
            children: vec![TreeNode {
                name: "a.md".into(),
                rel_path: "项目/a.md".into(),
                is_dir: false,
                children: vec![],
            }],
        }];
        let visible2 = flatten_visible(&tree, &collapsed, true);
        sel.select_range(&visible2, "项目");
        assert_eq!(sel.ordered(&visible2), vec!["项目"]);
    }

    #[test]
    fn keyboard_cursor_moves_and_extends() {
        let visible = rows();
        let mut sel = TreeSelection::default();
        // No cursor: Down lands on the first row, Up on the last.
        assert_eq!(sel.move_cursor(&visible, 1, false), Some(0));
        assert_eq!(sel.cursor.as_deref(), Some("项目"));
        assert_eq!(sel.move_cursor(&visible, 1, false), Some(1));
        assert_eq!(sel.ordered(&visible), vec!["项目/a.md"]);
        // Shift+Down extends from the anchor.
        assert_eq!(sel.move_cursor(&visible, 1, true), Some(2));
        assert_eq!(sel.ordered(&visible), vec!["项目/a.md", "项目/b.md"]);
        assert_eq!(sel.move_cursor(&visible, 1, true), Some(3));
        assert_eq!(sel.len(), 3);
        // Shift+Up shrinks back toward the anchor.
        sel.move_cursor(&visible, -1, true);
        assert_eq!(sel.ordered(&visible), vec!["项目/a.md", "项目/b.md"]);
        // Clamps at both ends.
        sel.select_single("根.md");
        assert_eq!(sel.move_cursor(&visible, 1, false), Some(5));
        sel.select_single("项目");
        assert_eq!(sel.move_cursor(&visible, -1, false), Some(0));
        // Empty tree: nowhere to move.
        assert_eq!(sel.move_cursor(&[], 1, false), None);
    }

    #[test]
    fn flatten_respects_collapse_and_attachments() {
        let tree = vec![
            TreeNode {
                name: "项目".into(),
                rel_path: "项目".into(),
                is_dir: true,
                children: vec![
                    TreeNode {
                        name: "a.md".into(),
                        rel_path: "项目/a.md".into(),
                        is_dir: false,
                        children: vec![],
                    },
                    TreeNode {
                        name: "图.png".into(),
                        rel_path: "项目/图.png".into(),
                        is_dir: false,
                        children: vec![],
                    },
                ],
            },
            TreeNode {
                name: "根.md".into(),
                rel_path: "根.md".into(),
                is_dir: false,
                children: vec![],
            },
        ];
        let none: HashSet<String> = HashSet::new();
        let all = flatten_visible(&tree, &none, true);
        assert_eq!(all.len(), 4);
        assert_eq!(all[1].depth, 1);
        let no_att = flatten_visible(&tree, &none, false);
        assert_eq!(no_att.len(), 3);
        let collapsed: HashSet<String> = ["项目".to_string()].into_iter().collect();
        let folded = flatten_visible(&tree, &collapsed, true);
        assert_eq!(
            folded.iter().map(|r| r.rel.as_str()).collect::<Vec<_>>(),
            vec!["项目", "根.md"]
        );
    }

    #[test]
    fn plan_move_legality() {
        let src = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // Plain file into a folder / to root.
        assert_eq!(
            plan_move(&src(&["项目/a.md"]), "知识库").unwrap(),
            vec![("项目/a.md".to_string(), "知识库/a.md".to_string())]
        );
        assert_eq!(
            plan_move(&src(&["项目/a.md"]), "").unwrap(),
            vec![("项目/a.md".to_string(), "a.md".to_string())]
        );
        // Folder into another folder.
        assert_eq!(
            plan_move(&src(&["项目"]), "知识库").unwrap(),
            vec![("项目".to_string(), "知识库/项目".to_string())]
        );
        // Onto itself / into own subtree: refused.
        assert_eq!(
            plan_move(&src(&["项目"]), "项目"),
            Err(DropReject::IntoOwnSubtree)
        );
        assert_eq!(
            plan_move(&src(&["项目"]), "项目/子"),
            Err(DropReject::IntoOwnSubtree)
        );
        // Already in the target folder (incl. root): no-op refused.
        assert_eq!(
            plan_move(&src(&["项目/a.md"]), "项目"),
            Err(DropReject::AlreadyThere)
        );
        assert_eq!(
            plan_move(&src(&["根.md"]), ""),
            Err(DropReject::AlreadyThere)
        );
        // Mixed batch: the already-there item is skipped, rest move.
        assert_eq!(
            plan_move(&src(&["项目/a.md", "根.md"]), "项目").unwrap(),
            vec![("根.md".to_string(), "项目/根.md".to_string())]
        );
        // Same basename from two folders clashes.
        assert_eq!(
            plan_move(&src(&["项目/a.md", "知识库/a.md"]), "日记"),
            Err(DropReject::NameClash)
        );
        // Folder + its own child selected: child is subsumed.
        assert_eq!(
            plan_move(&src(&["项目", "项目/a.md"]), "知识库").unwrap(),
            vec![("项目".to_string(), "知识库/项目".to_string())]
        );
        assert_eq!(
            normalize_sources(&src(&["项目/a.md", "项目"])),
            vec!["项目".to_string()]
        );
    }

    #[test]
    fn selection_remap_and_retain() {
        let mut sel = TreeSelection::default();
        sel.select_single("项目/a.md");
        sel.toggle("项目");
        sel.remap_prefix("项目", "知识库/项目");
        assert!(sel.is_selected("知识库/项目/a.md"));
        assert!(sel.is_selected("知识库/项目"));
        assert_eq!(sel.anchor.as_deref(), Some("知识库/项目"));
        sel.retain_existing(&|rel| rel != "知识库/项目");
        assert_eq!(sel.len(), 1);
        assert_eq!(sel.anchor, None);
    }
}

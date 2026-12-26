//! AppView: editor (split from main.rs, mechanical move).

use crate::*;

impl AppView {
    /// Settings default as a TabMode (new tabs start here).
    pub(crate) fn default_tab_mode(&self) -> TabMode {
        match self.core.settings.default_mode {
            DefaultMode::Reading => TabMode::Reading,
            DefaultMode::LivePreview => TabMode::LivePreview,
            DefaultMode::Source => TabMode::Source,
        }
    }

    /// Mode of the leaf's active tab; tabs without a recorded mode
    /// (legacy workspace, restored tabs) use the settings default.
    pub(crate) fn mode_of(&self, leaf_id: u64) -> EditorMode {
        self.space
            .layout
            .leaf(leaf_id)
            .and_then(|leaf| leaf.active_mode())
            .map(editor_mode_of)
            .unwrap_or_else(|| editor_mode_of(self.default_tab_mode()))
    }

    /// Set the active tab's mode (per-tab) and persist immediately
    /// so a restart restores exactly this tab's mode.
    pub(crate) fn set_mode(&mut self, leaf_id: u64, mode: EditorMode) {
        if mode == EditorMode::Reading {
            self.save_leaf(leaf_id);
        }
        if let Some(leaf) = self.space.layout.leaf_mut(leaf_id) {
            leaf.set_active_mode(tab_mode_of(mode));
            if mode != EditorMode::Reading {
                leaf.graph = false;
            }
        }
        self.persist_workspace();
    }

    pub(crate) fn toggle_edit(&mut self) {
        let next = match self.mode_of(self.space.focused_leaf) {
            EditorMode::Reading => EditorMode::LivePreview,
            _ => EditorMode::Reading,
        };
        self.set_mode(self.space.focused_leaf, next);
    }

    pub(crate) fn ensure_editor(&mut self, leaf_id: u64, rel: &str) {
        if !rel.ends_with(".md") {
            return; // .xml/.base/.canvas 等有各自的叶，文本编辑器不接
        }
        if !self.edit.editors.contains_key(&(leaf_id, rel.to_string())) {
            let content = self
                .core
                .index
                .note(rel)
                .and_then(|n| n.content.clone())
                .or_else(|| {
                    // Stub (index still building) or oversized note:
                    // read the body from disk on open.
                    std::fs::read_to_string(self.core.index.root.join(rel)).ok()
                })
                .unwrap_or_default();
            // Drop persisted fold headers that no longer name a
            // foldable line in the current text.
            if let Some(set) = self.edit.folds.get_mut(rel) {
                if fold::prune_stale(&content, set) {
                    self.save_folds();
                }
            }
            self.edit
                .editors
                .insert((leaf_id, rel.to_string()), EditorState::new(content));
        }
    }

    pub(crate) fn focused_editor(&mut self) -> Option<(&mut EditorState, String)> {
        let rel = self.active_rel()?;
        if is_empty_tab(&rel) || rel.starts_with("plugin:") || !rel.ends_with(".md") {
            return None;
        }
        let leaf = self.space.focused_leaf;
        self.ensure_editor(leaf, &rel);
        let ed = self.edit.editors.get_mut(&(leaf, rel.clone()))?;
        Some((ed, rel))
    }

    /// After a buffer change in the focused leaf: sync other leaves
    /// showing the same note and schedule debounced autosave; the
    /// resident index updates incrementally at save time (not per
    /// keystroke). Composition (marked text) never autosaves.
    pub(crate) fn after_edit(&mut self, cx: &mut Context<Self>) {
        let Some(rel) = self.active_rel() else { return };
        let leaf = self.space.focused_leaf;
        self.edit.caret_follow.insert(leaf);
        let Some(ed) = self.edit.editors.get(&(leaf, rel.clone())) else {
            return;
        };
        if !self
            .edit
            .editors
            .keys()
            .any(|(l, r)| r == &rel && *l != leaf)
        {
            return;
        }
        let text = ed.text.clone();
        let composing = ed.is_composing();
        for ((l, r), other) in self.edit.editors.iter_mut() {
            if *r == rel && *l != leaf {
                other.text = text.clone();
                other.clamp_cursors();
            }
        }
        self.reset_blink();
        if !composing {
            self.schedule_autosave(cx);
        }
        cx.notify();
    }

    pub(crate) fn schedule_autosave(&mut self, cx: &mut Context<Self>) {
        self.core.save_gen += 1;
        let gen = self.core.save_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(800))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.core.save_gen == gen {
                    this.save_all_dirty();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn save_leaf(&mut self, leaf_id: u64) {
        let rels: Vec<String> = self
            .edit
            .editors
            .keys()
            .filter(|(l, _)| *l == leaf_id)
            .map(|(_, r)| r.clone())
            .collect();
        for rel in rels {
            self.save_rel(&rel);
        }
    }

    pub(crate) fn save_all_dirty(&mut self) {
        let rels: Vec<String> = self
            .edit
            .editors
            .iter()
            .filter(|(_, e)| e.dirty && !e.is_composing())
            .map(|((_, r), _)| r.clone())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        for rel in rels {
            self.save_rel(&rel);
        }
    }

    pub(crate) fn save_rel(&mut self, rel: &str) {
        if is_empty_tab(rel) || rel.starts_with("plugin:") {
            return;
        }
        if rel.ends_with(".xml") {
            self.qdoc_save(rel);
            return;
        }
        // A pending external-change conflict (or external deletion)
        // blocks autosave: the banner choice decides what lands on
        // disk, never a silent overwrite/recreate.
        if self.sync.conflicts.contains_key(rel) || self.sync.deleted_open.contains(rel) {
            return;
        }
        let root = self.core.index.root.clone();
        let result = {
            let Some(text) = self
                .edit
                .editors
                .iter()
                .find(|((_, r), e)| r == rel && e.dirty)
                .map(|(_, e)| e.text.as_str())
            else {
                return;
            };
            let result = vaultfs::atomic_write(&root, rel, text.as_bytes());
            if result.is_ok() {
                self.sync.self_writes.insert(
                    rel.to_string(),
                    (vaultfs::content_hash(text.as_bytes()), Instant::now()),
                );
                self.core.index.upsert_content(rel, text);
            }
            result
        };
        match result {
            Ok(()) => {
                self.sync.deleted_open.remove(rel);
                for ((_, r), e) in self.edit.editors.iter_mut() {
                    if r == rel {
                        e.dirty = false;
                    }
                }
                self.core.status_msg = format!("已保存 {rel}");
                self.emit_plugin_event("noteChanged", serde_json::json!({"path": rel}));
            }
            Err(err) => {
                self.core.status_msg = format!("保存失败 {rel}：{err}");
            }
        }
    }

    /// Caret position in window coordinates from the layout cache.
    pub(crate) fn caret_point(&self, leaf_id: u64, offset: usize) -> Option<(f32, f32, f32)> {
        let layouts = self.edit.editor_layouts.borrow();
        let layout = layouts.get(&leaf_id)?;
        let scroll_y = self
            .edit
            .editor_scrolls
            .get(&leaf_id)
            .map(|h| f32::from(h.offset().y))
            .unwrap_or(0.);
        // Binary search: last line whose src_start <= offset.
        let lines = layout.lines.borrow();
        let idx = lines
            .partition_point(|line| line.src_start <= offset)
            .saturating_sub(1);
        if let Some(line) = lines.get(idx) {
            if offset >= line.src_start && offset <= line.src_end {
                let rel = offset - line.src_start;
                let display = line
                    .map
                    .iter()
                    .position(|&s| s >= rel)
                    .unwrap_or_else(|| line.wrapped.text.len());
                let pos = line.wrapped.position_for_index(display, px(line.lh))?;
                return Some((
                    layout.content_x + f32::from(pos.x),
                    layout.content_y + line.y + f32::from(pos.y) + scroll_y,
                    line.lh,
                ));
            }
        }
        None
    }

    /// Window point -> source offset via the layout cache.
    pub(crate) fn offset_for_point(&self, leaf_id: u64, x: f32, y: f32) -> Option<usize> {
        let layouts = self.edit.editor_layouts.borrow();
        let layout = layouts.get(&leaf_id)?;
        let scroll_y = self
            .edit
            .editor_scrolls
            .get(&leaf_id)
            .map(|h| f32::from(h.offset().y))
            .unwrap_or(0.);
        let local_y = y - layout.content_y - scroll_y;
        let local_x = x - layout.content_x;
        // Binary search: first line whose bottom is below local_y
        // (bottoms are non-decreasing; widget-covered rows=0 lines
        // share the widget top).
        let lines = layout.lines.borrow();
        let idx = lines.partition_point(|line| line.y + line.rows as f32 * line.lh <= local_y);
        let chosen = lines.get(idx).or_else(|| lines.last())?;
        let within_y = (local_y - chosen.y).max(0.);
        let idx = match chosen
            .wrapped
            .closest_index_for_position(point(px(local_x.max(0.)), px(within_y)), px(chosen.lh))
        {
            Ok(i) | Err(i) => i,
        };
        let rel = chosen
            .map
            .get(idx.min(chosen.map.len().saturating_sub(1)))
            .copied()
            .unwrap_or(0);
        Some(chosen.src_start + rel)
    }

    /// Visual-row caret movement (up/down/page) using shaped layouts.
    pub(crate) fn move_visual(&mut self, rows: i32, extend: bool) {
        let leaf = self.space.focused_leaf;
        let Some((ed, _)) = self.focused_editor() else {
            return;
        };
        let cursors: Vec<(usize, usize)> = std::iter::once((ed.anchor, ed.head))
            .chain(ed.extra.iter().copied())
            .collect();
        if cursors.len() == 1 {
            let head = ed.head;
            let Some((cx, cy, lh)) = self.caret_point(leaf, head) else {
                return;
            };
            let goal = self.edit.goal_x.unwrap_or(cx);
            self.edit.goal_x = Some(goal);
            let target_y = cy + rows as f32 * lh + lh / 2.;
            if let Some(offset) = self.offset_for_point(leaf, goal, target_y) {
                if let Some((ed, _)) = self.focused_editor() {
                    ed.set_caret(offset, extend);
                }
            }
            return;
        }
        // Multi-cursor: each cursor moves by visual rows from its
        // own column (no shared goal column), then collisions merge.
        // Hidden (folded) lines have no layout info, so movement
        // lands on visible lines only.
        let mut moved: Vec<(usize, usize)> = Vec::new();
        for (anchor, head) in cursors {
            let target = self.caret_point(leaf, head).and_then(|(cx, cy, lh)| {
                self.offset_for_point(leaf, cx, cy + rows as f32 * lh + lh / 2.)
            });
            match target {
                Some(offset) if extend => moved.push((anchor, offset)),
                Some(offset) => moved.push((offset, offset)),
                None => moved.push((anchor, head)),
            }
        }
        if let Some((ed, _)) = self.focused_editor() {
            ed.set_cursors(moved);
        }
    }
}

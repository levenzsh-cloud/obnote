//! AppView: tree (split from main.rs, mechanical move).

use crate::*;

impl AppView {
    /// Visible tree rows in render order (selection/keyboard model).
    pub(crate) fn visible_tree_rows(&self) -> Vec<tree_select::TreeRow> {
        let sorted = sort_tree(
            &self.core.index.tree,
            self.sidebar.sort_by_mtime,
            &self.core.index,
        );
        tree_select::flatten_visible(
            &sorted,
            &self.sidebar.collapsed_dirs,
            self.core.settings.show_attachments,
        )
    }

    pub(crate) fn focus_tree(&mut self) {
        self.sidebar.tree_focused = true;
        self.sidebar.tree_focused_at = Instant::now();
    }

    /// File-tree click semantics (Obsidian): plain click selects one
    /// item and opens files / toggles folders; Cmd/Ctrl+click
    /// toggles multi-selection without opening; Shift+click selects
    /// the visible range from the anchor. (Ctrl/Cmd+click no longer
    /// opens a new tab from the tree — middle click still does.)
    pub(crate) fn tree_click(&mut self, rel: &str, is_dir: bool, secondary: bool, shift: bool) {
        if self.sidebar.suppress_tree_click {
            self.sidebar.suppress_tree_click = false;
            return;
        }
        if self
            .sidebar
            .tree_rename
            .as_ref()
            .map(|r| r.rel == rel)
            .unwrap_or(false)
        {
            return;
        }
        self.clear_active_input();
        if shift {
            let rows = self.visible_tree_rows();
            self.sidebar.tree_sel.select_range(&rows, rel);
            self.focus_tree();
        } else if secondary {
            self.sidebar.tree_sel.toggle(rel);
            self.focus_tree();
        } else if is_dir {
            self.sidebar.tree_sel.select_single(rel);
            if !self.sidebar.collapsed_dirs.remove(rel) {
                self.sidebar.collapsed_dirs.insert(rel.to_string());
            }
            self.focus_tree();
            self.persist_workspace();
        } else {
            self.sidebar.tree_sel.select_single(rel);
            // Opening hands the keyboard to the editor (Obsidian);
            // selection/anchor stay for a later Shift+click.
            self.sidebar.tree_focused = false;
            self.open_note(rel);
        }
    }

    /// Right-click: an unselected item becomes the single selection
    /// first (Obsidian); a multi-selection gets the batch menu.
    pub(crate) fn tree_right_click(&mut self, rel: String, is_dir: bool, x: f32, y: f32) {
        if !self.sidebar.tree_sel.is_selected(&rel) {
            self.sidebar.tree_sel.select_single(&rel);
        }
        self.focus_tree();
        if self.sidebar.tree_sel.len() > 1 {
            self.tree_selection_menu(x, y);
        } else {
            self.file_context_menu(rel, is_dir, x, y);
        }
    }

    /// "移动到…" submenu: vault root + every folder, illegal
    /// destinations disabled (itself/subtree/already there).
    pub(crate) fn move_to_items(
        &self,
        sources: &[String],
        actions: &mut HashMap<String, MenuAction>,
    ) -> Vec<menu::MenuItem> {
        use menu::MenuItem as M;
        let mut dirs = Vec::new();
        collect_dirs(&self.core.index.tree, &mut dirs);
        dirs.sort();
        let mut targets: Vec<(String, String)> = vec![(String::new(), "Vault 根目录".to_string())];
        for dir in dirs.iter().take(24) {
            targets.push((dir.clone(), dir.clone()));
        }
        let mut items = Vec::new();
        for (i, (target, label)) in targets.into_iter().enumerate() {
            let id = format!("move-to-{i}");
            let legal = tree_select::plan_move(sources, &target).is_ok();
            actions.insert(id.clone(), MenuAction::MoveTreeItems { target });
            let item = M::new(&id, &label).icon("folder");
            items.push(if legal { item } else { item.disabled() });
        }
        if dirs.len() > 24 {
            items.push(
                M::new(
                    "move-to-more",
                    &format!("…共 {} 个文件夹（拖拽移动其余）", dirs.len()),
                )
                .icon("folder")
                .disabled(),
            );
        }
        items
    }

    /// Batch menu for a multi-selection.
    pub(crate) fn tree_selection_menu(&mut self, x: f32, y: f32) {
        use menu::MenuItem as M;
        let rows = self.visible_tree_rows();
        let sources = self.sidebar.tree_sel.ordered(&rows);
        let n = sources.len();
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        let move_items = self.move_to_items(&sources, &mut a);
        a.insert("delete-sel".into(), MenuAction::DeleteTreeSelection);
        let items = vec![
            M::new("sel-count", &format!("已选 {n} 项"))
                .icon("list-checks")
                .disabled(),
            M::new("move-to", "移动到…")
                .icon("folder-open")
                .submenu(move_items),
            M::new("delete-sel", &format!("删除 {n} 项"))
                .icon("trash")
                .sep()
                .danger()
                .shortcut("Delete"),
        ];
        self.open_menu(x, y, items, a);
    }

    /// Confirm + batch-delete the current selection (or cursor).
    pub(crate) fn confirm_delete_tree_selection(&mut self) {
        let rows = self.visible_tree_rows();
        let mut sources = self.sidebar.tree_sel.ordered(&rows);
        if sources.is_empty() {
            if let Some(cursor) = self.sidebar.tree_sel.cursor.clone() {
                sources.push(cursor);
            }
        }
        if sources.is_empty() {
            return;
        }
        let items: Vec<(String, bool)> = tree_select::normalize_sources(&sources)
            .into_iter()
            .map(|rel| {
                let is_dir = self.core.index.dirs.contains(&rel);
                (rel, is_dir)
            })
            .collect();
        let notes: usize = items
            .iter()
            .map(|(rel, is_dir)| {
                if *is_dir {
                    self.core
                        .index
                        .entries
                        .keys()
                        .filter(|k| k.starts_with(&format!("{rel}/")))
                        .count()
                } else if rel.ends_with(".md") {
                    1
                } else {
                    0
                }
            })
            .sum();
        let names: Vec<String> = items
            .iter()
            .take(3)
            .map(|(rel, _)| tree_select::base_name(rel).to_string())
            .collect();
        let mut body = format!(
            "{} 项（{}）将移入 Vault 的 .trash，可手动恢复。",
            items.len(),
            names.join("、")
        );
        if items.len() > 3 {
            body = format!(
                "{} 项（{} 等）将移入 Vault 的 .trash，可手动恢复。",
                items.len(),
                names.join("、")
            );
        }
        if notes > 0 {
            body.push_str(&format!("其中包含 {notes} 篇笔记。"));
        }
        self.overlays.confirm = Some(ConfirmState {
            title: "删除所选项？".into(),
            body,
            confirm_label: "移入 .trash".into(),
            action: ConfirmAction::DeleteTreeItems(items),
        });
    }

    pub(crate) fn delete_tree_items(&mut self, items: Vec<(String, bool)>) {
        let n = items.len();
        for (rel, is_dir) in &items {
            if *is_dir {
                self.delete_folder(rel);
            } else {
                self.delete_note(rel);
            }
        }
        self.sidebar.tree_sel.clear();
        self.core.status_msg = format!("已将 {n} 项移入 .trash");
        self.persist_workspace();
    }

    /// Move tree items into `target_dir` (drag-drop / 移动到…).
    /// Reuses the rename machinery: index prefix remap, tab/editor/
    /// history/bookmark refs, and inbound-link rewriting.
    pub(crate) fn move_tree_items(&mut self, sources: &[String], target_dir: &str) {
        let moves = match tree_select::plan_move(sources, target_dir) {
            Ok(moves) => moves,
            Err(tree_select::DropReject::IntoOwnSubtree) => {
                self.core.status_msg = "不能移动到自身或其子文件夹".into();
                return;
            }
            Err(tree_select::DropReject::AlreadyThere) => {
                self.core.status_msg = "已在该文件夹中".into();
                return;
            }
            Err(tree_select::DropReject::NameClash) => {
                self.core.status_msg = "所选项中有同名文件，不能一起移动".into();
                return;
            }
        };
        let mut pairs: Vec<(String, String)> = Vec::new();
        let mut moved = 0usize;
        let mut failures: Vec<String> = Vec::new();
        for (src, dst) in &moves {
            if self.core.index.root.join(dst).exists() {
                failures.push(format!("已存在 {dst}"));
                continue;
            }
            let is_dir = self.core.index.dirs.contains(src);
            // Flush unsaved edits of everything being moved.
            if is_dir {
                let inside: Vec<String> = self
                    .core
                    .index
                    .entries
                    .keys()
                    .filter(|k| k.starts_with(&format!("{src}/")))
                    .cloned()
                    .collect();
                for rel in &inside {
                    self.save_rel(rel);
                }
            } else {
                self.save_rel(src);
            }
            if let Err(err) = vaultfs::rename(&self.core.index.root, src, dst) {
                failures.push(err);
                continue;
            }
            if is_dir {
                pairs.extend(self.core.index.rename_prefix(src, dst));
                self.sidebar.collapsed_dirs = self
                    .sidebar
                    .collapsed_dirs
                    .iter()
                    .map(|d| {
                        if d == src {
                            dst.clone()
                        } else if let Some(rest) = d.strip_prefix(&format!("{src}/")) {
                            format!("{dst}/{rest}")
                        } else {
                            d.clone()
                        }
                    })
                    .collect();
            } else if self.core.index.entries.contains_key(src) {
                self.core.index.remove(src);
                self.core.index.upsert_from_disk(dst);
                pairs.push((src.clone(), dst.clone()));
            } else {
                // Attachment / .base: remap the index lists.
                self.core.index.rename_prefix(src, dst);
            }
            self.sidebar.tree_sel.remap_prefix(src, dst);
            moved += 1;
        }
        if moved == 0 {
            self.core.status_msg = failures
                .first()
                .cloned()
                .unwrap_or_else(|| "移动失败".into());
            return;
        }
        self.apply_renamed_pairs(&pairs);
        let rewritten = self.rewrite_links_for_pairs(&pairs);
        // Reveal the destination folder.
        if !target_dir.is_empty() {
            self.sidebar.collapsed_dirs.remove(target_dir);
            self.expand_tree_ancestors(&format!("{target_dir}/x"));
        }
        self.focus_tree();
        self.core.status_msg = if failures.is_empty() {
            if rewritten > 0 {
                format!("已移动 {moved} 项，更新 {rewritten} 篇笔记中的链接")
            } else {
                format!("已移动 {moved} 项")
            }
        } else {
            format!(
                "已移动 {moved} 项，{} 项失败：{}",
                failures.len(),
                failures[0]
            )
        };
        self.persist_workspace();
    }

    /// Keyboard model while the tree is focused: arrows move the
    /// cursor (Shift extends), Left/Right collapse/expand or jump
    /// to parent/child, Enter opens (Cmd/Ctrl+Enter new tab), F2
    /// renames, Delete batch-deletes with confirmation, Esc hands
    /// the keyboard back to the editor.
    pub(crate) fn tree_key(&mut self, key: &str, secondary: bool, shift: bool, alt: bool) -> bool {
        let rows = self.visible_tree_rows();
        match key {
            "up" | "down" if !secondary && !alt => {
                let delta = if key == "down" { 1 } else { -1 };
                if let Some(idx) = self.sidebar.tree_sel.move_cursor(&rows, delta, shift) {
                    self.sidebar.tree_scroll.scroll_to_item(idx);
                }
                true
            }
            "home" | "end" if !secondary && !alt => {
                if let Some(row) = if key == "home" {
                    rows.first()
                } else {
                    rows.last()
                } {
                    let rel = row.rel.clone();
                    if shift {
                        self.sidebar.tree_sel.select_range(&rows, &rel);
                    } else {
                        self.sidebar.tree_sel.select_single(&rel);
                    }
                    let idx = rows.iter().position(|r| r.rel == rel).unwrap_or(0);
                    self.sidebar.tree_scroll.scroll_to_item(idx);
                }
                true
            }
            "left" | "right" if !secondary && !alt && !shift => {
                let Some(cursor) = self.sidebar.tree_sel.cursor.clone() else {
                    return true;
                };
                let Some(row) = rows.iter().find(|r| r.rel == cursor).cloned() else {
                    return true;
                };
                if key == "right" {
                    if row.is_dir && self.sidebar.collapsed_dirs.contains(&cursor) {
                        self.sidebar.collapsed_dirs.remove(&cursor);
                        self.persist_workspace();
                    } else if row.is_dir {
                        // Already expanded: step into first child.
                        if let Some(idx) = self.sidebar.tree_sel.move_cursor(&rows, 1, false) {
                            self.sidebar.tree_scroll.scroll_to_item(idx);
                        }
                    }
                } else if row.is_dir && !self.sidebar.collapsed_dirs.contains(&cursor) {
                    self.sidebar.collapsed_dirs.insert(cursor);
                    self.persist_workspace();
                } else {
                    // Jump to the parent folder row.
                    let parent = tree_select::parent_dir(&cursor).to_string();
                    if !parent.is_empty() {
                        self.sidebar.tree_sel.select_single(&parent);
                        if let Some(idx) = rows.iter().position(|r| r.rel == parent) {
                            self.sidebar.tree_scroll.scroll_to_item(idx);
                        }
                    }
                }
                true
            }
            "enter" if !alt => {
                let Some(cursor) = self.sidebar.tree_sel.cursor.clone() else {
                    return true;
                };
                let is_dir = self.core.index.dirs.contains(&cursor);
                if is_dir {
                    if !self.sidebar.collapsed_dirs.remove(&cursor) {
                        self.sidebar.collapsed_dirs.insert(cursor);
                    }
                    self.persist_workspace();
                } else if secondary {
                    self.open_note_new_tab(&cursor);
                } else {
                    // Keep tree focus so navigation can continue;
                    // Esc or clicking the editor hands keys back.
                    self.open_note(&cursor);
                    self.focus_tree();
                }
                true
            }
            "f2" if !secondary && !alt => {
                if let Some(cursor) = self.sidebar.tree_sel.cursor.clone() {
                    let is_dir = self.core.index.dirs.contains(&cursor);
                    if is_dir || cursor.ends_with(".md") {
                        self.start_tree_rename(cursor, is_dir);
                    } else {
                        self.core.status_msg = "该文件类型不支持行内重命名".into();
                    }
                }
                true
            }
            "delete" if !alt => {
                self.confirm_delete_tree_selection();
                true
            }
            "backspace" if secondary => {
                self.confirm_delete_tree_selection();
                true
            }
            "escape" => {
                self.sidebar.tree_focused = false;
                true
            }
            _ => false,
        }
    }

    /// Right-click on blank file-tree area.
    pub(crate) fn tree_blank_menu(&mut self, x: f32, y: f32) {
        use menu::MenuItem as M;
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        a.insert("new-note".into(), MenuAction::TreeNewNote);
        a.insert("new-folder".into(), MenuAction::TreeNewFolder);
        a.insert("new-qbase".into(), MenuAction::TreeNewQBase);
        a.insert("new-qdoc".into(), MenuAction::TreeNewQDoc);
        let items = vec![
            M::new("new-note", "新建笔记").icon("pen-line"),
            M::new("new-folder", "新建文件夹").icon("folder-plus"),
            M::new("new-qbase", "新建多维表").icon("table"),
            M::new("new-qdoc", "新建富文档（块编辑器）").icon("layout-grid"),
        ];
        self.open_menu(x, y, items, a);
    }
}

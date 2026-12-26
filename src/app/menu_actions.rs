//! AppView: menu_actions (split from main.rs, mechanical move).

use crate::*;

impl AppView {
    /// Reading-mode right-click: copy / select all (basic selection).
    pub(crate) fn reading_context_menu(&mut self, x: f32, y: f32) {
        use menu::MenuItem as M;
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        a.insert("copy".into(), MenuAction::ReadingCopy);
        a.insert("select-all".into(), MenuAction::ReadingSelectAll);
        let has_sel = self
            .edit
            .reading_sel
            .as_ref()
            .map(|sel| reading::is_dragged(sel.anchor, sel.head))
            .unwrap_or(false);
        let copy = M::new("copy", "复制")
            .icon("copy")
            .icon("copy")
            .shortcut(&mod_hint("C"));
        let items = vec![
            if has_sel { copy } else { copy.disabled() },
            M::new("select-all", "全选")
                .icon("list-checks")
                .icon("list-checks")
                .shortcut(&mod_hint("A")),
        ];
        self.open_menu(x, y, items, a);
    }

    pub(crate) fn editor_context_menu(&mut self, x: f32, y: f32) {
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        use menu::MenuItem as M;
        for (id, action) in [
            ("cut", MenuAction::EditorCut),
            ("copy", MenuAction::EditorCopy),
            ("paste", MenuAction::EditorPaste),
            ("select-all", MenuAction::EditorSelectAll),
            ("bold", MenuAction::EditorBold),
            ("italic", MenuAction::EditorItalic),
            ("insert-link", MenuAction::EditorInsertLink),
            (
                "ai-rewrite",
                MenuAction::AiInline {
                    action: "rewrite".into(),
                },
            ),
            (
                "ai-continue",
                MenuAction::AiInline {
                    action: "continue".into(),
                },
            ),
            (
                "ai-summarize",
                MenuAction::AiInline {
                    action: "summarize".into(),
                },
            ),
            (
                "ai-translate",
                MenuAction::AiInline {
                    action: "translate".into(),
                },
            ),
        ] {
            a.insert(id.to_string(), action);
        }
        let mut items = vec![
            M::new("cut", "剪切")
                .icon("scissors")
                .shortcut(&mod_hint("X")),
            M::new("copy", "复制").icon("copy").shortcut(&mod_hint("C")),
            M::new("paste", "粘贴")
                .icon("clipboard-paste")
                .shortcut(&mod_hint("V")),
            M::new("select-all", "全选")
                .icon("list-checks")
                .sep()
                .shortcut(&mod_hint("A")),
            M::new("bold", "粗体")
                .icon("bold")
                .sep()
                .shortcut(&mod_hint("B")),
            M::new("italic", "斜体")
                .icon("italic")
                .shortcut(&mod_hint("I")),
            M::new("insert-link", "插入链接")
                .icon("link")
                .shortcut(&self.hotkey_label("insert-link")),
            M::new("ai", "AI").icon("sparkles").sep().submenu(vec![
                M::new("ai-rewrite", "AI 改写").icon("pen-line"),
                M::new("ai-continue", "AI 续写").icon("pen"),
                M::new("ai-summarize", "AI 总结").icon("list"),
                M::new("ai-translate", "AI 翻译").icon("type"),
            ]),
        ];
        let defs = self.core.registry.editor_menu.clone();
        let (path, selection) = match self.active_rel() {
            Some(rel) => {
                let leaf = self.space.focused_leaf;
                let selection = self
                    .edit
                    .editors
                    .get(&(leaf, rel.clone()))
                    .map(|ed| ed.selected_text().to_string())
                    .unwrap_or_default();
                (rel, selection)
            }
            None => (String::new(), String::new()),
        };
        self.append_plugin_menu_items(
            &defs,
            serde_json::json!({"path": path, "selection": selection}),
            &mut items,
            &mut a,
        );
        self.open_menu(x, y, items, a);
    }

    pub(crate) fn save_bookmarks(&self) {
        if let Ok(json) = serde_json::to_string_pretty(&self.space.bookmarks) {
            let _ = vaultfs::atomic_write(
                &self.core.index.root,
                ".obnote/bookmarks.json",
                json.as_bytes(),
            );
        }
    }

    pub(crate) fn after_tabs_changed(&mut self, leaf_id: u64) {
        // Leaf emptied by a bulk close: collapse the split if possible.
        let empty = self
            .space
            .layout
            .leaf(leaf_id)
            .map(|l| l.tabs.is_empty())
            .unwrap_or(false);
        if empty {
            let mut ids = Vec::new();
            self.space.layout.leaf_ids(&mut ids);
            if ids.len() > 1 && self.space.layout.close_leaf(leaf_id) {
                if self.space.focused_leaf == leaf_id {
                    self.space.focused_leaf = self.space.layout.first_leaf_id();
                }
            }
        }
        self.persist_workspace();
    }

    /// Move a tab into a fresh split of its own leaf (Obsidian
    /// 左右/上下分屏 tab-menu semantics). A lone tab duplicates.
    pub(crate) fn split_tab(&mut self, leaf_id: u64, idx: usize, dir: SplitDir) {
        let Some(leaf) = self.space.layout.leaf(leaf_id).cloned() else {
            return;
        };
        let Some(rel) = leaf.tabs.get(idx).cloned() else {
            return;
        };
        if leaf.tabs.len() <= 1 {
            self.set_focus(leaf_id);
            self.split_focused(dir, Some(rel));
            return;
        }
        let mut next = self.space.next_id;
        let Some(new_leaf) =
            self.space
                .layout
                .split_leaf(leaf_id, dir, Some(rel.clone()), &mut next)
        else {
            return;
        };
        self.space.next_id = next;
        if let Some(old) = self.space.layout.leaf_mut(leaf_id) {
            old.tabs.retain(|t| t != &rel);
            if old.active >= old.tabs.len() {
                old.active = old.tabs.len().saturating_sub(1);
            }
        }
        if let Some(ed) = self.edit.editors.remove(&(leaf_id, rel.clone())) {
            self.edit.editors.insert((new_leaf, rel.clone()), ed);
        }
        // The moved tab keeps its own mode in the new split.
        let mode = leaf
            .tab_mode(&rel)
            .unwrap_or_else(|| self.default_tab_mode());
        if let Some(l) = self.space.layout.leaf_mut(new_leaf) {
            l.set_active_mode(mode);
        }
        self.space.focused_leaf = new_leaf;
        self.persist_workspace();
    }

    pub(crate) fn delete_note(&mut self, rel: &str) {
        self.save_rel(rel);
        // Move to vault .trash (recoverable, never a hard delete).
        let trash_rel = format!(".trash/{}", rel.rsplit('/').next().unwrap_or(rel));
        let mut target = trash_rel.clone();
        let mut n = 1;
        while self.core.index.root.join(&target).exists() {
            n += 1;
            target = format!("{trash_rel}.{n}");
        }
        match vaultfs::rename(&self.core.index.root, rel, &target) {
            Ok(()) => {
                self.core.index.remove(rel);
                self.core.index.remove_other_file(rel);
                self.sidebar.tree_sel.selected.remove(rel);
                if self.sidebar.tree_sel.cursor.as_deref() == Some(rel) {
                    self.sidebar.tree_sel.cursor = None;
                }
                if self.sidebar.tree_sel.anchor.as_deref() == Some(rel) {
                    self.sidebar.tree_sel.anchor = None;
                }
                for hist in self.space.histories.values_mut() {
                    hist.remove(rel);
                }
                self.space.recent_notes.retain(|r| r != rel);
                self.space.bookmarks.retain(|b| b != rel);
                self.save_bookmarks();
                fn strip(node: &mut Node, rel: &str) {
                    match node {
                        Node::Leaf(l) => {
                            l.tabs.retain(|t| t != rel);
                            l.pinned.retain(|t| t != rel);
                            if l.active >= l.tabs.len() {
                                l.active = l.tabs.len().saturating_sub(1);
                            }
                        }
                        Node::Split { a, b, .. } => {
                            strip(a, rel);
                            strip(b, rel);
                        }
                    }
                }
                strip(&mut self.space.layout, rel);
                self.edit.editors.retain(|(_, r), _| r != rel);
                self.data.qdoc_states.remove(rel);
                self.sync.deleted_open.remove(rel);
                self.sync.conflicts.remove(rel);
                self.core.status_msg = format!("已移入 .trash：{rel}");
                self.persist_workspace();
                self.emit_plugin_event("noteDeleted", serde_json::json!({"path": rel}));
            }
            Err(err) => self.core.status_msg = err,
        }
    }

    pub(crate) fn merge_notes(&mut self, source: &str, target: &str) {
        if source == target {
            return;
        }
        if !source.ends_with(".md") || !target.ends_with(".md") {
            self.core.status_msg = "合并文件只支持 .md 笔记".into();
            return;
        }
        self.save_rel(source);
        self.save_rel(target);
        let src_text = self
            .core
            .index
            .note(source)
            .and_then(|e| e.content.as_deref())
            .unwrap_or_default();
        let tgt_text = self
            .core
            .index
            .note(target)
            .and_then(|e| e.content.as_deref())
            .unwrap_or_default();
        let merged = format!("{}\n\n{}", tgt_text.trim_end(), src_text.trim_start());
        match vaultfs::atomic_write(&self.core.index.root, target, merged.as_bytes()) {
            Ok(()) => {
                self.record_self_write(target, &merged);
                self.core.index.upsert_content(target, &merged);
                self.refresh_editors(target, &merged);
                self.delete_note(source);
                self.open_note(target);
                self.core.status_msg = format!("已将 {source} 合并到 {target}（源文件在 .trash）");
            }
            Err(err) => self.core.status_msg = err,
        }
    }

    pub(crate) fn add_property(&mut self, leaf_id: u64, idx: usize) {
        let Some(rel) = self
            .space
            .layout
            .leaf(leaf_id)
            .and_then(|l| l.tabs.get(idx).cloned())
        else {
            return;
        };
        self.set_focus(leaf_id);
        if let Some(l) = self.space.layout.leaf_mut(leaf_id) {
            l.active = idx;
            l.graph = false;
        }
        if self.mode_of(leaf_id) == EditorMode::Reading {
            self.set_mode(leaf_id, EditorMode::LivePreview);
        }
        self.ensure_editor(leaf_id, &rel);
        let computed = self
            .edit
            .editors
            .get(&(leaf_id, rel.clone()))
            .map(|ed| insert_property(&ed.text));
        if let (Some((new_text, caret)), Some(ed)) =
            (computed, self.edit.editors.get_mut(&(leaf_id, rel.clone())))
        {
            ed.text = new_text;
            ed.anchor = caret;
            ed.head = caret;
            ed.dirty = true;
        }
        self.core.status_msg = "已增加属性，输入属性名与值".into();
    }

    pub(crate) fn run_menu_action(&mut self, action: MenuAction, cx: &mut Context<Self>) {
        if let MenuAction::QBaseCsvImport { rel } = &action {
            let rel = rel.clone();
            self.qbase_csv_import_open(&rel, cx);
            return;
        }
        if self.qbase_menu_action(&action) {
            return;
        }
        match action {
            MenuAction::GraphLocal { rel } => {
                self.data.graph_state.local = true;
                self.data.graph_state.center = Some(rel);
                if let Some(leaf) = self.space.layout.leaf_mut(self.space.focused_leaf) {
                    leaf.graph = true;
                }
                self.data.graph_state.invalidate();
            }
            MenuAction::GraphResetView => self.data.graph_state.reset_view(),
            MenuAction::GraphToggleLocal => {
                self.data.graph_state.local = !self.data.graph_state.local;
                if self.data.graph_state.local && self.data.graph_state.center.is_none() {
                    self.data.graph_state.center = self.active_rel();
                }
                self.data.graph_state.invalidate();
            }
            MenuAction::CanvasAddText => self.canvas_add_node("text", cx),
            MenuAction::CanvasAddFile => self.canvas_add_node("file", cx),
            MenuAction::CanvasAddLink => self.canvas_add_node("link", cx),
            MenuAction::CanvasAddGroup => self.canvas_add_node("group", cx),
            MenuAction::CanvasDuplicate => self.canvas_duplicate_selection(cx),
            MenuAction::CanvasDelete => self.canvas_delete_selection(cx),
            MenuAction::CanvasColor { color } => self.canvas_set_color(color, cx),
            MenuAction::CanvasBringFront => self.canvas_reorder(true, cx),
            MenuAction::CanvasSendBack => self.canvas_reorder(false, cx),
            MenuAction::CanvasZoomFit => self.canvas_zoom_fit(),
            MenuAction::CanvasZoomReset => self.canvas_zoom_reset(),
            MenuAction::PluginMenu {
                plugin_id,
                command_id,
                context,
            } => {
                self.run_plugin_command_payload(
                    &plugin_id,
                    &command_id,
                    serde_json::json!({
                        "commandId": command_id,
                        "context": context,
                    }),
                    cx,
                );
            }
            MenuAction::PluginSchema {
                plugin_id,
                view_id,
                event,
                payload,
            } => {
                self.plugin_event(&plugin_id, &view_id, &event, payload, cx);
            }
            MenuAction::TabClose { leaf, idx } => {
                self.set_focus(leaf);
                self.close_tab(leaf, idx);
            }
            MenuAction::TabCloseOthers { leaf, idx } => {
                if let Some(l) = self.space.layout.leaf_mut(leaf) {
                    l.close_others(idx);
                }
                self.after_tabs_changed(leaf);
            }
            MenuAction::TabCloseRight { leaf, idx } => {
                if let Some(l) = self.space.layout.leaf_mut(leaf) {
                    l.close_right(idx);
                }
                self.after_tabs_changed(leaf);
            }
            MenuAction::TabCloseAll { leaf } => {
                if let Some(l) = self.space.layout.leaf_mut(leaf) {
                    l.close_all();
                }
                self.after_tabs_changed(leaf);
            }
            MenuAction::TabPin { leaf, idx } => {
                if let Some(l) = self.space.layout.leaf_mut(leaf) {
                    if let Some(rel) = l.tabs.get(idx).cloned() {
                        let pinned = l.toggle_pin(&rel);
                        self.core.status_msg = if pinned {
                            format!("已锁定标签页：{}", index::title_of(&rel))
                        } else {
                            format!("已取消锁定：{}", index::title_of(&rel))
                        };
                    }
                }
                self.persist_workspace();
            }
            MenuAction::TabLinkTo { leaf, target } => {
                if let Some(l) = self.space.layout.leaf_mut(leaf) {
                    l.linked = target;
                }
                self.core.status_msg = match target {
                    Some(_) => "已关联标签页：在目标分屏打开的笔记会同步到此分屏".into(),
                    None => "已取消关联标签页".into(),
                };
                self.persist_workspace();
            }
            MenuAction::TabMode { leaf, idx, mode } => {
                // Apply to the clicked tab itself (per-tab), without
                // switching the leaf's active tab.
                self.set_focus(leaf);
                if mode == EditorMode::Reading {
                    self.save_leaf(leaf);
                }
                if let Some(l) = self.space.layout.leaf_mut(leaf) {
                    if let Some(rel) = l.tabs.get(idx).cloned() {
                        l.set_tab_mode(&rel, tab_mode_of(mode));
                    }
                    if mode != EditorMode::Reading && idx == l.active {
                        l.graph = false;
                    }
                }
                self.persist_workspace();
            }
            MenuAction::TabFind { leaf } => {
                self.set_focus(leaf);
                if self.mode_of(leaf) == EditorMode::Reading {
                    self.set_mode(leaf, EditorMode::LivePreview);
                }
                self.open_find(leaf, false);
            }
            MenuAction::TabSplit { leaf, idx, dir } => self.split_tab(leaf, idx, dir),
            MenuAction::TabRename { leaf, idx } => {
                if let Some(rel) = self
                    .space
                    .layout
                    .leaf(leaf)
                    .and_then(|l| l.tabs.get(idx).cloned())
                {
                    self.set_focus(leaf);
                    self.sync.rename_target = Some(rel.clone());
                    self.overlays.palette_mode = PaletteMode::Rename;
                    self.overlays.palette_query = index::title_of(&rel);
                    self.overlays.palette_index = 0;
                    self.overlays.palette_open = true;
                }
            }
            MenuAction::TabBookmark { idx_rel } => {
                if let Some(pos) = self.space.bookmarks.iter().position(|b| b == &idx_rel) {
                    self.space.bookmarks.remove(pos);
                    self.core.status_msg = "已取消收藏".into();
                } else {
                    self.space.bookmarks.push(idx_rel);
                    self.core.status_msg = "已收藏（左栏书签视图）".into();
                }
                self.save_bookmarks();
            }
            MenuAction::TabMerge { source } => {
                self.overlays.merge_source = Some(source);
                self.overlays.palette_mode = PaletteMode::Merge;
                self.overlays.palette_query.clear();
                self.overlays.palette_index = 0;
                self.overlays.palette_open = true;
            }
            MenuAction::TabAddProperty { leaf, idx } => {
                self.add_property(leaf, idx);
                self.schedule_autosave(cx);
            }
            MenuAction::CopyPath { rel, kind } => {
                let text = match kind {
                    CopyKind::Relative => rel.clone(),
                    CopyKind::Absolute => self.core.index.root.join(&rel).display().to_string(),
                    CopyKind::Wikilink => format!("[[{}]]", index::title_of(&rel)),
                };
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.core.status_msg = "已复制到剪贴板".into();
            }
            MenuAction::RevealInTree { rel } => {
                // Reveal only: never switch/open a tab (Obsidian).
                self.sidebar.left_visible = true;
                self.sidebar.left_view = LeftView::Files;
                self.expand_tree_ancestors(&rel);
                *self.sidebar.tree_locate.borrow_mut() = true;
                *self.sidebar.tree_locate_rel.borrow_mut() = Some(rel);
                self.persist_workspace();
            }
            MenuAction::OpenRightView { view } => {
                self.sidebar.right_visible = true;
                self.sidebar.right_view = view;
                self.plugins.plugin_sidebar = None;
                self.persist_workspace();
            }
            MenuAction::OpenDefault { rel } => {
                let path = self.core.index.root.join(&rel);
                match open_with_system(&path, false) {
                    Ok(()) => self.core.status_msg = format!("已用默认应用打开 {rel}"),
                    Err(e) => self.core.status_msg = format!("用默认应用打开 {rel} 失败：{e}"),
                }
            }
            MenuAction::RevealOs { rel } => {
                let path = self.core.index.root.join(&rel);
                if let Err(e) = open_with_system(&path, true) {
                    self.core.status_msg = format!("在文件管理器中显示 {rel} 失败：{e}");
                }
            }
            MenuAction::DeleteNote { rel } => {
                self.overlays.confirm = Some(ConfirmState {
                    title: "删除文件？".into(),
                    body: format!(
                        "「{}」将移入 Vault 的 .trash 文件夹，可手动恢复。",
                        index::title_of(&rel)
                    ),
                    confirm_label: "移入 .trash".into(),
                    action: ConfirmAction::DeleteNote(rel),
                });
            }
            MenuAction::FileOpen { rel } => self.open_note(&rel),
            MenuAction::FileOpenNewTab { rel } => self.open_note_new_tab(&rel),
            MenuAction::FileSplit { rel, dir } => {
                self.split_focused(dir, Some(rel));
            }
            MenuAction::FileRename { rel } => self.start_tree_rename(rel, false),
            MenuAction::FolderNewNote { dir } => self.create_note_in(&dir),
            MenuAction::FolderNewFolder { dir } => self.create_folder_in(&dir),
            MenuAction::TreeNewNote => {
                let folder = self
                    .core
                    .settings
                    .new_note_folder
                    .trim()
                    .trim_matches('/')
                    .to_string();
                self.create_note_in(&folder);
            }
            MenuAction::TreeNewFolder => self.create_folder_in(""),
            // QBase* handled by qbase_menu_action above.
            MenuAction::QBaseSelect { .. }
            | MenuAction::QBaseSelectNew { .. }
            | MenuAction::QBaseDeleteField { .. }
            | MenuAction::QBaseDeleteRow { .. }
            | MenuAction::QBaseAddView { .. }
            | MenuAction::QBaseRenameView { .. }
            | MenuAction::QBaseDuplicateView { .. }
            | MenuAction::QBaseDeleteView { .. }
            | MenuAction::QBaseViewField { .. }
            | MenuAction::QBaseFieldRename { .. }
            | MenuAction::QBaseFieldEdit { .. }
            | MenuAction::QBaseFieldType { .. }
            | MenuAction::QBaseFieldHide { .. }
            | MenuAction::QBaseFieldInsert { .. }
            | MenuAction::QBaseDeleteSelected { .. }
            | MenuAction::QBaseStat { .. }
            | MenuAction::QBaseFreeze { .. }
            | MenuAction::QBaseCsvExport { .. }
            | MenuAction::QBaseCsvImport { .. } => {}
            MenuAction::TreeNewQBase => self.new_qbase_in(""),
            MenuAction::FolderNewQBase { dir } => self.new_qbase_in(&dir),
            MenuAction::TreeNewQDoc => self.new_qdoc_in(""),
            MenuAction::FolderNewQDoc { dir } => self.new_qdoc_in(&dir),
            MenuAction::FolderRename { rel } => self.start_tree_rename(rel, true),
            MenuAction::FolderDelete { rel } => {
                let count = self
                    .core
                    .index
                    .entries
                    .keys()
                    .filter(|k| k.starts_with(&format!("{rel}/")))
                    .count();
                self.overlays.confirm = Some(ConfirmState {
                    title: "删除文件夹？".into(),
                    body: format!(
                        "文件夹「{rel}」及其中 {count} 篇笔记将移入 Vault 的 .trash，可手动恢复。"
                    ),
                    confirm_label: "移入 .trash".into(),
                    action: ConfirmAction::DeleteFolder(rel),
                });
            }
            MenuAction::MoveTreeItems { target } => {
                let rows = self.visible_tree_rows();
                let sources = self.sidebar.tree_sel.ordered(&rows);
                if !sources.is_empty() {
                    self.move_tree_items(&sources, &target);
                }
            }
            MenuAction::DeleteTreeSelection => {
                self.confirm_delete_tree_selection();
            }
            MenuAction::ReadingCopy => {
                if let Some(text) = self.reading_selected_text() {
                    if !text.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        self.core.status_msg = "已复制".into();
                    }
                }
            }
            MenuAction::ReadingSelectAll => self.reading_select_all(),
            MenuAction::EditorCut => {
                if let Some((ed, _)) = self.focused_editor() {
                    let text = ed.selected_text().to_string();
                    if !text.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        ed.insert_text("");
                    }
                }
                self.after_edit(cx);
            }
            MenuAction::EditorCopy => {
                if let Some((ed, _)) = self.focused_editor() {
                    let text = ed.selected_text().to_string();
                    if !text.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                }
            }
            MenuAction::EditorPaste => {
                if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.insert_text(&text);
                    }
                }
                self.after_edit(cx);
            }
            MenuAction::EditorSelectAll => {
                if let Some((ed, _)) = self.focused_editor() {
                    ed.select_all();
                }
            }
            MenuAction::EditorBold => {
                if let Some((ed, _)) = self.focused_editor() {
                    ed.wrap_selection("**");
                }
                self.after_edit(cx);
            }
            MenuAction::EditorItalic => {
                if let Some((ed, _)) = self.focused_editor() {
                    ed.wrap_selection("*");
                }
                self.after_edit(cx);
            }
            MenuAction::EditorInsertLink => {
                if let Some((ed, _)) = self.focused_editor() {
                    let sel = ed.selected_text().to_string();
                    if sel.is_empty() {
                        ed.insert_text("[[]]");
                        ed.anchor = ed.head.saturating_sub(2);
                        ed.head = ed.anchor;
                    } else {
                        ed.insert_text(&format!("[[{sel}]]"));
                    }
                }
                self.after_edit(cx);
            }
            MenuAction::TabListPick { leaf, idx } => {
                self.set_focus(leaf);
                if let Some(l) = self.space.layout.leaf_mut(leaf) {
                    l.active = idx;
                    l.graph = false;
                }
                self.persist_workspace();
            }
            MenuAction::MoreMode { leaf, mode } => {
                self.set_focus(leaf);
                self.set_mode(leaf, mode);
            }
            MenuAction::MoreSplit { leaf, dir } => {
                self.set_focus(leaf);
                self.split_focused(dir, None);
            }
            MenuAction::MoreCloseSplit { leaf } => {
                self.set_focus(leaf);
                self.close_focused_split();
            }
            MenuAction::MoreCloseTab { leaf } => {
                self.set_focus(leaf);
                let idx = self.space.layout.leaf(leaf).map(|l| l.active).unwrap_or(0);
                self.close_tab(leaf, idx);
            }
            MenuAction::MoreRename { leaf } => {
                let idx = self.space.layout.leaf(leaf).map(|l| l.active).unwrap_or(0);
                self.run_menu_action(MenuAction::TabRename { leaf, idx }, cx);
            }
            MenuAction::MoreSettings => {
                self.prefs.settings_open = true;
                self.edit.editing_field = None;
            }
            MenuAction::PropSetType { key, ty } => {
                self.data.prop_types.insert(key.clone(), ty);
                self.save_prop_types();
                self.core.status_msg = format!("属性 {key} 类型设为{}", ty.label_cn());
            }
            MenuAction::AiInline { action } => {
                self.ai_inline(&action, cx);
            }
            MenuAction::PropDelete { rel, key } => match self.delete_property(&rel, &key) {
                Ok(()) => self.core.status_msg = format!("已删除属性 {key}"),
                Err(e) => self.core.status_msg = e,
            },
        }
        cx.notify();
    }

    pub(crate) fn run_confirm(&mut self, cx: &mut Context<Self>) {
        if let Some(confirm) = self.overlays.confirm.take() {
            match confirm.action {
                ConfirmAction::DeleteNote(rel) => self.delete_note(&rel),
                ConfirmAction::DeleteFolder(rel) => self.delete_folder(&rel),
                ConfirmAction::DeleteTreeItems(items) => self.delete_tree_items(items),
                ConfirmAction::DeleteAsset(rel) => self.delete_asset(&rel),
                ConfirmAction::Merge { source, target } => self.merge_notes(&source, &target),
                ConfirmAction::OpenExternalUrl(url) => {
                    // Re-validate at the point of use, not only when
                    // the confirmation was raised.
                    if !canvas::is_openable_link_url(&url) {
                        self.core.status_msg =
                            format!("链接卡 URL 不可打开（仅支持 http/https）：{url}");
                    } else {
                        match open_with_system_url(&url) {
                            Ok(()) => self.core.status_msg = format!("已在浏览器打开 {url}"),
                            Err(e) => self.core.status_msg = format!("打开链接失败：{e}"),
                        }
                    }
                }
            }
        }
        cx.notify();
    }
}

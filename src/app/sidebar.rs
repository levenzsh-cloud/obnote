//! AppView: sidebar (split from main.rs, mechanical move).

use crate::*;

impl AppView {
    pub(crate) fn render_ribbon(&self, cx: &mut Context<Self>) -> Div {
        let mut ribbon = div()
            .w(px(44.))
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .py(px(8.))
            .gap(px(4.))
            .bg(c(self.theme().bg_secondary))
            .border_r_1()
            .border_color(c(self.theme().border));

        let core_items: [(&str, &str, String); 2] = [
            (
                "ribbon-switcher",
                "file-search",
                format!("快速切换{}", self.hotkey_suffix("quick-switcher")),
            ),
            (
                "ribbon-palette",
                "terminal",
                format!("命令面板{}", self.hotkey_suffix("palette")),
            ),
        ];
        for (id, name, tip) in core_items {
            let is_palette = id == "ribbon-palette";
            ribbon = ribbon.child(
                icon_button(
                    &self.theme(),
                    id,
                    name,
                    self.graph_open() && name == "graph",
                    &tip,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let mode = if is_palette {
                        PaletteMode::Commands
                    } else {
                        PaletteMode::Notes
                    };
                    if this.overlays.palette_open && this.overlays.palette_mode == mode {
                        this.close_palette();
                    } else {
                        this.open_palette(mode);
                    }
                    cx.notify();
                })),
            );
        }
        let when_ctx = self.when_context();
        for item in self
            .core
            .registry
            .ribbon
            .clone()
            .into_iter()
            .filter(|item| self.when_visible(item.when.as_deref(), &when_ctx))
        {
            let action = item.action.clone();
            let context_action = item.context_action.clone();
            let active = (item.icon == "graph" && self.graph_open())
                || self
                    .plugins
                    .plugin_sidebar
                    .as_ref()
                    .map(|(pid, _)| pid == &item.plugin_id)
                    .unwrap_or(false);
            ribbon = ribbon.child(
                icon_button(
                    &self.theme(),
                    format!("ribbon-{}-{}", item.plugin_id, item.tooltip),
                    &item.icon,
                    active,
                    // Plugin-contributed tooltip, shown for real.
                    &item.tooltip,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.run_action(action.clone(), cx)))
                .when_some(context_action, |d, ctx_action| {
                    d.on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.run_action(ctx_action.clone(), cx);
                        }),
                    )
                }),
            );
        }

        // Sidebar toggles live in the topbar (Obsidian placement), not here.
        ribbon.child(div().flex_1()).child(
            icon_button(
                &self.theme(),
                "ribbon-settings",
                "settings",
                self.prefs.settings_open,
                &format!("设置{}", self.hotkey_suffix("settings")),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.prefs.settings_open = true;
                this.edit.editing_field = None;
                cx.notify();
            })),
        )
    }

    pub(crate) fn render_tree_nodes(
        &self,
        nodes: &[TreeNode],
        depth: usize,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let mut out = Vec::new();
        let active = self.active_rel();
        let t = self.theme();
        // Drag state snapshot for row highlighting.
        let drag_target = self
            .sidebar
            .tree_drag
            .as_ref()
            .filter(|d| d.active)
            .and_then(|d| d.target.clone());
        let drag_valid = self
            .sidebar
            .tree_drag
            .as_ref()
            .filter(|d| d.active)
            .and_then(|d| {
                d.target
                    .as_ref()
                    .map(|target| tree_select::plan_move(&d.sources, target).is_ok())
            })
            .unwrap_or(false);
        for node in nodes {
            let indent = 8. + depth as f32 * 16.;
            let selected = self.sidebar.tree_sel.is_selected(&node.rel_path);
            let is_cursor = self.sidebar.tree_focused
                && self.sidebar.tree_sel.cursor.as_deref() == Some(node.rel_path.as_str());
            // Selection highlight (Obsidian): selected rows get the
            // active background; the keyboard cursor row is stronger
            // while the tree is focused; a drag drop-target folder
            // tints accent (legal) or red (illegal).
            let row_bg = |is_drop_target: bool| -> Option<Hsla> {
                if is_drop_target {
                    Some(if drag_valid {
                        rgb(t.accent).opacity(0.24).into()
                    } else {
                        rgb(0xe5534b).opacity(0.20).into()
                    })
                } else if is_cursor {
                    Some(rgb(t.accent).opacity(0.30).into())
                } else if selected {
                    Some(c(t.bg_active))
                } else {
                    None
                }
            };
            if node.is_dir {
                let collapsed = self.sidebar.collapsed_dirs.contains(&node.rel_path);
                let rel = node.rel_path.clone();
                let renaming = self
                    .sidebar
                    .tree_rename
                    .as_ref()
                    .filter(|r| r.rel == node.rel_path && r.is_dir)
                    .map(|r| r.buffer.clone());
                let is_drop_target = drag_target.as_deref() == Some(node.rel_path.as_str());
                let bg = row_bg(is_drop_target);
                out.push(
                    div()
                        .id(SharedString::from(format!("dir-{}", node.rel_path)))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .pl(px(indent))
                        .pr(px(8.))
                        .py(px(3.))
                        .rounded(px(4.))
                        .when_some(bg, |d, bg| d.bg(bg))
                        .hover(|s| s.bg(c(t.bg_hover)))
                        .child(icon(
                            if collapsed {
                                "chevron-right"
                            } else {
                                "chevron-down"
                            },
                            14.,
                            c(t.text_faint),
                        ))
                        .child(match &renaming {
                            Some(buffer) => div()
                                .flex_1()
                                .min_w(px(0.))
                                .px(px(4.))
                                .rounded(px(3.))
                                .bg(c(t.bg_primary))
                                .border_1()
                                .border_color(c(t.accent))
                                .text_size(px(self.ui_fs()))
                                .text_color(c(t.text))
                                .child(format!("{buffer}▏")),
                            None => div()
                                .text_size(px(self.ui_fs()))
                                .text_color(c(if selected || is_cursor {
                                    t.text
                                } else {
                                    t.text_muted
                                }))
                                .font_weight(FontWeight::MEDIUM)
                                .child(node.name.clone()),
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener({
                                let rel = rel.clone();
                                move |this, event: &MouseDownEvent, _, _| {
                                    this.tree_drag_start(
                                        &rel,
                                        f32::from(event.position.x),
                                        f32::from(event.position.y),
                                    );
                                }
                            }),
                        )
                        .on_mouse_move(cx.listener({
                            let rel = rel.clone();
                            move |this, event: &MouseMoveEvent, _, cx| {
                                if this.tree_drag_hover(
                                    rel.clone(),
                                    f32::from(event.position.x),
                                    f32::from(event.position.y),
                                ) {
                                    cx.notify();
                                }
                            }
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener({
                                let rel = rel.clone();
                                move |this, event: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.tree_right_click(
                                        rel.clone(),
                                        true,
                                        f32::from(event.position.x),
                                        f32::from(event.position.y),
                                    );
                                    cx.notify();
                                }
                            }),
                        )
                        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                            let mods = event.modifiers();
                            this.tree_click(&rel, true, mods.control || mods.platform, mods.shift);
                            cx.notify();
                        })),
                );
                if !collapsed {
                    if node.children.is_empty() {
                        out.push(
                            div()
                                .id(SharedString::from(format!("dir-empty-{}", node.rel_path)))
                                .ml(px(indent + 20.))
                                .py(px(2.))
                                .text_size(px(12.))
                                .text_color(c(t.text_faint))
                                .child("空文件夹（右键新建笔记）"),
                        );
                    }
                    out.extend(self.render_tree_nodes(&node.children, depth + 1, cx));
                }
            } else {
                let is_note = node.rel_path.ends_with(".md");
                let is_base = node.rel_path.ends_with(".base");
                let is_canvas = node.rel_path.ends_with(".canvas");
                let is_qbase = node.rel_path.ends_with(".sqlite");
                let is_qdoc = node.rel_path.ends_with(".xml");
                if !is_note
                    && !is_base
                    && !is_canvas
                    && !is_qbase
                    && !is_qdoc
                    && !self.core.settings.show_attachments
                {
                    continue;
                }
                let is_active =
                    active.as_deref() == Some(node.rel_path.as_str()) && !self.graph_open();
                let renaming = self
                    .sidebar
                    .tree_rename
                    .as_ref()
                    .filter(|r| r.rel == node.rel_path && !r.is_dir)
                    .map(|r| r.buffer.clone());
                let rel = node.rel_path.clone();
                let parent = tree_select::parent_dir(&node.rel_path).to_string();
                let title = if is_note {
                    node.name.trim_end_matches(".md").to_string()
                } else if is_base {
                    node.name.trim_end_matches(".base").to_string()
                } else if is_canvas {
                    node.name.trim_end_matches(".canvas").to_string()
                } else if is_qbase {
                    node.name.trim_end_matches(".sqlite").to_string()
                } else if is_qdoc {
                    node.name.trim_end_matches(".xml").to_string()
                } else {
                    node.name.clone()
                };
                // Active file keeps its highlight even unselected;
                // selection/cursor/drop tints win over it.
                let bg = row_bg(false).or_else(|| {
                    if is_active {
                        Some(c(t.bg_active))
                    } else {
                        None
                    }
                });
                out.push(
                    div()
                        .id(SharedString::from(format!("file-{}", node.rel_path)))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .ml(px(indent + 8.))
                        .mr(px(8.))
                        .px(px(6.))
                        .py(px(3.))
                        .rounded(px(4.))
                        .when_some(bg, |d, bg| d.bg(bg))
                        .hover(|s| s.bg(c(t.bg_hover)))
                        .when(!is_note, |d| {
                            d.child(icon(
                                if is_base {
                                    "database"
                                } else if is_qbase {
                                    "table"
                                } else if is_qdoc {
                                    "layout-grid"
                                } else {
                                    match assets::AssetKind::from_path(&node.rel_path) {
                                        assets::AssetKind::Image => "image",
                                        assets::AssetKind::Pdf => "file",
                                        assets::AssetKind::Audio => "music",
                                        assets::AssetKind::Video => "video",
                                        assets::AssetKind::Other => "paperclip",
                                    }
                                },
                                14.,
                                c(t.text_faint),
                            ))
                        })
                        .child(match &renaming {
                            Some(buffer) => div()
                                .flex_1()
                                .min_w(px(0.))
                                .px(px(4.))
                                .rounded(px(3.))
                                .bg(c(t.bg_primary))
                                .border_1()
                                .border_color(c(t.accent))
                                .text_size(px(self.ui_fs()))
                                .text_color(c(t.text))
                                .child(format!("{buffer}▏")),
                            None => div()
                                .text_size(px(self.ui_fs()))
                                .text_color(c(if is_active || selected || is_cursor {
                                    t.text
                                } else {
                                    t.text_muted
                                }))
                                .child(title),
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener({
                                let rel = rel.clone();
                                move |this, event: &MouseDownEvent, _, _| {
                                    this.tree_drag_start(
                                        &rel,
                                        f32::from(event.position.x),
                                        f32::from(event.position.y),
                                    );
                                }
                            }),
                        )
                        .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                            // Hovering a file targets its folder.
                            if this.tree_drag_hover(
                                parent.clone(),
                                f32::from(event.position.x),
                                f32::from(event.position.y),
                            ) {
                                cx.notify();
                            }
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener({
                                let rel = rel.clone();
                                move |this, event: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.tree_right_click(
                                        rel.clone(),
                                        false,
                                        f32::from(event.position.x),
                                        f32::from(event.position.y),
                                    );
                                    cx.notify();
                                }
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Middle,
                            cx.listener({
                                let rel = rel.clone();
                                move |this, _: &MouseDownEvent, _, cx| {
                                    this.sidebar.tree_sel.select_single(&rel);
                                    this.open_note_new_tab(&rel);
                                    cx.notify();
                                }
                            }),
                        )
                        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                            let mods = event.modifiers();
                            this.tree_click(&rel, false, mods.control || mods.platform, mods.shift);
                            cx.notify();
                        })),
                );
            }
        }
        out
    }

    pub(crate) fn all_dirs_collapsed(&self) -> bool {
        let mut dirs = Vec::new();
        collect_dirs(&self.core.index.tree, &mut dirs);
        !dirs.is_empty() && dirs.iter().all(|d| self.sidebar.collapsed_dirs.contains(d))
    }

    /// Expand ancestors of the active file and scroll it into view
    /// (Obsidian "Reveal current file in navigation").
    pub(crate) fn reveal_active_in_tree(&mut self) {
        self.sidebar.left_visible = true;
        self.sidebar.left_view = LeftView::Files;
        if let Some(rel) = self.active_rel() {
            let mut parts: Vec<&str> = rel.split('/').collect();
            parts.pop();
            let mut acc = String::new();
            for part in parts {
                if !acc.is_empty() {
                    acc.push('/');
                }
                acc.push_str(part);
                self.sidebar.collapsed_dirs.remove(&acc);
            }
        }
        *self.sidebar.tree_locate.borrow_mut() = true;
        *self.sidebar.tree_locate_rel.borrow_mut() = self.active_rel();
    }

    /// Row index of the active file in the flattened visible tree,
    /// mirroring render_tree_nodes order/filtering.
    pub(crate) fn tree_row_index_of_active(&self) -> Option<usize> {
        let active = self
            .sidebar
            .tree_locate_rel
            .borrow()
            .clone()
            .or_else(|| self.active_rel())?;
        fn walk(
            nodes: &[TreeNode],
            collapsed: &HashSet<String>,
            show_attachments: bool,
            active: &str,
            counter: &mut usize,
        ) -> Option<usize> {
            for node in nodes {
                if node.is_dir {
                    *counter += 1;
                    if !collapsed.contains(&node.rel_path) {
                        if let Some(i) =
                            walk(&node.children, collapsed, show_attachments, active, counter)
                        {
                            return Some(i);
                        }
                    }
                } else {
                    let is_note = node.rel_path.ends_with(".md");
                    let is_base = node.rel_path.ends_with(".base");
                    let is_qbase = node.rel_path.ends_with(".sqlite");
                    let is_qdoc = node.rel_path.ends_with(".xml");
                    if !is_note && !is_base && !is_qbase && !is_qdoc && !show_attachments {
                        continue;
                    }
                    if node.rel_path == active {
                        return Some(*counter);
                    }
                    *counter += 1;
                }
            }
            None
        }
        let sorted = sort_tree(
            &self.core.index.tree,
            self.sidebar.sort_by_mtime,
            &self.core.index,
        );
        walk(
            &sorted,
            &self.sidebar.collapsed_dirs,
            self.core.settings.show_attachments,
            &active,
            &mut 0,
        )
    }

    pub(crate) fn new_folder(&mut self) {
        self.create_folder_in("");
    }

    /// Create an empty note in `dir` ("" = vault root), open it, and
    /// start inline rename in the tree (Obsidian: new note = empty
    /// body + name editable immediately).
    pub(crate) fn create_note_in(&mut self, dir: &str) {
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let mut n = 1;
        let mut rel = format!("{prefix}未命名.md");
        while self.core.index.entries.contains_key(&rel) || self.core.index.root.join(&rel).exists()
        {
            n += 1;
            rel = format!("{prefix}未命名 {n}.md");
        }
        let content = self.new_note_content(&index::title_of(&rel));
        match vaultfs::atomic_write(&self.core.index.root, &rel, content.as_bytes()) {
            Ok(()) => {
                self.record_self_write(&rel, &content);
                self.core.index.upsert_content(&rel, &content);
                self.open_note(&rel);
                self.start_tree_rename(rel.clone(), false);
                self.core.status_msg = format!("已新建 {rel}，输入名称后回车");
                self.emit_plugin_event("noteCreated", serde_json::json!({"path": rel}));
            }
            Err(err) => self.core.status_msg = err,
        }
    }

    /// 「用块编辑器打开当前笔记」: convert the active .md note into
    /// a sibling .xml 富文档 copy and open it in the block editor.
    /// The original .md is never modified (md→块→md cannot
    /// round-trip); an existing sibling copy is opened as-is.
    pub(crate) fn open_active_in_block_editor(&mut self) {
        let Some(rel) = self.active_rel() else {
            self.core.status_msg = "没有打开的笔记".into();
            return;
        };
        if rel.ends_with(".xml") {
            self.core.status_msg = "当前已是富文档（块编辑器）".into();
            return;
        }
        if !rel.ends_with(".md") {
            self.core.status_msg = "只有 Markdown 笔记可以转换到块编辑器".into();
            return;
        }
        let xml_rel = format!("{}.xml", rel.trim_end_matches(".md"));
        if self.core.index.root.join(&xml_rel).exists() {
            self.open_note(&xml_rel);
            self.core.status_msg = format!(
                "已打开同名富文档副本 {xml_rel}（原 {rel} 未改动；需重新转换请先改名或删除副本）"
            );
            return;
        }
        // Prefer the live buffer (unsaved edits included) over disk.
        let md = self
            .edit
            .editors
            .get(&(self.space.focused_leaf, rel.clone()))
            .map(|ed| ed.text.clone())
            .or_else(|| std::fs::read_to_string(self.core.index.root.join(&rel)).ok());
        let Some(md) = md else {
            self.core.status_msg = format!("读取 {rel} 失败");
            return;
        };
        let converted = md_convert::markdown_to_document(&md, &index::title_of(&rel));
        let xml = qdoc::docxml::serialize(&converted.doc);
        match vaultfs::atomic_write(&self.core.index.root, &xml_rel, xml.as_bytes()) {
            Ok(()) => {
                self.record_self_write(&xml_rel, &xml);
                self.core.index.upsert_from_disk(&xml_rel);
                self.open_note(&xml_rel);
                self.core.status_msg = if converted.warnings.is_empty() {
                    format!("已生成块编辑副本 {xml_rel}，原 {rel} 未改动")
                } else {
                    format!(
                        "已生成块编辑副本 {xml_rel}，原 {rel} 未改动；降级保留：{}",
                        converted.warnings.join("；")
                    )
                };
            }
            Err(e) => self.core.status_msg = format!("生成富文档副本失败：{e}"),
        }
    }

    pub(crate) fn create_folder_in(&mut self, dir: &str) {
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let mut n = 1;
        let mut rel = format!("{prefix}未命名文件夹");
        while self.core.index.root.join(&rel).exists() {
            n += 1;
            rel = format!("{prefix}未命名文件夹 {n}");
        }
        match vaultfs::create_dir(&self.core.index.root, &rel) {
            Ok(()) => {
                self.core.index.add_dir(&rel);
                self.expand_tree_ancestors(&format!("{rel}/x"));
                self.start_tree_rename(rel.clone(), true);
                self.core.status_msg = format!("已新建文件夹 {rel}，输入名称后回车");
            }
            Err(err) => self.core.status_msg = err,
        }
    }

    pub(crate) fn start_tree_rename(&mut self, rel: String, is_dir: bool) {
        self.sidebar.left_visible = true;
        self.sidebar.left_view = LeftView::Files;
        self.expand_tree_ancestors(&rel);
        let buffer = if is_dir {
            rel.rsplit('/').next().unwrap_or(&rel).to_string()
        } else {
            index::title_of(&rel)
        };
        // Commit any previous inline rename, then take ownership.
        self.set_active_input(ActiveInput::TreeRename);
        self.sidebar.tree_rename = Some(TreeRename {
            rel,
            buffer,
            is_dir,
        });
        self.persist_workspace();
    }

    pub(crate) fn commit_tree_rename(&mut self) {
        let Some(rename) = self.sidebar.tree_rename.take() else {
            return;
        };
        if self.edit.active_input == ActiveInput::TreeRename {
            self.edit.active_input = ActiveInput::None;
        }
        let name = rename.buffer.trim().to_string();
        if name.is_empty() || name.contains('/') || name.contains('\\') {
            return;
        }
        if rename.is_dir {
            self.rename_folder(&rename.rel, &name);
        } else if name != index::title_of(&rename.rel) {
            self.rename_note(&rename.rel, &name);
        }
    }

    pub(crate) fn rename_folder(&mut self, old_rel: &str, new_name: &str) {
        let new_rel = match old_rel.rsplit_once('/') {
            Some((dir, _)) => format!("{dir}/{new_name}"),
            None => new_name.to_string(),
        };
        if new_rel == old_rel {
            return;
        }
        if self.core.index.root.join(&new_rel).exists() {
            self.core.status_msg = format!("已存在同名文件夹：{new_rel}");
            return;
        }
        // Flush unsaved edits inside the folder first.
        let inside: Vec<String> = self
            .core
            .index
            .entries
            .keys()
            .filter(|k| k.starts_with(&format!("{old_rel}/")))
            .cloned()
            .collect();
        for rel in &inside {
            self.save_rel(rel);
        }
        if let Err(err) = vaultfs::rename(&self.core.index.root, old_rel, &new_rel) {
            self.core.status_msg = err;
            return;
        }
        let pairs = self.core.index.rename_prefix(old_rel, &new_rel);
        self.apply_renamed_pairs(&pairs);
        self.sidebar.tree_sel.remap_prefix(old_rel, &new_rel);
        self.rewrite_links_for_pairs(&pairs);
        self.sidebar.collapsed_dirs = self
            .sidebar
            .collapsed_dirs
            .iter()
            .map(|d| {
                if d == old_rel {
                    new_rel.clone()
                } else if let Some(rest) = d.strip_prefix(&format!("{old_rel}/")) {
                    format!("{new_rel}/{rest}")
                } else {
                    d.clone()
                }
            })
            .collect();
        self.core.status_msg = format!("已重命名文件夹为 {new_name}");
        self.persist_workspace();
    }

    /// Move a whole folder to vault .trash (recoverable).
    pub(crate) fn delete_folder(&mut self, rel: &str) {
        let inside: Vec<String> = self
            .core
            .index
            .entries
            .keys()
            .filter(|k| k.starts_with(&format!("{rel}/")))
            .cloned()
            .collect();
        for note in &inside {
            self.save_rel(note);
        }
        let name = rel.rsplit('/').next().unwrap_or(rel);
        let mut target = format!(".trash/{name}");
        let mut n = 1;
        while self.core.index.root.join(&target).exists() {
            n += 1;
            target = format!(".trash/{name}.{n}");
        }
        // .trash may not exist yet for a folder move.
        let _ = vaultfs::create_dir(&self.core.index.root, ".trash");
        match vaultfs::rename(&self.core.index.root, rel, &target) {
            Ok(()) => {
                let removed = self.core.index.remove_prefix(rel);
                for note in &removed {
                    self.space.bookmarks.retain(|b| b != note);
                    for hist in self.space.histories.values_mut() {
                        hist.remove(note);
                    }
                    self.edit.editors.retain(|(_, r), _| r != note);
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
                    strip(&mut self.space.layout, note);
                }
                self.sidebar
                    .tree_sel
                    .selected
                    .retain(|r| !tree_select::is_within(r, rel));
                if self
                    .sidebar
                    .tree_sel
                    .cursor
                    .as_deref()
                    .map(|c| tree_select::is_within(c, rel))
                    .unwrap_or(false)
                {
                    self.sidebar.tree_sel.cursor = None;
                }
                if self
                    .sidebar
                    .tree_sel
                    .anchor
                    .as_deref()
                    .map(|c| tree_select::is_within(c, rel))
                    .unwrap_or(false)
                {
                    self.sidebar.tree_sel.anchor = None;
                }
                self.sidebar
                    .collapsed_dirs
                    .retain(|d| !tree_select::is_within(d, rel));
                self.save_bookmarks();
                self.core.status_msg = format!("已将文件夹 {rel} 移入 .trash");
                self.persist_workspace();
            }
            Err(err) => self.core.status_msg = err,
        }
    }

    pub(crate) fn render_left(&self, cx: &mut Context<Self>) -> Div {
        // View switchers live in the topbar; below it sits the file-tree
        // tool row (new note / new folder / sort / collapse all).
        let t = self.theme();
        let tool_row = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(8.))
            .pt(px(6.))
            .pb(px(2.))
            .flex_none()
            .child(
                icon_button(
                    &t,
                    "tool-new-note",
                    "pen-line",
                    false,
                    &format!("新建笔记{}", self.hotkey_suffix("new-note")),
                )
                .on_click(
                    cx.listener(|this, _, _, cx| this.run_action(CommandAction::NewNote, cx)),
                ),
            )
            .child(
                icon_button(
                    &t,
                    "tool-new-qdoc",
                    "layout-grid",
                    false,
                    "新建富文档（块编辑器）",
                )
                .on_click(
                    cx.listener(|this, _, _, cx| this.run_action(CommandAction::NewQDoc, cx)),
                ),
            )
            .child(
                icon_button(&t, "tool-new-qbase", "table", false, "新建多维表").on_click(
                    cx.listener(|this, _, _, cx| this.run_action(CommandAction::NewQBase, cx)),
                ),
            )
            .child(
                icon_button(&t, "tool-new-folder", "folder-plus", false, "新建文件夹").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.new_folder();
                        cx.notify();
                    }),
                ),
            )
            .child(
                icon_button(
                    &t,
                    "tool-sort",
                    "arrow-up-narrow-wide",
                    self.sidebar.sort_by_mtime,
                    "排序（名称/修改时间）",
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.sidebar.sort_by_mtime = !this.sidebar.sort_by_mtime;
                    this.core.status_msg = if this.sidebar.sort_by_mtime {
                        "按修改时间排序".into()
                    } else {
                        "按名称排序".into()
                    };
                    this.persist_workspace();
                    cx.notify();
                })),
            )
            .child(
                icon_button(
                    &t,
                    "tool-collapse",
                    if self.all_dirs_collapsed() {
                        "chevrons-up-down"
                    } else {
                        "chevrons-down-up"
                    },
                    false,
                    if self.all_dirs_collapsed() {
                        "展开全部文件夹"
                    } else {
                        "折叠全部文件夹"
                    },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let mut dirs = Vec::new();
                    collect_dirs(&this.core.index.tree, &mut dirs);
                    if dirs.iter().all(|d| this.sidebar.collapsed_dirs.contains(d)) {
                        this.sidebar.collapsed_dirs.clear();
                    } else {
                        this.sidebar.collapsed_dirs.extend(dirs);
                    }
                    this.persist_workspace();
                    cx.notify();
                })),
            )
            .child(
                icon_button(&t, "tool-locate", "crosshair", false, "定位当前文件").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.reveal_active_in_tree();
                        cx.notify();
                    }),
                ),
            );

        let body = match self.sidebar.left_view {
            LeftView::Files => {
                if *self.sidebar.tree_locate.borrow() {
                    *self.sidebar.tree_locate.borrow_mut() = false;
                    if let Some(idx) = self.tree_row_index_of_active() {
                        self.sidebar.tree_scroll.scroll_to_item(idx);
                    }
                }
                let root_drop = self
                    .sidebar
                    .tree_drag
                    .as_ref()
                    .filter(|d| d.active && d.target.as_deref() == Some(""))
                    .map(|d| tree_select::plan_move(&d.sources, "").is_ok());
                let mut tree = div()
                    .id("file-tree")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .track_scroll(&self.sidebar.tree_scroll)
                    .px(px(4.))
                    .pb(px(12.))
                    .when_some(root_drop, |d, valid| {
                        d.bg(if valid {
                            rgb(t.accent).opacity(0.08)
                        } else {
                            rgb(0xe5534b).opacity(0.06)
                        })
                    })
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                        if this.tree_drag_hover_root(
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                        ) {
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            // Rows stop propagation via their own menu;
                            // reaching here means blank tree area.
                            if this.overlays.context_menu.is_none() {
                                this.tree_blank_menu(
                                    f32::from(event.position.x),
                                    f32::from(event.position.y),
                                );
                                cx.notify();
                            }
                        }),
                    )
                    .children(self.render_tree_nodes(
                        &sort_tree(
                            &self.core.index.tree,
                            self.sidebar.sort_by_mtime,
                            &self.core.index,
                        ),
                        0,
                        cx,
                    ));
                if self.core.index.tree.is_empty() {
                    tree = tree.child(
                        div()
                            .px(px(12.))
                            .py(px(16.))
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(self.ui_fs()))
                                    .text_color(c(self.theme().text_muted))
                                    .child("这个 Vault 还没有笔记"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(c(self.theme().text_faint))
                                    .child(format!(
                                        "按 {} 新建第一篇，或右键空白处新建。",
                                        self.hotkey_label("new-note")
                                    )),
                            ),
                    );
                }
                let handle = self.sidebar.tree_scroll.clone();
                self.scroll_wrap("file-tree", &handle, tree.into_any_element(), cx)
            }
            LeftView::Search => {
                // Title + full-text search over the resident index.
                // Empty query shows a hint, never the whole vault.
                let mut results: Vec<Stateful<Div>> = Vec::new();
                if self.sidebar.search_query.trim().is_empty() {
                    results.push(
                        div()
                            .id("search-hint")
                            .px(px(10.))
                            .py(px(6.))
                            .text_size(px(self.ui_fs()))
                            .text_color(c(self.theme().text_faint))
                            .child(format!(
                                "输入关键词搜索全库（{}），#标签 按标签筛选，↑↓ 选择、回车打开。",
                                self.hotkey_label("global-search")
                            )),
                    );
                } else {
                    let hits = {
                        let mut cache = self.sidebar.search_cache.borrow_mut();
                        let stale = cache
                            .as_ref()
                            .map(|(q, gen, _)| {
                                q != &self.sidebar.search_query
                                    || *gen != self.core.index.generation
                            })
                            .unwrap_or(true);
                        if stale {
                            *cache = Some((
                                self.sidebar.search_query.clone(),
                                self.core.index.generation,
                                self.core.index.search(&self.sidebar.search_query, 100),
                            ));
                        }
                        cache.as_ref().unwrap().2.clone()
                    };
                    for (i, hit) in hits.iter().enumerate() {
                        let rel = hit.rel_path.clone();
                        let query = self.sidebar.search_query.clone();
                        let selected = i == self.sidebar.search_index;
                        let meta = if hit.hits > 0 {
                            format!("{} · {} 处匹配", hit.rel_path, hit.hits)
                        } else {
                            hit.rel_path.clone()
                        };
                        results.push(
                            div()
                                .id(SharedString::from(format!("search-{rel}")))
                                .px(px(10.))
                                .py(px(6.))
                                .rounded(px(4.))
                                .when(selected, |d| d.bg(c(self.theme().bg_active)))
                                .hover(|s| s.bg(c(self.theme().bg_hover)))
                                .child(
                                    div()
                                        .text_size(px(self.ui_fs()))
                                        .text_color(c(self.theme().text))
                                        .child(highlighted_text(
                                            &hit.title,
                                            &self.sidebar.search_query,
                                            &self.theme(),
                                        )),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(c(self.theme().text_faint))
                                        .child(meta),
                                )
                                .when(!hit.snippet.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .mt(px(2.))
                                            .text_size(px(12.))
                                            .text_color(c(self.theme().text_muted))
                                            .child(highlighted_text(
                                                &hit.snippet,
                                                &self.sidebar.search_query,
                                                &self.theme(),
                                            )),
                                    )
                                })
                                .on_mouse_move(cx.listener(
                                    move |this, _: &MouseMoveEvent, _, cx| {
                                        if this.sidebar.search_index != i {
                                            this.sidebar.search_index = i;
                                            cx.notify();
                                        }
                                    },
                                ))
                                .on_mouse_down(
                                    MouseButton::Middle,
                                    cx.listener({
                                        let rel = rel.clone();
                                        let query = query.clone();
                                        move |this, _: &MouseDownEvent, _, cx| {
                                            this.open_search_hit(&rel, &query, true);
                                            cx.notify();
                                        }
                                    }),
                                )
                                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                    let mods = event.modifiers();
                                    this.open_search_hit(
                                        &rel,
                                        &query,
                                        mods.control || mods.platform,
                                    );
                                    cx.notify();
                                })),
                        );
                    }
                    if results.is_empty() {
                        results.push(
                            div()
                                .id("search-empty")
                                .px(px(10.))
                                .py(px(6.))
                                .text_size(px(self.ui_fs()))
                                .text_color(c(self.theme().text_faint))
                                .child(if self.core.index.ready {
                                    "无匹配结果".to_string()
                                } else {
                                    "索引构建中…".to_string()
                                }),
                        );
                    }
                }
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("global-search-input")
                            .mx(px(10.))
                            .mb(px(8.))
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .bg(c(self.theme().bg_primary))
                            .border_1()
                            .border_color(c(if self.sidebar.search_focused {
                                self.theme().accent
                            } else {
                                self.theme().border
                            }))
                            .cursor(CursorStyle::IBeam)
                            .text_size(px(self.ui_fs()))
                            .text_color(c(if self.sidebar.search_query.is_empty() {
                                self.theme().text_faint
                            } else {
                                self.theme().text
                            }))
                            .child(if self.sidebar.search_query.is_empty() {
                                "搜索…".to_string()
                            } else if self.sidebar.search_focused {
                                format!("{}▏", self.sidebar.search_query)
                            } else {
                                self.sidebar.search_query.clone()
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.set_active_input(ActiveInput::Search);
                                    cx.notify();
                                }),
                            ),
                    )
                    .child({
                        let handle = self.sidebar.search_scroll.clone();
                        self.scroll_wrap(
                            "search-results",
                            &handle,
                            div()
                                .id("search-results")
                                .flex_1()
                                .min_h(px(0.))
                                .overflow_y_scroll()
                                .track_scroll(&handle)
                                .px(px(4.))
                                .children(results)
                                .into_any_element(),
                            cx,
                        )
                    })
                    .into_any_element()
            }
            LeftView::Assets => self.render_assets_panel(cx),
            LeftView::Bookmarks => {
                let mut items = Vec::new();
                if self.space.bookmarks.is_empty() {
                    items.push(
                        div()
                            .id("bookmarks-empty")
                            .px(px(10.))
                            .py(px(6.))
                            .text_size(px(self.ui_fs()))
                            .text_color(c(self.theme().text_faint))
                            .child("暂无收藏（右键标签页 → 收藏）"),
                    );
                }
                for rel in self.space.bookmarks.clone() {
                    let title = self
                        .core
                        .index
                        .entries
                        .get(&rel)
                        .map(|n| n.title.clone())
                        .unwrap_or_else(|| index::title_of(&rel));
                    let rel2 = rel.clone();
                    items.push(
                        div()
                            .id(SharedString::from(format!("bookmark-{rel}")))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(4.))
                            .hover(|s| s.bg(c(self.theme().bg_hover)))
                            .child(icon("bookmark", 14., c(self.theme().accent)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .truncate()
                                    .text_size(px(self.ui_fs()))
                                    .text_color(c(self.theme().text))
                                    .child(title),
                            )
                            .on_mouse_down(
                                MouseButton::Middle,
                                cx.listener({
                                    let rel2 = rel2.clone();
                                    move |this, _: &MouseDownEvent, _, cx| {
                                        this.open_note_new_tab(&rel2);
                                        cx.notify();
                                    }
                                }),
                            )
                            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                let mods = event.modifiers();
                                this.open_note_click(&rel2, mods.control || mods.platform);
                                cx.notify();
                            })),
                    );
                }
                let handle = self.sidebar.bookmarks_scroll.clone();
                self.scroll_wrap(
                    "bookmarks",
                    &handle,
                    div()
                        .id("bookmarks")
                        .flex_1()
                        .min_h(px(0.))
                        .overflow_y_scroll()
                        .track_scroll(&handle)
                        .px(px(4.))
                        .children(items)
                        .into_any_element(),
                    cx,
                )
            }
        };

        div()
            .w(px(self.sidebar.left_width))
            .flex_none()
            .flex()
            .flex_col()
            .bg(c(self.theme().bg_secondary))
            // No border_r here: the full-height resize overlay draws
            // the single 1px divider; a root border next to it read
            // as a double/thick line (Mac feedback 2026-12-24).
            .when(self.sidebar.left_view == LeftView::Files, |d| {
                d.child(tool_row)
            })
            .when(self.sidebar.left_view != LeftView::Files, |d| {
                d.child(div().h(px(8.)).flex_none())
            })
            .child(body)
            .child(
                div()
                    .id("vault-switcher-entry")
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .h(px(40.))
                    .border_t_1()
                    .border_color(c(self.theme().border))
                    .cursor_pointer()
                    .hover(|d| d.bg(c(self.theme().bg_hover)))
                    .child(icon("vault", 16., c(self.theme().text_muted)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .text_size(px(self.ui_fs()))
                            .text_color(c(self.theme().text))
                            .font_weight(FontWeight::MEDIUM)
                            .child(self.core.index.name.clone()),
                    )
                    .child(icon("chevrons-up-down", 14., c(self.theme().text_faint)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.shell.vault_switcher_open = !this.shell.vault_switcher_open;
                        this.shell.vault_switcher_mode = "list";
                        this.shell.vault_switch_error = None;
                        cx.notify();
                    })),
            )
    }
}

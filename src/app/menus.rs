//! AppView: menus (split from main.rs, mechanical move).

use crate::*;

impl AppView {
    /// Close the palette and clear rename/merge residue so a later
    /// open never inherits a stale target.
    pub(crate) fn close_palette(&mut self) {
        self.overlays.palette_open = false;
        self.sync.rename_target = None;
        self.overlays.merge_source = None;
        if self.edit.active_input == ActiveInput::Palette {
            self.edit.active_input = ActiveInput::None;
        }
    }

    pub(crate) fn open_palette(&mut self, mode: PaletteMode) {
        self.set_active_input(ActiveInput::Palette);
        self.overlays.palette_open = true;
        self.overlays.palette_mode = mode;
        self.overlays.palette_query.clear();
        self.overlays.palette_index = 0;
        *self.overlays.palette_scroll_to.borrow_mut() = Some(0);
    }

    /// Window blur: transient overlays (menu/palette) close, modals
    /// (settings/confirm/approval/market/csv) stay.
    pub(crate) fn close_transient_overlays(&mut self) {
        self.overlays.context_menu = None;
        self.plugins.plugin_popover = None;
        if self.overlays.palette_open {
            self.close_palette();
        }
    }

    pub(crate) fn open_menu(
        &mut self,
        x: f32,
        y: f32,
        items: Vec<menu::MenuItem>,
        actions: HashMap<String, MenuAction>,
    ) {
        self.overlays.context_menu = Some(OpenMenu {
            x,
            y,
            items,
            actions,
            selected: None,
            submenu: None,
            sub_selected: None,
        });
    }

    pub(crate) fn tab_context_menu(&mut self, leaf_id: u64, idx: usize, x: f32, y: f32) {
        let Some(leaf) = self.space.layout.leaf(leaf_id).cloned() else {
            return;
        };
        let Some(rel) = leaf.tabs.get(idx).cloned() else {
            return;
        };
        let is_plugin = parse_plugin_tab(&rel).is_some() || is_empty_tab(&rel);
        // .base/.canvas are files but not markdown notes: rename
        // (would force .md), merge and add-property must not run.
        let is_md = rel.ends_with(".md");
        let pinned = leaf.is_pinned(&rel);
        let linked_to = leaf.linked;
        // Checked state = this tab's own mode (per-tab), which may
        // differ from the leaf's active tab.
        let mode = leaf
            .tab_mode(&rel)
            .map(editor_mode_of)
            .unwrap_or_else(|| editor_mode_of(self.default_tab_mode()));
        let bookmarked = self.space.bookmarks.iter().any(|b| b == &rel);
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        let mut reg = |id: &str, action: MenuAction| {
            a.insert(id.to_string(), action);
        };
        reg("close", MenuAction::TabClose { leaf: leaf_id, idx });
        reg(
            "close-others",
            MenuAction::TabCloseOthers { leaf: leaf_id, idx },
        );
        reg(
            "close-right",
            MenuAction::TabCloseRight { leaf: leaf_id, idx },
        );
        reg("close-all", MenuAction::TabCloseAll { leaf: leaf_id });
        reg("pin", MenuAction::TabPin { leaf: leaf_id, idx });
        reg(
            "reading",
            MenuAction::TabMode {
                leaf: leaf_id,
                idx,
                mode: EditorMode::Reading,
            },
        );
        reg(
            "live",
            MenuAction::TabMode {
                leaf: leaf_id,
                idx,
                mode: EditorMode::LivePreview,
            },
        );
        reg(
            "source",
            MenuAction::TabMode {
                leaf: leaf_id,
                idx,
                mode: EditorMode::Source,
            },
        );
        reg("find", MenuAction::TabFind { leaf: leaf_id });
        reg(
            "split-right",
            MenuAction::TabSplit {
                leaf: leaf_id,
                idx,
                dir: SplitDir::Vertical,
            },
        );
        reg(
            "split-down",
            MenuAction::TabSplit {
                leaf: leaf_id,
                idx,
                dir: SplitDir::Horizontal,
            },
        );
        reg("rename", MenuAction::TabRename { leaf: leaf_id, idx });
        reg(
            "bookmark",
            MenuAction::TabBookmark {
                idx_rel: rel.clone(),
            },
        );
        reg(
            "merge",
            MenuAction::TabMerge {
                source: rel.clone(),
            },
        );
        reg(
            "add-property",
            MenuAction::TabAddProperty { leaf: leaf_id, idx },
        );
        reg(
            "copy-rel",
            MenuAction::CopyPath {
                rel: rel.clone(),
                kind: CopyKind::Relative,
            },
        );
        reg(
            "copy-abs",
            MenuAction::CopyPath {
                rel: rel.clone(),
                kind: CopyKind::Absolute,
            },
        );
        reg(
            "copy-wiki",
            MenuAction::CopyPath {
                rel: rel.clone(),
                kind: CopyKind::Wikilink,
            },
        );
        reg("reveal-tree", MenuAction::RevealInTree { rel: rel.clone() });
        reg(
            "open-outline",
            MenuAction::OpenRightView {
                view: RightView::Outline,
            },
        );
        reg(
            "open-links",
            MenuAction::OpenRightView {
                view: RightView::Links,
            },
        );
        reg(
            "open-tags",
            MenuAction::OpenRightView {
                view: RightView::Tags,
            },
        );
        reg("open-default", MenuAction::OpenDefault { rel: rel.clone() });
        reg("reveal-os", MenuAction::RevealOs { rel: rel.clone() });
        reg("delete", MenuAction::DeleteNote { rel: rel.clone() });
        // Linked-tab selector: one entry per other leaf (named by
        // its active note) plus unlink; checked = current target.
        let mut leaf_ids = Vec::new();
        self.space.layout.leaf_ids(&mut leaf_ids);
        let mut link_items: Vec<menu::MenuItem> = Vec::new();
        for other in leaf_ids.iter().filter(|id| **id != leaf_id) {
            let title = self
                .space
                .layout
                .leaf(*other)
                .and_then(|l| l.active_tab().map(|t| index::title_of(t)))
                .unwrap_or_else(|| "空分屏".to_string());
            let id = format!("link-{other}");
            reg(
                &id,
                MenuAction::TabLinkTo {
                    leaf: leaf_id,
                    target: Some(*other),
                },
            );
            link_items.push(
                menu::MenuItem::new(&id, &format!("关联到分屏：{title}"))
                    .icon("link")
                    .checked(linked_to == Some(*other)),
            );
        }
        if link_items.is_empty() {
            link_items.push(
                menu::MenuItem::new("link-none", "只有一个分屏，先分屏再关联")
                    .icon("link")
                    .disabled(),
            );
        }
        if linked_to.is_some() {
            reg(
                "link-off",
                MenuAction::TabLinkTo {
                    leaf: leaf_id,
                    target: None,
                },
            );
            link_items.push(
                menu::MenuItem::new("link-off", "取消关联标签页")
                    .icon("x")
                    .sep(),
            );
        }
        use menu::MenuItem as M;
        let note_only = |item: M| if is_plugin { item.disabled() } else { item };
        let md_only = |item: M| if is_md { item } else { item.disabled() };
        let items = vec![
            M::new("close", "关闭")
                .icon("x")
                .shortcut(&self.hotkey_label("close-tab")),
            M::new("close-others", "关闭其他标签页").icon("x"),
            M::new("close-right", "关闭右侧所有标签页").icon("x"),
            M::new("close-all", "全部关闭").icon("x"),
            M::new("pin", if pinned { "取消锁定" } else { "锁定" })
                .icon("pin")
                .sep()
                .checked(pinned),
            note_only(
                M::new(
                    "link",
                    if linked_to.is_some() {
                        "关联标签页（已关联）"
                    } else {
                        "关联标签页…"
                    },
                )
                .icon("link")
                .checked(linked_to.is_some())
                .submenu(link_items),
            ),
            md_only(M::new("reading", "阅读").icon("book-open"))
                .checked(mode == EditorMode::Reading),
            md_only(M::new("live", "实时预览").icon("pen").icon("pen"))
                .checked(mode == EditorMode::LivePreview),
            md_only(M::new("source", "源码").icon("terminal")).checked(mode == EditorMode::Source),
            md_only(M::new("find", "在笔记中查找").icon("search"))
                .shortcut(&self.hotkey_label("find")),
            M::new("move-window", "移动至新窗口")
                .icon("external-link")
                .sep()
                .disabled(),
            M::new("split-right", "左右分屏").icon("columns"),
            M::new("split-down", "上下分屏").icon("rows"),
            md_only(M::new("rename", "重命名").icon("pen-line")).sep(),
            note_only(
                M::new("bookmark", if bookmarked { "取消收藏" } else { "收藏" }).icon("bookmark"),
            )
            .checked(bookmarked),
            md_only(M::new("merge", "将该文件合并到…").icon("merge")),
            md_only(M::new("add-property", "增加笔记属性").icon("plus")),
            M::new("export-pdf", "导出为 PDF")
                .icon("file-output")
                .disabled(),
            M::new("history", "打开版本历史")
                .icon("history")
                .sep()
                .disabled(),
            note_only(M::new("copy-path", "复制路径").icon("copy").submenu(vec![
                M::new("copy-rel", "相对路径").icon("copy"),
                M::new("copy-abs", "绝对路径").icon("copy"),
                M::new("copy-wiki", "Wikilink").icon("link"),
            ])),
            note_only(M::new("reveal-tree", "在文件列表中显示当前文件").icon("locate-fixed")),
            note_only(
                M::new("open-views", "打开当前笔记的…")
                    .icon("panel-right")
                    .submenu(vec![
                        M::new("open-outline", "大纲").icon("list"),
                        M::new("open-links", "链接（反链/出链）").icon("link"),
                        M::new("open-tags", "标签").icon("tags"),
                    ]),
            ),
            note_only(M::new("open-default", "使用默认应用打开").icon("external-link")).sep(),
            note_only(M::new("reveal-os", reveal_os_label()).icon("folder-open")),
            note_only(M::new("delete", "删除文件").icon("trash"))
                .sep()
                .danger(),
        ];
        self.open_menu(x, y, items, a);
    }

    /// Append plugin-contributed menu items (editorMenu/fileMenu).
    pub(crate) fn append_plugin_menu_items(
        &self,
        defs: &[plugin::MenuItemDef],
        context: serde_json::Value,
        items: &mut Vec<menu::MenuItem>,
        actions: &mut HashMap<String, MenuAction>,
    ) {
        use menu::MenuItem as M;
        let ctx = self.when_context();
        let defs: Vec<&plugin::MenuItemDef> = defs
            .iter()
            .filter(|def| self.when_visible(def.when.as_deref(), &ctx))
            .collect();
        for (i, def) in defs.iter().enumerate() {
            let key = format!("plugin-menu-{}-{}", def.plugin_id, def.id);
            let command_id = match &def.action {
                CommandAction::PluginCommand { command_id, .. } => command_id.clone(),
                _ => def.id.clone(),
            };
            actions.insert(
                key.clone(),
                MenuAction::PluginMenu {
                    plugin_id: def.plugin_id.clone(),
                    command_id,
                    context: context.clone(),
                },
            );
            let mut item = M::new(&key, &def.title).icon(if def.icon.is_empty() {
                "puzzle"
            } else {
                &def.icon
            });
            if i == 0 {
                item = item.sep();
            }
            items.push(item);
        }
    }

    pub(crate) fn file_context_menu(&mut self, rel: String, is_dir: bool, x: f32, y: f32) {
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        use menu::MenuItem as M;
        let mut items = if is_dir {
            a.insert(
                "new-note".into(),
                MenuAction::FolderNewNote { dir: rel.clone() },
            );
            a.insert(
                "new-qbase".into(),
                MenuAction::FolderNewQBase { dir: rel.clone() },
            );
            a.insert(
                "new-qdoc".into(),
                MenuAction::FolderNewQDoc { dir: rel.clone() },
            );
            a.insert(
                "new-folder".into(),
                MenuAction::FolderNewFolder { dir: rel.clone() },
            );
            a.insert(
                "rename".into(),
                MenuAction::FolderRename { rel: rel.clone() },
            );
            a.insert(
                "copy-rel".into(),
                MenuAction::CopyPath {
                    rel: rel.clone(),
                    kind: CopyKind::Relative,
                },
            );
            a.insert(
                "copy-abs".into(),
                MenuAction::CopyPath {
                    rel: rel.clone(),
                    kind: CopyKind::Absolute,
                },
            );
            a.insert(
                "reveal-os".into(),
                MenuAction::RevealOs { rel: rel.clone() },
            );
            a.insert(
                "delete".into(),
                MenuAction::FolderDelete { rel: rel.clone() },
            );
            let move_items = self.move_to_items(&[rel.clone()], &mut a);
            vec![
                M::new("new-note", "新建笔记").icon("pen-line"),
                M::new("new-folder", "新建文件夹").icon("folder-plus"),
                M::new("new-qbase", "新建多维表").icon("table"),
                M::new("new-qdoc", "新建富文档（块编辑器）").icon("layout-grid"),
                M::new("rename", "重命名").icon("pen-line").sep(),
                M::new("move-to", "移动到…")
                    .icon("folder-open")
                    .submenu(move_items),
                M::new("copy-path", "复制路径").icon("copy").submenu(vec![
                    M::new("copy-rel", "相对路径").icon("copy"),
                    M::new("copy-abs", "绝对路径").icon("copy"),
                ]),
                M::new("reveal-os", reveal_os_label()).icon("folder-open"),
                M::new("delete", "删除文件夹").icon("trash").sep().danger(),
            ]
        } else {
            let is_md = rel.ends_with(".md");
            a.insert("open".into(), MenuAction::FileOpen { rel: rel.clone() });
            a.insert(
                "open-new".into(),
                MenuAction::FileOpenNewTab { rel: rel.clone() },
            );
            a.insert(
                "split-right".into(),
                MenuAction::FileSplit {
                    rel: rel.clone(),
                    dir: SplitDir::Vertical,
                },
            );
            a.insert(
                "split-down".into(),
                MenuAction::FileSplit {
                    rel: rel.clone(),
                    dir: SplitDir::Horizontal,
                },
            );
            a.insert("rename".into(), MenuAction::FileRename { rel: rel.clone() });
            a.insert(
                "bookmark".into(),
                MenuAction::TabBookmark {
                    idx_rel: rel.clone(),
                },
            );
            a.insert(
                "copy-rel".into(),
                MenuAction::CopyPath {
                    rel: rel.clone(),
                    kind: CopyKind::Relative,
                },
            );
            a.insert(
                "copy-abs".into(),
                MenuAction::CopyPath {
                    rel: rel.clone(),
                    kind: CopyKind::Absolute,
                },
            );
            a.insert(
                "copy-wiki".into(),
                MenuAction::CopyPath {
                    rel: rel.clone(),
                    kind: CopyKind::Wikilink,
                },
            );
            a.insert(
                "open-default".into(),
                MenuAction::OpenDefault { rel: rel.clone() },
            );
            a.insert(
                "reveal-os".into(),
                MenuAction::RevealOs { rel: rel.clone() },
            );
            a.insert("delete".into(), MenuAction::DeleteNote { rel: rel.clone() });
            let bookmarked = self.space.bookmarks.iter().any(|b| b == &rel);
            let rename_item = M::new("rename", "重命名").icon("pen-line").sep();
            let move_items = self.move_to_items(&[rel.clone()], &mut a);
            vec![
                M::new("open", "打开").icon("file"),
                M::new("open-new", "在新标签页打开").icon("file-plus"),
                M::new("split-right", "左右分屏打开").icon("columns").sep(),
                M::new("split-down", "上下分屏打开").icon("rows"),
                if is_md {
                    rename_item
                } else {
                    rename_item.disabled()
                },
                M::new("move-to", "移动到…")
                    .icon("folder-open")
                    .submenu(move_items),
                M::new("bookmark", if bookmarked { "取消收藏" } else { "收藏" })
                    .icon("bookmark")
                    .checked(bookmarked),
                M::new("copy-path", "复制路径").icon("copy").submenu(vec![
                    M::new("copy-rel", "相对路径").icon("copy"),
                    M::new("copy-abs", "绝对路径").icon("copy"),
                    M::new("copy-wiki", "Wikilink").icon("link"),
                ]),
                M::new("open-default", "使用默认应用打开")
                    .icon("external-link")
                    .sep(),
                M::new("reveal-os", reveal_os_label()).icon("folder-open"),
                M::new("delete", "删除").icon("trash").sep().danger(),
            ]
        };
        let defs = self.core.registry.file_menu.clone();
        self.append_plugin_menu_items(
            &defs,
            serde_json::json!({"path": rel, "isDir": is_dir}),
            &mut items,
            &mut a,
        );
        self.open_menu(x, y, items, a);
    }
}

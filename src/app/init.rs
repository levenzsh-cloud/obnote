//! AppView: init (split from main.rs, mechanical move).

use crate::*;

impl AppView {
    pub(crate) fn new(index: VaultIndex, cx: &mut Context<Self>) -> Self {
        let settings = Settings::load(&index.root);
        let ws = WorkspaceState::load(&index.root);
        let registry = plugin::build_registry_with(
            PluginOptions {
                inspiration: settings.inspiration_enabled,
                graph: settings.core_graph_enabled,
                canvas: settings.core_canvas_enabled,
                daily: settings.core_daily_enabled,
                templates: settings.core_templates_enabled,
            },
            &[],
        );

        let mut layout = ws.layout.clone().unwrap_or_else(|| {
            let mut tabs: Vec<String> = Vec::new();
            for candidate in [
                "欢迎使用 obnote.md",
                "项目/GPUI 复刻计划.md",
                "知识库/双链与图谱.md",
            ] {
                if index.contains(candidate) {
                    tabs.push(candidate.to_string());
                }
            }
            if tabs.is_empty() {
                if let Some(first) = index.entries.keys().next() {
                    tabs.push(first.clone());
                }
            }
            Node::Leaf(Leaf::new(1, tabs))
        });
        layout.retain_tabs(&|t| {
            index.contains_file(t) || is_empty_tab(t) || t.starts_with("plugin:")
        });
        let focused_leaf = if layout.leaf(ws.focused_leaf).is_some() {
            ws.focused_leaf
        } else {
            layout.first_leaf_id()
        };
        let next_id = layout.max_id() + 1;

        let demo = std::env::var("OBNOTE_DEMO").unwrap_or_default();
        let ai_state = ai_ui::AiState::new(&index.root);
        let custom_themes = theme::load_custom_themes(&index.root);
        let custom_snippets = theme::load_custom_snippets(&index.root);
        let bookmarks = load_bookmarks(&index.root);
        let hotkeys = hotkeys::Hotkeys::load(&index.root);
        // Restore per-leaf history stacks for leaves that still exist.
        let histories: HashMap<u64, NavHistory> = ws
            .histories
            .iter()
            .filter_map(|(id, hist)| {
                let id: u64 = id.parse().ok()?;
                if layout.leaf(id).is_some() {
                    Some((id, hist.clone()))
                } else {
                    None
                }
            })
            .collect();
        let folds = load_folds(&index.root);
        let vault_root = index.root.clone();
        let caret_state = Rc::new(RefCell::new(CaretState {
            on: true,
            rects: Vec::new(),
            color: 0,
        }));
        let caret_layer = cx.new(|_| CaretLayer {
            state: caret_state.clone(),
        });
        let mut view = AppView {
            core: CoreState {
                index,
                registry,
                settings,
                focus: cx.focus_handle(),
                win_w: 1440.,
                win_h: 900.,
                status_msg: String::new(),
                toast: None,
                toast_seen: String::new(),
                save_gen: 0,
            },
            space: SpaceState {
                layout,
                focused_leaf,
                next_id,
                histories,
                nav_suppress: false,
                recent_notes: Vec::new(),
                last_active_rel: None,
                bookmarks,
            },
            sidebar: SidebarState {
                left_width: ws.left_width,
                right_width: ws.right_width,
                collapsed_dirs: ws.collapsed_dirs.iter().cloned().collect(),
                left_visible: ws.left_visible,
                right_visible: ws.right_visible,
                left_view: LeftView::from_str(&ws.left_view),
                right_view: RightView::from_str(&ws.right_view),
                sort_by_mtime: ws.sort_by_mtime,
                tree_scroll: ScrollHandle::new(),
                tree_locate: RefCell::new(false),
                tree_locate_rel: RefCell::new(None),
                search_query: String::new(),
                search_focused: false,
                search_index: 0,
                search_scroll: ScrollHandle::new(),
                search_cache: RefCell::new(None),
                tree_rename: None,
                tree_sel: tree_select::TreeSelection::default(),
                tree_focused: false,
                tree_focused_at: Instant::now(),
                tree_drag: None,
                suppress_tree_click: false,
                right_scroll: ScrollHandle::new(),
                bookmarks_scroll: ScrollHandle::new(),
                left_anim: None,
                right_anim: None,
                left_shown_w: if ws.left_visible { ws.left_width } else { 0. },
                right_shown_w: if ws.right_visible { ws.right_width } else { 0. },
                anim_ticking: false,
                index_spin_start: None,
            },
            tabs: TabsState {
                tab_drag: None,
                suppress_tab_click: false,
                leaf_rects: RefCell::new(HashMap::new()),
                tab_bar_rects: RefCell::new(HashMap::new()),
                tab_fade: None,
                pending_link_new_tab: false,
            },
            edit: EditState {
                editors: HashMap::new(),
                editor_scrolls: HashMap::new(),
                editor_layouts: RefCell::new(HashMap::new()),
                editor_geom_cache: RefCell::new(HashMap::new()),
                editor_line_cache: RefCell::new(HashMap::new()),
                reading_scrolls: HashMap::new(),
                reading_cache: RefCell::new(HashMap::new()),
                reading_sel: None,
                reading_hover_link: None,
                editor_hover_link: None,
                caret_follow: HashSet::new(),
                caret_state,
                caret_layer,
                editor_drag: None,
                folds,
                goal_x: None,
                props_panel_bottom: Rc::new(RefCell::new(HashMap::new())),
                demo_fold_arrows: demo == "folding",
                demo_divider: demo.starts_with("divider"),
                scrollbar_drag: None,
                find: None,
                find_cache: RefCell::new(None),
                code_block_fill: RefCell::new(None),
                active_input: ActiveInput::None,
                active_input_at: Instant::now(),
                editing_field: None,
                drag: None,
            },
            overlays: OverlaysState {
                context_menu: None,
                confirm: None,
                merge_source: None,
                palette_open: demo == "palette",
                palette_mode: PaletteMode::Commands,
                palette_query: String::new(),
                palette_index: 0,
                palette_scroll: ScrollHandle::new(),
                palette_scroll_to: RefCell::new(None),
                snippet_popup: None,
                snippet_dismissed: None,
                demo_tooltip: demo == "tooltip",
            },
            prefs: PrefsState {
                settings_open: demo.starts_with("settings"),
                settings_page: if demo == "settings-plugins" {
                    SettingsPage::CorePlugins
                } else if demo.starts_with("settings-editor") {
                    SettingsPage::Editor
                } else if demo.starts_with("settings-hotkeys") {
                    SettingsPage::Hotkeys
                } else {
                    SettingsPage::Appearance
                },
                settings_modal_w: ws.settings_modal_w,
                settings_modal_h: ws.settings_modal_h,
                market_modal_w: ws.market_modal_w,
                market_modal_h: ws.market_modal_h,
                settings_modal_pos: ws.settings_modal_pos,
                market_modal_pos: ws.market_modal_pos,
                hotkey_query: String::new(),
                hotkeys,
                hotkey_recording: None,
                hotkey_conflict: None,
                hotkey_error: None,
                settings_scroll: ScrollHandle::new(),
                plugin_scroll: ScrollHandle::new(),
                custom_themes,
                custom_snippets,
            },
            sync: SyncState {
                index_rx: None,
                watcher: None,
                self_writes: HashMap::new(),
                conflicts: HashMap::new(),
                deleted_open: HashSet::new(),
                rename_target: None,
                activation_sub: None,
            },
            plugins: PluginsState {
                discovered_plugins: Vec::new(),
                trust_store: TrustStore::load(),
                loaded_plugins: HashMap::new(),
                plugin_errors: HashMap::new(),
                approval_pending: None,
                uninstall_pending: None,
                plugin_sidebar: None,
                plugin_view_cache: HashMap::new(),
                plugin_settings_cache: HashMap::new(),
                code_block_cache: RefCell::new(HashMap::new()),
                plugin_input: schema_ui::SchemaInputState::default(),
                plugin_input_target: None,
                plugin_input_rect: (0., 0.),
                plugin_popover: None,
                plugin_status: HashMap::new(),
                plugin_usage: plugin_api::UsageLog::new(),
                plugin_search_cache: None,
                plugin_view_titles: HashMap::new(),
                pending_plugin_events: Vec::new(),
                event_throttle: plugin_api::EventThrottle::new(),
                schedule_next: HashMap::new(),
                schedule_last_check: Instant::now(),
                pending_clipboard_write: None,
                plugin_logs: Vec::new(),
                author_trust: market::AuthorTrustStore::load(),
                plugin_mtimes: HashMap::new(),
                last_hot_reload_check: Instant::now(),
                market: market_ui::MarketState::default(),
            },
            data: DataState {
                prop_types: std::collections::BTreeMap::new(),
                props_collapsed: HashSet::new(),
                prop_edit: None,
                base_states: HashMap::new(),
                qbase_states: HashMap::new(),
                qbase_backlink_cache: RefCell::new(None),
                qdoc_states: HashMap::new(),
                qdoc_clip_stash: None,
                base_col_widths: HashMap::new(),
                asset_filter: None,
                asset_selected: None,
                asset_edit: None,
                csv: None,
                graph_state: graph_ui::GraphState::load(&vault_root, &demo),
                canvas_states: HashMap::new(),
            },
            assist: AssistState {
                ai: ai_state,
                mcp: mcp_ui::McpUiState::new(),
            },
            shell: ShellState {
                welcome: demo == "welcome" || std::env::var("OBNOTE_WELCOME").is_ok(),
                welcome_new_path: release::default_new_vault_path()
                    .to_string_lossy()
                    .into_owned(),
                welcome_open_path: String::new(),
                welcome_error: None,
                update_status: None,
                update_checking: false,
                update_rx: None,
                vault_switcher_open: false,
                vault_switcher_mode: "list",
                vault_new_name: String::new(),
                vault_new_parent: release::default_new_vault_path()
                    .parent()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                vault_open_path: String::new(),
                vault_switch_error: None,
            },
        };
        view.load_prop_types();
        // Screenshot states for the topbar slice (theme/sidebar overrides
        // are in-memory only, never persisted).
        if demo.contains("light") {
            view.core.settings.theme = ThemeKind::Light;
        }
        if demo.contains("dark") {
            view.core.settings.theme = ThemeKind::Dark;
        }
        // Editor-switch screenshot states (in-memory only).
        if demo.starts_with("settings-editor") || demo == "editor-banner" {
            view.core.settings.default_editor = DefaultEditor::Block;
        }
        if demo == "editor-banner" {
            view.space.layout = Node::Leaf(Leaf::new(1, vec!["欢迎使用 obnote.md".to_string()]));
            view.space.focused_leaf = 1;
            view.space.next_id = 2;
        }
        if demo == "empty-state" || demo == "empty-state-light" {
            view.ensure_sample_qbase();
            view.space.layout = Node::Leaf(Leaf::new(1, vec!["obnote:empty:1".to_string()]));
            view.space.focused_leaf = 1;
            view.space.next_id = 2;
        }
        if demo.starts_with("topbar") {
            view.sidebar.left_visible = !demo.contains("closed");
            view.sidebar.right_visible = !demo.contains("closed");
            let mut tabs: Vec<String> = Vec::new();
            for candidate in [
                "欢迎使用 obnote.md",
                "项目/GPUI 复刻计划.md",
                "知识库/双链与图谱.md",
            ] {
                if view.core.index.entries.contains_key(candidate) {
                    tabs.push(candidate.to_string());
                }
            }
            view.space.layout = Node::Leaf(Leaf::new(1, tabs));
            view.space.focused_leaf = 1;
            view.space.next_id = 2;
        }
        if demo == "split" || demo == "topbar-split" {
            // Screenshot state: a right split showing the second note.
            let tab = view
                .core
                .index
                .entries
                .keys()
                .find(|k| k.contains("GPUI"))
                .cloned()
                .or_else(|| view.active_rel());
            view.split_focused(SplitDir::Vertical, tab);
        }
        if demo == "narrow" {
            view.sidebar.left_width = 196.;
            view.sidebar.right_width = 224.;
        }
        if demo == "index-search" {
            view.sidebar.left_visible = true;
            view.sidebar.left_view = LeftView::Search;
            view.sidebar.search_query = "插件".to_string();
        }
        if demo == "tree-multiselect" {
            // Screenshot state: file-tree multi-selection highlight
            // (Cmd/Ctrl+click toggles) with keyboard cursor row.
            view.sidebar.left_visible = true;
            view.sidebar.right_visible = true;
            view.sidebar.left_view = LeftView::Files;
            view.sidebar.collapsed_dirs.clear();
            for rel in [
                "知识库/双链与图谱.md",
                "项目/GPUI 复刻计划.md",
                "项目/插件系统设计.md",
            ] {
                if view.core.index.contains_file(rel) {
                    view.sidebar.tree_sel.toggle(rel);
                }
            }
            view.sidebar.tree_sel.cursor = Some("项目/插件系统设计.md".to_string());
            view.sidebar.tree_focused = true;
        }
        if demo == "graph" || demo == "graph-local" {
            // Screenshot state: force the graph tab open in the
            // focused leaf (global, or local around the welcome note).
            view.sidebar.left_visible = true;
            view.sidebar.right_visible = true;
            if let Some(leaf) = view.space.layout.leaf_mut(view.space.focused_leaf) {
                leaf.graph = true;
            }
            if demo == "graph-local" {
                view.data.graph_state.local = true;
                view.data.graph_state.center = Some("欢迎使用 obnote.md".to_string());
                view.data.graph_state.depth = 2;
            }
        }
        if demo == "canvas" {
            view.sidebar.left_visible = true;
            view.sidebar.right_visible = true;
            view.space.layout =
                Node::Leaf(Leaf::new(1, vec!["项目/ObNote 路线图.canvas".to_string()]));
            view.space.focused_leaf = 1;
            view.space.next_id = 2;
        }
        if demo.starts_with("divider") {
            view.sidebar.left_visible = true;
            view.sidebar.right_visible = true;
        }
        if demo == "folding" || demo == "replace" {
            // Screenshot state: heading folded (+ list item when the
            // note has nested items), fold arrows forced visible;
            // "replace" additionally opens the replace bar.
            view.sidebar.left_visible = true;
            view.sidebar.right_visible = true;
            view.space.layout = Node::Leaf(Leaf::new(1, vec!["欢迎使用 obnote.md".to_string()]));
            view.space.focused_leaf = 1;
            view.space.next_id = 2;
            if let Some(leaf) = view.space.layout.leaf_mut(1) {
                leaf.set_active_mode(tab_mode_of(EditorMode::LivePreview));
            }
            let rel = "欢迎使用 obnote.md".to_string();
            view.ensure_editor(1, &rel);
            if let Some(ed) = view.edit.editors.get(&(1, rel.clone())) {
                let text = &ed.text;
                let ranges = fold::foldable_ranges(text);
                let mut set = HashSet::new();
                for (i, line) in text.split('\n').enumerate() {
                    let want = line.starts_with("## 本周计划") || line.contains("双向链接");
                    if want && ranges.iter().any(|r| r.header == i) {
                        set.insert(i);
                    }
                }
                view.edit.folds.insert(rel.clone(), set);
                if let Some(ed) = view.edit.editors.get_mut(&(1, rel.clone())) {
                    let at = ed.text.find("核心概念").unwrap_or(0);
                    ed.anchor = at;
                    ed.head = at;
                }
            }
            // Scroll so the folded 本周计划 heading is in frame.
            view.edit
                .editor_scrolls
                .entry(1)
                .or_insert_with(ScrollHandle::new)
                .set_offset(point(px(0.), px(-330.)));
            if demo == "replace" {
                view.edit.find = Some(FindState {
                    leaf: 1,
                    query: "插件".to_string(),
                    current: 0,
                    focused: true,
                    replacement: "扩展".to_string(),
                    replace_open: true,
                    focus_replace: false,
                    case_sensitive: false,
                    use_regex: false,
                    message: None,
                });
                view.edit.active_input = ActiveInput::Find;
            }
        }
        // Screenshot states for the P1 plugin platform. The demo config
        // dir is isolated via OBNOTE_CONFIG_DIR by the screenshot script,
        // so trust/approval here never touches the user's real store.
        if demo.starts_with("plugin-") {
            view.install_example_plugin();
            view.install_builtin_plugin("daily-quote");
            view.reload_plugins();
            if demo == "plugin-settings" {
                view.prefs.settings_open = true;
                view.prefs.settings_page = SettingsPage::CommunityPlugins;
            } else if demo == "plugin-approval" {
                view.prefs.settings_open = true;
                view.prefs.settings_page = SettingsPage::CommunityPlugins;
                view.plugins.approval_pending = Some("daily-quote".to_string());
            } else if demo == "plugin-log" {
                let root = view.core.index.root.clone();
                view.plugins.trust_store.set_trusted(&root, true);
                if let Some(manifest) = view
                    .plugins
                    .discovered_plugins
                    .iter()
                    .find(|d| d.id() == "daily-quote")
                    .and_then(|d| d.manifest.clone())
                {
                    view.plugins.trust_store.approve_manifest(&root, &manifest);
                }
                if !view
                    .core
                    .settings
                    .enabled_plugins
                    .iter()
                    .any(|id| id == "daily-quote")
                {
                    view.core
                        .settings
                        .enabled_plugins
                        .push("daily-quote".to_string());
                }
                view.reload_plugins();
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                for (method, ok, detail, ago) in [
                    ("vault.deleteNote", true, "旧草稿.md", 3600),
                    ("ai.complete", true, "完成", 1800),
                    ("clipboard.read", true, "读取 128 字节", 900),
                    (
                        "net.fetch",
                        false,
                        "GET evil.example.com → 拒绝：域名不在已批准白名单",
                        300,
                    ),
                    ("net.fetch", true, "GET v1.hitokoto.cn → 200", 42),
                ] {
                    view.plugins
                        .plugin_usage
                        .record("daily-quote", method, ok, detail, now - ago);
                }
                view.prefs.settings_open = true;
                view.prefs.settings_page = SettingsPage::CommunityPlugins;
                view.prefs
                    .settings_scroll
                    .set_offset(point(px(0.), px(-420.)));
            } else if demo == "plugin-permissions" {
                // Screenshot: per-item permission management — one
                // grant revoked, network scope rows, plus a revoked
                // installed plugin warning on word-stats.
                let root = view.core.index.root.clone();
                view.plugins.trust_store.set_trusted(&root, true);
                if let Some(manifest) = view
                    .plugins
                    .discovered_plugins
                    .iter()
                    .find(|d| d.id() == "daily-quote")
                    .and_then(|d| d.manifest.clone())
                {
                    view.plugins.trust_store.approve_manifest(&root, &manifest);
                }
                view.plugins.trust_store.revoke_permission(
                    &root,
                    "daily-quote",
                    plugin::Permission::EditorWrite,
                );
                if !view
                    .core
                    .settings
                    .enabled_plugins
                    .iter()
                    .any(|id| id == "daily-quote")
                {
                    view.core
                        .settings
                        .enabled_plugins
                        .push("daily-quote".to_string());
                }
                view.plugins.market.revoked = vec![market::RevokedEntry {
                    id: "word-stats".into(),
                    version: None,
                    reason: "示例吊销：旧版存在数据外泄风险".into(),
                }];
                view.plugins.market.revocation_known = true;
                view.reload_plugins();
                view.prefs.settings_open = true;
                view.prefs.settings_page = SettingsPage::CommunityPlugins;
                view.prefs
                    .settings_scroll
                    .set_offset(point(px(0.), px(-560.)));
            } else if demo == "plugin-view" {
                let root = view.core.index.root.clone();
                view.plugins.trust_store.set_trusted(&root, true);
                if let Some(manifest) = view
                    .plugins
                    .discovered_plugins
                    .iter()
                    .find(|d| d.id() == "word-stats")
                    .and_then(|d| d.manifest.clone())
                {
                    view.plugins
                        .trust_store
                        .approve(&root, "word-stats", &manifest.permissions);
                }
                if !view
                    .core
                    .settings
                    .enabled_plugins
                    .iter()
                    .any(|id| id == "word-stats")
                {
                    view.core
                        .settings
                        .enabled_plugins
                        .push("word-stats".to_string());
                }
                view.reload_plugins();
                view.open_plugin_view("word-stats", "stats");
            }
        }
        // Screenshot states for the TSX plugin track: task-board
        // sidebar view, and the same view after a hot-reload edit.
        if demo.starts_with("tsx-") {
            view.install_builtin_plugin("task-board");
            let root = view.core.index.root.clone();
            view.plugins.trust_store.set_trusted(&root, true);
            if let Some(manifest) = view
                .plugins
                .discovered_plugins
                .iter()
                .find(|d| d.id() == "task-board")
                .and_then(|d| d.manifest.clone())
            {
                view.plugins.trust_store.approve_manifest(&root, &manifest);
            }
            if !view
                .core
                .settings
                .enabled_plugins
                .iter()
                .any(|id| id == "task-board")
            {
                view.core
                    .settings
                    .enabled_plugins
                    .push("task-board".to_string());
            }
            view.reload_plugins();
            view.sidebar.right_width = 360.;
            view.open_plugin_view("task-board", "main");
            if demo == "tsx-hotreload" {
                // Simulate the dev loop: edit main.tsx on disk, let
                // hot reload pick it up, view re-renders in place.
                view.core.settings.plugin_dev_hot_reload = true;
                view.snapshot_plugin_mtimes();
                let path = root.join(".obnote/plugins/task-board/main.tsx");
                if let Ok(source) = std::fs::read_to_string(&path) {
                    let edited = source.replace(
                        "<Heading level={2}>任务看板</Heading>",
                        "<Heading level={2}>任务看板 · 热更新</Heading>",
                    );
                    let _ = std::fs::write(&path, edited);
                }
                view.plugins.last_hot_reload_check =
                    Instant::now() - std::time::Duration::from_secs(2);
                view.hot_reload_check();
            }
        }
        // Screenshot states for the first-party calendar plugin:
        // calendar-month / calendar-week / calendar-day /
        // calendar-light (month, light theme). The view kind is
        // seeded through the plugin's own storage preference.
        if demo.starts_with("calendar-") {
            view.install_builtin_plugin("calendar");
            let root = view.core.index.root.clone();
            view.plugins.trust_store.set_trusted(&root, true);
            if let Some(manifest) = view
                .plugins
                .discovered_plugins
                .iter()
                .find(|d| d.id() == "calendar")
                .and_then(|d| d.manifest.clone())
            {
                view.plugins.trust_store.approve_manifest(&root, &manifest);
            }
            if !view
                .core
                .settings
                .enabled_plugins
                .iter()
                .any(|id| id == "calendar")
            {
                view.core
                    .settings
                    .enabled_plugins
                    .push("calendar".to_string());
            }
            let kind = demo.trim_start_matches("calendar-");
            let pref = match kind {
                "week" | "drag-week" => "week",
                "day" => "day",
                _ => "month",
            };
            let _ = vaultfs::atomic_write(
                &root,
                ".obnote/plugins/calendar/data.json",
                format!("{{\"calendar.view\":\"{pref}\"}}").as_bytes(),
            );
            if kind == "light" {
                view.core.settings.theme = settings::ThemeKind::Light;
                view.core.settings.theme_id = "light".to_string();
            }
            view.reload_plugins();
            view.open_plugin_view("calendar", "main");
            if kind == "drag" || kind == "drag-week" {
                // Screenshot: mid-drag state — the cross-day
                // entry is being dragged to 2026-12-28, source
                // dimmed, target cell shows the ghost preview.
                let start = schema_calendar::days_from_civil(2026, 12, 24);
                schema_drag::stage_demo(
                    schema_drag::SchemaDrag {
                        owner: "calendar".to_string(),
                        payload: serde_json::json!({"entryId": "note:项目/日历插件验收.md"}),
                        label: "日历插件验收".to_string(),
                        kind: schema_drag::DragKind::Calendar(schema_drag::CalendarDrag {
                            entry_id: "note:项目/日历插件验收.md".to_string(),
                            title: "日历插件验收".to_string(),
                            start,
                            start_min: None,
                            end: start + 2,
                            end_min: None,
                            all_day: true,
                            had_end: true,
                            color: Some(0x2f9e6e),
                        }),
                    },
                    if kind == "drag-week" {
                        schema_drag::DragHover {
                            key: "demo".to_string(),
                            day: Some(schema_calendar::days_from_civil(2026, 12, 25)),
                            minutes: Some(14 * 60),
                            all_day_zone: false,
                        }
                    } else {
                        schema_drag::DragHover {
                            key: "demo".to_string(),
                            day: Some(schema_calendar::days_from_civil(2026, 12, 28)),
                            minutes: None,
                            all_day_zone: true,
                        }
                    },
                    std::rc::Rc::new(|_, _, _, _| {}),
                );
            }
        }
        // Screenshot states for the first-party tasks plugin:
        // tasks-today / tasks-light (list), tasks-menu (row menu
        // open), tasks-datepicker (month panel open).
        if demo.starts_with("tasks-") {
            view.install_builtin_plugin("tasks");
            let root = view.core.index.root.clone();
            view.plugins.trust_store.set_trusted(&root, true);
            if let Some(manifest) = view
                .plugins
                .discovered_plugins
                .iter()
                .find(|d| d.id() == "tasks")
                .and_then(|d| d.manifest.clone())
            {
                view.plugins.trust_store.approve_manifest(&root, &manifest);
            }
            if !view
                .core
                .settings
                .enabled_plugins
                .iter()
                .any(|id| id == "tasks")
            {
                view.core.settings.enabled_plugins.push("tasks".to_string());
            }
            let kind = demo.trim_start_matches("tasks-");
            if kind == "light" {
                view.core.settings.theme = settings::ThemeKind::Light;
                view.core.settings.theme_id = "light".to_string();
            }
            view.reload_plugins();
            view.open_plugin_view("tasks", "main");
            if kind == "menu" {
                // Stage the first row's menu at its anchor (items
                // mirror the plugin's row menu; screenshot only).
                let items = schema_popover::parse_menu_items(&serde_json::json!([
                    {"id": "open", "label": "打开笔记", "icon": "file"},
                    {"separator": true},
                    {"id": "today", "label": "设为今天", "icon": "calendar"},
                    {"id": "tomorrow", "label": "设为明天", "icon": "calendar-days"},
                    {"id": "pick-date", "label": "选择日期…", "icon": "calendar-clock"},
                    {"id": "clear-date", "label": "清除日期", "icon": "x"},
                    {"separator": true},
                    {"id": "priority-high", "label": "优先级：高", "icon": "flame", "checked": true},
                    {"id": "priority-medium", "label": "优先级：中"},
                    {"id": "priority-low", "label": "优先级：低"},
                    {"id": "priority-none", "label": "优先级：无"},
                    {"separator": true},
                    {"id": "delete", "label": "删除任务行", "icon": "trash", "danger": true},
                ]));
                let mut actions: HashMap<String, MenuAction> = HashMap::new();
                let mut host_items = schema_popover::to_host_menu_items(&items);
                for (i, host) in host_items.iter_mut().enumerate() {
                    host.id = format!("schema-menu-{i}");
                    actions.insert(
                        host.id.clone(),
                        MenuAction::PluginSchema {
                            plugin_id: "tasks".to_string(),
                            view_id: "main".to_string(),
                            event: String::new(),
                            payload: serde_json::json!({}),
                        },
                    );
                }
                view.open_menu(1010., 330., host_items, actions);
            }
            if kind == "datepicker" {
                view.plugins.plugin_popover = Some(PluginPopover {
                    plugin_id: "tasks".to_string(),
                    view_id: "main".to_string(),
                    event: String::new(),
                    x: 1010.,
                    y: 330.,
                    state: schema_popover::date_picker_state("2026-12-24", "2026-12-24", 1),
                    allow_clear: true,
                    clear_label: "清除".to_string(),
                    today_label: "今天".to_string(),
                });
            }
        }
        // Screenshot states for the first-party ai-chat plugin:
        // ai-chat (dark) / ai-chat-light. Seeds a conversation
        // (Markdown bubbles + citations) plus one queued question,
        // which the plugin sends on load — the Mock provider then
        // streams a real reply into the shot.
        if demo == "ai-chat" || demo == "ai-chat-light" || demo == "ai-chat-long" {
            view.install_builtin_plugin("ai-chat");
            let root = view.core.index.root.clone();
            view.plugins.trust_store.set_trusted(&root, true);
            if let Some(manifest) = view
                .plugins
                .discovered_plugins
                .iter()
                .find(|d| d.id() == "ai-chat")
                .and_then(|d| d.manifest.clone())
            {
                view.plugins.trust_store.approve_manifest(&root, &manifest);
            }
            if !view
                .core
                .settings
                .enabled_plugins
                .iter()
                .any(|id| id == "ai-chat")
            {
                view.core
                    .settings
                    .enabled_plugins
                    .push("ai-chat".to_string());
            }
            if demo == "ai-chat-light" {
                view.core.settings.theme = settings::ThemeKind::Light;
                view.core.settings.theme_id = "light".to_string();
            }
            // ai-chat-long: 1000-message session for VirtualList
            // screenshots/perf (OBNOTE_DEMO_SCROLL_ITEM parks it
            // mid-list; only visible rows are built).
            let long_messages: Vec<serde_json::Value> = (0..1000)
                .map(|i| {
                    if i % 2 == 0 {
                        serde_json::json!({"id": format!("u{i}"), "role": "user",
                            "status": "done", "text": format!("第 {} 个问题：插件系统如何保证安全？", i / 2)})
                    } else {
                        serde_json::json!({"id": format!("a{i}"), "role": "assistant",
                            "status": "done", "model": "mock · mock-1",
                            "text": format!("## 回答 {}\n\n这是第 {} 条消息。**受限模式**默认不运行第三方代码，权限逐项审批、逐项可撤销。\n\n- 签名与吊销\n- 网络围栏\n- 逐权限撤销\n\n> 插件永远拿不到 API Key。", i / 2, i)})
                    }
                })
                .collect();
            let seed = if demo == "ai-chat-long" {
                serde_json::json!({"chat": {
                    "messages": long_messages,
                    "settings": {"citeVault": true,
                        "systemPrompt": "你是 ObNote 里的 AI 助手。"},
                    "queue": [],
                }})
            } else {
                serde_json::json!({"chat": {
                    "messages": [
                        {"id": "u1", "role": "user", "status": "done",
                         "text": "ObNote 的插件系统是怎么保证安全的？"},
                        {"id": "a1", "role": "assistant", "status": "done",
                         "model": "mock · mock-1",
                         "citations": [
                             {"path": "项目/插件系统设计.md", "title": "插件系统设计"},
                             {"path": "项目/ObNote 路线图.md", "title": "ObNote 路线图"},
                         ],
                         "text": "## 三层防线 [1]\n\n- **受限模式**：新 Vault 默认不运行第三方代码，信任记录存在 Vault 之外\n- **逐项审批**：`ai:invoke`、`vault:write` 等权限逐项批准，可逐项撤销\n- **签名与吊销**：市场包 Ed25519 签名，吊销名单离线也能拦截\n\n> 插件永远拿不到 API Key，调用经宿主转发。\n\n```ts\nconst handle = obnote.ai.complete({ messages, onChunk });\nhandle.cancel(); // 停止生成\n```\n\n| 轨道 | 状态 |\n| --- | --- |\n| TSX | 唯一公开轨道 |\n| WASM | 已移除 |"},
                        {"id": "u2", "role": "user", "status": "done",
                         "text": "那日历和任务也是插件吗？"},
                        {"id": "a2", "role": "assistant", "status": "done",
                         "model": "mock · mock-1",
                         "text": "是的，都是**一方 TSX 插件**，和第三方走同一条边界：日历用宿主 `Calendar` 组件，任务用 `Menu` / `DatePicker` / `Editable`，本对话用 `Markdown` + `Composer`。详见 [[插件系统设计]]。"},
                    ],
                    "settings": {"citeVault": true,
                        "systemPrompt": "你是 ObNote 里的 AI 助手。回答简洁准确，用 Markdown 排版；引用资料时标注 [n]。"},
                    "queue": ["插件系统设计 权限审批"],
                }})
            };
            let _ = vaultfs::atomic_write(
                &root,
                ".obnote/plugins/ai-chat/data.json",
                seed.to_string().as_bytes(),
            );
            view.reload_plugins();
            view.open_plugin_view("ai-chat", "main");
        }
        if demo == "snippets" || demo == "when-palette" {
            // Screenshot: snippet completion popup over the editor
            // (daily-quote contributes ;quote / ;date).
            view.install_builtin_plugin("daily-quote");
            let root = view.core.index.root.clone();
            view.plugins.trust_store.set_trusted(&root, true);
            if let Some(manifest) = view
                .plugins
                .discovered_plugins
                .iter()
                .find(|d| d.id() == "daily-quote")
                .and_then(|d| d.manifest.clone())
            {
                view.plugins.trust_store.approve_manifest(&root, &manifest);
            }
            if !view
                .core
                .settings
                .enabled_plugins
                .iter()
                .any(|id| id == "daily-quote")
            {
                view.core
                    .settings
                    .enabled_plugins
                    .push("daily-quote".to_string());
            }
            view.reload_plugins();
            if demo == "when-palette" {
                // Reading mode: insert-quote's when
                // (mode != 'reading') hides it from the palette;
                // the open command and snippets stay listed.
                if let Some(leaf) = view.space.layout.leaf_mut(view.space.focused_leaf) {
                    leaf.set_active_mode(tab_mode_of(EditorMode::Reading));
                }
                view.open_palette(PaletteMode::Commands);
                view.overlays.palette_query = "每日".to_string();
            }
            if demo == "snippets" {
                if let Some(rel) = view.active_rel() {
                    let leaf = view.space.focused_leaf;
                    view.ensure_editor(leaf, &rel);
                    if let Some(ed) = view.edit.editors.get_mut(&(leaf, rel)) {
                        // Type the trigger right after the first heading
                        // so the popup anchors on screen.
                        let at = ed
                            .text
                            .find("\n# ")
                            .and_then(|h| ed.text[h + 1..].find('\n').map(|e| h + 1 + e))
                            .unwrap_or(ed.text.len());
                        ed.text.insert_str(at, "\n;quo");
                        ed.set_caret(at + 5, false);
                    }
                    view.refresh_snippet_popup();
                    // Re-render once layout exists so the popup anchors
                    // on the real caret (first frame has no layout).
                    cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(800))
                            .await;
                        let _ = this.update(cx, |_, cx| cx.notify());
                    })
                    .detach();
                }
            }
        }
        if demo == "github-install" || demo == "github-confirm" {
            view.prefs.settings_open = true;
            view.prefs.settings_page = SettingsPage::CommunityPlugins;
            view.plugins.market.github_repo = "acme/task-board".into();
            if demo == "github-confirm" {
                if let Some(files) = market::builtin_package_files("task-board") {
                    if let Ok(package) = market::verify_package(&market::tar_write(&files)) {
                        view.plugins.market.pending = Some(market_ui::PendingInstall {
                            package,
                            trust: market::TrustLevel::Unsigned,
                            source: Some(github_install::PluginSource {
                                repo: "acme/task-board".into(),
                                tag: "v1.0.0".into(),
                                version: "1.0.0".into(),
                                asset_sha256: "0123456789abcdef0123456789abcdef".into(),
                                release_url: String::new(),
                            }),
                            show_source: true,
                            warning: None,
                        });
                    }
                }
            }
        }
        if demo == "market-revoked" {
            // Screenshot: revoked market card (red, not installable)
            // next to normal built-in entries.
            view.core.settings.market_registry_url = String::new();
            view.open_market();
            let mut evil = market::CatalogEntry::default();
            evil.id = "acme.evil".into();
            evil.name = "快速同步助手".into();
            evil.version = "2.3.1".into();
            evil.author = "Acme".into();
            evil.description = "把笔记同步到云端（示例条目）。".into();
            evil.permissions = vec![plugin::Permission::VaultRead, plugin::Permission::Network];
            evil.kind = plugin::PluginKind::Declarative;
            evil.downloads = 4210;
            evil.commit = Some("0123456789abcdef0123456789abcdef01234567".into());
            evil.package_url = Some(
                "https://raw.githubusercontent.com/acme/evil/0123456789abcdef0123456789abcdef01234567/evil.obnote-plugin"
                    .into(),
            );
            view.plugins.market.entries.insert(0, evil);
            view.plugins.market.revoked = vec![market::RevokedEntry {
                id: "acme.evil".into(),
                version: Some("2.3.1".into()),
                reason: "该版本被发现把笔记内容发送到未声明的服务器".into(),
            }];
            view.plugins.market.revocation_known = true;
            view.plugins.market.source_note = "远程注册表 + 内置目录 · 吊销 1 条".into();
        }
        // Screenshot states for the editor slice.
        if demo.starts_with("editor-") {
            let mode = if demo == "editor-source" {
                EditorMode::Source
            } else {
                EditorMode::LivePreview
            };
            if let Some(leaf) = view.space.layout.leaf_mut(view.space.focused_leaf) {
                leaf.set_active_mode(tab_mode_of(mode));
            }
            if let Some(rel) = view.active_rel() {
                let leaf = view.space.focused_leaf;
                view.ensure_editor(leaf, &rel);
                if let Some(ed) = view.edit.editors.get_mut(&(leaf, rel)) {
                    if demo == "editor-ime" {
                        let at = ed.text.find("核心概念").unwrap_or(0);
                        ed.anchor = at;
                        ed.head = at;
                        ed.set_marked(None, "shurufa zuzi zhong", None);
                    } else {
                        let at = ed.text.find("纯 Rust").unwrap_or(0);
                        ed.anchor = at;
                        ed.head = at + "纯 Rust + GPUI".len();
                    }
                }
            }
        }
        if demo.starts_with("p2-") {
            // Screenshot states for the P2 data layer.
            view.sidebar.left_visible = true;
            view.sidebar.right_visible = true;
            match demo.as_str() {
                "p2-properties" => {
                    view.space.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/GPUI 复刻计划.md".to_string()]));
                    view.space.focused_leaf = 1;
                    view.space.next_id = 2;
                }
                "p2-base-table"
                | "p2-base-board"
                | "p2-base-relation"
                | "p2-base-relation-light"
                | "p2-base-calendar"
                | "p2-base-calendar-week"
                | "p2-base-calendar-light" => {
                    view.space.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/项目数据库.base".to_string()]));
                    view.space.focused_leaf = 1;
                    view.space.next_id = 2;
                    if demo == "p2-base-board" {
                        view.data
                            .base_states
                            .entry("项目/项目数据库.base".to_string())
                            .or_default()
                            .view_idx = 1;
                    }
                    if demo.starts_with("p2-base-calendar") {
                        let state = view
                            .data
                            .base_states
                            .entry("项目/项目数据库.base".to_string())
                            .or_default();
                        state.view_idx = 3;
                        state.cal_anchor = Some("2026-12-24".to_string());
                        state.cal_selected = Some("2026-12-24".to_string());
                        state.cal_mode = Some(
                            if demo == "p2-base-calendar-week" {
                                "week"
                            } else {
                                "month"
                            }
                            .to_string(),
                        );
                    }
                    if demo == "p2-base-calendar-light" {
                        view.core.settings.theme = ThemeKind::Light;
                        view.core.settings.theme_id = "light".into();
                    }
                    if demo == "p2-base-relation-light" {
                        view.core.settings.theme = ThemeKind::Light;
                        view.core.settings.theme_id = "light".into();
                    }
                    if demo.starts_with("p2-base-relation") {
                        // Staged relation editor open (screenshot).
                        view.data
                            .base_states
                            .entry("项目/项目数据库.base".to_string())
                            .or_default()
                            .relation_edit = Some(crate::data_ui::RelationEdit {
                            note_rel: "项目/GPUI 复刻计划.md".to_string(),
                            column: "任务".to_string(),
                            query: String::new(),
                            selected: vec![
                                "任务/编辑器三模式验收.md".to_string(),
                                "任务/图谱与 Canvas 打磨.md".to_string(),
                                "任务/插件市场签名.md".to_string(),
                            ],
                            index: 0,
                            anchor_x: 760.,
                            anchor_y: 210.,
                        });
                    }
                }
                "p2-qbase" | "p2-qbase-light" => {
                    view.ensure_sample_qbase();
                    view.space.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/项目管理.sqlite".to_string()]));
                    view.space.focused_leaf = 1;
                    view.space.next_id = 2;
                    if demo == "p2-qbase-light" {
                        view.core.settings.theme = ThemeKind::Light;
                        view.core.settings.theme_id = "light".into();
                    }
                }
                "p2-qbase-board"
                | "p2-qbase-board-light"
                | "p2-qbase-calendar"
                | "p2-qbase-calendar-light"
                | "p2-qbase-gantt"
                | "p2-qbase-gantt-light"
                | "p2-qbase-form"
                | "p2-qbase-form-light"
                | "p2-qbase-gallery"
                | "p2-qbase-gallery-light" => {
                    view.ensure_sample_qbase();
                    view.space.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/项目管理.sqlite".to_string()]));
                    view.space.focused_leaf = 1;
                    view.space.next_id = 2;
                    if demo.ends_with("-light") {
                        view.core.settings.theme = ThemeKind::Light;
                        view.core.settings.theme_id = "light".into();
                    }
                    view.qbase_demo_view(
                        "项目/项目管理.sqlite",
                        if demo.contains("board") {
                            qbase::table_model::ViewKind::Kanban
                        } else if demo.contains("gantt") {
                            qbase::table_model::ViewKind::Gantt
                        } else if demo.contains("gallery") {
                            qbase::table_model::ViewKind::Gallery
                        } else if demo.contains("form") {
                            qbase::table_model::ViewKind::Form
                        } else {
                            qbase::table_model::ViewKind::Calendar
                        },
                    );
                }
                "p2-qbase-fill"
                | "p2-qbase-field"
                | "p2-qbase-field-type"
                | "p2-qbase-field-light" => {
                    view.ensure_sample_qbase();
                    view.space.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/项目管理.sqlite".to_string()]));
                    view.space.focused_leaf = 1;
                    view.space.next_id = 2;
                    if demo.ends_with("-light") {
                        view.core.settings.theme = ThemeKind::Light;
                        view.core.settings.theme_id = "light".into();
                    }
                    match demo.as_str() {
                        "p2-qbase-fill" => view.qbase_demo_fill("项目/项目管理.sqlite"),
                        "p2-qbase-field-type" => {
                            view.qbase_demo_field("项目/项目管理.sqlite", true)
                        }
                        _ => view.qbase_demo_field("项目/项目管理.sqlite", false),
                    }
                }
                "p2-qbase-toolbar" | "p2-qbase-toolbar-light" | "p2-qbase-filter" => {
                    view.ensure_sample_qbase();
                    view.space.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/项目管理.sqlite".to_string()]));
                    view.space.focused_leaf = 1;
                    view.space.next_id = 2;
                    if demo.ends_with("-light") {
                        view.core.settings.theme = ThemeKind::Light;
                        view.core.settings.theme_id = "light".into();
                    }
                    if demo == "p2-qbase-filter" {
                        view.qbase_demo_panel("项目/项目管理.sqlite", "filter", "");
                    } else {
                        view.qbase_demo_panel("项目/项目管理.sqlite", "search", "看板");
                    }
                }
                "p2-qbase-stats" | "p2-qbase-stats-light" | "p2-qbase-csv" => {
                    view.ensure_sample_qbase();
                    view.space.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/项目管理.sqlite".to_string()]));
                    view.space.focused_leaf = 1;
                    view.space.next_id = 2;
                    if demo.ends_with("-light") {
                        view.core.settings.theme = ThemeKind::Light;
                        view.core.settings.theme_id = "light".into();
                    }
                    if demo == "p2-qbase-csv" {
                        view.qbase_demo_csv("项目/项目管理.sqlite");
                    } else {
                        view.qbase_demo_longtail("项目/项目管理.sqlite");
                    }
                }
                "p2-qbase-form-attach" | "p2-qbase-form-attach-light" => {
                    view.ensure_sample_qbase();
                    view.space.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/项目管理.sqlite".to_string()]));
                    view.space.focused_leaf = 1;
                    view.space.next_id = 2;
                    if demo.ends_with("-light") {
                        view.core.settings.theme = ThemeKind::Light;
                        view.core.settings.theme_id = "light".into();
                    }
                    view.qbase_demo_form_attach("项目/项目管理.sqlite");
                }
                "p2-qbase-attach" | "p2-qbase-attach-light" => {
                    view.ensure_sample_qbase();
                    view.space.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/项目管理.sqlite".to_string()]));
                    view.space.focused_leaf = 1;
                    view.space.next_id = 2;
                    if demo.ends_with("-light") {
                        view.core.settings.theme = ThemeKind::Light;
                        view.core.settings.theme_id = "light".into();
                    }
                    view.qbase_demo_attach("项目/项目管理.sqlite");
                }
                "p2-qbase-note" | "p2-qbase-note-light" => {
                    view.ensure_sample_qbase();
                    view.space.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/项目管理.sqlite".to_string()]));
                    view.space.focused_leaf = 1;
                    view.space.next_id = 2;
                    if demo.ends_with("-light") {
                        view.core.settings.theme = ThemeKind::Light;
                        view.core.settings.theme_id = "light".into();
                    }
                    view.qbase_demo_note("项目/项目管理.sqlite");
                }
                "p2-qbase-backlink" | "p2-qbase-backlink-light" => {
                    view.ensure_sample_qbase();
                    view.sidebar.right_visible = true;
                    view.sidebar.right_view = RightView::Links;
                    view.space.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/GPUI 复刻计划.md".to_string()]));
                    view.space.focused_leaf = 1;
                    view.space.next_id = 2;
                    if demo.ends_with("-light") {
                        view.core.settings.theme = ThemeKind::Light;
                        view.core.settings.theme_id = "light".into();
                    }
                }
                "p2-qdoc" | "p2-qdoc-light" => {
                    view.space.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/富文档演示.xml".to_string()]));
                    view.space.focused_leaf = 1;
                    view.space.next_id = 2;
                    if demo == "p2-qdoc-light" {
                        view.core.settings.theme = ThemeKind::Light;
                        view.core.settings.theme_id = "light".into();
                    }
                }
                "p2-qdoc-slash"
                | "p2-qdoc-slash-light"
                | "p2-qdoc-drag"
                | "p2-qdoc-drag-light"
                | "p2-qdoc-grid"
                | "p2-qdoc-grid-light"
                | "p2-qdoc-selection"
                | "p2-qdoc-selection-light"
                | "p2-qdoc-comments"
                | "p2-qdoc-comments-light"
                | "p2-qdoc-equation"
                | "p2-qdoc-equation-light"
                | "p2-qdoc-paste"
                | "p2-qdoc-paste-light"
                | "p2-qdoc-crop"
                | "p2-qdoc-crop-light" => {
                    view.space.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/富文档演示.xml".to_string()]));
                    view.space.focused_leaf = 1;
                    view.space.next_id = 2;
                    if demo.ends_with("-light") {
                        view.core.settings.theme = ThemeKind::Light;
                        view.core.settings.theme_id = "light".into();
                    }
                    let stage = if demo.contains("crop") {
                        "crop"
                    } else if demo.contains("paste") {
                        "paste"
                    } else if demo.contains("comments") {
                        "comments"
                    } else if demo.contains("equation") {
                        "equation"
                    } else if demo.contains("selection") {
                        "selection"
                    } else if demo.contains("slash") {
                        "slash"
                    } else if demo.contains("grid") {
                        "grid"
                    } else {
                        "drag"
                    };
                    view.qdoc_demo_stage("项目/富文档演示.xml", stage);
                }
                "p2-qdoc-datatable" | "p2-qdoc-datatable-light" => {
                    view.ensure_sample_qbase();
                    view.space.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/富文档演示.xml".to_string()]));
                    view.space.focused_leaf = 1;
                    view.space.next_id = 2;
                    if demo.ends_with("-light") {
                        view.core.settings.theme = ThemeKind::Light;
                        view.core.settings.theme_id = "light".into();
                    }
                    view.qdoc_demo_stage("项目/富文档演示.xml", "datatable");
                }
                "p2-qdoc-index" | "p2-qdoc-index-light" => {
                    // 搜索命中 .xml + 反链面板 + Properties 面板同框。
                    view.sidebar.left_visible = true;
                    view.sidebar.right_visible = true;
                    view.sidebar.left_view = LeftView::Search;
                    view.sidebar.search_query = "块编辑器".to_string();
                    view.sidebar.right_view = RightView::Links;
                    view.space.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/富文档演示.xml".to_string()]));
                    view.space.focused_leaf = 1;
                    view.space.next_id = 2;
                    if demo.ends_with("-light") {
                        view.core.settings.theme = ThemeKind::Light;
                        view.core.settings.theme_id = "light".into();
                    }
                }
                "p2-assets" => {
                    view.sidebar.left_view = LeftView::Assets;
                    view.data.asset_selected = Some("附件/架构图.svg".to_string());
                    view.space.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/数据层设计.md".to_string()]));
                    view.space.focused_leaf = 1;
                    view.space.next_id = 2;
                }
                _ => {}
            }
        }
        if demo.starts_with("tab-") {
            // Screenshot states for the tab 1:1 slice.
            view.core.settings.theme = ThemeKind::Light;
            view.sidebar.left_visible = true;
            view.sidebar.right_visible = true;
            let mut tabs: Vec<String> = Vec::new();
            for candidate in [
                "欢迎使用 obnote.md",
                "项目/GPUI 复刻计划.md",
                "知识库/双链与图谱.md",
                "项目/插件系统设计.md",
            ] {
                if view.core.index.entries.contains_key(candidate) {
                    tabs.push(candidate.to_string());
                }
            }
            view.space.layout = Node::Leaf(Leaf::new(1, tabs));
            view.space.focused_leaf = 1;
            view.space.next_id = 2;
            if demo == "tab-menu" {
                view.tab_context_menu(1, 0, 760., 36.);
            } else if demo == "tab-drag" {
                view.split_focused(SplitDir::Vertical, None);
                let rel = view.active_rel().unwrap_or_default();
                view.tabs.tab_drag = Some(TabDrag {
                    leaf: 1,
                    idx: 0,
                    rel: rel.clone(),
                    title: index::title_of(&rel),
                    start_x: 560.,
                    start_y: 16.,
                    x: 980.,
                    y: 300.,
                    active: true,
                    target: Some(TabDrop::Split {
                        leaf: view.space.focused_leaf,
                        dir: SplitDir::Vertical,
                        before: false,
                    }),
                });
            }
        }
        if !demo.starts_with("plugin-") && !demo.starts_with("tsx-") {
            view.reload_plugins();
        }
        if demo.starts_with("p3-") {
            // Screenshot states for the P3 AI sidebar (Mock provider,
            // isolated config dir via OBNOTE_CONFIG_DIR).
            view.sidebar.right_visible = true;
            view.sidebar.right_width = 380.;
            view.assist.ai.config = ai::AiConfig::default();
            match demo.as_str() {
                "p3-ai-settings" => {
                    view.prefs.settings_open = true;
                    view.prefs.settings_page = SettingsPage::Ai;
                }
                "p3-ai-edit" => {
                    view.space.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/插件系统设计.md".to_string()]));
                    view.space.focused_leaf = 1;
                    view.space.next_id = 2;
                    view.open_ai_sidebar(Some(ai::AiMode::Edit));
                    // Demo selection: first paragraph of the note.
                    view.ensure_editor(1, "项目/插件系统设计.md");
                    if let Some(ed) = view
                        .edit
                        .editors
                        .get_mut(&(1, "项目/插件系统设计.md".to_string()))
                    {
                        if let (Some(a), Some(b)) = (
                            ed.text.find("插件通过注册表"),
                            ed.text.find("吃自己的狗粮。"),
                        ) {
                            ed.anchor = a;
                            ed.head = b + "吃自己的狗粮。".len();
                        }
                    }
                    view.assist.ai.demo_pending = Some("总结以下文本为简洁要点".to_string());
                }
                _ => {
                    view.open_ai_sidebar(Some(ai::AiMode::Ask));
                    view.assist.ai.demo_pending =
                        Some("插件系统如何做沙箱隔离和权限审批？".to_string());
                }
            }
        }
        if demo.starts_with("p4-") {
            // Screenshot states for P4 (isolated config/vault copies).
            view.sidebar.right_visible = true;
            match demo.as_str() {
                "p4-mcp-settings" => {
                    view.prefs.settings_open = true;
                    view.prefs.settings_page = SettingsPage::Mcp;
                    view.assist.mcp.server.enabled = true;
                    view.assist.mcp.server.ensure_token();
                    view.assist
                        .mcp
                        .clients_file
                        .servers
                        .push(mcp_client::McpClientConfig {
                            name: "weather".into(),
                            transport: mcp_client::McpTransport::Stdio,
                            command: "npx".into(),
                            args: vec!["-y".into(), "weather-mcp".into()],
                            ..Default::default()
                        });
                }
                "p4-review" => {
                    view.sidebar.right_width = 400.;
                    let root = view.core.index.root.clone();
                    let before = std::fs::read_to_string(root.join("项目/插件系统设计.md"))
                        .unwrap_or_default();
                    let after = before.replace(
                        "吃自己的狗粮。",
                        "吃自己的狗粮。TSX 插件与核心功能走同一注册表。",
                    );
                    let _ = changeset_store::submit(
                        &root,
                        "mcp",
                        "MCP 修改 项目/插件系统设计.md",
                        ai::ChangeSet::single("项目/插件系统设计.md", "MCP 修改", &before, &after),
                    );
                    let _ = changeset_store::submit(
                        &root,
                        "agent",
                        "Agent 新建 周回顾.md",
                        ai::ChangeSet::single(
                            "周回顾.md",
                            "新建",
                            "",
                            "# 周回顾\n\n- P4 MCP 双向完成\n",
                        ),
                    );
                    view.open_review_center();
                    if let Some(first) = view.assist.mcp.review_items.first() {
                        view.assist.mcp.review_expanded = Some(first.id.clone());
                    }
                }
                _ => {
                    // p4-ai-base (AI .base view generation demo)
                    view.sidebar.right_width = 400.;
                    view.assist.ai.config = ai::AiConfig::default();
                    view.open_generate();
                    view.assist.mcp.demo_generate = Some("项目看板，按状态分组".into());
                }
            }
        }
        if demo.starts_with("p5-") {
            // Screenshot states for P5 ecosystem.
            match demo.as_str() {
                "p5-theme" => {
                    view.prefs.settings_open = true;
                    view.prefs.settings_page = SettingsPage::Appearance;
                    if let Some(pack) = view.all_themes().into_iter().find(|t| t.id == "warm-paper")
                    {
                        view.select_theme(&pack);
                    }
                }
                "p5-plugin-detail" => {
                    view.prefs.settings_open = true;
                    view.prefs.settings_page = SettingsPage::CommunityPlugins;
                    view.open_market();
                    view.plugins.market.busy = false;
                    view.plugins.market.detail_id = Some("daily-review".into());
                }
                _ => {
                    // p5-market
                    view.prefs.settings_open = true;
                    view.prefs.settings_page = SettingsPage::CommunityPlugins;
                    view.open_market();
                    view.plugins.market.busy = false;
                }
            }
        }
        if demo.starts_with("fix2-") {
            // Screenshot states: modal corners / resize / market
            // browse, light theme like zhao's Mac shot.
            if !demo.contains("dark") {
                view.core.settings.theme = ThemeKind::Light;
                view.core.settings.theme_id = "light".into();
            }
            view.prefs.settings_open = true;
            view.prefs.settings_page = SettingsPage::CommunityPlugins;
            if demo == "fix2-resize" {
                view.prefs.settings_modal_w = 1120.;
                view.prefs.settings_modal_h = 760.;
            }
            if demo == "fix2-market" {
                view.open_market();
                view.plugins.market.busy = false;
            }
        }
        if demo.starts_with("fix3-") {
            view.core.settings.theme = ThemeKind::Light;
            view.core.settings.theme_id = "light".into();
            if demo == "fix3-vault-switcher" {
                view.shell.vault_switcher_open = true;
            }
            if demo == "fix3-drag-collapse" {
                // Mid-drag below the collapse threshold: left sidebar
                // dragged shut, right kept narrow (120px, no floor).
                view.edit.drag = Some(Drag::LeftSidebar {
                    start_x: 304.,
                    start_w: 260.,
                });
                view.sidebar.left_width = 40.;
                view.sidebar.left_shown_w = 0.;
                view.sidebar.right_width = 120.;
                view.sidebar.right_shown_w = 120.;
                view.core.status_msg = "插件已更新 欢迎使用 obnote.md".into();
            }
        }
        if demo.starts_with("fix4-") {
            view.core.settings.theme = ThemeKind::Light;
            view.core.settings.theme_id = "light".into();
            if demo == "fix4-modal-drag" {
                // Settings modal dragged off-center (persisted pos).
                view.prefs.settings_open = true;
                view.prefs.settings_page = SettingsPage::CommunityPlugins;
                view.prefs.settings_modal_pos = Some((36., 28.));
            }
            if demo == "fix4-left-max" {
                // Left sidebar dragged to the right sidebar's edge:
                // center squeezed away (1440 window assumed; the
                // display fit clamps to the real window).
                view.sidebar.left_width = 1440. - 44. - view.sidebar.right_width;
            }
            if demo == "fix4-right-max" {
                view.sidebar.right_width = 1440. - 44. - view.sidebar.left_width;
            }
        }
        if demo == "settings-hotkeys" {
            // Screenshot state: recording the palette binding while a
            // steal-conflict prompt is open for the graph command.
            view.prefs.hotkey_recording = Some("palette".to_string());
            view.prefs.hotkey_conflict = Some((
                "graph".to_string(),
                hotkeys::parse_binding("mod+p").unwrap(),
                "打开命令面板".to_string(),
            ));
            view.prefs.hotkey_error = Some("Ctrl+C 是固定快捷键（复制），不能绑定。".to_string());
        }
        if !demo.is_empty() {
            view.sidebar.left_shown_w = if view.sidebar.left_visible {
                view.sidebar.left_width
            } else {
                0.
            };
            view.sidebar.right_shown_w = if view.sidebar.right_visible {
                view.sidebar.right_width
            } else {
                0.
            };
            view.sidebar.left_anim = None;
            view.sidebar.right_anim = None;
        }
        view.snapshot_plugin_mtimes();
        // Poll + blink loops are entity-level, not vault-level: on an
        // in-place vault switch AppView::new runs again for the new
        // vault, but the loops from the first construction keep
        // ticking against the swapped state — never spawn duplicates
        // (plugin schedules would double-fire).
        static LOOPS_STARTED: std::sync::atomic::AtomicBool =
            std::sync::atomic::AtomicBool::new(false);
        let first = !LOOPS_STARTED.swap(true, std::sync::atomic::Ordering::SeqCst);
        view.start_index_and_watcher(cx, first);
        if !first {
            return view;
        }
        // Caret blink loop: toggles the shared caret state and
        // notifies ONLY the isolated CaretLayer entity — the
        // AppView element tree (editor included) is not rebuilt
        // on blink (P0 渲染三件套, docs/rendering.md).
        let caret_layer = view.edit.caret_layer.clone();
        let caret_state = view.edit.caret_state.clone();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(530))
                .await;
            let editing = this
                .update(cx, |this, _cx| {
                    this.mode_of(this.space.focused_leaf) != EditorMode::Reading
                        && !this.graph_open()
                        && !this.overlays.palette_open
                        && !this.prefs.settings_open
                        && this.overlays.context_menu.is_none()
                        && this.overlays.confirm.is_none()
                })
                .unwrap_or(false);
            if editing {
                let on = !caret_state.borrow().on;
                caret_state.borrow_mut().on = on;
                caret_layer.update(cx, |_, cx| cx.notify());
            }
        })
        .detach();
        view
    }

    /// Caret visible again after edit/click; the CaretLayer picks
    /// it up on its next notify (blink tick or editor render).
    pub(crate) fn reset_blink(&self) {
        self.edit.caret_state.borrow_mut().on = true;
    }

    pub(crate) fn theme(&self) -> Theme {
        // P5: theme pack tokens > base; user accent override beats
        // the pack; snippets beat both (see theme.rs precedence).
        let pack = self.active_theme_pack();
        let mut snippets = theme::builtin_snippets();
        for custom in &self.prefs.custom_snippets {
            if !snippets.iter().any(|s| s.id == custom.id) {
                snippets.push(custom.clone());
            }
        }
        let enabled: Vec<theme::Snippet> = snippets
            .into_iter()
            .filter(|s| self.core.settings.enabled_snippets.contains(&s.id))
            .collect();
        Theme::from_resolved(theme::resolve(
            &pack,
            if self.core.settings.accent_override {
                Some(self.core.settings.accent)
            } else {
                None
            },
            &enabled,
        ))
    }

    pub(crate) fn persist_settings(&self) {
        self.core.settings.save(&self.core.index.root);
    }

    /// Displayed sidebar widths for this frame (L3 animation).
    /// Visibility/width changes start a ~150ms slide from the last
    /// rendered width — centrally, so every toggle path (topbar,
    /// hotkey, command, search-for-tag) animates the same way.
    /// Divider drags snap (the pointer owns the width).
    pub(crate) fn sidebar_widths(&mut self, win_w: f32, cx: &mut Context<Self>) -> (f32, f32) {
        fn step(
            shown: &mut f32,
            anim: &mut Option<SidebarAnim>,
            target: f32,
            dragging: bool,
        ) -> f32 {
            if dragging {
                *anim = None;
                *shown = target;
                return target;
            }
            if let Some(a) = *anim {
                if a.to != target {
                    // Retarget mid-flight from the current width.
                    *anim = Some(SidebarAnim {
                        from: *shown,
                        to: target,
                        start: Instant::now(),
                    });
                } else if anim::finished(a.start.elapsed().as_millis(), anim::SIDEBAR_MS) {
                    *anim = None;
                    *shown = target;
                    return target;
                }
            } else if (*shown - target).abs() > 0.5 {
                *anim = Some(SidebarAnim {
                    from: *shown,
                    to: target,
                    start: Instant::now(),
                });
            }
            if let Some(a) = *anim {
                *shown = anim::width_at(
                    a.from,
                    a.to,
                    a.start.elapsed().as_millis(),
                    anim::SIDEBAR_MS,
                );
            }
            *shown
        }
        // While dragging, the live width may go below the collapse
        // threshold: shown width snaps to 0 (dragged shut) and comes
        // back if the pointer returns before release (Obsidian).
        let left_target = if !self.sidebar.left_visible
            || (matches!(self.edit.drag, Some(Drag::LeftSidebar { .. }))
                && settings::sidebar_collapses_at(self.sidebar.left_width))
        {
            0.
        } else {
            self.sidebar.left_width
        };
        let right_target = if !self.sidebar.right_visible
            || (matches!(self.edit.drag, Some(Drag::RightSidebar { .. }))
                && settings::sidebar_collapses_at(self.sidebar.right_width))
        {
            0.
        } else {
            self.sidebar.right_width
        };
        let left = step(
            &mut self.sidebar.left_shown_w,
            &mut self.sidebar.left_anim,
            left_target,
            matches!(self.edit.drag, Some(Drag::LeftSidebar { .. })),
        );
        let right = step(
            &mut self.sidebar.right_shown_w,
            &mut self.sidebar.right_anim,
            right_target,
            matches!(self.edit.drag, Some(Drag::RightSidebar { .. })),
        );
        self.ensure_anim_ticker(cx);
        // A dragged-to-max sidebar plus a shrunken window must not
        // overflow: shrink proportionally for display only (the
        // stored widths return when the window grows back).
        let ribbon_w = if self.core.settings.show_ribbon {
            44.
        } else {
            0.
        };
        settings::fit_sidebar_widths(left, right, win_w, ribbon_w)
    }

    pub(crate) fn anim_active(&self) -> bool {
        self.sidebar.left_anim.is_some()
            || self.sidebar.right_anim.is_some()
            || self
                .tabs
                .tab_fade
                .as_ref()
                .map(|(_, _, at)| !anim::finished(at.elapsed().as_millis(), anim::TAB_FADE_MS))
                .unwrap_or(false)
    }

    /// 16ms GPUI-executor tick while a sidebar slide or tab fade
    /// runs; stops itself when nothing is animating.
    pub(crate) fn ensure_anim_ticker(&mut self, cx: &mut Context<Self>) {
        if self.sidebar.anim_ticking || !self.anim_active() {
            return;
        }
        self.sidebar.anim_ticking = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(anim::TICK_MS))
                .await;
            let keep = this
                .update(cx, |this, cx| {
                    if this.anim_active() {
                        cx.notify();
                        true
                    } else {
                        this.sidebar.anim_ticking = false;
                        cx.notify();
                        false
                    }
                })
                .unwrap_or(false);
            if !keep {
                break;
            }
        })
        .detach();
    }

    /// Current binding label for a rebindable command ("" unbound);
    /// menus/tooltips/palette all read through here so hints follow
    /// rebinding immediately.
    pub(crate) fn hotkey_label(&self, id: &str) -> String {
        self.prefs.hotkeys.label(id, cfg!(target_os = "macos"))
    }

    /// " Ctrl+P"-style suffix, empty when unbound.
    pub(crate) fn hotkey_suffix(&self, id: &str) -> String {
        let label = self.hotkey_label(id);
        if label.is_empty() {
            String::new()
        } else {
            format!(" {label}")
        }
    }

    pub(crate) fn apply_hotkey(&mut self, id: &str, binding: Option<hotkeys::Binding>) {
        self.prefs.hotkeys.set(id, binding);
        self.prefs.hotkeys.save(&self.core.index.root);
    }

    /// Interface font size (外观 → 界面字号 slider, truly wired:
    /// chrome text sized 13px at the default scales with this).
    pub(crate) fn ui_fs(&self) -> f32 {
        self.core.settings.ui_font_size
    }

    pub(crate) fn persist_workspace(&self) {
        // Per-tab modes ride inside the layout leaves; prune stale
        // keys first so direct tabs.retain sites cannot leak them.
        let mut layout = self.space.layout.clone();
        layout.prune_tab_modes();
        let mut collapsed_dirs: Vec<String> = self.sidebar.collapsed_dirs.iter().cloned().collect();
        collapsed_dirs.sort();
        let histories = self
            .space
            .histories
            .iter()
            .filter(|(id, h)| layout.leaf(**id).is_some() && (h.can_back() || h.can_forward()))
            .map(|(id, h)| {
                let mut hist = h.clone();
                hist.truncate();
                (id.to_string(), hist)
            })
            .collect();
        WorkspaceState {
            left_width: self.sidebar.left_width,
            right_width: self.sidebar.right_width,
            left_visible: self.sidebar.left_visible,
            right_visible: self.sidebar.right_visible,
            layout: Some(layout),
            focused_leaf: self.space.focused_leaf,
            left_view: self.sidebar.left_view.as_str().to_string(),
            right_view: self.sidebar.right_view.as_str().to_string(),
            collapsed_dirs,
            sort_by_mtime: self.sidebar.sort_by_mtime,
            histories,
            settings_modal_w: self.prefs.settings_modal_w,
            settings_modal_h: self.prefs.settings_modal_h,
            market_modal_w: self.prefs.market_modal_w,
            market_modal_h: self.prefs.market_modal_h,
            settings_modal_pos: self.prefs.settings_modal_pos,
            market_modal_pos: self.prefs.market_modal_pos,
        }
        .save(&self.core.index.root);
    }

    /// Kick off the background index build + filesystem watcher, and a
    /// poll loop that drains both on the UI thread. The window renders
    /// immediately from the path-only stub index.
    pub(crate) fn start_index_and_watcher(&mut self, cx: &mut Context<Self>, spawn_poll: bool) {
        let root = self.core.index.root.clone();
        let (tx, rx) = std::sync::mpsc::channel::<VaultIndex>();
        self.sync.index_rx = Some(rx);
        self.sidebar.index_spin_start = Some(Instant::now());
        let build_root = root.clone();
        std::thread::Builder::new()
            .name("obnote-index-build".into())
            .spawn(move || {
                let built = VaultIndex::build(&build_root);
                let _ = tx.send(built);
            })
            .ok();
        let watcher = watcher::start(&root);
        eprintln!("obnote: file watcher mode = {:?}", watcher.mode);
        self.sync.watcher = Some(watcher);
        if !spawn_poll {
            return;
        }
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(120))
                .await;
            if this
                .update(cx, |this, cx| {
                    if this.poll_external(cx) {
                        cx.notify();
                    }
                })
                .is_err()
            {
                break;
            }
        })
        .detach();
    }

    pub(crate) fn record_self_write(&mut self, rel: &str, content: &str) {
        self.sync.self_writes.insert(
            rel.to_string(),
            (vaultfs::content_hash(content.as_bytes()), Instant::now()),
        );
    }
}

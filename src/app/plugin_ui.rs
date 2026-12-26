//! AppView: plugin_ui (split from main.rs, mechanical move).

use crate::*;

impl AppView {
    pub(crate) fn schema_theme(&self) -> schema_ui::SchemaTheme {
        let t = self.theme();
        schema_ui::SchemaTheme {
            bg_primary: t.bg_primary,
            bg_secondary: t.bg_secondary,
            bg_hover: t.bg_hover,
            bg_active: t.bg_active,
            border: t.border,
            text: t.text,
            text_muted: t.text_muted,
            text_faint: t.text_faint,
            accent: t.accent,
            accent_deep: t.accent_deep,
            code_bg: t.code_bg,
            code_fg: t.code_fg,
            inline_code_bg: t.inline_code_bg,
            inline_code_fg: t.inline_code_fg,
            modal_bg: t.modal_bg,
            modal_border: t.modal_border,
            ui_font_size: self.ui_fs(),
            vault_root: Some(self.core.index.root.clone()),
        }
    }

    pub(crate) fn plugin_event_handler(
        &self,
        plugin_id: &str,
        view_id: &str,
        cx: &mut Context<Self>,
    ) -> schema_ui::EventHandler {
        let weak = cx.weak_entity();
        let plugin_id = plugin_id.to_string();
        let view_id = view_id.to_string();
        std::rc::Rc::new(move |event, payload, _window, cx| {
            let plugin_id = plugin_id.clone();
            let view_id = view_id.clone();
            let _ = weak.update(cx, |this, cx| {
                this.plugin_event(&plugin_id, &view_id, &event, payload, cx);
                cx.notify();
            });
        })
    }

    /// Install the bundled example plugin into this vault (explicit user
    /// action from settings; never auto-installed, never auto-enabled).
    pub(crate) fn install_builtin_plugin(&mut self, id: &str) {
        let Some(files) = market::builtin_package_files(id) else {
            return;
        };
        for (name, bytes) in files {
            let _ = vaultfs::atomic_write(
                &self.core.index.root,
                &format!(".obnote/plugins/{id}/{name}"),
                &bytes,
            );
        }
        self.plugins.discovered_plugins = plugin_host::discover(&self.core.index.root);
    }

    pub(crate) fn install_example_plugin(&mut self) {
        // Built-in TSX example (word-stats); never auto-enabled.
        self.install_builtin_plugin("word-stats");
        if self
            .plugins
            .discovered_plugins
            .iter()
            .any(|d| d.id() == "word-stats" && d.error.is_none())
        {
            self.core.status_msg = "示例插件已安装（未启用）".into();
        } else {
            self.core.status_msg = "安装示例插件失败".into();
        }
    }

    /// (Re)discover plugins and load those that pass trust + enablement +
    /// approval. Everything else stays unloaded with a visible reason.
    /// Plugin views currently open: sidebar + every center tab.
    pub(crate) fn open_plugin_views(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        if let Some(pair) = &self.plugins.plugin_sidebar {
            out.push(pair.clone());
        }
        fn collect(node: &Node, out: &mut Vec<(String, String)>) {
            match node {
                Node::Leaf(leaf) => {
                    for tab in &leaf.tabs {
                        if let Some(pair) = parse_plugin_tab(tab) {
                            if !out.contains(&pair) {
                                out.push(pair);
                            }
                        }
                    }
                }
                Node::Split { a, b, .. } => {
                    collect(a, out);
                    collect(b, out);
                }
            }
        }
        collect(&self.space.layout, &mut out);
        out
    }

    pub(crate) fn reload_plugins(&mut self) {
        // Hot reload keeps TSX hooks state (best effort snapshot).
        let mut tsx_states: std::collections::HashMap<String, serde_json::Value> =
            std::collections::HashMap::new();
        for (pid, plugin) in self.plugins.loaded_plugins.iter_mut() {
            if let Some(state) = plugin.snapshot_state() {
                tsx_states.insert(pid.clone(), state);
            }
        }
        for (_, mut plugin) in self.plugins.loaded_plugins.drain() {
            plugin.unload();
        }
        self.plugins.plugin_errors.clear();
        self.plugins.plugin_view_cache.clear();
        self.plugins.plugin_settings_cache.clear();
        self.plugins.code_block_cache.borrow_mut().clear();
        self.plugins.discovered_plugins = plugin_host::discover(&self.core.index.root);
        let trust = self.plugins.trust_store.trust_for(&self.core.index.root);
        let discovered = self.plugins.discovered_plugins.clone();
        for entry in &discovered {
            let Some(manifest) = &entry.manifest else {
                continue;
            };
            if entry.error.is_some() {
                continue;
            }
            let enabled = self
                .core
                .settings
                .enabled_plugins
                .iter()
                .any(|id| id == &manifest.id);
            if let Err(reason) = plugin_host::can_load(&trust, enabled, manifest) {
                if enabled {
                    self.plugins
                        .plugin_errors
                        .insert(manifest.id.clone(), reason);
                }
                continue;
            }
            let grants = plugin_host::PluginGrants::effective(manifest, &trust);
            match plugin_host::load_plugin_with_state(
                &self.core.index.root,
                entry,
                tsx_states.get(&manifest.id),
                &grants,
            ) {
                Ok(plugin) => {
                    self.plugins
                        .loaded_plugins
                        .insert(manifest.id.clone(), plugin);
                }
                Err(err) => {
                    self.plugins.plugin_errors.insert(manifest.id.clone(), err);
                }
            }
        }
        if let Some((pid, _)) = &self.plugins.plugin_sidebar {
            if !self.plugins.loaded_plugins.contains_key(pid) {
                self.plugins.plugin_sidebar = None;
            }
        }
        self.rebuild_registry();
        // The cache was cleared above; re-render every plugin view
        // that is currently open (sidebar + center tabs) so a reload
        // (index ready, hot reload, enable/disable) never leaves an
        // open view stuck on 「未加载」.
        for (pid, vid) in self.open_plugin_views() {
            if self.plugins.loaded_plugins.contains_key(&pid) {
                self.refresh_plugin_view(&pid, &vid);
            }
        }
    }

    pub(crate) fn set_plugin_enabled(&mut self, plugin_id: &str, enabled: bool) {
        if enabled {
            if !self
                .core
                .settings
                .enabled_plugins
                .iter()
                .any(|id| id == plugin_id)
            {
                self.core
                    .settings
                    .enabled_plugins
                    .push(plugin_id.to_string());
            }
            // Enabling surfaces the permission approval before any load.
            let trust = self.plugins.trust_store.trust_for(&self.core.index.root);
            if let Some(manifest) = self
                .plugins
                .discovered_plugins
                .iter()
                .find(|d| d.id() == plugin_id)
                .and_then(|d| d.manifest.clone())
            {
                if plugin_host::needs_approval(&manifest, &trust) {
                    self.plugins.approval_pending = Some(plugin_id.to_string());
                }
            }
        } else {
            self.core
                .settings
                .enabled_plugins
                .retain(|id| id != plugin_id);
            if self.plugins.approval_pending.as_deref() == Some(plugin_id) {
                self.plugins.approval_pending = None;
            }
        }
        self.persist_settings();
        self.reload_plugins();
    }

    pub(crate) fn approve_plugin(&mut self, plugin_id: &str) {
        if let Some(manifest) = self
            .plugins
            .discovered_plugins
            .iter()
            .find(|d| d.id() == plugin_id)
            .and_then(|d| d.manifest.clone())
        {
            let root = self.core.index.root.clone();
            self.plugins.trust_store.approve_manifest(&root, &manifest);
        }
        self.plugins.approval_pending = None;
        self.reload_plugins();
        if self.plugins.loaded_plugins.contains_key(plugin_id) {
            self.core.status_msg = format!("插件 {plugin_id} 已批准并加载");
        }
    }

    pub(crate) fn uninstall_plugin(&mut self, plugin_id: &str, keep_data: bool) {
        self.core
            .settings
            .enabled_plugins
            .retain(|id| id != plugin_id);
        self.persist_settings();
        match market::uninstall(&self.core.index.root, plugin_id, keep_data) {
            Ok(()) => {
                // Deleting plugin data also clears its keychain
                // secrets (the uninstall dialog asks keep vs
                // delete for both together).
                let mut secret_note = "";
                if !keep_data {
                    let ns = secrets::plugin_namespace(plugin_id);
                    match secrets::default_store().delete_namespace(&ns) {
                        Ok(0) => {}
                        Ok(_) => secret_note = "，插件密钥已清除",
                        Err(_) => secret_note = "，但插件密钥清除失败（可在钥匙串中手动删除）",
                    }
                }
                self.core.status_msg = format!(
                    "插件 {plugin_id} 已卸载{}{}",
                    if keep_data {
                        "（数据与密钥已保留）"
                    } else {
                        ""
                    },
                    secret_note
                )
            }
            Err(err) => self.core.status_msg = err,
        }
        self.plugins.uninstall_pending = None;
        self.reload_plugins();
        self.snapshot_plugin_mtimes();
    }

    pub(crate) fn host_context(&mut self) -> HostContext {
        self.host_context_full(None, true)
    }

    /// Full context for command/event entry points: clipboard
    /// snapshot (readable only here, never during render) and an
    /// index-backed vault.search closure.
    pub(crate) fn host_context_full(
        &mut self,
        clipboard: Option<String>,
        with_search: bool,
    ) -> HostContext {
        let notes = self
            .core
            .index
            .entries
            .values()
            .map(|n| plugin_host::NoteInfo {
                path: n.rel_path.clone(),
                title: n.title.clone(),
                word_count: n.word_count,
                tags: n.tags.clone(),
            })
            .collect();
        let mut contents = HashMap::new();
        let active = self.active_rel().and_then(|rel| {
            if rel.starts_with("plugin:") {
                return None;
            }
            let leaf = self.space.focused_leaf;
            let (selection, text) = match self.edit.editors.get(&(leaf, rel.clone())) {
                Some(ed) => (ed.selected_text().to_string(), Some(ed.text.clone())),
                None => (String::new(), None),
            };
            if let Some(text) = text {
                contents.insert(rel.clone(), text);
            }
            Some(plugin_host::ActiveNote {
                title: index::title_of(&rel),
                path: rel,
                selection,
            })
        });
        let search = if with_search {
            // Snapshot entries so the closure can run the resident
            // index search without borrowing the app; cached per
            // index generation so render-triggered async jobs
            // (e.g. a chat plugin sending on load) also search
            // the real index instead of the title-substring
            // fallback.
            let generation = self.core.index.generation;
            let stale = self
                .plugins
                .plugin_search_cache
                .as_ref()
                .map(|(gen, _)| *gen != generation)
                .unwrap_or(true);
            if stale {
                let snapshot = self.core.index.snapshot_for_search();
                let closure = std::sync::Arc::new(move |query: &str, limit: usize| {
                    snapshot
                        .search(query, limit)
                        .into_iter()
                        .map(|h| plugin_host::SearchHitLite {
                            path: h.rel_path,
                            title: h.title,
                            hits: h.hits,
                            snippet: h.snippet,
                        })
                        .collect::<Vec<_>>()
                })
                    as std::sync::Arc<
                        dyn Fn(&str, usize) -> Vec<plugin_host::SearchHitLite> + Send + Sync,
                    >;
                self.plugins.plugin_search_cache = Some((generation, closure));
            }
            self.plugins
                .plugin_search_cache
                .as_ref()
                .map(|(_, closure)| closure.clone())
        } else {
            None
        };
        // Active .xml serialized from the open editor state so
        // block APIs see unsaved edits; dispatch falls back to
        // disk when the state is not loaded yet.
        let active_xml = active.as_ref().and_then(|a| {
            if !a.path.ends_with(".xml") {
                return None;
            }
            self.data
                .qdoc_states
                .get(&a.path)
                .and_then(|state| state.core.as_ref())
                .map(|core| crate::qdoc::docxml::serialize(&core.doc))
        });
        HostContext {
            notes,
            contents,
            active,
            active_xml,
            data_notes: self.note_data_all(),
            ai_config: Some(self.assist.ai.config.clone()),
            clipboard,
            search,
            language: self.core.settings.language.clone(),
        }
    }

    pub(crate) fn merge_plugin_usage(&mut self, plugin: &mut plugin_host::PluginRuntime) {
        for entry in plugin.take_usage() {
            self.plugins.plugin_usage.record(
                &entry.plugin,
                &entry.method,
                entry.ok,
                &entry.detail,
                entry.unix_secs,
            );
        }
    }

    /// Queue a plugin event; delivery (throttled/coalesced) happens
    /// on the poll tick so bursts cannot storm plugin code.
    pub(crate) fn emit_plugin_event(&mut self, name: &str, payload: serde_json::Value) {
        if self.plugins.loaded_plugins.is_empty() {
            return;
        }
        // Coalesce identical (event,path) already queued.
        let path = payload.get("path").cloned();
        if self
            .plugins
            .pending_plugin_events
            .iter()
            .any(|(n, p)| n == name && p.get("path").cloned() == path && path.is_some())
        {
            return;
        }
        if self.plugins.pending_plugin_events.len() < 256 {
            self.plugins
                .pending_plugin_events
                .push((name.to_string(), payload));
        }
    }

    /// Land one validated plugin block write: flush the open
    /// editor first, refuse if the file changed since dispatch
    /// computed it (base_hash), then atomic write + index +
    /// editor reload + noteChanged.
    pub(crate) fn apply_block_write(
        &mut self,
        plugin_id: &str,
        path: &str,
        xml: &str,
        base_hash: u64,
        summary: &str,
    ) {
        self.qdoc_save(path);
        let current = std::fs::read_to_string(self.core.index.root.join(path)).unwrap_or_default();
        if crate::vaultfs::content_hash(current.as_bytes()) != base_hash {
            self.core.status_msg =
                format!("插件 {plugin_id} 的块操作已放弃：{path} 在调用后已被修改，请重试");
            return;
        }
        match vaultfs::atomic_write(&self.core.index.root, path, xml.as_bytes()) {
            Ok(()) => {
                self.record_self_write(path, xml);
                self.core.index.upsert_content(path, xml);
                self.qdoc_reload(path);
                self.core.status_msg = format!("插件 {plugin_id}：{summary}（{path}）");
                self.emit_plugin_event("noteChanged", serde_json::json!({ "path": path }));
            }
            Err(err) => {
                self.core.status_msg = format!("插件 {plugin_id} 块操作落盘失败：{err}");
            }
        }
    }

    pub(crate) fn apply_plugin_effects(
        &mut self,
        plugin_id: &str,
        effects: Vec<Effect>,
        cx: &mut Context<Self>,
    ) {
        for effect in effects {
            match effect {
                Effect::Notice(message) => self.core.status_msg = message,
                Effect::Log(message) => {
                    eprintln!("obnote: plugin {plugin_id}: {message}");
                    self.push_plugin_log(plugin_id, &message);
                }
                Effect::SetStatus(text) => {
                    self.plugins
                        .plugin_status
                        .insert(plugin_id.to_string(), text);
                }
                Effect::InsertText(text) => {
                    if let Some(rel) = self.active_rel() {
                        if !rel.starts_with("plugin:") {
                            let leaf = self.space.focused_leaf;
                            self.ensure_editor(leaf, &rel);
                            if let Some(ed) = self.edit.editors.get_mut(&(leaf, rel)) {
                                ed.insert_text(&text);
                            }
                            self.after_edit(cx);
                        }
                    }
                }
                Effect::CreateNote { path, content } => {
                    if path.ends_with(".xml") {
                        self.core.status_msg =
                            "插件不能以文本新建富文档，请用「新建富文档」".into();
                    } else if self.core.index.entries.contains_key(&path) {
                        self.core.status_msg = format!("插件新建失败：{path} 已存在");
                    } else {
                        match vaultfs::atomic_write(
                            &self.core.index.root,
                            &path,
                            content.as_bytes(),
                        ) {
                            Ok(()) => {
                                self.record_self_write(&path, &content);
                                self.core.index.upsert_content(&path, &content);
                                self.core.status_msg = format!("插件已新建 {path}");
                                self.emit_plugin_event(
                                    "noteCreated",
                                    serde_json::json!({"path": path}),
                                );
                            }
                            Err(err) => self.core.status_msg = format!("插件新建失败：{err}"),
                        }
                    }
                }
                Effect::UpdateNote { path, content } => {
                    // .xml: content 是投影，只翻译属性/待办勾选。
                    let content = if path.ends_with(".xml") {
                        self.qdoc_save(&path);
                        match std::fs::read_to_string(self.core.index.root.join(&path))
                            .map_err(|e| e.to_string())
                            .and_then(|xml| {
                                crate::qdoc_index::apply_projection_edit(&xml, &content)
                            }) {
                            Ok(xml) => xml,
                            Err(e) => {
                                self.core.status_msg = format!("插件更新富文档失败：{e}");
                                continue;
                            }
                        }
                    } else {
                        content
                    };
                    match vaultfs::atomic_write(&self.core.index.root, &path, content.as_bytes()) {
                        Ok(()) => {
                            self.record_self_write(&path, &content);
                            self.core.index.upsert_content(&path, &content);
                            if self.is_open(&path) && !self.rel_is_dirty(&path) {
                                self.refresh_editors(&path, &content);
                            } else if self.is_open(&path) {
                                self.sync.conflicts.insert(path.clone(), content);
                            }
                            if path.ends_with(".xml") {
                                self.qdoc_reload(&path);
                            }
                            self.core.status_msg = format!("插件已更新 {path}");
                            self.emit_plugin_event(
                                "noteChanged",
                                serde_json::json!({"path": path}),
                            );
                        }
                        Err(err) => self.core.status_msg = format!("插件更新失败：{err}"),
                    }
                }
                Effect::ReplaceSelection(text) => {
                    if let Some(rel) = self.active_rel() {
                        if !rel.starts_with("plugin:") {
                            let leaf = self.space.focused_leaf;
                            self.ensure_editor(leaf, &rel);
                            if let Some(ed) = self.edit.editors.get_mut(&(leaf, rel)) {
                                ed.insert_text(&text);
                            }
                            self.after_edit(cx);
                        }
                    }
                }
                Effect::SetCursor {
                    offset,
                    line,
                    column,
                } => {
                    if let Some(rel) = self.active_rel() {
                        if !rel.starts_with("plugin:") {
                            let leaf = self.space.focused_leaf;
                            self.ensure_editor(leaf, &rel);
                            if let Some(ed) = self.edit.editors.get_mut(&(leaf, rel)) {
                                let target = match (offset, line) {
                                    (Some(off), _) => {
                                        let mut off = off.min(ed.text.len());
                                        while off > 0 && !ed.text.is_char_boundary(off) {
                                            off -= 1;
                                        }
                                        off
                                    }
                                    (None, Some(line)) => {
                                        let col = column.unwrap_or(1).max(1);
                                        let mut pos = 0usize;
                                        for (i, l) in ed.text.split_inclusive('\n').enumerate() {
                                            if i + 1 == line {
                                                let line_text = l.trim_end_matches('\n');
                                                let byte_col = line_text
                                                    .char_indices()
                                                    .nth(col - 1)
                                                    .map(|(b, _)| b)
                                                    .unwrap_or(line_text.len());
                                                pos += byte_col;
                                                break;
                                            }
                                            pos += l.len();
                                        }
                                        pos.min(ed.text.len())
                                    }
                                    (None, None) => ed.head,
                                };
                                ed.head = target;
                                ed.anchor = target;
                                ed.extra.clear();
                            }
                            cx.notify();
                        }
                    }
                }
                Effect::DeleteNote { path } => {
                    if self.core.index.entries.contains_key(&path) {
                        self.delete_note(&path);
                        self.core.status_msg = format!("插件已删除 {path}（移入 .trash）");
                    } else {
                        self.core.status_msg = format!("插件删除失败：{path} 不存在");
                    }
                }
                Effect::RenameNote { from, to } => {
                    self.plugin_rename_note(&from, &to);
                }
                Effect::OpenNote { path, new_tab } => {
                    if self.core.index.entries.contains_key(&path) {
                        self.open_note_with(
                            &path,
                            if new_tab {
                                OpenMode::NewTab
                            } else {
                                OpenMode::Current
                            },
                        );
                        cx.notify();
                    } else {
                        self.core.status_msg = format!("插件打开失败：{path} 不存在");
                    }
                }
                Effect::OpenView { view_id } => {
                    self.open_plugin_view(plugin_id, &view_id);
                    cx.notify();
                }
                Effect::SetViewTitle {
                    view_id,
                    title,
                    icon,
                } => {
                    self.plugins
                        .plugin_view_titles
                        .insert((plugin_id.to_string(), view_id), (title, icon));
                    cx.notify();
                }
                Effect::BlockWrite {
                    path,
                    xml,
                    base_hash,
                    summary,
                    ..
                } => {
                    self.apply_block_write(plugin_id, &path, &xml, base_hash, &summary);
                    cx.notify();
                }
                Effect::ClipboardWrite(text) => {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                }
            }
        }
    }

    /// Call a plugin export; on trap/error the plugin is unloaded and
    /// the error surfaces in settings + status bar (host stays up).
    pub(crate) fn call_plugin(
        &mut self,
        plugin_id: &str,
        export: &str,
        payload: serde_json::Value,
        cx: &mut Context<Self>,
    ) -> Option<serde_json::Value> {
        let mut plugin = self.plugins.loaded_plugins.remove(plugin_id)?;
        let clipboard = cx.read_from_clipboard().and_then(|item| item.text());
        let ctx = self.host_context_full(clipboard, true);
        match plugin.call_json(export, &payload, ctx) {
            Ok((value, effects)) => {
                self.merge_plugin_usage(&mut plugin);
                self.plugins
                    .loaded_plugins
                    .insert(plugin_id.to_string(), plugin);
                self.apply_plugin_effects(plugin_id, effects, cx);
                Some(value)
            }
            Err(err) => {
                self.merge_plugin_usage(&mut plugin);
                self.plugins
                    .plugin_errors
                    .insert(plugin_id.to_string(), err.clone());
                self.core.status_msg = format!("插件 {plugin_id} 出错已停用：{err}");
                self.plugins.code_block_cache.borrow_mut().clear();
                self.rebuild_registry();
                None
            }
        }
    }

    pub(crate) fn run_plugin_command(
        &mut self,
        plugin_id: &str,
        command_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.run_plugin_command_payload(
            plugin_id,
            command_id,
            serde_json::json!({"commandId": command_id}),
            cx,
        );
    }

    pub(crate) fn run_plugin_command_payload(
        &mut self,
        plugin_id: &str,
        _command_id: &str,
        payload: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        if !self.plugins.loaded_plugins.contains_key(plugin_id) {
            self.core.status_msg = format!("插件 {plugin_id} 未加载（受限模式/未启用/待审批）");
            return;
        }
        if let Some(response) = self.call_plugin(plugin_id, "obnote_on_command", payload, cx) {
            if let Some(view_id) = response.get("openView").and_then(|v| v.as_str()) {
                let view_id = view_id.to_string();
                self.open_plugin_view(plugin_id, &view_id);
            }
        }
    }

    pub(crate) fn refresh_plugin_view(&mut self, plugin_id: &str, view_id: &str) {
        // No Context handy on every path; effects from view renders are
        // applied with a detached no-op context via call_plugin_raw.
        if let Some(schema) = self.call_plugin_no_cx(
            plugin_id,
            "obnote_on_view_render",
            serde_json::json!({"viewId": view_id}),
        ) {
            self.plugins
                .plugin_view_cache
                .insert((plugin_id.to_string(), view_id.to_string()), schema);
        }
    }

    /// call_plugin variant for render/index paths without a Context:
    /// effects that need the editor are queued into status only. View
    /// renders should be pure; insert/write effects still apply.
    pub(crate) fn call_plugin_no_cx(
        &mut self,
        plugin_id: &str,
        export: &str,
        payload: serde_json::Value,
    ) -> Option<serde_json::Value> {
        let mut plugin = self.plugins.loaded_plugins.remove(plugin_id)?;
        let ctx = self.host_context();
        match plugin.call_json(export, &payload, ctx) {
            Ok((value, effects)) => {
                self.merge_plugin_usage(&mut plugin);
                self.plugins
                    .loaded_plugins
                    .insert(plugin_id.to_string(), plugin);
                for effect in effects {
                    match effect {
                        Effect::Notice(message) => self.core.status_msg = message,
                        Effect::Log(message) => {
                            eprintln!("obnote: plugin {plugin_id}: {message}");
                            self.push_plugin_log(plugin_id, &message);
                        }
                        Effect::SetStatus(text) => {
                            self.plugins
                                .plugin_status
                                .insert(plugin_id.to_string(), text);
                        }
                        // Writes from a render are applied directly.
                        Effect::CreateNote { path, content }
                        | Effect::UpdateNote { path, content } => {
                            if vaultfs::atomic_write(
                                &self.core.index.root,
                                &path,
                                content.as_bytes(),
                            )
                            .is_ok()
                            {
                                self.record_self_write(&path, &content);
                                self.core.index.upsert_content(&path, &content);
                            }
                        }
                        Effect::InsertText(_) | Effect::ReplaceSelection(_) => {
                            self.core.status_msg = "插件在渲染期间请求插入文本，已忽略".into();
                        }
                        Effect::DeleteNote { path } => {
                            if self.core.index.entries.contains_key(&path) {
                                self.delete_note(&path);
                            }
                        }
                        Effect::RenameNote { from, to } => {
                            self.plugin_rename_note(&from, &to);
                        }
                        Effect::OpenNote { path, new_tab } => {
                            if self.core.index.entries.contains_key(&path) {
                                self.open_note_with(
                                    &path,
                                    if new_tab {
                                        OpenMode::NewTab
                                    } else {
                                        OpenMode::Current
                                    },
                                );
                            }
                        }
                        Effect::OpenView { view_id } => {
                            let pid = plugin_id.to_string();
                            self.open_plugin_view(&pid, &view_id);
                        }
                        Effect::SetViewTitle {
                            view_id,
                            title,
                            icon,
                        } => {
                            self.plugins
                                .plugin_view_titles
                                .insert((plugin_id.to_string(), view_id), (title, icon));
                        }
                        Effect::BlockWrite {
                            path,
                            xml,
                            base_hash,
                            summary,
                            ..
                        } => {
                            self.apply_block_write(plugin_id, &path, &xml, base_hash, &summary);
                        }
                        Effect::ClipboardWrite(text) => {
                            self.plugins.pending_clipboard_write = Some(text);
                        }
                        Effect::SetCursor { .. } => {}
                    }
                }
                Some(value)
            }
            Err(err) => {
                self.plugins
                    .plugin_errors
                    .insert(plugin_id.to_string(), err.clone());
                self.core.status_msg = format!("插件 {plugin_id} 出错已停用：{err}");
                self.rebuild_registry();
                None
            }
        }
    }

    /// Effective view title/icon: ui.setViewTitle override wins
    /// over the manifest declaration.
    pub(crate) fn plugin_view_title(&self, plugin_id: &str, view_id: &str) -> (String, String) {
        let base = self.core.registry.view(plugin_id, view_id);
        let mut title = base
            .map(|v| v.title.clone())
            .unwrap_or_else(|| view_id.to_string());
        let mut icon_name = base
            .map(|v| {
                if v.icon.is_empty() {
                    "puzzle".to_string()
                } else {
                    v.icon.clone()
                }
            })
            .unwrap_or_else(|| "puzzle".to_string());
        if let Some((t, icon)) = self
            .plugins
            .plugin_view_titles
            .get(&(plugin_id.to_string(), view_id.to_string()))
        {
            title = t.clone();
            if let Some(icon) = icon {
                if !icon.is_empty() {
                    icon_name = icon.clone();
                }
            }
        }
        (title, icon_name)
    }

    pub(crate) fn open_plugin_view(&mut self, plugin_id: &str, view_id: &str) {
        let placement = self
            .core
            .registry
            .view(plugin_id, view_id)
            .map(|v| v.placement)
            .unwrap_or(ViewPlacement::Sidebar);
        self.refresh_plugin_view(plugin_id, view_id);
        match placement {
            ViewPlacement::Sidebar => {
                self.plugins.plugin_sidebar = Some((plugin_id.to_string(), view_id.to_string()));
                self.sidebar.right_visible = true;
            }
            ViewPlacement::Center => {
                let tab = format!("plugin:{plugin_id}:{view_id}");
                let default_mode = self.default_tab_mode();
                if let Some(leaf) = self.space.layout.leaf_mut(self.space.focused_leaf) {
                    leaf.open(&tab, default_mode);
                    leaf.graph = false;
                }
            }
        }
        self.persist_workspace();
    }

    pub(crate) fn refresh_plugin_settings(&mut self, plugin_id: &str) {
        // Only plugins that declared a settings page get a
        // __settings render; calling it on others (e.g. task-board)
        // surfaced as a spurious "视图 __settings 未注册" error.
        let declared = self
            .plugins
            .loaded_plugins
            .get(plugin_id)
            .map(|p| p.manifest().contributes.settings_page)
            .unwrap_or(false);
        if !declared {
            return;
        }
        if let Some(schema) = self.call_plugin_no_cx(
            plugin_id,
            "obnote_on_view_render",
            serde_json::json!({"viewId": "__settings"}),
        ) {
            self.plugins
                .plugin_settings_cache
                .insert(plugin_id.to_string(), schema);
        }
    }

    /// Date-picker panel interactions (internal events from
    /// schema_popover's overlay). Select/clear close the panel
    /// and fire the node's event into the owning plugin view;
    /// nav/today only move the panel state.
    pub(crate) fn date_picker_event(
        &mut self,
        event: &str,
        payload: &serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        match event {
            "__datepicker_close" => self.plugins.plugin_popover = None,
            "__datepicker_nav" => {
                if let Some(pop) = &mut self.plugins.plugin_popover {
                    pop.state
                        .shift_month(payload.get("delta").and_then(|v| v.as_i64()).unwrap_or(0));
                }
            }
            "__datepicker_today" => {
                if let Some(pop) = &mut self.plugins.plugin_popover {
                    pop.state.focus_today();
                }
            }
            "__datepicker_select" | "__datepicker_clear" => {
                let Some(pop) = self.plugins.plugin_popover.take() else {
                    return;
                };
                let value = if event == "__datepicker_clear" {
                    serde_json::Value::Null
                } else {
                    match payload.get("date").and_then(|v| v.as_str()) {
                        Some(date) => serde_json::json!(date),
                        None => return,
                    }
                };
                self.plugin_event(
                    &pop.plugin_id,
                    &pop.view_id,
                    &pop.event,
                    serde_json::json!({ "value": value }),
                    cx,
                );
            }
            _ => {}
        }
    }

    /// Root overlay for an open schema date-picker. Scrim +
    /// panel occlude inside schema_popover's renderer (guard
    /// test there); this layer only routes its internal events
    /// back to the owning plugin view.
    pub(crate) fn render_plugin_popover(
        &self,
        win_w: f32,
        win_h: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let pop = self.plugins.plugin_popover.as_ref()?;
        let handler = self.plugin_event_handler(&pop.plugin_id, &pop.view_id, cx);
        Some(
            schema_popover::render_date_picker_overlay(
                &pop.state,
                &self.schema_theme(),
                pop.x,
                pop.y,
                win_w,
                win_h,
                pop.allow_clear,
                &pop.clear_label,
                &pop.today_label,
                &handler,
            )
            .into_any_element(),
        )
    }

    pub(crate) fn plugin_event(
        &mut self,
        plugin_id: &str,
        view_id: &str,
        event: &str,
        payload: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        // Internal schema-component events (menu / date-picker /
        // editable triggers): handled by the host, never forwarded
        // to the plugin as-is.
        if event == "__copy_text" {
            // Host Markdown code-block copy button.
            if let Some(text) = payload.get("text").and_then(|v| v.as_str()) {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
                self.core.status_msg = "代码已复制".into();
            }
            return;
        }
        if event == "__composer_submit" {
            // Send-button submit: clear the focused composer buffer
            // (focus stays), then forward to the plugin's event.
            let node_event = payload
                .get("event")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let value = payload
                .get("value")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if node_event.is_empty() || value.trim().is_empty() {
                return;
            }
            if self.plugins.plugin_input.focused_event.as_deref() == Some(node_event.as_str()) {
                self.plugins.plugin_input.editor = editor::EditorState::new(String::new());
            }
            self.plugin_event(
                plugin_id,
                view_id,
                &node_event,
                serde_json::json!({"value": value}),
                cx,
            );
            return;
        }
        if event == "__focus_input" {
            let mode = match payload.get("mode").and_then(|v| v.as_str()) {
                Some("textarea") => schema_ui::SchemaInputMode::Textarea,
                Some("editable") => schema_ui::SchemaInputMode::Editable,
                Some("composer") => schema_ui::SchemaInputMode::Composer,
                _ => schema_ui::SchemaInputMode::Input,
            };
            // Single keyboard owner: blur whatever held typing.
            self.set_active_input(ActiveInput::Plugin);
            if let Some(event_id) = payload.get("event").and_then(|v| v.as_str()) {
                self.plugins.plugin_input.focus(
                    event_id.to_string(),
                    payload
                        .get("cancelEvent")
                        .and_then(|v| v.as_str())
                        .filter(|v| !v.is_empty())
                        .map(|v| v.to_string()),
                    payload
                        .get("value")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    mode,
                );
                self.plugins.plugin_input_target =
                    Some((plugin_id.to_string(), view_id.to_string()));
                self.plugins.plugin_input_rect = (
                    payload.get("x").and_then(|v| v.as_f64()).unwrap_or(0.) as f32,
                    payload.get("y").and_then(|v| v.as_f64()).unwrap_or(0.) as f32,
                );
            }
            return;
        }
        if event == "__open_menu" {
            let node_event = payload
                .get("event")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let items = schema_popover::parse_menu_items(
                payload.get("items").unwrap_or(&serde_json::Value::Null),
            );
            if node_event.is_empty() || items.is_empty() {
                return;
            }
            self.plugins.plugin_popover = None;
            let mut actions: HashMap<String, MenuAction> = HashMap::new();
            let mut host_items = schema_popover::to_host_menu_items(&items);
            for (i, (host, item)) in host_items.iter_mut().zip(items.iter()).enumerate() {
                // Host ids must be unique even if the plugin
                // repeats an id; the plugin-facing id rides in
                // the payload.
                host.id = format!("schema-menu-{i}");
                actions.insert(
                    host.id.clone(),
                    MenuAction::PluginSchema {
                        plugin_id: plugin_id.to_string(),
                        view_id: view_id.to_string(),
                        event: node_event.clone(),
                        payload: serde_json::json!({
                            "id": item.id,
                            "payload": item.payload,
                        }),
                    },
                );
            }
            let x = payload.get("x").and_then(|v| v.as_f64()).unwrap_or(0.) as f32;
            let y = payload.get("y").and_then(|v| v.as_f64()).unwrap_or(0.) as f32;
            self.open_menu(x, y + 6., host_items, actions);
            return;
        }
        if event == "__open_date_picker" {
            let node_event = payload
                .get("event")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if node_event.is_empty() {
                return;
            }
            self.overlays.context_menu = None;
            let text = |key: &str| {
                payload
                    .get(key)
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string()
            };
            self.plugins.plugin_popover = Some(PluginPopover {
                plugin_id: plugin_id.to_string(),
                view_id: view_id.to_string(),
                event: node_event,
                x: payload.get("x").and_then(|v| v.as_f64()).unwrap_or(0.) as f32,
                y: payload.get("y").and_then(|v| v.as_f64()).unwrap_or(0.) as f32,
                state: schema_popover::date_picker_state(
                    &text("value"),
                    &text("today"),
                    payload
                        .get("weekStart")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(1) as u32,
                ),
                allow_clear: payload
                    .get("allowClear")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true),
                clear_label: text("clearLabel"),
                today_label: text("todayLabel"),
            });
            return;
        }
        if event.starts_with("__datepicker_") {
            self.date_picker_event(event, &payload, cx);
            return;
        }
        if let Some(schema) = self.call_plugin(
            plugin_id,
            "obnote_on_event",
            serde_json::json!({
                "viewId": view_id,
                "eventId": event,
                "payload": payload,
            }),
            cx,
        ) {
            if view_id == "__settings" {
                self.plugins
                    .plugin_settings_cache
                    .insert(plugin_id.to_string(), schema);
            } else if let Some(lang) = view_id.strip_prefix("__codeblock:") {
                let _ = lang;
                self.plugins.code_block_cache.borrow_mut().clear();
            } else {
                self.plugins
                    .plugin_view_cache
                    .insert((plugin_id.to_string(), view_id.to_string()), schema);
            }
        }
    }

    /// Fill the code-block schema cache for registered languages in
    /// `text` (reading + Live Preview render from cache; disabling a
    /// plugin clears it via reload).
    /// Code blocks in `text` handled by plugins and not yet
    /// cached: (plugin_id, lang, source). Extracted under a
    /// borrowed text so callers never clone the whole note.
    pub(crate) fn code_blocks_to_fill(&self, text: &str) -> Vec<(String, String, String)> {
        if self.core.registry.code_blocks.is_empty() {
            return Vec::new();
        }
        markdown::parse(text)
            .into_iter()
            .filter_map(|block| match block {
                Block::Code { lang, text: source } => {
                    let plugin_id = self.core.registry.code_block_plugin(&lang)?.to_string();
                    let key = (
                        plugin_id.clone(),
                        lang.clone(),
                        vaultfs::content_hash(source.as_bytes()),
                    );
                    if self.plugins.code_block_cache.borrow().contains_key(&key) {
                        None
                    } else {
                        Some((plugin_id, lang, source))
                    }
                }
                _ => None,
            })
            .collect()
    }

    pub(crate) fn fill_code_block_cache(&mut self, blocks: Vec<(String, String, String)>) {
        for (plugin_id, lang, source) in blocks {
            let key = (
                plugin_id.clone(),
                lang.clone(),
                vaultfs::content_hash(source.as_bytes()),
            );
            if let Some(schema) = self.call_plugin_no_cx(
                &plugin_id,
                "obnote_on_code_block",
                serde_json::json!({"language": lang, "source": source}),
            ) {
                self.plugins
                    .code_block_cache
                    .borrow_mut()
                    .insert(key, schema);
            }
        }
    }

    pub(crate) fn code_block_schema(
        &self,
        lang: &str,
        source: &str,
    ) -> Option<(String, serde_json::Value)> {
        let plugin_id = self.core.registry.code_block_plugin(lang)?.to_string();
        let key = (
            plugin_id.clone(),
            lang.to_string(),
            vaultfs::content_hash(source.as_bytes()),
        );
        self.plugins
            .code_block_cache
            .borrow()
            .get(&key)
            .cloned()
            .map(|schema| (plugin_id, schema))
    }
}

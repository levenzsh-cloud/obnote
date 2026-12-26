//! AppView: sync (split from main.rs, mechanical move).

use crate::*;

impl AppView {
    /// Plugin runtime tick (on the 120ms poll): flush queued
    /// clipboard writes, detect active-note changes, deliver
    /// throttled/coalesced events, run due schedules (app-runtime
    /// only; missed runs while closed never catch up).
    pub(crate) fn plugin_tick(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        // TSX plugins: resolve async host calls, run timers, and
        // re-render views whose hook state changed. Other tracks
        // are synchronous and poll to None.
        let tsx_ids: Vec<String> = self.plugins.loaded_plugins.keys().cloned().collect();
        for pid in tsx_ids {
            let Some(mut plugin) = self.plugins.loaded_plugins.remove(&pid) else {
                continue;
            };
            let Some(poll) = plugin.poll_tsx() else {
                self.plugins.loaded_plugins.insert(pid, plugin);
                continue;
            };
            self.merge_plugin_usage(&mut plugin);
            if let Some(fatal) = poll.fatal {
                self.plugins
                    .plugin_errors
                    .insert(pid.clone(), fatal.clone());
                self.core.status_msg = format!("插件 {pid} 出错已停用：{fatal}");
                self.plugins.code_block_cache.borrow_mut().clear();
                self.rebuild_registry();
                changed = true;
                continue;
            }
            self.plugins.loaded_plugins.insert(pid.clone(), plugin);
            if !poll.effects.is_empty() {
                self.apply_plugin_effects(&pid, poll.effects, cx);
                changed = true;
            }
            // Agent-started async work: writes become review
            // proposals, destructive/editor/clipboard effects drop.
            for effect in poll.quarantined_effects {
                changed = true;
                match effect {
                    Effect::CreateNote { path, content } | Effect::UpdateNote { path, content } => {
                        let before = self
                            .core
                            .index
                            .note(&path)
                            .and_then(|n| n.content.clone())
                            .unwrap_or_default();
                        let _ = changeset_store::submit(
                            &self.core.index.root,
                            &format!("plugin:{pid}"),
                            &format!("Agent 经插件 {pid} 修改 {path}"),
                            ai::ChangeSet::single(&path, "插件修改", &before, &content),
                        );
                        self.core.status_msg = format!("插件 {pid} 的修改已进入审核中心：{path}");
                    }
                    Effect::BlockWrite {
                        path,
                        xml,
                        op,
                        summary,
                        ..
                    } => {
                        // Agent block writes review as a block
                        // ChangeSet: projection diff preview + op
                        // re-applied on approval.
                        let before_xml = std::fs::read_to_string(self.core.index.root.join(&path))
                            .unwrap_or_default();
                        let before = crate::qdoc_index::extract(&before_xml)
                            .map(|ex| ex.projection)
                            .unwrap_or_default();
                        let after = crate::qdoc_index::extract(&xml)
                            .map(|ex| ex.projection)
                            .unwrap_or_default();
                        let _ = changeset_store::submit(
                            &self.core.index.root,
                            &format!("plugin:{pid}"),
                            &format!("Agent 经插件 {pid} 块操作 {path}：{summary}"),
                            ai::block_changeset(&path, &summary, &before, &after, op, &summary),
                        );
                        self.core.status_msg = format!("插件 {pid} 的块操作已进入审核中心：{path}");
                    }
                    Effect::Notice(message) => self.core.status_msg = message,
                    Effect::Log(message) => self.push_plugin_log(&pid, &message),
                    Effect::SetStatus(text) => {
                        self.plugins.plugin_status.insert(pid.clone(), text);
                    }
                    _ => self.push_plugin_log(
                        &pid,
                        "Agent 调用产生的删除/重命名/编辑器/剪贴板请求已忽略",
                    ),
                }
            }
            for result in poll.command_results {
                if let Some(view_id) = result.get("openView").and_then(|v| v.as_str()) {
                    let view_id = view_id.to_string();
                    self.open_plugin_view(&pid, &view_id);
                    changed = true;
                }
            }
            for view_id in poll.dirty_views {
                if view_id == "__settings" {
                    if self.plugins.plugin_settings_cache.contains_key(&pid) {
                        self.refresh_plugin_settings(&pid);
                        changed = true;
                    }
                } else if self
                    .plugins
                    .plugin_view_cache
                    .contains_key(&(pid.clone(), view_id.clone()))
                {
                    self.refresh_plugin_view(&pid, &view_id);
                    changed = true;
                }
            }
        }
        if let Some(text) = self.plugins.pending_clipboard_write.take() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
        let active = self.active_rel().filter(|rel| !rel.starts_with("plugin:"));
        if active != self.space.last_active_rel {
            let first = self.space.last_active_rel.is_none() && active.is_some();
            self.space.last_active_rel = active.clone();
            if !first {
                if let Some(rel) = active {
                    self.emit_plugin_event("activeNoteChanged", serde_json::json!({"path": rel}));
                }
            }
        }
        // Events: deliver to subscribers, 500ms per plugin+event;
        // throttled ones stay queued and coalesce by count.
        if !self.plugins.pending_plugin_events.is_empty() && !self.plugins.loaded_plugins.is_empty()
        {
            let now = Instant::now();
            let queued = std::mem::take(&mut self.plugins.pending_plugin_events);
            let mut deferred: Vec<(String, serde_json::Value)> = Vec::new();
            for (name, payload) in queued {
                let subscribers: Vec<String> = self
                    .plugins
                    .loaded_plugins
                    .iter()
                    .filter(|(_, p)| p.manifest().contributes.events.iter().any(|e| e == &name))
                    .map(|(pid, _)| pid.clone())
                    .collect();
                let mut delivered_any = false;
                for pid in subscribers {
                    let key = plugin_api::event_key(&pid, &name);
                    if self.plugins.event_throttle.should_deliver(&key, now) {
                        let coalesced = self.plugins.event_throttle.take_coalesced(&key);
                        let mut body = payload.clone();
                        if coalesced > 0 {
                            if let Some(obj) = body.as_object_mut() {
                                obj.insert("coalesced".into(), serde_json::json!(coalesced));
                            }
                        }
                        self.call_plugin(
                            &pid,
                            "obnote_on_event",
                            serde_json::json!({
                                "viewId": "__event",
                                "eventId": name,
                                "payload": body,
                            }),
                            cx,
                        );
                        delivered_any = true;
                        changed = true;
                    }
                }
                if !delivered_any {
                    deferred.push((name, payload));
                }
            }
            // Keep deferred (throttled) events for the next tick,
            // capped so a storm cannot grow unboundedly.
            deferred.truncate(64);
            self.plugins.pending_plugin_events = deferred;
            self.plugins.event_throttle.prune(now);
        } else if self.plugins.loaded_plugins.is_empty() {
            self.plugins.pending_plugin_events.clear();
        }
        // Schedules: check ~1/s.
        if self.plugins.schedule_last_check.elapsed() >= std::time::Duration::from_secs(1) {
            self.plugins.schedule_last_check = Instant::now();
            let now_unix = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let tz_offset = local_tz_offset_secs(now_unix);
            let mut due: Vec<(String, String)> = Vec::new();
            let schedules = self.core.registry.schedules.clone();
            for sched in &schedules {
                let key = format!("{}:{}", sched.plugin_id, sched.id);
                if self.core.settings.paused_schedules.contains(&key) {
                    continue;
                }
                let Ok(spec) = plugin_api::parse_schedule(&sched.spec) else {
                    continue;
                };
                let next = *self
                    .plugins
                    .schedule_next
                    .entry(key.clone())
                    .or_insert_with(|| spec.next_due(now_unix, tz_offset).unwrap_or(i64::MAX));
                if now_unix >= next {
                    if let CommandAction::PluginCommand { command_id, .. } = &sched.action {
                        due.push((sched.plugin_id.clone(), command_id.clone()));
                    }
                    self.plugins
                        .schedule_next
                        .insert(key, spec.next_due(now_unix, tz_offset).unwrap_or(i64::MAX));
                }
            }
            for (pid, command) in due {
                if self.plugins.loaded_plugins.contains_key(&pid) {
                    let title = self
                        .core
                        .registry
                        .schedules
                        .iter()
                        .find(|sc| sc.plugin_id == pid)
                        .map(|sc| sc.title.clone())
                        .unwrap_or_default();
                    self.push_plugin_log(&pid, &format!("定时任务触发：{title}"));
                    self.run_plugin_command(&pid, &command, cx);
                    changed = true;
                }
            }
        }
        changed
    }

    /// Drain background build + watcher batches. Returns true if the UI
    /// should repaint.
    pub(crate) fn poll_external(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        // Plugin drag finished (dropped / Esc / released outside
        // a target / dragged out of the window): fire onDragEnd
        // through the normal plugin-event path. onDrop already
        // fired synchronously on mouse-up, so order is
        // onDrop → onDragEnd.
        if let Some(ended) = schema_drag::take_ended(cx.has_active_drag()) {
            self.plugin_event(
                &ended.owner,
                &ended.view_id,
                &ended.event,
                ended.payload,
                cx,
            );
            changed = true;
        }
        if let Some(rx) = &self.sync.index_rx {
            if let Ok(built) = rx.try_recv() {
                self.core.index = built;
                self.sync.index_rx = None;
                self.sidebar.index_spin_start = None;
                // Edits/saves that raced the build win over its snapshot.
                let dirty_rels: Vec<String> = self
                    .edit
                    .editors
                    .iter()
                    .filter(|(_, e)| e.dirty)
                    .map(|((_, r), _)| r.clone())
                    .collect();
                for rel in dirty_rels {
                    if let Some((_, e)) = self
                        .edit
                        .editors
                        .iter()
                        .find(|((_, r), e)| *r == rel && e.dirty)
                    {
                        let text = &e.text;
                        self.core.index.upsert_content(&rel, text);
                    }
                }
                let saved: Vec<String> = self.sync.self_writes.keys().cloned().collect();
                for rel in saved {
                    self.core.index.upsert_from_disk(&rel);
                }
                eprintln!(
                    "obnote: index ready: {} notes, ~{:.1} MiB resident",
                    self.core.index.len(),
                    self.core.index.approx_memory_bytes() as f64 / 1048576.0
                );
                self.core.status_msg = format!("已索引 {} 篇笔记", self.core.index.len());
                self.ensure_sample_qbase();
                // Plugin views/code blocks rendered against the stub
                // index need a refresh with real data: notify data
                // plugins (noteChanged = reload) and re-render every
                // open plugin view, center tabs included.
                self.plugins.code_block_cache.borrow_mut().clear();
                self.emit_plugin_event("noteChanged", serde_json::json!({"path": ""}));
                for (pid, vid) in self.open_plugin_views() {
                    if self.plugins.loaded_plugins.contains_key(&pid) {
                        self.refresh_plugin_view(&pid, &vid);
                    }
                }
                changed = true;
                if let Some(prompt) = self.assist.ai.demo_pending.take() {
                    self.ai_send_prompt(prompt, cx);
                }
                if let Some(desc) = self.assist.mcp.demo_generate.take() {
                    self.assist.ai.input = editor::EditorState::new(desc);
                    self.generate_submit(cx);
                }
            }
        }
        if self.ai_poll(cx) {
            changed = true;
        }
        if self.mcp_poll(cx) {
            changed = true;
        }
        if self.market_poll() {
            changed = true;
        }
        if self.update_poll() {
            changed = true;
        }
        if self.hot_reload_check() {
            changed = true;
        }
        if self.plugin_tick(cx) {
            changed = true;
        }
        let batches: Vec<Vec<PathBuf>> = match &self.sync.watcher {
            Some(w) => {
                let mut out = Vec::new();
                while let Ok(batch) = w.batches.try_recv() {
                    out.push(batch);
                }
                out
            }
            None => Vec::new(),
        };
        for batch in batches {
            if self.reconcile_batch(batch) {
                changed = true;
            }
        }
        if changed {
            // External creates/deletes: prune stale tree selection
            // and collapsed folders that no longer exist.
            let index = &self.core.index;
            self.sidebar.tree_sel.retain_existing(&|rel| {
                index.entries.contains_key(rel)
                    || index.dirs.contains(rel)
                    || index.bases.contains(rel)
                    || index.qbases.contains(rel)
                    || index.attachments.iter().any(|a| a.rel_path == rel)
            });
            self.sidebar
                .collapsed_dirs
                .retain(|d| self.core.index.dirs.contains(d));
        }
        // Toast mirrors status_msg changes (Obsidian bottom-right
        // notice); expiry needs a repaint even when nothing else did.
        if !self.core.status_msg.is_empty() && self.core.status_msg != self.core.toast_seen {
            self.core.toast_seen = self.core.status_msg.clone();
            self.core.toast = Some((self.core.status_msg.clone(), Instant::now()));
            changed = true;
        }
        if let Some((_, at)) = &self.core.toast {
            if at.elapsed() > std::time::Duration::from_millis(4500) {
                self.core.toast = None;
                changed = true;
            }
        }
        // Keep repainting while the index builds so the status-bar
        // spinner animates (120ms poll cadence).
        changed || self.sync.index_rx.is_some()
    }

    pub(crate) fn reconcile_batch(&mut self, batch: Vec<PathBuf>) -> bool {
        // Snapshot open-note contents before reconcile so deletions can
        // retain them in their tabs.
        let mut open_contents: HashMap<String, String> = HashMap::new();
        for rel in self.all_open_rels() {
            if let Some(entry) = self.core.index.note(&rel) {
                if let Some(content) = &entry.content {
                    open_contents.insert(rel, content.clone());
                }
            }
        }
        self.sync
            .self_writes
            .retain(|_, (_, at)| at.elapsed() < std::time::Duration::from_secs(15));
        let own: HashMap<String, u64> = self
            .sync
            .self_writes
            .iter()
            .map(|(k, (h, _))| (k.clone(), *h))
            .collect();
        let report = self.core.index.reconcile_paths(&batch, &own);
        if report.is_empty() {
            return false;
        }
        // Renames: tabs and editor state follow the file.
        for (old, new) in &report.renamed {
            self.rename_open_refs(old, new);
            self.core.status_msg = format!("外部重命名：{old} → {new}");
        }
        for rel in report.created.iter().chain(report.modified.iter()) {
            self.sync.deleted_open.remove(rel);
            if self.is_open(rel) && !rel.ends_with(".xml") {
                let external = self
                    .core
                    .index
                    .note(rel)
                    .and_then(|e| e.content.clone())
                    .unwrap_or_default();
                if self.rel_is_dirty(rel) {
                    // Never silently overwrite unsaved work.
                    self.sync.conflicts.insert(rel.clone(), external);
                    self.core.status_msg = format!("冲突：{rel} 被外部修改，你的未保存修改已保留");
                } else {
                    self.refresh_editors(rel, &external);
                }
            }
        }
        for rel in &report.deleted {
            if self.is_open(rel) && !rel.ends_with(".xml") {
                // Retain content in every leaf showing it.
                let content = open_contents.get(rel).cloned().unwrap_or_default();
                for leaf_id in self.leaves_showing(rel) {
                    self.edit
                        .editors
                        .entry((leaf_id, rel.clone()))
                        .or_insert_with(|| EditorState::new(content.clone()));
                }
                self.sync.deleted_open.insert(rel.clone());
                self.core.status_msg = format!("文件已在外部删除：{rel}（内容保留在标签页）");
            }
        }
        let external_count = report.created.len() + report.modified.len() + report.deleted.len();
        if external_count > 0 && self.sync.conflicts.is_empty() && self.sync.deleted_open.is_empty()
        {
            self.core.status_msg = format!("外部变更已同步：{external_count} 篇");
        }
        true
    }

    pub(crate) fn all_open_rels(&self) -> Vec<String> {
        let mut rels = Vec::new();
        fn walk(node: &Node, out: &mut Vec<String>) {
            match node {
                Node::Leaf(leaf) => out.extend(leaf.tabs.iter().cloned()),
                Node::Split { a, b, .. } => {
                    walk(a, out);
                    walk(b, out);
                }
            }
        }
        walk(&self.space.layout, &mut rels);
        rels.sort();
        rels.dedup();
        rels
    }

    pub(crate) fn is_open(&self, rel: &str) -> bool {
        self.all_open_rels().iter().any(|r| r == rel)
            || self.edit.editors.keys().any(|(_, r)| r == rel)
    }

    pub(crate) fn leaves_showing(&self, rel: &str) -> Vec<u64> {
        let mut out = Vec::new();
        fn walk(node: &Node, rel: &str, out: &mut Vec<u64>) {
            match node {
                Node::Leaf(leaf) => {
                    if leaf.tabs.iter().any(|t| t == rel) {
                        out.push(leaf.id);
                    }
                }
                Node::Split { a, b, .. } => {
                    walk(a, rel, out);
                    walk(b, rel, out);
                }
            }
        }
        walk(&self.space.layout, rel, &mut out);
        out
    }

    pub(crate) fn rel_is_dirty(&self, rel: &str) -> bool {
        self.edit
            .editors
            .iter()
            .any(|((_, r), e)| r == rel && (e.dirty || e.is_composing()))
    }

    /// Replace editor buffers for `rel` with external content, keeping
    /// each caret's line/column (clamped to the new text).
    pub(crate) fn refresh_editors(&mut self, rel: &str, external: &str) {
        for ((_, r), ed) in self.edit.editors.iter_mut() {
            if r == rel {
                let (line, col) = line_col_of(&ed.text, ed.head);
                let (aline, acol) = line_col_of(&ed.text, ed.anchor);
                ed.text = external.to_string();
                ed.head = offset_of_line_col(external, line, col);
                ed.anchor = offset_of_line_col(external, aline, acol);
                ed.marked = None;
                ed.dirty = false;
            }
        }
    }

    pub(crate) fn rename_open_refs(&mut self, old: &str, new: &str) {
        // Tabs + pinned + per-tab modes move with the note.
        self.space.layout.rename_tab(old, new);
        if let Some(state) = self.data.qdoc_states.remove(old) {
            self.data.qdoc_states.insert(new.to_string(), state);
        }
        self.sidebar.tree_sel.remap_prefix(old, new);
        let keys: Vec<(u64, String)> = self
            .edit
            .editors
            .keys()
            .filter(|(_, r)| r == old)
            .cloned()
            .collect();
        for (leaf, _) in keys {
            if let Some(ed) = self.edit.editors.remove(&(leaf, old.to_string())) {
                self.edit.editors.insert((leaf, new.to_string()), ed);
            }
        }
        if let Some(c) = self.sync.conflicts.remove(old) {
            self.sync.conflicts.insert(new.to_string(), c);
        }
        if self.sync.deleted_open.remove(old) {
            self.sync.deleted_open.insert(new.to_string());
        }
        self.persist_workspace();
    }

    /// Conflict resolution from the banner.
    pub(crate) fn resolve_conflict(&mut self, rel: &str, load_external: bool) {
        let Some(external) = self.sync.conflicts.remove(rel) else {
            return;
        };
        if load_external {
            self.refresh_editors(rel, &external);
            self.core.index.upsert_content(rel, &external);
            self.core.status_msg = format!("已载入外部版本：{rel}");
        } else {
            // Keep mine: force-save the buffer over the external version.
            for ((_, r), e) in self.edit.editors.iter_mut() {
                if r == rel {
                    e.dirty = true;
                }
            }
            self.save_rel(rel);
            self.core.status_msg = format!("已保留我的版本并覆盖：{rel}");
        }
    }

    /// Restore an externally deleted note from its retained tab content.
    pub(crate) fn restore_deleted(&mut self, rel: &str) {
        let root = self.core.index.root.clone();
        let result = {
            let content = self
                .edit
                .editors
                .iter()
                .find(|((_, r), _)| r == rel)
                .map(|(_, e)| e.text.as_str())
                .unwrap_or_default();
            let result = vaultfs::atomic_write(&root, rel, content.as_bytes());
            if result.is_ok() {
                self.sync.self_writes.insert(
                    rel.to_string(),
                    (vaultfs::content_hash(content.as_bytes()), Instant::now()),
                );
                self.core.index.upsert_content(rel, content);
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
                self.core.status_msg = format!("已恢复文件：{rel}");
            }
            Err(err) => self.core.status_msg = err,
        }
    }

    /// After notes moved on disk (rename / folder rename / tree
    /// drag-move): point tabs, editors, history, bookmarks and
    /// recents at the new rels.
    pub(crate) fn apply_renamed_pairs(&mut self, pairs: &[(String, String)]) {
        for (old, new) in pairs {
            self.rename_open_refs(old, new);
            for hist in self.space.histories.values_mut() {
                hist.rename(old, new);
            }
            for b in self.space.bookmarks.iter_mut() {
                if b == old {
                    *b = new.clone();
                }
            }
            for r in self.space.recent_notes.iter_mut() {
                if r == old {
                    *r = new.clone();
                }
            }
            self.sync.deleted_open.remove(old);
        }
        if !pairs.is_empty() {
            self.save_bookmarks();
        }
    }

    /// Rewrite inbound wikilink/md links for moved notes (the same
    /// pass rename uses). Returns how many notes were rewritten.
    pub(crate) fn rewrite_links_for_pairs(&mut self, pairs: &[(String, String)]) -> usize {
        let mut rewritten = 0usize;
        for (old_rel, new_rel) in pairs {
            // .md 来源：文本重写（投影不参与，.xml 单独处理）。
            let sources: Vec<(String, String)> = self
                .core
                .index
                .entries
                .values()
                .filter(|e| e.rel_path.ends_with(".md"))
                .filter_map(|e| e.content.clone().map(|c| (e.rel_path.clone(), c)))
                .collect();
            for (rel, content) in sources {
                if let Some(new_content) = index::rewrite_links_for_rename(
                    &self.core.index,
                    &rel,
                    &content,
                    old_rel,
                    new_rel,
                ) {
                    if self.rel_is_dirty(&rel) {
                        // Buffer wins; rewrite it and let autosave persist.
                        for ((_, r), e) in self.edit.editors.iter_mut() {
                            if r == &rel {
                                e.text = new_content.clone();
                            }
                        }
                        self.core.index.upsert_content(&rel, &new_content);
                    } else if vaultfs::atomic_write(
                        &self.core.index.root,
                        &rel,
                        new_content.as_bytes(),
                    )
                    .is_ok()
                    {
                        self.record_self_write(&rel, &new_content);
                        self.core.index.upsert_content(&rel, &new_content);
                        self.refresh_editors(&rel, &new_content);
                    }
                    rewritten += 1;
                }
            }
            // .xml 来源：链接标记/提及/[[文本]]/属性关系列表在
            // 块树内重写后序列化（未知块原样保留）。
            let xml_rels: Vec<String> = self.core.index.qdocs.iter().cloned().collect();
            for rel in xml_rels {
                self.qdoc_save(&rel);
                let Ok(xml) = std::fs::read_to_string(self.core.index.root.join(&rel)) else {
                    continue;
                };
                let index = &self.core.index;
                let resolve = |t: &str| index.resolve_link(t, Some(&rel));
                if let Some(updated) =
                    crate::qdoc_index::rewrite_links_xml(&xml, &resolve, old_rel, new_rel)
                {
                    if vaultfs::atomic_write(&self.core.index.root, &rel, updated.as_bytes())
                        .is_ok()
                    {
                        self.record_self_write(&rel, &updated);
                        self.core.index.upsert_content(&rel, &updated);
                        self.qdoc_reload(&rel);
                        rewritten += 1;
                    }
                }
            }
            // .sqlite 来源：Note 单元格 href 同步（引擎
            // rewrite_notes 只写变化的格）；打开中的表重载。
            let qbase_files: Vec<String> = self.core.index.qbases.iter().cloned().collect();
            let changed = crate::qbase_query::rewrite_qbase_note_refs(
                &self.core.index.root,
                &qbase_files,
                old_rel,
                new_rel,
            );
            if changed > 0 {
                rewritten += changed;
                for rel in &qbase_files {
                    if let Some(state) = self.data.qbase_states.get_mut(rel) {
                        state.stamp = None;
                    }
                    self.qbase_ensure(rel);
                }
            }
        }
        rewritten
    }

    /// In-app rename: move the file, then rewrite every wikilink/md link
    /// in the vault that resolved to it (alias/anchor preserved).
    pub(crate) fn rename_note(&mut self, old_rel: &str, new_title: &str) {
        let ext = if old_rel.ends_with(".xml") {
            ".xml"
        } else {
            ".md"
        };
        let new_title = new_title
            .trim()
            .trim_end_matches(".md")
            .trim_end_matches(".xml");
        if new_title.is_empty() || new_title.contains('/') || new_title.contains('\\') {
            self.core.status_msg = "名称无效".into();
            return;
        }
        let new_rel = match old_rel.rsplit_once('/') {
            Some((dir, _)) => format!("{dir}/{new_title}{ext}"),
            None => format!("{new_title}{ext}"),
        };
        if new_rel == old_rel {
            return;
        }
        if self.core.index.contains_file(&new_rel) || self.core.index.root.join(&new_rel).exists() {
            self.core.status_msg = format!("已存在同名笔记：{new_rel}");
            return;
        }
        // Flush unsaved edits of the note itself first.
        self.save_rel(old_rel);
        if let Err(err) = vaultfs::rename(&self.core.index.root, old_rel, &new_rel) {
            self.core.status_msg = err;
            return;
        }
        self.core.index.remove(old_rel);
        self.core.index.upsert_from_disk(&new_rel);
        let pairs = vec![(old_rel.to_string(), new_rel.clone())];
        self.apply_renamed_pairs(&pairs);
        let rewritten = self.rewrite_links_for_pairs(&pairs);
        self.core.status_msg = format!("已重命名为 {new_title}，更新 {rewritten} 篇笔记中的链接");
    }

    /// Plugin vault.renameNote: full-path move (cross-folder ok)
    /// with the same link rewriting as UI rename.
    pub(crate) fn plugin_rename_note(&mut self, from: &str, to: &str) {
        if !self.core.index.entries.contains_key(from) {
            self.core.status_msg = format!("插件重命名失败：{from} 不存在");
            return;
        }
        if self.core.index.entries.contains_key(to) || self.core.index.root.join(to).exists() {
            self.core.status_msg = format!("插件重命名失败：{to} 已存在");
            return;
        }
        self.save_rel(from);
        if let Err(err) = vaultfs::rename(&self.core.index.root, from, to) {
            self.core.status_msg = format!("插件重命名失败：{err}");
            return;
        }
        self.core.index.remove(from);
        self.core.index.upsert_from_disk(to);
        let pairs = vec![(from.to_string(), to.to_string())];
        self.apply_renamed_pairs(&pairs);
        let rewritten = self.rewrite_links_for_pairs(&pairs);
        self.core.status_msg =
            format!("插件已重命名 {from} → {to}，更新 {rewritten} 篇笔记中的链接");
        self.emit_plugin_event(
            "noteChanged",
            serde_json::json!({"path": to, "renamedFrom": from}),
        );
    }

    /// Banner for external-change conflicts / deletions of open notes.
    pub(crate) fn render_conflict_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let rel = self.active_rel()?;
        let t = self.theme();
        let (message, actions): (String, Vec<(&'static str, bool)>) =
            if self.sync.conflicts.contains_key(&rel) {
                (
                    format!(
                        "「{}」被外部修改，你有未保存的修改。",
                        index::title_of(&rel)
                    ),
                    vec![("载入外部版本", true), ("保留我的版本", false)],
                )
            } else if self.sync.deleted_open.contains(&rel) {
                (
                    format!(
                        "「{}」的文件已在外部删除，内容保留在此标签页。",
                        index::title_of(&rel)
                    ),
                    vec![("另存恢复文件", true), ("忽略", false)],
                )
            } else {
                return None;
            };
        let is_conflict = self.sync.conflicts.contains_key(&rel);
        let mut bar = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(14.))
            .py(px(7.))
            .flex_none()
            .bg(rgb(t.accent_deep).opacity(0.18))
            .border_b_1()
            .border_color(c(t.border))
            .text_size(px(13.))
            .text_color(c(t.text))
            .child(div().flex_1().child(message));
        for (label, primary) in actions {
            let rel = rel.clone();
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("banner-{label}")))
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .bg(c(if primary { t.accent_deep } else { t.bg_hover }))
                    .text_color(c(if primary { 0xffffff } else { t.text }))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if is_conflict {
                            this.resolve_conflict(&rel, primary);
                        } else if primary {
                            this.restore_deleted(&rel);
                        } else {
                            this.sync.deleted_open.remove(&rel);
                        }
                        cx.notify();
                    })),
            );
        }
        Some(bar.into_any_element())
    }
}

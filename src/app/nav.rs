//! AppView: nav (split from main.rs, mechanical move).

use crate::*;

impl AppView {
    pub(crate) fn focused(&self) -> Option<&Leaf> {
        self.space.layout.leaf(self.space.focused_leaf)
    }

    pub(crate) fn active_rel(&self) -> Option<String> {
        self.focused()
            .and_then(|l| l.active_tab().map(|s| s.to_string()))
    }

    pub(crate) fn graph_open(&self) -> bool {
        self.focused().map(|l| l.graph).unwrap_or(false)
    }

    pub(crate) fn active_note(&self) -> Option<&NoteEntry> {
        self.active_rel().and_then(|rel| self.core.index.note(&rel))
    }

    /// Context snapshot for `when` clauses (when.rs), built fresh
    /// at render/dispatch so contribution visibility tracks the
    /// current note/selection/mode in real time.
    pub(crate) fn when_context(&self) -> when::Context {
        let rel = self.active_rel();
        let view = if self.graph_open() {
            "graph"
        } else {
            match rel.as_deref() {
                None => "empty",
                Some(r) if is_empty_tab(r) => "empty",
                Some(r) if r.starts_with("plugin:") => "plugin",
                Some(r) if r.ends_with(".canvas") => "canvas",
                Some(r) if r.ends_with(".base") => "base",
                Some(r) if r.ends_with(".sqlite") => "qbase",
                Some(r) if r.ends_with(".xml") => "qdoc",
                Some(_) => "markdown",
            }
        };
        let mode = if view == "markdown" {
            match self.mode_of(self.space.focused_leaf) {
                EditorMode::Reading => "reading",
                EditorMode::LivePreview => "livePreview",
                EditorMode::Source => "source",
            }
        } else {
            ""
        };
        let editor_has_selection = rel
            .as_ref()
            .and_then(|r| self.edit.editors.get(&(self.space.focused_leaf, r.clone())))
            .map(|ed| {
                let sel = ed.selection();
                sel.start != sel.end
            })
            .unwrap_or(false);
        when::Context {
            note_tags: rel
                .as_deref()
                .and_then(|r| self.core.index.note(r))
                .map(|n| n.tags.clone())
                .unwrap_or_default(),
            active_note: rel.filter(|r| !is_empty_tab(r) && !r.starts_with("plugin:")),
            view: view.to_string(),
            mode: mode.to_string(),
            editor_has_selection,
            vault_trusted: self
                .plugins
                .trust_store
                .trust_for(&self.core.index.root)
                .trusted,
        }
    }

    pub(crate) fn when_visible(&self, when: Option<&str>, ctx: &when::Context) -> bool {
        when::visible(when, ctx)
    }

    /// Snippets visible in the current context (when-filtered).
    pub(crate) fn visible_snippets(&self, ctx: &when::Context) -> Vec<plugin::SnippetDef> {
        self.core
            .registry
            .snippets
            .iter()
            .filter(|s| self.when_visible(s.when.as_deref(), ctx))
            .cloned()
            .collect()
    }

    /// Recompute the snippet completion popup from the text before
    /// the caret. Called after editor text commits and deletions;
    /// never while composing (IME owns the text then).
    pub(crate) fn refresh_snippet_popup(&mut self) {
        self.overlays.snippet_popup = None;
        if self.core.registry.snippets.is_empty()
            || self.overlays.palette_open
            || self.prefs.settings_open
            || self.mode_of(self.space.focused_leaf) == EditorMode::Reading
            || self.graph_open()
        {
            return;
        }
        let Some(rel) = self.active_rel() else { return };
        if is_empty_tab(&rel) || rel.starts_with("plugin:") || !rel.ends_with(".md") {
            return;
        }
        let Some(ed) = self.edit.editors.get(&(self.space.focused_leaf, rel)) else {
            return;
        };
        if ed.is_composing() || !ed.extra.is_empty() {
            return;
        }
        let sel = ed.selection();
        if sel.start != sel.end {
            return;
        }
        let Some((start, typed)) = templates::trigger_prefix(&ed.text, sel.start) else {
            self.overlays.snippet_dismissed = None;
            return;
        };
        if self.overlays.snippet_dismissed.as_deref() == Some(typed.as_str()) {
            return;
        }
        let ctx = self.when_context();
        let mut items: Vec<plugin::SnippetDef> = self
            .visible_snippets(&ctx)
            .into_iter()
            .filter(|s| s.trigger.starts_with(&typed))
            .collect();
        if items.is_empty() {
            return;
        }
        // Exact trigger first, then shortest trigger, then name.
        items.sort_by(|a, b| {
            (b.trigger == typed)
                .cmp(&(a.trigger == typed))
                .then(a.trigger.len().cmp(&b.trigger.len()))
                .then(a.name.cmp(&b.name))
        });
        items.truncate(8);
        self.overlays.snippet_popup = Some(SnippetPopup {
            items,
            selected: 0,
            range: start..sel.start,
            typed,
        });
    }

    /// Insert a snippet: expand template variables + $0, replace
    /// `range` (the typed trigger, or the selection from the
    /// palette) as one undo step, caret at $0.
    pub(crate) fn insert_snippet(
        &mut self,
        snippet: &plugin::SnippetDef,
        range: Option<Range<usize>>,
        cx: &mut Context<Self>,
    ) {
        let Some(rel) = self.active_rel() else {
            self.core.status_msg = "先打开一篇笔记，再插入片段".into();
            return;
        };
        if is_empty_tab(&rel) || !rel.ends_with(".md") {
            self.core.status_msg = "先打开一篇笔记，再插入片段".into();
            return;
        }
        if self.mode_of(self.space.focused_leaf) == EditorMode::Reading {
            self.set_mode(self.space.focused_leaf, EditorMode::LivePreview);
        }
        let title = index::title_of(&rel);
        let (text, caret) =
            templates::expand_snippet(&snippet.body, &title, &templates::now_parts());
        let leaf = self.space.focused_leaf;
        self.ensure_editor(leaf, &rel);
        if let Some(ed) = self.edit.editors.get_mut(&(leaf, rel.clone())) {
            let range = range.unwrap_or_else(|| ed.selection());
            let start = range.start.min(ed.text.len());
            ed.replace_range_undo(range, &text);
            ed.set_caret(start + caret, false);
        }
        self.overlays.snippet_popup = None;
        self.overlays.snippet_dismissed = None;
        self.after_edit(cx);
        self.core.status_msg = format!("已插入片段「{}」", snippet.name);
    }

    /// Accept the selected snippet-popup item.
    pub(crate) fn accept_snippet_popup(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(popup) = self.overlays.snippet_popup.take() else {
            return false;
        };
        let Some(snippet) = popup.items.get(popup.selected).cloned() else {
            return false;
        };
        self.insert_snippet(&snippet, Some(popup.range), cx);
        true
    }

    /// Substitute `{{t.key}}` in a plugin Schema UI tree with the
    /// plugin's localization strings (app language). Declarative
    /// plugins already render {{t.*}} in the interpreter; this
    /// covers TSX/declarative-compat schemas.
    pub(crate) fn localize_schema(
        &self,
        plugin_id: &str,
        schema: &serde_json::Value,
    ) -> serde_json::Value {
        let Some((_, tables)) = self
            .core
            .registry
            .localizations
            .iter()
            .find(|(pid, _)| pid == plugin_id)
        else {
            return schema.clone();
        };
        fn walk(
            value: &serde_json::Value,
            tables: &plugin::Localizations,
            language: &str,
        ) -> serde_json::Value {
            match value {
                serde_json::Value::String(s) => {
                    let mut out = String::new();
                    let mut rest = s.as_str();
                    while let Some(start) = rest.find("{{t.") {
                        out.push_str(&rest[..start]);
                        let after = &rest[start + 4..];
                        match after.find("}}") {
                            Some(end) => {
                                let key = after[..end].trim();
                                out.push_str(plugin::localize(tables, language, key));
                                rest = &after[end + 2..];
                            }
                            None => {
                                out.push_str("{{t.");
                                rest = after;
                            }
                        }
                    }
                    out.push_str(rest);
                    serde_json::Value::String(out)
                }
                serde_json::Value::Array(items) => serde_json::Value::Array(
                    items.iter().map(|i| walk(i, tables, language)).collect(),
                ),
                serde_json::Value::Object(map) => serde_json::Value::Object(
                    map.iter()
                        .map(|(k, v)| (k.clone(), walk(v, tables, language)))
                        .collect(),
                ),
                other => other.clone(),
            }
        }
        walk(schema, tables, &self.core.settings.language)
    }

    pub(crate) fn set_focus(&mut self, leaf_id: u64) {
        if self.space.focused_leaf != leaf_id {
            self.space.focused_leaf = leaf_id;
        }
    }

    /// Make `input` the single keyboard owner, blurring/committing
    /// the previous one (property/tree/base edits commit on blur,
    /// Obsidian-style; find/search/AI just lose focus).
    pub(crate) fn set_active_input(&mut self, input: ActiveInput) {
        // Re-entering the same inline edit commits the previous one
        // (clicking another property while editing commits first).
        if input == ActiveInput::Prop && self.data.prop_edit.is_some() {
            self.commit_prop_edit();
            self.data.prop_edit = None;
        }
        if input == ActiveInput::TreeRename && self.sidebar.tree_rename.is_some() {
            self.commit_tree_rename();
        }
        if input != ActiveInput::SettingsField {
            self.edit.editing_field = None;
        }
        self.edit.active_input_at = Instant::now();
        if input != ActiveInput::Search {
            self.sidebar.search_focused = false;
        } else {
            self.sidebar.search_focused = true;
        }
        if input != ActiveInput::Ai {
            self.assist.ai.input_focused = false;
        } else {
            self.assist.ai.input_focused = true;
        }
        if input != ActiveInput::Find {
            if let Some(find) = &mut self.edit.find {
                find.focused = false;
            }
        } else if let Some(find) = &mut self.edit.find {
            find.focused = true;
        }
        if input != ActiveInput::Prop && self.data.prop_edit.is_some() {
            self.commit_prop_edit();
            // commit may reopen as value-edit (key phase); blur then
            // cancels that fresh edit rather than trapping typing.
            if self.edit.active_input == ActiveInput::Prop {
                self.data.prop_edit = None;
            }
        }
        if input != ActiveInput::Plugin {
            self.plugins.plugin_input.blur();
            self.plugins.plugin_input_target = None;
        }
        // A Markdown-node drag selection must not hijack Cmd/Ctrl+C
        // after keyboard focus moved elsewhere.
        schema_markdown::clear_selection();
        if input != ActiveInput::TreeRename && self.sidebar.tree_rename.is_some() {
            self.commit_tree_rename();
        }
        if input != ActiveInput::AssetRename {
            if let Some((rel, buffer)) = self.data.asset_edit.take() {
                self.rename_asset(&rel, &buffer);
            }
        }
        if input != ActiveInput::BaseCell {
            let editing: Vec<String> = self
                .data
                .base_states
                .iter()
                .filter(|(_, st)| st.editing.is_some())
                .map(|(rel, _)| rel.clone())
                .collect();
            for rel in editing {
                self.commit_cell_edit(&rel);
            }
            for st in self.data.base_states.values_mut() {
                st.filter_focused = false;
            }
            let qediting: Vec<String> = self
                .data
                .qbase_states
                .iter()
                .filter(|(_, st)| st.editing.is_some())
                .map(|(rel, _)| rel.clone())
                .collect();
            for rel in qediting {
                self.qbase_commit_edit(&rel);
            }
        }
        self.edit.active_input = input;
    }

    pub(crate) fn clear_active_input(&mut self) {
        self.set_active_input(ActiveInput::None);
    }

    pub(crate) fn touch_recent(&mut self, rel: &str) {
        if is_empty_tab(rel) || rel.starts_with("plugin:") {
            return;
        }
        self.space.recent_notes.retain(|r| r != rel);
        self.space.recent_notes.insert(0, rel.to_string());
        self.space.recent_notes.truncate(50);
    }

    pub(crate) fn record_history(&mut self, leaf_id: u64, from: Option<String>, to: &str) {
        if self.space.nav_suppress {
            return;
        }
        if let Some(from) = from {
            if !is_empty_tab(&from) && !from.starts_with("plugin:") && from != to {
                self.space
                    .histories
                    .entry(leaf_id)
                    .or_default()
                    .record(&from, to);
            }
        }
    }

    /// Open a note with Obsidian open policy, identical from every
    /// source (file tree / search / backlinks / outline / quick
    /// switcher / links):
    /// - Current: focus the existing tab if open anywhere; else
    ///   replace the focused leaf's active tab (pinned → new tab).
    /// - NewTab (Ctrl/Cmd+click, middle click): focus if already in
    ///   the focused leaf, else append a new tab there.
    pub(crate) fn open_note_with(&mut self, rel_path: &str, mode: OpenMode) {
        self.clear_active_input();
        self.edit.reading_sel = None;
        if mode == OpenMode::Current {
            // Already open in some leaf: focus that tab.
            let mut ids = Vec::new();
            self.space.layout.leaf_ids(&mut ids);
            for id in ids {
                if let Some(leaf) = self.space.layout.leaf(id) {
                    if let Some(pos) = leaf.tabs.iter().position(|t| t == rel_path) {
                        let prev = if id == self.space.focused_leaf {
                            leaf.active_tab().map(|s| s.to_string())
                        } else {
                            None
                        };
                        self.space.focused_leaf = id;
                        if let Some(leaf) = self.space.layout.leaf_mut(id) {
                            leaf.active = pos;
                            leaf.graph = false;
                        }
                        self.record_history(id, prev, rel_path);
                        self.tabs.tab_fade = Some((id, rel_path.to_string(), Instant::now()));
                        self.touch_recent(rel_path);
                        self.edit.caret_follow.insert(id);
                        self.persist_workspace();
                        return;
                    }
                }
            }
        }
        let leaf_id = self.space.focused_leaf;
        let default_mode = self.default_tab_mode();
        let prev = self
            .space
            .layout
            .leaf_mut(leaf_id)
            .and_then(|leaf| leaf.open_with(rel_path, mode, default_mode));
        self.record_history(leaf_id, prev, rel_path);
        self.tabs.tab_fade = Some((leaf_id, rel_path.to_string(), Instant::now()));
        // Linked tabs (关联标签页): leaves linked to the focused leaf
        // follow it to the same note.
        let mut ids = Vec::new();
        self.space.layout.leaf_ids(&mut ids);
        for id in ids {
            if id != leaf_id && self.space.layout.leaf(id).and_then(|l| l.linked) == Some(leaf_id) {
                if let Some(leaf) = self.space.layout.leaf_mut(id) {
                    leaf.open_with(rel_path, OpenMode::Current, default_mode);
                }
            }
        }
        self.touch_recent(rel_path);
        self.edit.caret_follow.insert(leaf_id);
        // Current file auto-expands its ancestors in the tree.
        self.expand_tree_ancestors(rel_path);
        self.persist_workspace();
    }

    pub(crate) fn open_note(&mut self, rel_path: &str) {
        self.open_note_with(rel_path, OpenMode::Current);
    }

    pub(crate) fn open_note_new_tab(&mut self, rel_path: &str) {
        self.open_note_with(rel_path, OpenMode::NewTab);
    }

    /// Open honoring click modifiers: Ctrl/Cmd or middle = new tab.
    pub(crate) fn open_note_click(&mut self, rel_path: &str, new_tab: bool) {
        self.open_note_with(
            rel_path,
            if new_tab {
                OpenMode::NewTab
            } else {
                OpenMode::Current
            },
        );
    }

    pub(crate) fn expand_tree_ancestors(&mut self, rel: &str) {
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

    pub(crate) fn can_go_back(&self, leaf_id: u64) -> bool {
        self.space
            .histories
            .get(&leaf_id)
            .map(|h| h.can_back())
            .unwrap_or(false)
    }
    pub(crate) fn can_go_forward(&self, leaf_id: u64) -> bool {
        self.space
            .histories
            .get(&leaf_id)
            .map(|h| h.can_forward())
            .unwrap_or(false)
    }

    /// Back/forward within a leaf: the target replaces the active
    /// tab (or activates it if it is a tab here), history stacks
    /// move browser-style, and the navigation itself is not
    /// re-recorded.
    pub(crate) fn navigate_history(&mut self, leaf_id: u64, back: bool) {
        let current = self
            .space
            .layout
            .leaf(leaf_id)
            .and_then(|l| l.active_tab().map(|s| s.to_string()))
            .unwrap_or_default();
        let target = {
            let Some(hist) = self.space.histories.get_mut(&leaf_id) else {
                return;
            };
            if back {
                hist.go_back(&current)
            } else {
                hist.go_forward(&current)
            }
        };
        let Some(target) = target else { return };
        if !self.core.index.contains_file(&target) && !target.starts_with("plugin:") {
            self.core.status_msg = format!("历史目标已不存在：{target}");
            return;
        }
        self.space.focused_leaf = leaf_id;
        self.space.nav_suppress = true;
        if let Some(leaf) = self.space.layout.leaf_mut(leaf_id) {
            if let Some(pos) = leaf.tabs.iter().position(|t| t == &target) {
                leaf.active = pos;
                leaf.graph = false;
            } else if leaf.tabs.is_empty() {
                leaf.tabs.push(target.clone());
                leaf.active = 0;
                leaf.graph = false;
            } else {
                // Same tab navigating: its mode follows (per-tab).
                let active = leaf.active.min(leaf.tabs.len() - 1);
                let old = std::mem::replace(&mut leaf.tabs[active], target.clone());
                if let Some(m) = leaf.modes.remove(&old) {
                    leaf.modes.insert(target.clone(), m);
                }
                leaf.active = active;
                leaf.graph = false;
            }
        }
        self.space.nav_suppress = false;
        self.touch_recent(&target);
        self.edit.caret_follow.insert(leaf_id);
        self.expand_tree_ancestors(&target);
        self.persist_workspace();
    }

    /// Follow a wikilink / markdown link / external URL.
    /// Unresolved wikilinks create the note (Obsidian behaviour).
    pub(crate) fn follow_link(&mut self, target: &str, external: bool, new_tab: bool) {
        if external {
            match open_with_system_url(target) {
                Ok(()) => self.core.status_msg = format!("已在浏览器打开 {target}"),
                Err(e) => self.core.status_msg = format!("打开链接失败：{e}"),
            }
            return;
        }
        let from = self.active_rel();
        // Strip anchor for resolution; jump after opening.
        let (path_part, anchor) = match target.split_once('#') {
            Some((p, a)) => (p, Some(a.to_string())),
            None => (target, None),
        };
        let decoded = percent_decode(path_part);
        if let Some(rel) = self.core.index.resolve_link(&decoded, from.as_deref()) {
            self.open_note_click(&rel, new_tab);
            if let Some(anchor) = anchor {
                self.jump_to_heading(&rel, &anchor);
            }
            return;
        }
        // Attachment / non-note file?
        if let Some(rel) = self.core.index.resolve_asset(&decoded, from.as_deref()) {
            self.open_note_click(&rel, new_tab);
            return;
        }
        // Create the missing note next to the current one.
        let title = decoded.trim().trim_end_matches(".md");
        if title.is_empty() {
            return;
        }
        let rel = match from.as_deref().and_then(|f| f.rsplit_once('/')) {
            Some((dir, _)) if !title.contains('/') => format!("{dir}/{title}.md"),
            _ => format!("{title}.md"),
        };
        match vaultfs::atomic_write(&self.core.index.root, &rel, b"") {
            Ok(()) => {
                self.record_self_write(&rel, "");
                self.core.index.upsert_content(&rel, "");
                self.open_note_click(&rel, new_tab);
                self.core.status_msg = format!("已创建 {rel}");
            }
            Err(e) => self.core.status_msg = e,
        }
    }

    pub(crate) fn jump_to_heading(&mut self, rel: &str, heading_text: &str) {
        let Some(note) = self.core.index.note(rel) else {
            return;
        };
        let Some(heading) = note
            .headings
            .iter()
            .find(|h| h.text == heading_text)
            .cloned()
        else {
            return;
        };
        self.jump_to_offset(rel, heading.offset);
    }

    /// Move the focused leaf's caret to `offset` in `rel` and scroll
    /// it into view (editor caret-follow / reading scroll_to_item).
    pub(crate) fn jump_to_offset(&mut self, rel: &str, offset: usize) {
        if rel.ends_with(".xml") {
            // 大纲偏移在投影里；按标题序映射回块。
            let ordinal = self
                .core
                .index
                .note(rel)
                .map(|n| {
                    n.headings
                        .iter()
                        .position(|h| h.offset == offset)
                        .unwrap_or(0)
                })
                .unwrap_or(0);
            self.qdoc_jump_heading(rel, ordinal);
            return;
        }
        let leaf_id = self.space.focused_leaf;
        self.unfold_to_offset(rel, offset);
        self.ensure_editor(leaf_id, rel);
        if let Some(ed) = self.edit.editors.get_mut(&(leaf_id, rel.to_string())) {
            let at = offset.min(ed.text.len());
            ed.set_caret(at, false);
        }
        self.edit.caret_follow.insert(leaf_id);
        self.reset_blink();
        if self.mode_of(leaf_id) == EditorMode::Reading {
            // Reading: scroll to the block containing this offset.
            if let Some(text) = self.core.index.note(rel).and_then(|n| n.content.as_deref()) {
                let blocks = markdown::parse(text);
                let line = text[..offset.min(text.len())].matches('\n').count();
                let mut block_idx = 0usize;
                for (i, block) in blocks.iter().enumerate() {
                    let bl = match block {
                        Block::Heading { line, .. } => Some(*line),
                        Block::ListItem { line, .. } => Some(*line),
                        _ => None,
                    };
                    if let Some(bl) = bl {
                        if bl <= line {
                            block_idx = i;
                        }
                    }
                }
                // Virtualized reading: scroll by estimated y, not
                // element index (spacers replaced offscreen blocks).
                let inner_w = if self.core.settings.readable_line_length {
                    self.core.settings.line_width
                } else {
                    720.
                };
                let mut y = if blocks.iter().any(|b| matches!(b, Block::Properties(_))) {
                    0.
                } else {
                    48.
                };
                for block in blocks.iter().take(block_idx) {
                    y += if matches!(block, Block::Properties(_)) {
                        120.
                    } else {
                        self.estimate_block_height(block, inner_w)
                    };
                }
                if let Some(handle) = self.edit.reading_scrolls.get(&leaf_id) {
                    handle.set_offset(point(px(0.), px(-y)));
                }
            }
        }
    }

    /// Source line the leaf's caret currently sits on, if an editor
    /// exists for its active tab.
    pub(crate) fn caret_line(&self, leaf_id: u64) -> Option<usize> {
        let rel = self.space.layout.leaf(leaf_id)?.active_tab()?;
        let ed = self.edit.editors.get(&(leaf_id, rel.to_string()))?;
        Some(line_col_of(&ed.text, ed.head).0)
    }

    /// What a click at `offset` in the editor hits: task checkbox,
    /// link, or tag (Live Preview / source hit-testing).
    pub(crate) fn editor_hit(&self, leaf_id: u64, offset: usize) -> Option<EditorHit> {
        let rel = self
            .space
            .layout
            .leaf(leaf_id)
            .and_then(|l| l.active_tab().map(|s| s.to_string()))?;
        let text = self
            .edit
            .editors
            .get(&(leaf_id, rel.clone()))
            .map(|e| e.text.as_str())
            .or_else(|| {
                self.core
                    .index
                    .note(&rel)
                    .and_then(|n| n.content.as_deref())
            })?;
        let (line_no, _col_chars) = line_col_of(text, offset);
        let line_start = text
            .split('\n')
            .take(line_no)
            .map(|l| l.len() + 1)
            .sum::<usize>();
        let line_text = text[line_start..].split('\n').next().unwrap_or("");
        let col = offset.saturating_sub(line_start).min(line_text.len());
        if let Some(range) = task_checkbox_range(line_text) {
            // The whole marker ("- [ ]") is the click target; in LP
            // it renders as one checkbox glyph.
            let indent = line_text.len() - line_text.trim_start().len();
            if col >= indent && col <= range.end {
                return Some(EditorHit::Task { rel, line: line_no });
            }
        }
        let hit = link_at(line_text, col)?;
        Some(match hit.target {
            InlineTarget::Wiki { target, anchor } => EditorHit::Link {
                target: match anchor {
                    Some(a) => format!("{target}#{a}"),
                    None => target,
                },
                external: false,
                range: (line_start + hit.range.start)..(line_start + hit.range.end),
                line: line_no,
            },
            InlineTarget::Url { url, external } => EditorHit::Link {
                target: url,
                external,
                range: (line_start + hit.range.start)..(line_start + hit.range.end),
                line: line_no,
            },
            InlineTarget::Tag { tag } => EditorHit::Tag { tag, line: line_no },
        })
    }

    /// Toggle a task checkbox by source line and write back to disk.
    pub(crate) fn toggle_task_at_line(&mut self, rel: &str, line: usize, cx: &mut Context<Self>) {
        let leaf_id = self.space.focused_leaf;
        self.ensure_editor(leaf_id, rel);
        let new_text = {
            let text = self
                .edit
                .editors
                .get(&(leaf_id, rel.to_string()))
                .map(|e| e.text.as_str())
                .or_else(|| self.core.index.note(rel).and_then(|n| n.content.as_deref()))
                .unwrap_or_default();
            toggle_task_line(text, line)
        };
        let Some(new_text) = new_text else {
            return;
        };
        for ((_, r), ed) in self.edit.editors.iter_mut() {
            if r == rel {
                let (line, col) = line_col_of(&ed.text, ed.head);
                ed.text = new_text.clone();
                ed.head = offset_of_line_col(&new_text, line, col);
                ed.anchor = ed.head;
                ed.dirty = true;
            }
        }
        self.core.index.upsert_content(rel, &new_text);
        self.save_rel(rel);
        cx.notify();
    }

    pub(crate) fn reading_selected_text(&self) -> Option<String> {
        let sel = self.edit.reading_sel.as_ref()?;
        if !reading::is_dragged(sel.anchor, sel.head) {
            return None;
        }
        let text = self
            .core
            .index
            .note(&sel.rel)
            .and_then(|n| n.content.as_deref())
            .or_else(|| {
                self.edit
                    .editors
                    .get(&(sel.leaf, sel.rel.clone()))
                    .map(|e| e.text.as_str())
            })?;
        let block_texts: Vec<String> = markdown::parse(text).iter().map(block_plain_text).collect();
        let copy = reading::assemble_copy(&block_texts, sel.anchor, sel.head);
        if copy.is_empty() {
            None
        } else {
            Some(copy)
        }
    }

    pub(crate) fn reading_select_all(&mut self) {
        let leaf_id = self.space.focused_leaf;
        let Some(rel) = self.active_rel() else { return };
        let Some(text) = self
            .core
            .index
            .note(&rel)
            .and_then(|n| n.content.as_deref())
        else {
            return;
        };
        let blocks = markdown::parse(text);
        if blocks.is_empty() {
            return;
        }
        let last = blocks.len() - 1;
        let last_len = block_plain_text(&blocks[last]).len();
        self.edit.reading_sel = Some(ReadingSel {
            leaf: leaf_id,
            rel,
            anchor: reading::SelPoint::new(0, 0),
            head: reading::SelPoint::new(last, last_len),
        });
    }

    /// Open a search hit and jump to the first match in the note.
    pub(crate) fn open_search_hit(&mut self, rel: &str, query: &str, new_tab: bool) {
        self.open_note_click(rel, new_tab);
        let q = query.trim().trim_start_matches('#');
        if q.is_empty() {
            return;
        }
        let first = self
            .core
            .index
            .note(rel)
            .and_then(|n| n.content.as_deref())
            .and_then(|text| find_matches(text, q).into_iter().next());
        if let Some(first) = first {
            self.jump_to_offset(rel, first.start);
            // Select the match in the editor for visibility.
            let leaf_id = self.space.focused_leaf;
            if let Some(ed) = self.edit.editors.get_mut(&(leaf_id, rel.to_string())) {
                ed.anchor = first.start;
                ed.head = first.end;
            }
        }
    }

    /// Tag click → global search filtered by the tag.
    pub(crate) fn search_for_tag(&mut self, tag: &str) {
        self.sidebar.left_visible = true;
        self.sidebar.left_view = LeftView::Search;
        self.sidebar.search_query = format!("#{tag}");
        self.sidebar.search_index = 0;
        self.set_active_input(ActiveInput::Search);
        self.persist_workspace();
    }

    /// Ctrl/Cmd+T: a fresh empty tab in the focused leaf.
    pub(crate) fn new_empty_tab(&mut self) {
        let id = empty_tab_id(self.space.next_id);
        self.space.next_id += 1;
        let default_mode = self.default_tab_mode();
        self.tabs.tab_fade = Some((self.space.focused_leaf, id.clone(), Instant::now()));
        if let Some(leaf) = self.space.layout.leaf_mut(self.space.focused_leaf) {
            leaf.modes.insert(id.clone(), default_mode);
            leaf.tabs.push(id);
            leaf.active = leaf.tabs.len() - 1;
            leaf.graph = false;
        }
        self.clear_active_input();
        self.persist_workspace();
    }

    /// Ctrl/Cmd+W: close the focused leaf's active tab (graph first).
    pub(crate) fn close_active_tab(&mut self) {
        let leaf_id = self.space.focused_leaf;
        if self.graph_open() {
            if let Some(leaf) = self.space.layout.leaf_mut(leaf_id) {
                leaf.graph = false;
            }
            self.persist_workspace();
            return;
        }
        let idx = self
            .space
            .layout
            .leaf(leaf_id)
            .map(|l| l.active)
            .unwrap_or(0);
        self.close_tab(leaf_id, idx);
    }

    /// Ctrl/Cmd+Tab / Ctrl/Cmd+Shift+Tab: cycle tabs in focused leaf.
    pub(crate) fn cycle_tab(&mut self, delta: i32) {
        if let Some(leaf) = self.space.layout.leaf_mut(self.space.focused_leaf) {
            let n = leaf.tabs.len();
            if n > 1 {
                leaf.active = (leaf.active as i32 + delta).rem_euclid(n as i32) as usize;
                leaf.graph = false;
            }
        }
        self.persist_workspace();
    }

    pub(crate) fn close_tab(&mut self, leaf_id: u64, index: usize) {
        let emptied = match self.space.layout.leaf_mut(leaf_id) {
            Some(leaf) => {
                leaf.close_tab(index);
                leaf.tabs.is_empty()
            }
            None => false,
        };
        if emptied {
            // Closing the last tab of a split closes the split; the
            // very last leaf stays as an empty state (Obsidian).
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

    pub(crate) fn split_focused(&mut self, dir: SplitDir, tab: Option<String>) {
        let tab = tab.or_else(|| self.active_rel());
        let mode = self.mode_of(self.space.focused_leaf);
        let mut next = self.space.next_id;
        if let Some(new_leaf) =
            self.space
                .layout
                .split_leaf(self.space.focused_leaf, dir, tab, &mut next)
        {
            self.space.next_id = next;
            // Split inherits the source tab's mode, not the default.
            if let Some(leaf) = self.space.layout.leaf_mut(new_leaf) {
                leaf.set_active_mode(tab_mode_of(mode));
            }
            self.space.focused_leaf = new_leaf;
            self.persist_workspace();
        }
    }

    pub(crate) fn close_focused_split(&mut self) {
        if self.space.layout.close_leaf(self.space.focused_leaf) {
            self.space.focused_leaf = self.space.layout.first_leaf_id();
            self.persist_workspace();
        } else {
            self.core.status_msg = "最后一个分屏不能关闭".into();
        }
    }
}

//! AppView: keys (split from main.rs, mechanical move).

use crate::*;

impl AppView {
    /// (title, hint, shortcut label, pick); shortcut is the
    /// command's current binding, right-aligned muted in the list.
    pub(crate) fn palette_items(&self) -> Vec<(String, String, String, PalettePick)> {
        let q = self.overlays.palette_query.trim().to_lowercase();
        match self.overlays.palette_mode {
            PaletteMode::Commands => {
                let ctx = self.when_context();
                let mut scored: Vec<(i32, String, String, String, PalettePick)> = self
                    .core
                    .registry
                    .commands
                    .iter()
                    .filter(|c| self.when_visible(c.when.as_deref(), &ctx))
                    .filter_map(|c| {
                        fuzzy_score(&q, &c.title).map(|score| {
                            (
                                score,
                                c.title.clone(),
                                c.hint.clone(),
                                match &c.action {
                                    CommandAction::PluginCommand {
                                        plugin_id,
                                        command_id,
                                    } => self
                                        .hotkey_label(&format!("plugin:{plugin_id}:{command_id}")),
                                    action => hotkey_id_for_action(action)
                                        .map(|id| self.hotkey_label(id))
                                        .unwrap_or_default(),
                                },
                                PalettePick::Action(c.action.clone()),
                            )
                        })
                    })
                    .collect();
                // Plugin snippets are insertable from the palette
                // too (trigger shown as the shortcut column).
                for snippet in self.visible_snippets(&ctx) {
                    let title = format!("插入片段：{}", snippet.name);
                    if let Some(score) =
                        fuzzy_score(&q, &title).or_else(|| fuzzy_score(&q, &snippet.trigger))
                    {
                        scored.push((
                            score,
                            title,
                            snippet.plugin_name.clone(),
                            snippet.trigger.clone(),
                            PalettePick::Snippet(snippet),
                        ));
                    }
                }
                if !q.is_empty() {
                    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
                }
                scored
                    .into_iter()
                    .map(|(_, title, hint, shortcut, pick)| (title, hint, shortcut, pick))
                    .collect()
            }
            PaletteMode::Rename => Vec::new(),
            PaletteMode::Merge => self
                .core
                .index
                .entries
                .values()
                .filter(|n| Some(&n.rel_path) != self.overlays.merge_source.as_ref())
                .filter(|n| q.is_empty() || n.title.to_lowercase().contains(&q))
                .map(|n| {
                    (
                        n.title.clone(),
                        format!("合并到 {}", n.rel_path),
                        String::new(),
                        PalettePick::MergeTarget(n.rel_path.clone()),
                    )
                })
                .collect(),
            PaletteMode::Templates => {
                let mut scored: Vec<(i32, String, String, String, PalettePick)> =
                    templates::list_templates(
                        &self.core.index.root,
                        &self.core.settings.template_folder,
                    )
                    .into_iter()
                    .filter_map(|tpl| {
                        fuzzy_score(&q, &tpl.name).map(|score| {
                            (
                                score,
                                tpl.name.clone(),
                                tpl.rel.clone(),
                                String::new(),
                                PalettePick::Template(tpl.rel),
                            )
                        })
                    })
                    .collect();
                if !q.is_empty() {
                    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
                }
                scored
                    .into_iter()
                    .map(|(_, title, hint, shortcut, pick)| (title, hint, shortcut, pick))
                    .collect()
            }
            PaletteMode::Notes => {
                // Fuzzy match over title / aliases / path; empty
                // query lists recently opened notes first, then the
                // rest by modification time (Obsidian quick switcher).
                let recent_rank = |rel: &str| {
                    self.space
                        .recent_notes
                        .iter()
                        .position(|r| r == rel)
                        .map(|i| i as i32)
                };
                let mut scored: Vec<(i32, i64, String, String, PalettePick)> = Vec::new();
                for note in self.core.index.entries.values() {
                    let alias_hit = note.aliases.iter().filter_map(|a| fuzzy_score(&q, a)).max();
                    let score = [
                        fuzzy_score(&q, &note.title),
                        alias_hit,
                        fuzzy_score(&q, &note.rel_path).map(|v| v - 20),
                    ]
                    .into_iter()
                    .flatten()
                    .max();
                    let Some(mut score) = score else { continue };
                    if q.is_empty() {
                        score = match recent_rank(&note.rel_path) {
                            Some(rank) => 10_000 - rank * 10,
                            None => 0,
                        };
                    } else if recent_rank(&note.rel_path).is_some() {
                        score += 5;
                    }
                    let mtime = note
                        .mtime
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs() as i64)
                        .unwrap_or(0);
                    let hint = if !note.aliases.is_empty() {
                        format!("{} · 别名 {}", note.rel_path, note.aliases.join("、"))
                    } else {
                        note.rel_path.clone()
                    };
                    scored.push((
                        score,
                        mtime,
                        note.title.clone(),
                        hint,
                        PalettePick::Note(note.rel_path.clone()),
                    ));
                }
                for rel in self
                    .core
                    .index
                    .canvases
                    .iter()
                    .chain(self.core.index.bases.iter())
                {
                    let title = index::title_of(rel);
                    let score = [
                        fuzzy_score(&q, &title),
                        fuzzy_score(&q, rel).map(|v| v - 20),
                    ]
                    .into_iter()
                    .flatten()
                    .max();
                    let Some(score) = score else { continue };
                    let score = if q.is_empty() {
                        match recent_rank(rel) {
                            Some(rank) => 10_000 - rank * 10,
                            None => 0,
                        }
                    } else {
                        score
                    };
                    scored.push((score, 0, title, rel.clone(), PalettePick::Note(rel.clone())));
                }
                scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
                let mut items: Vec<(String, String, String, PalettePick)> = scored
                    .into_iter()
                    .take(100)
                    .map(|(_, _, title, hint, pick)| (title, hint, String::new(), pick))
                    .collect();
                // No exact title match: offer creating the note.
                let query_title = self.overlays.palette_query.trim();
                if !query_title.is_empty()
                    && !self
                        .core
                        .index
                        .entries
                        .values()
                        .any(|n| n.title.eq_ignore_ascii_case(query_title))
                {
                    items.push((
                        format!("创建新笔记「{query_title}」"),
                        "Enter 创建并打开".to_string(),
                        String::new(),
                        PalettePick::CreateNote(query_title.to_string()),
                    ));
                }
                items
            }
        }
    }

    pub(crate) fn on_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        // Platform modifier: Cmd on macOS, Ctrl elsewhere (Obsidian).
        // The other modifier must not trigger app shortcuts.
        let secondary = if cfg!(target_os = "macos") {
            ks.modifiers.platform
        } else {
            ks.modifiers.control
        };
        let shift = ks.modifiers.shift;
        let alt = ks.modifiers.alt;
        let modal_open = self.prefs.settings_open
            || self.overlays.confirm.is_some()
            || self.plugins.approval_pending.is_some()
            || self.plugins.market.open
            || self.plugins.market.pending.is_some()
            || self.data.csv.is_some();

        // VirtualList paging keys: route to the plugin list the
        // user last clicked into, but only while a plugin surface
        // is focused and no input/overlay owns the keyboard —
        // editor PageUp/PageDown is never stolen.
        if matches!(ks.key.as_str(), "pageup" | "pagedown" | "home" | "end")
            && !secondary
            && !alt
            && !modal_open
            && !self.overlays.palette_open
            && !self.plugins.plugin_input.is_focused()
            && !self.assist.ai.input_focused
            && self.edit.find.is_none()
            && self.overlays.context_menu.is_none()
            && self.plugins.plugin_popover.is_none()
        {
            let plugin_focused = self.plugins.plugin_sidebar.is_some()
                || self
                    .space
                    .layout
                    .leaf(self.space.focused_leaf)
                    .and_then(|leaf| leaf.active_tab())
                    .map(|tab| parse_plugin_tab(tab).is_some())
                    .unwrap_or(false);
            if plugin_focused && schema_virtual::handle_key(&ks.key) {
                cx.notify();
                return;
            }
        }

        // Hotkey recording (settings → 快捷键): the next combination
        // becomes the binding; Esc cancels, plain Backspace/Delete
        // unbinds, modifier-only presses keep waiting.
        if self.prefs.settings_open && self.prefs.hotkey_recording.is_some() {
            let id = self.prefs.hotkey_recording.clone().unwrap();
            if ks.key == "escape" {
                self.prefs.hotkey_recording = None;
            } else if (ks.key == "backspace" || ks.key == "delete") && !secondary && !alt {
                self.prefs.hotkey_recording = None;
                self.apply_hotkey(&id, None);
            } else if let Some(binding) = hotkeys::record(&ks.key, secondary, shift, alt) {
                self.prefs.hotkey_recording = None;
                self.prefs.hotkey_error = None;
                match self.prefs.hotkeys.conflict(&id, &binding) {
                    Some(hotkeys::Conflict::Fixed(label)) => {
                        self.prefs.hotkey_error = Some(format!(
                            "{} 是固定快捷键（{label}），不能绑定。",
                            binding.display(cfg!(target_os = "macos"))
                        ));
                    }
                    Some(hotkeys::Conflict::Command(other)) => {
                        self.prefs.hotkey_conflict = Some((
                            id,
                            binding,
                            self.prefs
                                .hotkeys
                                .title_of(&other)
                                .unwrap_or_else(|| other.clone()),
                        ));
                    }
                    None => self.apply_hotkey(&id, Some(binding)),
                }
            }
            cx.notify();
            return;
        }

        // Global shortcuts: rebindable commands routed through the
        // user's hotkey table (hotkeys.rs). Suppressed under
        // modals/menus except the palette/settings toggles, which
        // close their own overlay. A schema input / date-picker
        // popover owns the keyboard outright (typing must never
        // fire a command hotkey).
        if self.overlays.context_menu.is_none()
            && self.plugins.plugin_popover.is_none()
            && !self.plugins.plugin_input.is_focused()
        {
            // when-scoped plugin keybindings may share a key:
            // dispatch the first candidate whose context matches.
            let when_ctx = self.when_context();
            let routed = self
                .prefs
                .hotkeys
                .route_all(&ks.key, secondary, shift, alt)
                .into_iter()
                .find(|id| {
                    self.prefs
                        .hotkeys
                        .when_of(id)
                        .map(|w| when::visible(Some(w), &when_ctx))
                        .unwrap_or(true)
                });
            if let Some(action) = routed {
                let allowed = match action.as_str() {
                    "palette" | "quick-switcher" | "settings" => {
                        !self.shell.welcome
                            && self.overlays.confirm.is_none()
                            && self.plugins.approval_pending.is_none()
                            && self.plugins.market.pending.is_none()
                            && self.data.csv.is_none()
                    }
                    _ => !modal_open && !self.overlays.palette_open && !self.shell.welcome,
                };
                if allowed {
                    match action.as_str() {
                        "palette" => {
                            if self.overlays.palette_open
                                && self.overlays.palette_mode == PaletteMode::Commands
                            {
                                self.close_palette();
                            } else if !self.prefs.settings_open {
                                self.open_palette(PaletteMode::Commands);
                            }
                        }
                        "quick-switcher" => {
                            if self.overlays.palette_open
                                && self.overlays.palette_mode == PaletteMode::Notes
                            {
                                self.close_palette();
                            } else if !self.prefs.settings_open {
                                self.open_palette(PaletteMode::Notes);
                            }
                        }
                        "settings" => {
                            self.prefs.settings_open = !self.prefs.settings_open;
                            self.edit.editing_field = None;
                            self.prefs.hotkey_recording = None;
                            if !self.prefs.settings_open {
                                self.persist_settings();
                            }
                        }
                        "toggle-left" => {
                            self.sidebar.left_visible = !self.sidebar.left_visible;
                            self.persist_workspace();
                        }
                        "toggle-right" => {
                            self.sidebar.right_visible = !self.sidebar.right_visible;
                            self.persist_workspace();
                        }
                        "ai-sidebar" => self.open_ai_sidebar(None),
                        "split-right" => self.split_focused(SplitDir::Vertical, None),
                        "split-down" => self.split_focused(SplitDir::Horizontal, None),
                        "close-split" => self.close_focused_split(),
                        "new-note" => {
                            self.run_action(CommandAction::NewNote, cx);
                            return;
                        }
                        "new-tab" => self.new_empty_tab(),
                        "close-tab" => self.close_active_tab(),
                        "cycle-tab" => self.cycle_tab(1),
                        "cycle-tab-back" => self.cycle_tab(-1),
                        "graph" => {
                            self.run_action(CommandAction::OpenGraph, cx);
                            return;
                        }
                        "local-graph" => {
                            self.run_action(CommandAction::OpenLocalGraph, cx);
                            return;
                        }
                        "new-canvas" => {
                            self.run_action(CommandAction::NewCanvas, cx);
                            return;
                        }
                        "toggle-edit" => self.toggle_edit(),
                        "find" => {
                            let leaf = self.space.focused_leaf;
                            self.run_menu_action(MenuAction::TabFind { leaf }, cx);
                            return;
                        }
                        "replace" => {
                            let leaf = self.space.focused_leaf;
                            self.set_focus(leaf);
                            if self.mode_of(leaf) == EditorMode::Reading {
                                self.set_mode(leaf, EditorMode::LivePreview);
                            }
                            self.open_find(leaf, true);
                            cx.notify();
                            return;
                        }
                        "global-search" => {
                            self.sidebar.left_visible = true;
                            self.sidebar.left_view = LeftView::Search;
                            self.sidebar.search_index = 0;
                            self.set_active_input(ActiveInput::Search);
                            self.persist_workspace();
                        }
                        "history-back" => {
                            let leaf = self.space.focused_leaf;
                            self.navigate_history(leaf, true);
                        }
                        "history-forward" => {
                            let leaf = self.space.focused_leaf;
                            self.navigate_history(leaf, false);
                        }
                        "insert-template" => {
                            self.run_action(CommandAction::InsertTemplate, cx);
                            return;
                        }
                        "insert-link" => {
                            if self.mode_of(self.space.focused_leaf) == EditorMode::Reading {
                                self.set_mode(self.space.focused_leaf, EditorMode::LivePreview);
                            }
                            self.run_menu_action(MenuAction::EditorInsertLink, cx);
                            return;
                        }
                        other => {
                            // Plugin command hotkey:
                            // plugin:<plugin-id>:<command-id>[#n]
                            if let Some(rest) = other.strip_prefix("plugin:") {
                                let rest = rest.split('#').next().unwrap_or(rest);
                                if let Some((pid, cmd)) = rest.rsplit_once(':') {
                                    let (pid, cmd) = (pid.to_string(), cmd.to_string());
                                    self.run_plugin_command(&pid, &cmd, cx);
                                    return;
                                }
                            }
                        }
                    }
                    cx.notify();
                    return;
                }
            }
        }
        if ks.key == "escape"
            && self
                .sidebar
                .tree_drag
                .as_ref()
                .map(|d| d.active)
                .unwrap_or(false)
        {
            self.sidebar.tree_drag = None;
            self.sidebar.suppress_tree_click = true;
            cx.notify();
            return;
        }
        if self.overlays.context_menu.is_some() {
            self.menu_key(ks.key.as_str(), cx);
            return;
        }
        if self.plugins.plugin_popover.is_some() {
            // Date-picker keyboard: arrows move the day cursor,
            // PageUp/PageDown shift month, Enter picks, Esc and
            // click-outside close.
            match ks.key.as_str() {
                "escape" => self.plugins.plugin_popover = None,
                "left" => {
                    if let Some(pop) = &mut self.plugins.plugin_popover {
                        pop.state.move_focus(-1);
                    }
                }
                "right" => {
                    if let Some(pop) = &mut self.plugins.plugin_popover {
                        pop.state.move_focus(1);
                    }
                }
                "up" => {
                    if let Some(pop) = &mut self.plugins.plugin_popover {
                        pop.state.move_focus(-7);
                    }
                }
                "down" => {
                    if let Some(pop) = &mut self.plugins.plugin_popover {
                        pop.state.move_focus(7);
                    }
                }
                "pageup" => {
                    if let Some(pop) = &mut self.plugins.plugin_popover {
                        pop.state.shift_month(-1);
                    }
                }
                "pagedown" => {
                    if let Some(pop) = &mut self.plugins.plugin_popover {
                        pop.state.shift_month(1);
                    }
                }
                "enter" => {
                    let date = self
                        .plugins
                        .plugin_popover
                        .as_ref()
                        .map(|pop| schema_calendar::format_day(pop.state.focused));
                    if let Some(date) = date {
                        self.date_picker_event(
                            "__datepicker_select",
                            &serde_json::json!({ "date": date }),
                            cx,
                        );
                    }
                }
                _ => {}
            }
            cx.notify();
            return;
        }
        if self.overlays.confirm.is_some() {
            match ks.key.as_str() {
                "escape" => self.overlays.confirm = None,
                "enter" => {
                    self.run_confirm(cx);
                    return;
                }
                _ => {}
            }
            cx.notify();
            return;
        }
        // Esc closes the topmost modal layer first.
        if ks.key == "escape" {
            if self.plugins.market.pending.is_some() {
                self.plugins.market.pending = None;
                cx.notify();
                return;
            }
            if self.plugins.market.open {
                self.plugins.market.open = false;
                cx.notify();
                return;
            }
            if self.data.csv.is_some() {
                self.data.csv = None;
                cx.notify();
                return;
            }
            if self.plugins.approval_pending.is_some() {
                self.plugins.approval_pending = None;
                cx.notify();
                return;
            }
            if self.shell.vault_switcher_open {
                self.shell.vault_switcher_open = false;
                cx.notify();
                return;
            }
        }
        // AI chat input owns the keyboard while focused (text itself
        // arrives via EntityInputHandler for IME; control keys here).
        if self.assist.ai.input_focused
            && self.sidebar.right_visible
            && self.sidebar.right_view == RightView::Ai
            && !self.overlays.palette_open
            && !self.prefs.settings_open
            && !self.assist.ai.input.is_composing()
        {
            match ks.key.as_str() {
                "escape" => self.clear_active_input(),
                "enter" if ks.modifiers.shift => {
                    self.assist.ai.input.insert_text("\n");
                }
                "enter" => {
                    self.ai_send(cx);
                }
                "backspace" => self.assist.ai.input.backspace(),
                "delete" => self.assist.ai.input.delete_forward(),
                "left" => self.assist.ai.input.move_left(ks.modifiers.shift),
                "right" => self.assist.ai.input.move_right(ks.modifiers.shift),
                "up" => self.assist.ai.input.move_line_start(ks.modifiers.shift),
                "down" => self.assist.ai.input.move_line_end(ks.modifiers.shift),
                "a" if secondary => self.assist.ai.input.select_all(),
                "c" if secondary => {
                    let text = self.assist.ai.input.selected_text().to_string();
                    if !text.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                }
                "v" if secondary => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                        self.assist.ai.input.insert_text(&text);
                    }
                }
                "x" if secondary => {
                    let text = self.assist.ai.input.selected_text().to_string();
                    if !text.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        self.assist.ai.input.insert_text("");
                    }
                }
                _ => {}
            }
            cx.notify();
            return;
        }
        if !self.overlays.palette_open && !self.prefs.settings_open && self.data_key(ks, cx) {
            return;
        }
        if !self.overlays.palette_open
            && !self.prefs.settings_open
            && (self.canvas_key(ks, secondary, shift, cx) || self.graph_key(ks, secondary, cx))
        {
            return;
        }
        if self.edit.find.as_ref().map(|f| f.focused).unwrap_or(false)
            && !self.overlays.palette_open
            && !self.prefs.settings_open
        {
            match ks.key.as_str() {
                "escape" => {
                    self.edit.find = None;
                    self.clear_active_input();
                }
                // Tab switches find/replace field (opens replace row).
                "tab" => {
                    if let Some(find) = &mut self.edit.find {
                        find.replace_open = true;
                        find.focus_replace = !find.focus_replace;
                    }
                }
                // Enter: next match in the find field; replace the
                // current match in the replace field.
                "enter" => {
                    let in_replace = self
                        .edit
                        .find
                        .as_ref()
                        .map(|f| f.replace_open && f.focus_replace)
                        .unwrap_or(false);
                    if in_replace && !ks.modifiers.shift {
                        self.replace_current(cx);
                    } else {
                        self.find_jump(if ks.modifiers.shift { -1 } else { 1 });
                    }
                }
                // Undo/redo reach the editor while the bar is focused
                // (replace-all is one undo step).
                "z" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        if shift {
                            ed.redo();
                        } else {
                            ed.undo();
                        }
                    }
                    self.after_edit(cx);
                }
                "backspace" => {
                    if let Some(find) = &mut self.edit.find {
                        if find.replace_open && find.focus_replace {
                            find.replacement.pop();
                        } else {
                            find.query.pop();
                            find.current = 0;
                        }
                        find.message = None;
                    }
                }
                _ => {
                    if let Some(ch) = &ks.key_char {
                        if !secondary && !alt {
                            let mut jump = false;
                            if let Some(find) = &mut self.edit.find {
                                if find.replace_open && find.focus_replace {
                                    find.replacement.push_str(ch);
                                } else {
                                    find.query.push_str(ch);
                                    find.current = 0;
                                    jump = true;
                                }
                                find.message = None;
                            }
                            if jump {
                                self.find_jump(0);
                            }
                        }
                    }
                }
            }
            cx.notify();
            return;
        }
        if self.plugins.plugin_input.is_focused()
            && !self.overlays.palette_open
            && self.plugins.approval_pending.is_none()
            && !self.plugins.plugin_input.editor.is_composing()
        {
            // Schema input / editable owns the keyboard. Text
            // itself arrives via EntityInputHandler (IME), never
            // key_char here, so composition cannot double-insert;
            // this branch is control keys only (mirrors AI input).
            match ks.key.as_str() {
                "escape" => {
                    let cancel = self.plugins.plugin_input.cancel_event.take();
                    let target = self.plugins.plugin_input_target.take();
                    self.plugins.plugin_input.blur();
                    self.clear_active_input();
                    if let (Some(cancel), Some((pid, vid))) = (cancel, target) {
                        self.plugin_event(&pid, &vid, &cancel, serde_json::json!({}), cx);
                    }
                }
                "enter"
                    if self.plugins.plugin_input.mode == schema_ui::SchemaInputMode::Composer =>
                {
                    if shift {
                        self.plugins.plugin_input.editor.insert_text("\n");
                    } else if let (Some(event), Some((pid, vid))) = (
                        self.plugins.plugin_input.focused_event.clone(),
                        self.plugins.plugin_input_target.clone(),
                    ) {
                        // Composer submit: clear the buffer but keep
                        // focus so the next message can be typed
                        // immediately (chat behaviour). Empty submit
                        // is a no-op.
                        let value = self.plugins.plugin_input.editor.text.clone();
                        if !value.trim().is_empty() {
                            self.plugins.plugin_input.editor =
                                editor::EditorState::new(String::new());
                            self.plugin_event(
                                &pid,
                                &vid,
                                &event,
                                serde_json::json!({"value": value}),
                                cx,
                            );
                        }
                    }
                }
                "enter" => {
                    if let (Some(event), Some((pid, vid))) = (
                        self.plugins.plugin_input.focused_event.take(),
                        self.plugins.plugin_input_target.take(),
                    ) {
                        let value = self.plugins.plugin_input.editor.text.clone();
                        self.plugins.plugin_input.blur();
                        self.clear_active_input();
                        self.plugin_event(
                            &pid,
                            &vid,
                            &event,
                            serde_json::json!({"value": value}),
                            cx,
                        );
                    }
                }
                "backspace" if alt => self.plugins.plugin_input.editor.backspace_word(),
                "backspace" => self.plugins.plugin_input.editor.backspace(),
                "delete" => self.plugins.plugin_input.editor.delete_forward(),
                "left" if alt => self.plugins.plugin_input.editor.move_word_left(shift),
                "left" if secondary => self.plugins.plugin_input.editor.move_line_start(shift),
                "left" => self.plugins.plugin_input.editor.move_left(shift),
                "right" if alt => self.plugins.plugin_input.editor.move_word_right(shift),
                "right" if secondary => self.plugins.plugin_input.editor.move_line_end(shift),
                "right" => self.plugins.plugin_input.editor.move_right(shift),
                "home" => self.plugins.plugin_input.editor.move_line_start(shift),
                "end" => self.plugins.plugin_input.editor.move_line_end(shift),
                "a" if secondary => self.plugins.plugin_input.editor.select_all(),
                "z" if secondary && shift => self.plugins.plugin_input.editor.redo(),
                "z" if secondary => self.plugins.plugin_input.editor.undo(),
                "c" if secondary => {
                    let text = self.plugins.plugin_input.editor.selected_text().to_string();
                    if !text.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                }
                "x" if secondary => {
                    let text = self.plugins.plugin_input.editor.selected_text().to_string();
                    if !text.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        self.plugins.plugin_input.editor.insert_text("");
                    }
                }
                "v" if secondary => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                        let text = if matches!(
                            self.plugins.plugin_input.mode,
                            schema_ui::SchemaInputMode::Textarea
                                | schema_ui::SchemaInputMode::Composer
                        ) {
                            text
                        } else {
                            text.replace(['\n', '\r'], " ")
                        };
                        self.plugins.plugin_input.editor.insert_text(&text);
                    }
                }
                _ => {}
            }
            cx.notify();
            return;
        }
        if self.shell.welcome {
            match ks.key.as_str() {
                "backspace" => self.settings_backspace(),
                "enter" => match self.edit.editing_field {
                    Some(TextField::WelcomeNewPath) => self.welcome_create(cx),
                    Some(TextField::WelcomeOpenPath) => self.welcome_open_existing(cx),
                    Some(TextField::VaultNewName) | Some(TextField::VaultNewParent) => {
                        self.vault_switcher_create(cx)
                    }
                    Some(TextField::VaultOpenPath) => self.vault_switcher_open_path(cx),
                    _ => {}
                },
                _ => {
                    if let Some(ch) = &ks.key_char {
                        if !secondary {
                            self.settings_type(ch);
                        }
                    }
                }
            }
            cx.notify();
            return;
        }
        if self.prefs.settings_open {
            match ks.key.as_str() {
                "escape" => {
                    if self.edit.editing_field.take().is_none() {
                        self.prefs.settings_open = false;
                        self.prefs.hotkey_recording = None;
                    }
                    self.persist_settings();
                }
                "backspace" => self.settings_backspace(),
                "enter" => {
                    self.edit.editing_field = None;
                    self.persist_settings();
                }
                _ => {
                    if let Some(ch) = &ks.key_char {
                        if !secondary {
                            self.settings_type(ch);
                        }
                    }
                }
            }
            cx.notify();
            return;
        }
        if self.overlays.palette_open {
            match ks.key.as_str() {
                "escape" => self.close_palette(),
                "down" => {
                    let len = self.palette_items().len();
                    if len > 0 {
                        self.overlays.palette_index = (self.overlays.palette_index + 1) % len;
                        *self.overlays.palette_scroll_to.borrow_mut() =
                            Some(self.overlays.palette_index);
                    }
                }
                "up" => {
                    let len = self.palette_items().len();
                    if len > 0 {
                        self.overlays.palette_index = (self.overlays.palette_index + len - 1) % len;
                        *self.overlays.palette_scroll_to.borrow_mut() =
                            Some(self.overlays.palette_index);
                    }
                }
                "enter" => {
                    if self.overlays.palette_mode == PaletteMode::Rename {
                        self.overlays.palette_open = false;
                        if let Some(old) = self.sync.rename_target.take() {
                            let new_title = self.overlays.palette_query.clone();
                            self.rename_note(&old, &new_title);
                        }
                        cx.notify();
                        return;
                    }
                    let items = self.palette_items();
                    if let Some((_, _, _, pick)) = items.get(self.overlays.palette_index).cloned() {
                        self.overlays.palette_open = false;
                        self.sync.rename_target = None;
                        match pick {
                            PalettePick::Action(a) => self.run_action(a, cx),
                            PalettePick::Template(rel) => self.insert_template(&rel, cx),
                            PalettePick::Snippet(snippet) => {
                                self.insert_snippet(&snippet, None, cx)
                            }
                            PalettePick::Note(rel) => self.open_note(&rel),
                            PalettePick::CreateNote(title) => {
                                let folder = self
                                    .core
                                    .settings
                                    .new_note_folder
                                    .trim()
                                    .trim_matches('/')
                                    .to_string();
                                let rel = if folder.is_empty() {
                                    format!("{title}.md")
                                } else {
                                    format!("{folder}/{title}.md")
                                };
                                let content = self.new_note_content(&title);
                                match vaultfs::atomic_write(
                                    &self.core.index.root,
                                    &rel,
                                    content.as_bytes(),
                                ) {
                                    Ok(()) => {
                                        self.record_self_write(&rel, &content);
                                        self.core.index.upsert_content(&rel, &content);
                                        self.open_note(&rel);
                                        self.core.status_msg = format!("已创建 {rel}");
                                    }
                                    Err(e) => self.core.status_msg = e,
                                }
                            }
                            PalettePick::MergeTarget(target) => {
                                if let Some(source) = self.overlays.merge_source.take() {
                                    self.overlays.confirm = Some(ConfirmState {
                                        title: "合并文件？".into(),
                                        body: format!(
                                            "「{}」的内容将追加到「{}」，源文件移入 .trash。",
                                            index::title_of(&source),
                                            index::title_of(&target)
                                        ),
                                        confirm_label: "合并".into(),
                                        action: ConfirmAction::Merge { source, target },
                                    });
                                }
                            }
                        }
                    }
                }
                "backspace" => {
                    self.overlays.palette_query.pop();
                    self.overlays.palette_index = 0;
                    *self.overlays.palette_scroll_to.borrow_mut() = Some(0);
                }
                _ => {
                    if let Some(ch) = &ks.key_char {
                        if !secondary {
                            self.overlays.palette_query.push_str(ch);
                            self.overlays.palette_index = 0;
                            *self.overlays.palette_scroll_to.borrow_mut() = Some(0);
                        }
                    }
                }
            }
            cx.notify();
            return;
        }
        // Inline tree rename owns typing.
        if self.edit.active_input == ActiveInput::TreeRename && self.sidebar.tree_rename.is_some() {
            match ks.key.as_str() {
                "escape" => {
                    self.sidebar.tree_rename = None;
                    self.edit.active_input = ActiveInput::None;
                }
                "enter" => self.commit_tree_rename(),
                "backspace" => {
                    if let Some(rename) = &mut self.sidebar.tree_rename {
                        rename.buffer.pop();
                    }
                }
                _ => {
                    if let Some(ch) = &ks.key_char {
                        if !secondary && !alt {
                            if let Some(rename) = &mut self.sidebar.tree_rename {
                                rename.buffer.push_str(ch);
                            }
                        }
                    }
                }
            }
            cx.notify();
            return;
        }
        // File-tree keyboard model (arrows/Enter/F2/Delete) while
        // the tree is focused and no input/modal owns the keyboard.
        if self.sidebar.tree_focused
            && self.sidebar.left_visible
            && self.sidebar.left_view == LeftView::Files
            && self.edit.active_input == ActiveInput::None
            && !self.overlays.palette_open
            && !self.prefs.settings_open
            && self.tree_key(ks.key.as_str(), secondary, shift, alt)
        {
            cx.notify();
            return;
        }
        // F2 renames the active note inline in the tree (Obsidian).
        if ks.key == "f2" && !secondary && !alt {
            if let Some(rel) = self.active_rel() {
                if rel.ends_with(".md") {
                    self.start_tree_rename(rel, false);
                    cx.notify();
                }
            }
            return;
        }
        // Global search input owns plain typing while focused, in
        // every editor mode (it must not leak into the note).
        if self.sidebar.search_focused
            && self.sidebar.left_visible
            && self.sidebar.left_view == LeftView::Search
        {
            match ks.key.as_str() {
                "escape" => self.clear_active_input(),
                "backspace" => {
                    self.sidebar.search_query.pop();
                    self.sidebar.search_index = 0;
                }
                "down" | "up" => {
                    let hits = self.core.index.search(&self.sidebar.search_query, 100);
                    if !hits.is_empty() {
                        let delta = if ks.key == "down" { 1 } else { -1 };
                        self.sidebar.search_index = (self.sidebar.search_index as i32 + delta)
                            .rem_euclid(hits.len() as i32)
                            as usize;
                        self.sidebar
                            .search_scroll
                            .scroll_to_item(self.sidebar.search_index);
                    }
                }
                "enter" => {
                    if !self.sidebar.search_query.trim().is_empty() {
                        let hits = self.core.index.search(&self.sidebar.search_query, 100);
                        if let Some(hit) = hits.get(self.sidebar.search_index).or(hits.first()) {
                            let rel = hit.rel_path.clone();
                            let query = self.sidebar.search_query.clone();
                            self.open_search_hit(&rel, &query, secondary);
                        }
                    }
                }
                _ => {
                    if let Some(ch) = &ks.key_char {
                        if !secondary && !alt {
                            self.sidebar.search_query.push_str(ch);
                            self.sidebar.search_index = 0;
                        }
                    }
                }
            }
            cx.notify();
            return;
        }
        // Plugin Markdown node drag-selection copy (chat replies
        // etc.): wins over editor copy only while a selection
        // exists and no input owns the keyboard; focus moves
        // clear it (set_active_input).
        if ks.key.as_str() == "c"
            && secondary
            && self.edit.active_input == ActiveInput::None
            && !self.plugins.plugin_input.is_focused()
        {
            if let Some(text) = schema_markdown::selection_text() {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.core.status_msg = "已复制".into();
                cx.notify();
                return;
            }
        }
        if ks.key.as_str() == "escape" && schema_markdown::selection_text().is_some() {
            schema_markdown::clear_selection();
            cx.notify();
            return;
        }
        // Reading mode: copy / select-all / Esc clears selection.
        if self.mode_of(self.space.focused_leaf) == EditorMode::Reading
            && !self.graph_open()
            && self.edit.active_input == ActiveInput::None
        {
            match ks.key.as_str() {
                "c" if secondary => {
                    if let Some(text) = self.reading_selected_text() {
                        if !text.is_empty() {
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                            self.core.status_msg = "已复制".into();
                        }
                    }
                    cx.notify();
                    return;
                }
                "a" if secondary => {
                    self.reading_select_all();
                    cx.notify();
                    return;
                }
                "escape" if self.edit.reading_sel.is_some() => {
                    self.edit.reading_sel = None;
                    cx.notify();
                    return;
                }
                _ => {}
            }
        }
        // Editor keyboard handling. Text insertion itself arrives via
        // EntityInputHandler (platform IME / key_char), never here, so
        // composition cannot double-insert.
        if self.mode_of(self.space.focused_leaf) != EditorMode::Reading && !self.graph_open() {
            let composing = self
                .active_rel()
                .and_then(|rel| self.edit.editors.get(&(self.space.focused_leaf, rel)))
                .map(|e| e.is_composing())
                .unwrap_or(false);
            if composing {
                // IME owns the keyboard while composing.
                return;
            }
            // Snippet completion popup owns navigation keys while
            // open; typing/backspace fall through and refresh it.
            if self.overlays.snippet_popup.is_some() {
                match ks.key.as_str() {
                    "down" | "up" => {
                        if let Some(popup) = &mut self.overlays.snippet_popup {
                            let len = popup.items.len();
                            if len > 0 {
                                popup.selected = if ks.key == "down" {
                                    (popup.selected + 1) % len
                                } else {
                                    (popup.selected + len - 1) % len
                                };
                            }
                        }
                        cx.notify();
                        return;
                    }
                    "enter" | "tab" if !secondary && !alt => {
                        if self.accept_snippet_popup(cx) {
                            cx.notify();
                            return;
                        }
                    }
                    "escape" => {
                        if let Some(popup) = self.overlays.snippet_popup.take() {
                            self.overlays.snippet_dismissed = Some(popup.typed);
                        }
                        cx.notify();
                        return;
                    }
                    _ => {}
                }
            }
            let shift = ks.modifiers.shift;
            let alt = ks.modifiers.alt;
            let mut edited = false;
            let mut moved = false;
            match ks.key.as_str() {
                // Esc never leaves editing mode (Obsidian); overlays
                // above already consumed it when open. With
                // multi-cursor it collapses to the primary cursor.
                "escape" => {
                    if let Some((ed, _)) = self.focused_editor() {
                        if ed.is_multi() {
                            ed.collapse_cursors();
                            moved = true;
                        }
                    }
                }
                "enter" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.toggle_task();
                        edited = true;
                    }
                }
                "s" if secondary => {
                    self.save_all_dirty();
                    self.core.status_msg = "已保存".into();
                }
                "z" if secondary && shift => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.redo();
                    }
                    edited = true;
                }
                "z" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.undo();
                    }
                    edited = true;
                }
                "y" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.redo();
                    }
                    edited = true;
                }
                "a" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.select_all();
                    }
                    moved = true;
                }
                "b" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.wrap_selection("**");
                    }
                    edited = true;
                }
                "i" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.wrap_selection("*");
                    }
                    edited = true;
                }
                "c" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        // Multi-cursor copy joins selections by \n.
                        let text = ed.copy_text();
                        if !text.is_empty() {
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                        }
                    }
                }
                "x" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        let text = ed.copy_text();
                        if !text.is_empty() {
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                            ed.insert_text("");
                            edited = true;
                        }
                    }
                }
                "v" if secondary => {
                    let item = cx.read_from_clipboard();
                    let image = item.as_ref().and_then(|i| {
                        i.entries().iter().find_map(|e| match e {
                            gpui::ClipboardEntry::Image(img) => Some(img.clone()),
                            _ => None,
                        })
                    });
                    if let Some(img) = image {
                        let ext = match img.format {
                            gpui::ImageFormat::Png => "png",
                            gpui::ImageFormat::Jpeg => "jpg",
                            gpui::ImageFormat::Webp => "webp",
                            gpui::ImageFormat::Gif => "gif",
                            gpui::ImageFormat::Svg => "svg",
                            _ => "png",
                        };
                        if self.insert_attachment_bytes(&img.bytes, ext) {
                            edited = true;
                        }
                    } else if let Some(text) = item.and_then(|i| i.text()) {
                        if let Some((ed, _)) = self.focused_editor() {
                            ed.insert_text(&text);
                        }
                        edited = true;
                    }
                }
                "left" if secondary || alt => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.move_word_left(shift);
                    }
                    moved = true;
                }
                "right" if secondary || alt => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.move_word_right(shift);
                    }
                    moved = true;
                }
                "left" => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.move_left(shift);
                    }
                    moved = true;
                }
                "right" => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.move_right(shift);
                    }
                    moved = true;
                }
                "up" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.move_doc_start(shift);
                    }
                    moved = true;
                }
                "down" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.move_doc_end(shift);
                    }
                    moved = true;
                }
                "up" => {
                    self.move_visual(-1, shift);
                    moved = true;
                }
                "down" => {
                    self.move_visual(1, shift);
                    moved = true;
                }
                "pageup" => {
                    self.move_visual(-20, shift);
                    moved = true;
                }
                "pagedown" => {
                    self.move_visual(20, shift);
                    moved = true;
                }
                "home" => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.move_line_start(shift);
                    }
                    moved = true;
                }
                "end" => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.move_line_end(shift);
                    }
                    moved = true;
                }
                "backspace" if secondary || alt => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.backspace_word();
                    }
                    edited = true;
                }
                "backspace" => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.backspace();
                    }
                    edited = true;
                }
                "delete" => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.delete_forward();
                    }
                    edited = true;
                }
                "enter" => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.insert_newline();
                    }
                    edited = true;
                }
                "tab" if shift => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.outdent();
                    }
                    edited = true;
                }
                "tab" => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.indent();
                    }
                    edited = true;
                }
                _ => {}
            }
            if !matches!(ks.key.as_str(), "up" | "down" | "pageup" | "pagedown") {
                self.edit.goal_x = None;
            }
            if edited {
                self.after_edit(cx);
                if matches!(ks.key.as_str(), "backspace" | "delete") {
                    self.refresh_snippet_popup();
                    cx.notify();
                }
            } else {
                if moved {
                    self.overlays.snippet_popup = None;
                    self.reset_blink();
                    self.edit.caret_follow.insert(self.space.focused_leaf);
                }
                cx.notify();
            }
        }
    }
}

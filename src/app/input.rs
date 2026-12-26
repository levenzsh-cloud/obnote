//! AppView: input (split from main.rs, mechanical move).

use crate::*;

impl AppView {
    pub(crate) fn rebuild_registry(&mut self) {
        let manifests: Vec<plugin::Manifest> = self
            .plugins
            .loaded_plugins
            .values()
            .map(|p| p.manifest().clone())
            .collect();
        self.core.registry = plugin::build_registry_with(
            PluginOptions {
                inspiration: self.core.settings.inspiration_enabled,
                graph: self.core.settings.core_graph_enabled,
                canvas: self.core.settings.core_canvas_enabled,
                daily: self.core.settings.core_daily_enabled,
                templates: self.core.settings.core_templates_enabled,
            },
            &manifests,
        );
        // Plugin command hotkey suggestions enter the rebind table;
        // suggestions colliding with existing bindings are dropped
        // (a plugin can never steal a key by installing).
        let mut dynamic: Vec<hotkeys::DynamicCommand> = Vec::new();
        for m in &manifests {
            for cmd in &m.contributes.commands {
                dynamic.push(hotkeys::DynamicCommand {
                    id: format!("plugin:{}:{}", m.id, cmd.id),
                    title: format!("{}：{}", m.name, cmd.title),
                    default: cmd.hotkey.as_deref().and_then(hotkeys::parse_binding),
                    when: cmd.when.clone(),
                });
            }
        }
        // contributes.keybindings: extra bindings per command.
        // Ids carry a #n suffix so several bindings for one
        // command coexist in the rebind table; dispatch strips
        // it. Same-key bindings with different `when` clauses
        // share the key (hotkeys.rs), collisions never steal.
        for (n, binding) in self.core.registry.keybindings.iter().enumerate() {
            let manifest = manifests.iter().find(|m| m.id == binding.plugin_id);
            let title = manifest
                .and_then(|m| {
                    m.contributes
                        .commands
                        .iter()
                        .find(|c| c.id == binding.command_id)
                        .map(|c| format!("{}：{}", m.name, c.title))
                })
                .unwrap_or_else(|| binding.command_id.clone());
            dynamic.push(hotkeys::DynamicCommand {
                id: format!(
                    "plugin:{}:{}#{}",
                    binding.plugin_id,
                    binding.command_id,
                    n + 1
                ),
                title,
                default: hotkeys::parse_binding(&binding.key),
                when: binding.when.clone(),
            });
        }
        self.prefs.hotkeys.set_dynamic(dynamic);
    }

    pub(crate) fn settings_type(&mut self, ch: &str) {
        match self.edit.editing_field {
            Some(TextField::NewNoteFolder) => self.core.settings.new_note_folder.push_str(ch),
            Some(TextField::AttachmentFolder) => self.core.settings.attachment_folder.push_str(ch),
            Some(TextField::HotkeySearch) => self.prefs.hotkey_query.push_str(ch),
            Some(TextField::TemplateFolder) => self.core.settings.template_folder.push_str(ch),
            Some(TextField::DefaultTemplate) => self.core.settings.default_template.push_str(ch),
            Some(TextField::AiBaseUrl) => {
                self.assist.ai.config.base_url.push_str(ch);
                self.ai_save_config();
            }
            Some(TextField::AiModel) => {
                self.assist.ai.config.model.push_str(ch);
                self.ai_save_config();
            }
            Some(TextField::AiApiKey) => {
                self.assist.ai.config.api_key.push_str(ch);
                self.ai_save_config();
            }
            Some(TextField::AiEmbedding) => {
                self.assist.ai.config.embedding_model.push_str(ch);
                self.ai_save_config();
            }
            Some(TextField::AiTemperature) => {
                let mut v = format!("{}", self.assist.ai.config.temperature);
                v.push_str(ch);
                if let Ok(parsed) = v.parse::<f32>() {
                    self.assist.ai.config.temperature = parsed.clamp(0., 2.);
                    self.ai_save_config();
                }
            }
            Some(TextField::AiMaxTokens) => {
                let mut v = format!("{}", self.assist.ai.config.max_tokens);
                v.push_str(ch);
                if let Ok(parsed) = v.parse::<u32>() {
                    self.assist.ai.config.max_tokens = parsed.clamp(64, 128000);
                    self.ai_save_config();
                }
            }
            Some(TextField::AiAgentSteps) => {
                let mut v = format!("{}", self.assist.ai.config.agent_max_steps);
                v.push_str(ch);
                if let Ok(parsed) = v.parse::<usize>() {
                    self.assist.ai.config.agent_max_steps = parsed.clamp(1, 30);
                    self.ai_save_config();
                }
            }
            Some(TextField::McpClientName) => self.assist.mcp.draft_name.push_str(ch),
            Some(TextField::McpClientCommand) => self.assist.mcp.draft_command.push_str(ch),
            Some(TextField::McpClientArgs) => self.assist.mcp.draft_args.push_str(ch),
            Some(TextField::McpClientUrl) => self.assist.mcp.draft_url.push_str(ch),
            Some(TextField::McpClientToken) => self.assist.mcp.draft_token.push_str(ch),
            Some(TextField::MarketSearch) => self.plugins.market.query.push_str(ch),
            Some(TextField::RegistryUrl) => {
                self.core.settings.market_registry_url.push_str(ch);
                self.persist_settings();
            }
            Some(TextField::GithubRepo) => self.plugins.market.github_repo.push_str(ch),
            Some(TextField::GithubTag) => self.plugins.market.github_tag.push_str(ch),
            Some(TextField::ThemeImportPath) => self.plugins.market.theme_import_path.push_str(ch),
            Some(TextField::WelcomeNewPath) => self.shell.welcome_new_path.push_str(ch),
            Some(TextField::WelcomeOpenPath) => self.shell.welcome_open_path.push_str(ch),
            Some(TextField::VaultNewName) => self.shell.vault_new_name.push_str(ch),
            Some(TextField::VaultNewParent) => self.shell.vault_new_parent.push_str(ch),
            Some(TextField::VaultOpenPath) => self.shell.vault_open_path.push_str(ch),
            None => {
                if self.prefs.settings_page == SettingsPage::Hotkeys {
                    self.prefs.hotkey_query.push_str(ch);
                }
            }
        }
    }

    pub(crate) fn settings_backspace(&mut self) {
        match self.edit.editing_field {
            Some(TextField::NewNoteFolder) => {
                self.core.settings.new_note_folder.pop();
            }
            Some(TextField::AttachmentFolder) => {
                self.core.settings.attachment_folder.pop();
            }
            Some(TextField::HotkeySearch) => {
                self.prefs.hotkey_query.pop();
            }
            Some(TextField::TemplateFolder) => {
                self.core.settings.template_folder.pop();
            }
            Some(TextField::DefaultTemplate) => {
                self.core.settings.default_template.pop();
            }
            Some(TextField::AiBaseUrl) => {
                self.assist.ai.config.base_url.pop();
                self.ai_save_config();
            }
            Some(TextField::AiModel) => {
                self.assist.ai.config.model.pop();
                self.ai_save_config();
            }
            Some(TextField::AiApiKey) => {
                self.assist.ai.config.api_key.pop();
                self.ai_save_config();
            }
            Some(TextField::AiEmbedding) => {
                self.assist.ai.config.embedding_model.pop();
                self.ai_save_config();
            }
            Some(TextField::AiTemperature) => {
                self.assist.ai.config.temperature = 0.7;
                self.ai_save_config();
            }
            Some(TextField::AiMaxTokens) => {
                let mut v = format!("{}", self.assist.ai.config.max_tokens);
                v.pop();
                self.assist.ai.config.max_tokens = v.parse().unwrap_or(2048);
                self.ai_save_config();
            }
            Some(TextField::AiAgentSteps) => {
                let mut v = format!("{}", self.assist.ai.config.agent_max_steps);
                v.pop();
                self.assist.ai.config.agent_max_steps = v.parse().unwrap_or(6).clamp(1, 30);
                self.ai_save_config();
            }
            Some(TextField::McpClientName) => {
                self.assist.mcp.draft_name.pop();
            }
            Some(TextField::McpClientCommand) => {
                self.assist.mcp.draft_command.pop();
            }
            Some(TextField::McpClientArgs) => {
                self.assist.mcp.draft_args.pop();
            }
            Some(TextField::McpClientUrl) => {
                self.assist.mcp.draft_url.pop();
            }
            Some(TextField::McpClientToken) => {
                self.assist.mcp.draft_token.pop();
            }
            Some(TextField::MarketSearch) => {
                self.plugins.market.query.pop();
            }
            Some(TextField::RegistryUrl) => {
                self.core.settings.market_registry_url.pop();
                self.persist_settings();
            }
            Some(TextField::GithubRepo) => {
                self.plugins.market.github_repo.pop();
            }
            Some(TextField::GithubTag) => {
                self.plugins.market.github_tag.pop();
            }
            Some(TextField::ThemeImportPath) => {
                self.plugins.market.theme_import_path.pop();
            }
            Some(TextField::WelcomeNewPath) => {
                self.shell.welcome_new_path.pop();
            }
            Some(TextField::WelcomeOpenPath) => {
                self.shell.welcome_open_path.pop();
            }
            Some(TextField::VaultNewName) => {
                self.shell.vault_new_name.pop();
            }
            Some(TextField::VaultNewParent) => {
                self.shell.vault_new_parent.pop();
            }
            Some(TextField::VaultOpenPath) => {
                self.shell.vault_open_path.pop();
            }
            None => {
                if self.prefs.settings_page == SettingsPage::Hotkeys {
                    self.prefs.hotkey_query.pop();
                }
            }
        }
    }

    pub(crate) fn on_drag_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = self.edit.drag else { return };
        let x = f32::from(event.position.x);
        let y = f32::from(event.position.y);
        match drag {
            Drag::LeftSidebar { start_x, start_w } => {
                // No fixed cap: drag until the divider meets the
                // right sidebar (or the window edge when it is
                // collapsed), squeezing the center away (Obsidian).
                let ribbon_w = if self.core.settings.show_ribbon {
                    44.
                } else {
                    0.
                };
                let other = if self.sidebar.right_visible {
                    self.sidebar.right_width
                } else {
                    0.
                };
                let max = settings::sidebar_max_width(self.core.win_w, ribbon_w, other);
                self.sidebar.left_width = settings::sidebar_drag_width(start_w, x - start_x, max);
            }
            Drag::RightSidebar { start_x, start_w } => {
                let ribbon_w = if self.core.settings.show_ribbon {
                    44.
                } else {
                    0.
                };
                let other = if self.sidebar.left_visible {
                    self.sidebar.left_width
                } else {
                    0.
                };
                let max = settings::sidebar_max_width(self.core.win_w, ribbon_w, other);
                self.sidebar.right_width = settings::sidebar_drag_width(start_w, start_x - x, max);
            }
            Drag::Split {
                id,
                dir,
                origin,
                extent,
            } => {
                if extent > 0. {
                    let pos = match dir {
                        SplitDir::Vertical => x,
                        SplitDir::Horizontal => y,
                    };
                    let ratio = (pos - origin) / extent;
                    self.space.layout.set_ratio(id, ratio);
                }
            }
            Drag::Slider { kind, x0, width } => {
                if width > 0. {
                    let frac = ((x - x0) / width).clamp(0., 1.);
                    self.apply_slider(kind, frac);
                }
            }
            Drag::ModalResize {
                kind,
                start_x,
                start_y,
                start_w,
                start_h,
            } => {
                // Top-left anchored (position was pinned explicit
                // at drag start): size follows the pointer 1:1 and
                // the grabbed corner tracks it.
                let w =
                    (start_w + (x - start_x)).clamp(settings::MODAL_MIN_W, settings::MODAL_MAX_W);
                let h =
                    (start_h + (y - start_y)).clamp(settings::MODAL_MIN_H, settings::MODAL_MAX_H);
                match kind {
                    ModalKind::Settings => {
                        self.prefs.settings_modal_w = w;
                        self.prefs.settings_modal_h = h;
                    }
                    ModalKind::Market => {
                        self.prefs.market_modal_w = w;
                        self.prefs.market_modal_h = h;
                    }
                }
            }
            Drag::ModalMove {
                kind,
                start_x,
                start_y,
                start_pos,
                modal_w,
                modal_h,
                win_w,
                win_h,
            } => {
                let pos = settings::clamp_modal_pos(
                    start_pos.0 + (x - start_x),
                    start_pos.1 + (y - start_y),
                    modal_w,
                    modal_h,
                    win_w,
                    win_h,
                );
                match kind {
                    ModalKind::Settings => self.prefs.settings_modal_pos = Some(pos),
                    ModalKind::Market => self.prefs.market_modal_pos = Some(pos),
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn apply_slider(&mut self, kind: SliderKind, frac: f32) {
        match kind {
            SliderKind::EditorFontSize => {
                self.core.settings.editor_font_size = (13. + frac * 9.).round();
            }
            SliderKind::LineWidth => {
                self.core.settings.line_width = ((480. + frac * 520.) / 10.).round() * 10.;
            }
            SliderKind::UiFontSize => {
                self.core.settings.ui_font_size = (12. + frac * 3.).round();
            }
        }
    }

    pub(crate) fn on_drag_end(&mut self, cx: &mut Context<Self>) {
        if let Some(drag) = self.edit.drag.take() {
            match drag {
                Drag::Slider { .. } => self.persist_settings(),
                Drag::LeftSidebar { start_w, .. } => {
                    if settings::sidebar_collapses_at(self.sidebar.left_width) {
                        // Dragged shut: hide, keep pre-drag width so
                        // the toggle/drag-back restores it (Obsidian).
                        self.sidebar.left_visible = false;
                        self.sidebar.left_width = settings::clamp_sidebar(start_w);
                        self.sidebar.left_shown_w = 0.;
                    }
                    self.persist_workspace();
                }
                Drag::RightSidebar { start_w, .. } => {
                    if settings::sidebar_collapses_at(self.sidebar.right_width) {
                        self.sidebar.right_visible = false;
                        self.sidebar.right_width = settings::clamp_sidebar(start_w);
                        self.sidebar.right_shown_w = 0.;
                    }
                    self.persist_workspace();
                }
                _ => self.persist_workspace(),
            }
            cx.notify();
        }
    }

    // ---------- context menus (tab / file tree / editor) ----------
}

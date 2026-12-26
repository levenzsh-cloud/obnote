//! AppView: settings_ui (split from main.rs, mechanical move).

use crate::*;

impl AppView {
    pub(crate) fn apply_toggle(&mut self, which: &str) {
        match which {
            "readable" => {
                self.core.settings.readable_line_length = !self.core.settings.readable_line_length
            }
            "properties" => {
                self.core.settings.show_properties = !self.core.settings.show_properties
            }
            "attachments" => {
                self.core.settings.show_attachments = !self.core.settings.show_attachments
            }
            "ribbon" => self.core.settings.show_ribbon = !self.core.settings.show_ribbon,
            "status" => self.core.settings.show_status_bar = !self.core.settings.show_status_bar,
            "inspiration" => {
                self.core.settings.inspiration_enabled = !self.core.settings.inspiration_enabled;
                self.rebuild_registry();
            }
            "graph" => {
                self.core.settings.core_graph_enabled = !self.core.settings.core_graph_enabled;
                self.rebuild_registry();
            }
            "canvas" => {
                self.core.settings.core_canvas_enabled = !self.core.settings.core_canvas_enabled;
                self.rebuild_registry();
            }
            "daily" => {
                self.core.settings.core_daily_enabled = !self.core.settings.core_daily_enabled;
                self.rebuild_registry();
            }
            "templates" => {
                self.core.settings.core_templates_enabled =
                    !self.core.settings.core_templates_enabled;
                self.rebuild_registry();
            }
            "template-on-new" => {
                self.core.settings.template_on_new_note = !self.core.settings.template_on_new_note;
            }
            "hot-reload" => {
                self.core.settings.plugin_dev_hot_reload =
                    !self.core.settings.plugin_dev_hot_reload;
                if self.core.settings.plugin_dev_hot_reload {
                    self.snapshot_plugin_mtimes();
                }
            }
            _ => {}
        }
        self.persist_settings();
    }

    pub(crate) fn toggle_control(
        &self,
        id: &'static str,
        on: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme();
        div()
            .id(id)
            .w(px(40.))
            .h(px(22.))
            .flex_none()
            .flex()
            .items_center()
            .px(px(2.))
            .rounded_full()
            .bg(c(if on { t.accent_deep } else { t.bg_active }))
            .hover(|s| s.opacity(0.85))
            .child(
                div()
                    .size(px(18.))
                    .rounded_full()
                    .bg(c(0xffffff))
                    .when(on, |d| d.ml(px(18.))),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.apply_toggle(id);
                cx.notify();
            }))
    }

    pub(crate) fn segmented(
        &self,
        options: Vec<(&'static str, bool, &'static str)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme();
        let mut bar = div()
            .flex()
            .gap(px(2.))
            .p(px(3.))
            .rounded(px(8.))
            .bg(c(t.bg_primary_alt))
            .border_1()
            .border_color(c(t.border));
        for (label, selected, action) in options {
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("seg-{action}")))
                    .px(px(14.))
                    .py(px(5.))
                    .rounded(px(6.))
                    .when(selected, |d| d.bg(c(t.bg_active)))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .text_size(px(self.ui_fs()))
                    .text_color(c(if selected { t.text } else { t.text_muted }))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        match action {
                            "theme-dark" => {
                                this.core.settings.theme = ThemeKind::Dark;
                                this.core.settings.theme_id = "dark".into();
                                this.core.settings.accent_override = false;
                            }
                            "theme-light" => {
                                this.core.settings.theme = ThemeKind::Light;
                                this.core.settings.theme_id = "light".into();
                                this.core.settings.accent_override = false;
                            }
                            "editor-md" => {
                                this.core.settings.default_editor = DefaultEditor::Markdown
                            }
                            "editor-block" => {
                                this.core.settings.default_editor = DefaultEditor::Block
                            }
                            "mode-reading" => {
                                this.core.settings.default_mode = DefaultMode::Reading
                            }
                            "mode-live" => {
                                this.core.settings.default_mode = DefaultMode::LivePreview
                            }
                            "mode-source" => this.core.settings.default_mode = DefaultMode::Source,
                            "link-wiki" => this.core.settings.link_format = LinkFormat::Wikilink,
                            "link-md" => this.core.settings.link_format = LinkFormat::Markdown,
                            "lang-zh" | "lang-en" => {
                                this.core.settings.language =
                                    if action == "lang-zh" { "zh" } else { "en" }.into();
                                // Plugin views re-render in the new
                                // language on next open/refresh.
                                this.plugins.plugin_view_cache.clear();
                                this.plugins.plugin_settings_cache.clear();
                            }
                            _ => {}
                        }
                        this.persist_settings();
                        cx.notify();
                    })),
            );
        }
        bar
    }

    pub(crate) fn slider_control(
        &self,
        kind: SliderKind,
        frac: f32,
        value_label: String,
        modal_w: f32,
        win_w: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme();
        // Track geometry mirrors the modal layout so drags map 1:1.
        let track_w = 180.;
        let modal_left = (win_w - modal_w) / 2.;
        let x0 = modal_left + modal_w - 32. - 240.;
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .w(px(240.))
            .child(
                div()
                    .id(SharedString::from(format!("slider-{kind:?}")))
                    .w(px(track_w))
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .relative()
                            .w(px(track_w))
                            .h(px(4.))
                            .rounded_full()
                            .bg(c(t.bg_active))
                            .child(
                                div()
                                    .absolute()
                                    .left(px(0.))
                                    .top(px(0.))
                                    .h(px(4.))
                                    .w(px(track_w * frac.clamp(0., 1.)))
                                    .rounded_full()
                                    .bg(c(t.accent)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .left(px(track_w * frac.clamp(0., 1.) - 8.))
                                    .top(px(-6.))
                                    .size(px(16.))
                                    .rounded_full()
                                    .bg(c(0xffffff))
                                    .border_1()
                                    .border_color(c(t.border))
                                    .shadow_sm(),
                            ),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            let x = f32::from(event.position.x);
                            this.edit.drag = Some(Drag::Slider {
                                kind,
                                x0,
                                width: track_w,
                            });
                            this.apply_slider(kind, (x - x0) / track_w);
                            cx.notify();
                        }),
                    ),
            )
            .child(
                div()
                    .w(px(48.))
                    .text_size(px(self.ui_fs()))
                    .text_color(c(t.text_muted))
                    .child(value_label),
            )
    }

    pub(crate) fn text_field_control(
        &self,
        field: TextField,
        value: &str,
        placeholder: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme();
        let editing = self.edit.editing_field == Some(field);
        div()
            .id(SharedString::from(format!("field-{field:?}")))
            .w(px(240.))
            .px(px(10.))
            .py(px(6.))
            .rounded(px(6.))
            .bg(c(t.bg_primary))
            .border_1()
            .border_color(c(if editing { t.accent } else { t.border }))
            .cursor(CursorStyle::IBeam)
            .text_size(px(self.ui_fs()))
            .text_color(c(if value.is_empty() {
                t.text_faint
            } else {
                t.text
            }))
            .child(if value.is_empty() {
                placeholder.to_string()
            } else if editing {
                format!("{value}▌")
            } else {
                value.to_string()
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_active_input(ActiveInput::SettingsField);
                this.edit.editing_field = Some(field);
                cx.notify();
            }))
    }

    pub(crate) fn setting_row(&self, title: &str, desc: &str, control: AnyElement) -> Div {
        let t = self.theme();
        div()
            .flex()
            .items_center()
            .gap(px(24.))
            .py(px(14. * t.density))
            .border_b_1()
            .border_color(c(t.border))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(c(t.text))
                            .child(title.to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(c(t.text_muted))
                            .child(desc.to_string()),
                    ),
            )
            .child(div().flex_none().child(control))
    }

    pub(crate) fn settings_page_content(
        &self,
        modal_w: f32,
        win_w: f32,
        cx: &mut Context<Self>,
    ) -> (String, Div) {
        let t = self.theme();
        let s = &self.core.settings;
        let body = div().flex().flex_col();
        match self.prefs.settings_page {
            SettingsPage::Editor => (
                "编辑器".into(),
                body.child(self.setting_row(
                    "默认编辑器",
                    "Markdown 编辑器打开 .md 笔记（实时预览/阅读/源码）；块编辑器（Quiet 式）打开 .xml 富文档。选块编辑器后新建笔记默认建富文档；打开 .md 时顶部会出现「用块编辑器打开」——它生成同名 .xml 转换副本供块编辑，原 .md 文件永不改动（两种格式无法无损互转，副本与原文之后各自独立）。",
                    self.segmented(
                        vec![
                            (
                                "Markdown 编辑器",
                                s.default_editor == DefaultEditor::Markdown,
                                "editor-md",
                            ),
                            (
                                "块编辑器",
                                s.default_editor == DefaultEditor::Block,
                                "editor-block",
                            ),
                        ],
                        cx,
                    )
                    .into_any_element(),
                ))
                .child(self.setting_row(
                    "正文字号",
                    "阅读视图的正文字体大小，标题按比例缩放。",
                    self.slider_control(
                        SliderKind::EditorFontSize,
                        (s.editor_font_size - 13.) / 9.,
                        format!("{} px", s.editor_font_size as i32),
                        modal_w,
                        win_w,
                        cx,
                    )
                    .into_any_element(),
                ))
                .child(self.setting_row(
                    "可读行宽",
                    "限制正文最大宽度并居中，关闭后铺满分屏。",
                    self.toggle_control("readable", s.readable_line_length, cx)
                        .into_any_element(),
                ))
                .child(self.setting_row(
                    "行宽",
                    "可读行宽开启时的正文最大宽度。",
                    self.slider_control(
                        SliderKind::LineWidth,
                        (s.line_width - 480.) / 520.,
                        format!("{} px", s.line_width as i32),
                        modal_w,
                        win_w,
                        cx,
                    )
                    .into_any_element(),
                ))
                .child(self.setting_row(
                    "默认编辑模式",
                    "新打开的笔记与新分屏进入的模式（已打开的分屏不受影响）。",
                    self.segmented(
                        vec![
                            (
                                "阅读",
                                s.default_mode == DefaultMode::Reading,
                                "mode-reading",
                            ),
                            (
                                "实时预览",
                                s.default_mode == DefaultMode::LivePreview,
                                "mode-live",
                            ),
                            (
                                "源码",
                                s.default_mode == DefaultMode::Source,
                                "mode-source",
                            ),
                        ],
                        cx,
                    )
                    .into_any_element(),
                ))
                .child(self.setting_row(
                    "显示属性区",
                    "在正文顶部显示 frontmatter 属性（tags、created 等）。",
                    self.toggle_control("properties", s.show_properties, cx)
                        .into_any_element(),
                )),
            ),
            SettingsPage::Appearance => {
                let accents: [(u32, &str); 5] = [
                    (0xa882ff, "紫"),
                    (0x4aa8e0, "蓝"),
                    (0x4caf7d, "绿"),
                    (0xe8a13a, "橙"),
                    (0xe06a9a, "粉"),
                ];
                let mut swatches = div().flex().gap(px(8.)).w(px(240.)).justify_end();
                for (color, _name) in accents {
                    let selected = s.accent == color;
                    swatches = swatches.child(
                        div()
                            .id(SharedString::from(format!("accent-{color:x}")))
                            .size(px(26.))
                            .rounded_full()
                            .bg(c(color))
                            .when(selected, |d| {
                                d.border_2().border_color(c(t.text))
                            })
                            .hover(|st| st.opacity(0.85))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.core.settings.accent = color;
                                this.core.settings.accent_override = true;
                                this.persist_settings();
                                cx.notify();
                            })),
                    );
                }
                (
                    "外观".into(),
                    body.child(self.appearance_theme_section(cx))
                    .child(self.setting_row(
                        "强调色",
                        "双链、标签、选中态等高亮颜色。点选后覆盖主题包的强调色；切换主题时恢复主题色。",
                        swatches.into_any_element(),
                    ))
                    .child(self.setting_row(
                        "界面字号",
                        "文件树与标签页的字体大小。",
                        self.slider_control(
                            SliderKind::UiFontSize,
                            (s.ui_font_size - 12.) / 3.,
                            format!("{} px", s.ui_font_size as i32),
                            modal_w,
                            win_w,
                            cx,
                        )
                        .into_any_element(),
                    ))
                    .child(self.setting_row(
                        "显示 Ribbon",
                        "最左侧图标栏。关闭后可用命令面板操作。",
                        self.toggle_control("ribbon", s.show_ribbon, cx)
                            .into_any_element(),
                    ))
                    .child(self.setting_row(
                        "插件界面语言",
                        "插件字符串表（localizations）与 {{t.*}} 文案跟随此设置；宿主界面暂未全量翻译。",
                        self.segmented(
                            vec![
                                ("中文", s.language == "zh", "lang-zh"),
                                ("English", s.language == "en", "lang-en"),
                            ],
                            cx,
                        )
                        .into_any_element(),
                    ))
                    .child(self.setting_row(
                        "显示状态栏",
                        "底部笔记数、字数与插件状态项。",
                        self.toggle_control("status", s.show_status_bar, cx)
                            .into_any_element(),
                    )),
                )
            }
            SettingsPage::FilesLinks => (
                "文件与链接".into(),
                body.child(self.setting_row(
                    "新建笔记位置",
                    "相对 Vault 的文件夹，留空为 Vault 根目录。点击后直接打字修改，Enter 确认。",
                    self.text_field_control(
                        TextField::NewNoteFolder,
                        &s.new_note_folder,
                        "Vault 根目录",
                        cx,
                    )
                    .into_any_element(),
                ))
                .child(self.setting_row(
                    "附件文件夹",
                    "粘贴或拖入图片/文件时的存放位置，链接自动插入当前笔记。",
                    self.text_field_control(
                        TextField::AttachmentFolder,
                        &s.attachment_folder,
                        "附件",
                        cx,
                    )
                    .into_any_element(),
                ))
                .child(self.setting_row(
                    "文件树显示附件",
                    "在左侧文件树中显示图片、PDF 等非 Markdown 文件。",
                    self.toggle_control("attachments", s.show_attachments, cx)
                        .into_any_element(),
                ))
                .child(self.setting_row(
                    "链接格式",
                    "插入链接时使用的格式（灵感卡片等插件插入动作会遵循）。",
                    self.segmented(
                        vec![
                            (
                                "[[双链]]",
                                s.link_format == LinkFormat::Wikilink,
                                "link-wiki",
                            ),
                            (
                                "Markdown",
                                s.link_format == LinkFormat::Markdown,
                                "link-md",
                            ),
                        ],
                        cx,
                    )
                    .into_any_element(),
                )),
            ),
            SettingsPage::Hotkeys => {
                let q = self.prefs.hotkey_query.to_lowercase();
                let mac = cfg!(target_os = "macos");
                let mut list = div().flex().flex_col().child(
                    div()
                        .py(px(10.))
                        .child(self.text_field_control(
                            TextField::HotkeySearch,
                            &self.prefs.hotkey_query,
                            "搜索命令…（直接打字）",
                            cx,
                        )),
                );
                if let Some(error) = &self.prefs.hotkey_error {
                    list = list.child(
                        div()
                            .px(px(12.))
                            .py(px(8.))
                            .mb(px(8.))
                            .rounded(px(8.))
                            .bg(rgb(0xe5534b).opacity(0.14))
                            .text_size(px(self.ui_fs()))
                            .text_color(c(0xe5534b))
                            .child(error.clone()),
                    );
                }
                if let Some((id, binding, owner)) = &self.prefs.hotkey_conflict {
                    let title = hotkeys::command_title(id).unwrap_or(id.as_str());
                    list = list.child(
                        div()
                            .px(px(12.))
                            .py(px(10.))
                            .mb(px(8.))
                            .rounded(px(8.))
                            .bg(rgb(t.accent_deep).opacity(0.16))
                            .border_1()
                            .border_color(c(t.accent_deep))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .text_size(px(self.ui_fs()))
                                    .line_height(px(19.))
                                    .text_color(c(t.text))
                                    .child(format!(
                                        "{} 已被「{owner}」使用。替换后「{owner}」将解除绑定，「{title}」改用该组合键。",
                                        binding.display(mac)
                                    )),
                            )
                            .child(
                                div()
                                    .id("hotkey-conflict-replace")
                                    .flex_none()
                                    .px(px(12.))
                                    .py(px(5.))
                                    .rounded(px(6.))
                                    .bg(c(t.accent_deep))
                                    .text_size(px(self.ui_fs()))
                                    .text_color(c(0xffffff))
                                    .hover(|st| st.opacity(0.85))
                                    .child("替换")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some((id, binding, _)) =
                                            this.prefs.hotkey_conflict.take()
                                        {
                                            // Steal: unbind the owner,
                                            // then assign.
                                            if let Some(
                                                hotkeys::Conflict::Command(
                                                    owner,
                                                ),
                                            ) = this.prefs.hotkeys.conflict(&id, &binding)
                                            {
                                                this.prefs.hotkeys.set(&owner, None);
                                            }
                                            this.apply_hotkey(&id, Some(binding));
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("hotkey-conflict-cancel")
                                    .flex_none()
                                    .px(px(12.))
                                    .py(px(5.))
                                    .rounded(px(6.))
                                    .bg(c(t.bg_hover))
                                    .text_size(px(self.ui_fs()))
                                    .text_color(c(t.text))
                                    .hover(|st| st.opacity(0.85))
                                    .child("取消")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.prefs.hotkey_conflict = None;
                                        cx.notify();
                                    })),
                            ),
                    );
                }
                // Built-in commands + plugin commands (suggested
                // hotkeys enter the same rebind table).
                let mut hotkey_rows: Vec<(String, String)> = hotkeys::COMMANDS
                    .iter()
                    .map(|(id, title, _)| (id.to_string(), title.to_string()))
                    .collect();
                for dyn_cmd in self.prefs.hotkeys.dynamic() {
                    hotkey_rows.push((dyn_cmd.id.clone(), dyn_cmd.title.clone()));
                }
                for (id, title) in &hotkey_rows {
                    let id = id.as_str();
                    let title = title.as_str();
                    if !q.is_empty() && !title.to_lowercase().contains(&q) {
                        continue;
                    }
                    let recording = self.prefs.hotkey_recording.as_deref() == Some(id);
                    let binding = self.prefs.hotkeys.effective(id);
                    let custom = self.prefs.hotkeys.is_custom(id);
                    let id_owned = id.to_string();
                    let id_reset = id.to_string();
                    let id_unbind = id.to_string();
                    let chip_label = if recording {
                        "按下组合键…（Esc 取消）".to_string()
                    } else {
                        match &binding {
                            Some(b) => b.display(mac),
                            None => "未绑定".to_string(),
                        }
                    };
                    let mut row = div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .py(px(9.))
                        .border_b_1()
                        .border_color(c(t.border))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .text_size(px(self.ui_fs()))
                                        .text_color(c(t.text))
                                        .child(title.to_string()),
                                )
                                .when(custom, |d| {
                                    d.child(
                                        div()
                                            .px(px(6.))
                                            .py(px(1.))
                                            .rounded_full()
                                            .bg(rgb(t.accent_deep).opacity(0.18))
                                            .text_size(px(11.))
                                            .text_color(c(t.accent))
                                            .child("已自定义"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("hotkey-chip-{id}")))
                                .min_w(px(120.))
                                .px(px(10.))
                                .py(px(5.))
                                .rounded(px(6.))
                                .text_center()
                                .bg(c(if recording {
                                    t.bg_active
                                } else {
                                    t.bg_primary_alt
                                }))
                                .border_1()
                                .border_color(c(if recording {
                                    t.accent
                                } else {
                                    t.border
                                }))
                                .text_size(px(12.))
                                .text_color(c(if binding.is_some() || recording {
                                    t.text
                                } else {
                                    t.text_faint
                                }))
                                .hover(|st| st.border_color(c(t.accent)))
                                .child(chip_label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.prefs.hotkey_error = None;
                                    this.prefs.hotkey_conflict = None;
                                    this.prefs.hotkey_recording =
                                        if this.prefs.hotkey_recording.as_deref()
                                            == Some(id_owned.as_str())
                                        {
                                            None
                                        } else {
                                            Some(id_owned.clone())
                                        };
                                    cx.notify();
                                })),
                        );
                    if binding.is_some() && !recording {
                        row = row.child(icon_button(
                            &t,
                            format!("hotkey-unbind-{id}"),
                            "x",
                            false,
                            "解除绑定",
                        ).on_click(cx.listener(move |this, _, _, cx| {
                            this.apply_hotkey(&id_unbind, None);
                            cx.notify();
                        })));
                    }
                    if custom {
                        row = row.child(icon_button(
                            &t,
                            format!("hotkey-reset-{id}"),
                            "rotate-ccw",
                            false,
                            "恢复默认",
                        ).on_click(cx.listener(move |this, _, _, cx| {
                            this.prefs.hotkeys.reset(&id_reset);
                            this.prefs.hotkeys.save(&this.core.index.root);
                            cx.notify();
                        })));
                    }
                    list = list.child(row);
                }
                // Registry commands without a rebindable binding yet.
                let others: Vec<String> = self
                    .core.registry
                    .commands
                    .iter()
                    .filter(|cmd| {
                        hotkey_id_for_action(&cmd.action).is_none()
                            && !matches!(
                                cmd.action,
                                CommandAction::PluginCommand { .. }
                            )
                    })
                    .map(|cmd| cmd.title.clone())
                    .filter(|title| q.is_empty() || title.to_lowercase().contains(&q))
                    .collect();
                if !others.is_empty() {
                    list = list.child(
                        div()
                            .pt(px(16.))
                            .pb(px(4.))
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text_faint))
                            .child("其他命令（暂不支持绑定快捷键）"),
                    );
                    for title in others {
                        list = list.child(
                            div()
                                .flex()
                                .items_center()
                                .py(px(9.))
                                .border_b_1()
                                .border_color(c(t.border))
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(px(self.ui_fs()))
                                        .text_color(c(t.text_muted))
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .px(px(8.))
                                        .py(px(3.))
                                        .text_size(px(12.))
                                        .text_color(c(t.text_faint))
                                        .child("—"),
                                ),
                        );
                    }
                }
                (
                    "快捷键".into(),
                    body.child(list)
                        .child(
                            div()
                                .pt(px(14.))
                                .flex()
                                .items_center()
                                .gap(px(12.))
                                .child(
                                    div()
                                        .id("hotkey-reset-all")
                                        .px(px(12.))
                                        .py(px(6.))
                                        .rounded(px(6.))
                                        .bg(c(t.bg_hover))
                                        .text_size(px(self.ui_fs()))
                                        .text_color(c(t.text))
                                        .hover(|st| st.opacity(0.85))
                                        .child("恢复全部默认")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.prefs.hotkeys.reset_all();
                                            this.prefs.hotkeys.save(&this.core.index.root);
                                            this.prefs.hotkey_recording = None;
                                            this.prefs.hotkey_conflict = None;
                                            this.prefs.hotkey_error = None;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(px(12.))
                                        .line_height(px(17.))
                                        .text_color(c(t.text_faint))
                                        .child(
                                            "点击组合键后按下新组合即可改绑（需含 ⌘/Ctrl 或 Alt）；录制时按 Backspace 解除绑定。改绑保存在 .obnote/hotkeys.json，菜单与命令面板提示随之更新。",
                                        ),
                                ),
                        ),
                )
            }
            SettingsPage::CorePlugins => (
                "核心插件".into(),
                body.child(self.setting_row(
                    "图谱视图",
                    "Ribbon 图谱入口与「打开图谱」命令。",
                    self.toggle_control("graph", s.core_graph_enabled, cx)
                        .into_any_element(),
                ))
                .child(self.setting_row(
                    "Canvas 白板",
                    "Ribbon 白板入口与「新建 Canvas」命令；.canvas 为 JSON Canvas 格式，与 Obsidian 互通。",
                    self.toggle_control("canvas", s.core_canvas_enabled, cx)
                        .into_any_element(),
                ))
                .child(self.setting_row(
                    "日记",
                    "Ribbon 日记入口与「打开今日日记」命令。",
                    self.toggle_control("daily", s.core_daily_enabled, cx)
                        .into_any_element(),
                ))
                .child(self.setting_row(
                    "模板",
                    "Ribbon 模板入口与「插入模板」命令；模板是模板文件夹里的普通笔记，支持 {{title}} / {{date}} / {{time}} 变量。",
                    self.toggle_control("templates", s.core_templates_enabled, cx)
                        .into_any_element(),
                ))
                .when(s.core_templates_enabled, |d| {
                    let count = templates::list_templates(
                        &self.core.index.root,
                        &s.template_folder,
                    )
                    .len();
                    d.child(self.setting_row(
                        "模板文件夹",
                        &format!(
                            "相对 Vault 的文件夹，当前找到 {count} 个模板。点击后直接打字修改，Enter 确认。"
                        ),
                        self.text_field_control(
                            TextField::TemplateFolder,
                            &s.template_folder,
                            "模板",
                            cx,
                        )
                        .into_any_element(),
                    ))
                    .child(self.setting_row(
                        "新建笔记套用模板",
                        "新建笔记时自动套用下方默认模板（变量按新笔记标题替换）。",
                        self.toggle_control(
                            "template-on-new",
                            s.template_on_new_note,
                            cx,
                        )
                        .into_any_element(),
                    ))
                    .child(self.setting_row(
                        "默认模板",
                        "模板的相对路径，如 模板/日记.md。点击后直接打字修改，Enter 确认。",
                        self.text_field_control(
                            TextField::DefaultTemplate,
                            &s.default_template,
                            "模板/日记.md",
                            cx,
                        )
                        .into_any_element(),
                    ))
                })
                .child(self.setting_row(
                    "灵感卡片（示例插件）",
                    "通过插件注册表贡献 Ribbon 图标、命令与状态栏项。关闭后三处立即消失。",
                    self.toggle_control("inspiration", s.inspiration_enabled, cx)
                        .into_any_element(),
                ))
                .child(
                    div()
                        .pt(px(14.))
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(c(t.text_faint))
                        .child(
                            "文件浏览器、搜索、命令面板等核心功能始终启用。核心插件与第三方 TSX 插件走同一贡献注册表；第三方插件在「第三方插件」页管理（受限模式 + 权限审批 + 沙箱）。",
                        ),
                ),
            ),
            SettingsPage::CommunityPlugins =>
                ("第三方插件".into(), self.community_plugins_page(cx)),
            SettingsPage::Ai => self.ai_settings_content(cx),
            SettingsPage::Mcp => self.mcp_settings_content(cx),
            SettingsPage::About => (
                "关于".into(),
                body.child(self.setting_row(
                    "ObNote",
                    "纯 Rust + GPUI 的桌面笔记应用，布局与交互对齐 Obsidian。",
                    div()
                        .text_size(px(self.ui_fs()))
                        .text_color(c(t.text_muted))
                        .child(format!("版本 {}", env!("CARGO_PKG_VERSION")))
                        .into_any_element(),
                ))
                .child(self.setting_row(
                    "GPUI",
                    "Zed 的 GPU 渲染 UI 框架（Apache 2.0）。",
                    div()
                        .text_size(px(self.ui_fs()))
                        .text_color(c(t.text_muted))
                        .child("0.3.0")
                        .into_any_element(),
                ))
                .child(self.setting_row(
                    "仓库",
                    "github.com/levenzsh-cloud/obnote",
                    div()
                        .text_size(px(self.ui_fs()))
                        .text_color(c(t.accent))
                        .child("levenzsh-cloud/obnote")
                        .into_any_element(),
                ))
                .child(self.setting_row(
                    "配置目录",
                    "设置与布局保存在 Vault 的 .obnote/ 下（settings.json / workspace.json）。",
                    div().into_any_element(),
                ))
                .child(self.setting_row(
                    "检查更新",
                    "查询 GitHub Releases 最新版本；ObNote 不自动下载或安装更新。",
                    self.small_button(
                        "about-check-update".into(),
                        if self.shell.update_checking { "检查中…" } else { "检查更新" },
                        false,
                        cx,
                        |this, _| this.start_update_check(),
                    )
                    .into_any_element(),
                ))
                .when_some(self.shell.update_status.clone(), |body, status| {
                    body.child(
                        div()
                            .py(px(8.))
                            .text_size(px(self.ui_fs()))
                            .text_color(c(t.accent))
                            .child(status),
                    )
                })
                .child(self.setting_row(
                    "诊断信息",
                    "复制版本 / 系统 / Vault 笔记数 / 崩溃日志尾部（已脱敏，不含笔记内容与密钥），用于反馈问题。",
                    self.small_button(
                        "about-copy-diagnostics".into(),
                        "复制诊断信息",
                        false,
                        cx,
                        |this, cx| {
                            let text = release::diagnostics(&this.core.index.root, this.core.index.len());
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                            this.shell.update_status = Some("诊断信息已复制到剪贴板".into());
                        },
                    )
                    .into_any_element(),
                ))
                .child(self.setting_row(
                    "崩溃日志",
                    &format!("panic 记录追加到 {}（设置页诊断信息包含其尾部）。", release::crash_log_path().display()),
                    div().into_any_element(),
                )),
            ),
        }
    }

    pub(crate) fn plugin_toggle(
        &self,
        id: String,
        on: bool,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let t = self.theme();
        div()
            .id(SharedString::from(id))
            .w(px(40.))
            .h(px(22.))
            .flex_none()
            .flex()
            .items_center()
            .px(px(2.))
            .rounded_full()
            .bg(c(if on { t.accent_deep } else { t.bg_active }))
            .hover(|s| s.opacity(0.85))
            .child(
                div()
                    .size(px(18.))
                    .rounded_full()
                    .bg(c(0xffffff))
                    .when(on, |d| d.ml(px(18.))),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                on_click(this, cx);
                cx.notify();
            }))
    }

    pub(crate) fn small_button(
        &self,
        id: String,
        label: &str,
        primary: bool,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let t = self.theme();
        div()
            .id(SharedString::from(id))
            .flex_none()
            .px(px(12.))
            .py(px(5.))
            .rounded(px(6.))
            .text_size(px(self.ui_fs()))
            .when(primary, |d| d.bg(c(t.accent_deep)).text_color(c(0xffffff)))
            .when(!primary, |d| {
                d.bg(c(t.bg_hover))
                    .border_1()
                    .border_color(c(t.border))
                    .text_color(c(t.text))
            })
            .hover(|s| s.opacity(0.85))
            .child(label.to_string())
            .on_click(cx.listener(move |this, _, _, cx| {
                on_click(this, cx);
                cx.notify();
            }))
    }
}

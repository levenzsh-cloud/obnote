//! AppView: palette (split from main.rs, mechanical move).

use crate::*;

impl AppView {
    /// Snippet completion popup anchored below the caret.
    pub(crate) fn render_snippet_popup(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let popup = self.overlays.snippet_popup.as_ref()?;
        let (x, y, lh) = self.caret_point(self.space.focused_leaf, popup.range.end)?;
        let t = self.theme();
        let mut panel = div()
            .id("snippet-popup")
            .occlude()
            .absolute()
            .left(px(x.min((self.core.win_w - 340.).max(8.))))
            .top(px((y + lh + 4.).min((self.core.win_h - 240.).max(8.))))
            .w(px(320.))
            .p(px(4.))
            .rounded(px(10.))
            .bg(c(t.modal_bg))
            .border_1()
            .border_color(c(t.modal_border))
            .shadow_lg()
            .flex()
            .flex_col();
        for (i, snippet) in popup.items.iter().enumerate() {
            let selected = i == popup.selected;
            let snippet_click = snippet.clone();
            let range = popup.range.clone();
            panel = panel.child(
                div()
                    .id(SharedString::from(format!(
                        "snippet-{}-{}",
                        snippet.plugin_id, snippet.id
                    )))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .when(selected, |d| d.bg(c(t.bg_active)))
                    .hover(|st| st.bg(c(t.bg_hover)))
                    .cursor_pointer()
                    .child(icon("scissors", 14., c(t.accent)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(self.ui_fs()))
                                    .text_color(c(t.text))
                                    .child(snippet.name.clone()),
                            )
                            .child(div().text_size(px(11.)).text_color(c(t.text_faint)).child(
                                if snippet.description.is_empty() {
                                    snippet.plugin_name.clone()
                                } else {
                                    format!("{} · {}", snippet.plugin_name, snippet.description)
                                },
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(c(t.text_muted))
                            .child(snippet.trigger.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.insert_snippet(&snippet_click, Some(range.clone()), cx);
                        cx.notify();
                    })),
            );
        }
        Some(panel.into_any_element())
    }

    pub(crate) fn render_palette(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let items = self.palette_items();
        if let Some(idx) = self.overlays.palette_scroll_to.borrow_mut().take() {
            self.overlays
                .palette_scroll
                .scroll_to_item(idx.min(items.len().saturating_sub(1)));
        }
        let placeholder = match self.overlays.palette_mode {
            PaletteMode::Commands => "输入命令…",
            PaletteMode::Notes => "输入笔记名…",
            PaletteMode::Rename => "输入新名称，回车确认…",
            PaletteMode::Merge => "选择合并目标笔记…",
            PaletteMode::Templates => "选择模板插入到光标处…",
        };
        let mut list = div()
            .id("palette-list")
            .flex()
            .flex_col()
            .py(px(6.))
            .max_h(px(420.))
            .overflow_y_scroll()
            .track_scroll(&self.overlays.palette_scroll);
        for (i, (title, hint, shortcut, pick)) in items.iter().enumerate() {
            let selected = i == self.overlays.palette_index;
            let pick = pick.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("palette-{i}")))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .mx(px(6.))
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(6.))
                    .when(selected, |d| {
                        d.bg(rgb(self.theme().accent_deep).opacity(0.30))
                    })
                    .hover(|s| s.bg(c(self.theme().bg_hover)))
                    .child(icon(
                        match &pick {
                            PalettePick::CreateNote(_) => "file-plus",
                            PalettePick::Template(_) => "layout-template",
                            PalettePick::Snippet(_) => "scissors",
                            _ => match self.overlays.palette_mode {
                                PaletteMode::Commands => "terminal",
                                PaletteMode::Notes => "file-search",
                                PaletteMode::Templates => "layout-template",
                                PaletteMode::Rename | PaletteMode::Merge => "file",
                            },
                        },
                        15.,
                        c(if selected {
                            self.theme().accent
                        } else {
                            self.theme().text_faint
                        }),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(self.ui_fs() + 1.))
                            .text_color(c(self.theme().text))
                            .child(title.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(self.theme().text_faint))
                            .child(hint.clone()),
                    )
                    .when(!shortcut.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_none()
                                .min_w(px(64.))
                                .text_right()
                                .text_size(px(12.))
                                .text_color(c(self.theme().text_faint))
                                .child(shortcut.clone()),
                        )
                    })
                    .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
                        if this.overlays.palette_index != i {
                            this.overlays.palette_index = i;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Not close_palette(): a merge pick still needs
                        // merge_source below.
                        this.overlays.palette_open = false;
                        this.sync.rename_target = None;
                        match pick.clone() {
                            PalettePick::Action(a) => this.run_action(a, cx),
                            PalettePick::Template(rel) => {
                                this.insert_template(&rel, cx);
                                cx.notify();
                            }
                            PalettePick::Snippet(snippet) => {
                                this.insert_snippet(&snippet, None, cx);
                                cx.notify();
                            }
                            PalettePick::Note(rel) => {
                                this.open_note(&rel);
                                cx.notify();
                            }
                            PalettePick::CreateNote(title) => {
                                let folder = this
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
                                let content = this.new_note_content(&title);
                                match vaultfs::atomic_write(
                                    &this.core.index.root,
                                    &rel,
                                    content.as_bytes(),
                                ) {
                                    Ok(()) => {
                                        this.record_self_write(&rel, &content);
                                        this.core.index.upsert_content(&rel, &content);
                                        this.open_note(&rel);
                                    }
                                    Err(e) => this.core.status_msg = e,
                                }
                                cx.notify();
                            }
                            PalettePick::MergeTarget(target) => {
                                if let Some(source) = this.overlays.merge_source.take() {
                                    this.overlays.confirm = Some(ConfirmState {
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
                                cx.notify();
                            }
                        }
                    })),
            );
        }
        if items.is_empty() {
            list = list.child(
                div()
                    .px(px(18.))
                    .py(px(12.))
                    .text_size(px(self.ui_fs()))
                    .text_color(c(self.theme().text_faint))
                    .child(match self.overlays.palette_mode {
                        PaletteMode::Rename => "回车确认重命名，全库双链将自动更新",
                        PaletteMode::Templates => {
                            "模板文件夹里还没有模板（设置 → 核心插件 → 模板）"
                        }
                        _ => "无匹配结果",
                    }),
            );
        }

        overlay_scrim("palette-scrim")
            .flex()
            .justify_center()
            .items_start()
            .bg(rgb(0x000000).opacity(self.theme().scrim))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.close_palette();
                    cx.notify();
                }),
            )
            .child(
                overlay_panel(cx)
                    .mt(px(90.))
                    .w(px(560.))
                    .flex()
                    .flex_col()
                    .rounded(px(12.))
                    .bg(c(self.theme().modal_bg))
                    .border_1()
                    .border_color(c(self.theme().modal_border))
                    .shadow_lg()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .px(px(16.))
                            .py(px(14.))
                            .border_b_1()
                            .border_color(c(self.theme().border))
                            .child(icon("search", 17., c(self.theme().text_muted)))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(15.))
                                    .text_color(c(if self.overlays.palette_query.is_empty() {
                                        self.theme().text_faint
                                    } else {
                                        self.theme().text
                                    }))
                                    .child(if self.overlays.palette_query.is_empty() {
                                        placeholder.to_string()
                                    } else {
                                        self.overlays.palette_query.clone()
                                    }),
                            )
                            .child(
                                div()
                                    .px(px(6.))
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .bg(c(self.theme().bg_active))
                                    .text_size(px(11.))
                                    .text_color(c(self.theme().text_muted))
                                    .child("esc"),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .group("palette-scroll-group")
                            .child(list)
                            .children(self.render_scrollbar(
                                "palette",
                                "palette-scroll-group",
                                &self.overlays.palette_scroll,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .px(px(16.))
                            .py(px(8.))
                            .border_t_1()
                            .border_color(c(self.theme().border))
                            .text_size(px(11.))
                            .text_color(c(self.theme().text_faint))
                            .child("↑↓ 选择 · Enter 执行 · 命令来自核心与插件注册表"),
                    ),
            )
    }
}

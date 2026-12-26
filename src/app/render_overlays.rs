//! AppView: render_overlays (split from main.rs, mechanical move).

use crate::*;

impl AppView {
    /// Generic context-menu overlay (menu.rs model): Obsidian shape —
    /// rounded, deep shadow, separators, hover highlight, checked
    /// tick, shortcut hints, submenu chevron, danger items red.
    /// Placement flips at window edges; scrim click / Esc closes.
    pub(crate) fn render_menus(
        &self,
        win_w: f32,
        win_h: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.overlays.context_menu.as_ref()?;
        let t = self.theme();
        let menu_w = 264.;
        let menu_h = menu::menu_height(&open.items);
        let (mx, my) = menu::place_menu(open.x, open.y, menu_w, menu_h, win_w, win_h);

        let render_items = |items: &[menu::MenuItem],
                            selected: Option<usize>,
                            submenu_of: Option<usize>,
                            in_submenu: bool,
                            cx: &mut Context<Self>| {
            let mut col = div().flex().flex_col().p(px(6.));
            for (i, item) in items.iter().enumerate() {
                if item.separator_before {
                    col = col.child(div().h(px(1.)).my(px(4.)).mx(px(8.)).bg(c(t.border)));
                }
                let id = item.id.clone();
                let has_sub = !item.submenu.is_empty();
                let disabled = item.disabled;
                let highlighted = selected == Some(i) || submenu_of == Some(i);
                let mut row = div()
                    .id(SharedString::from(format!(
                        "menu-{}-{i}-{id}",
                        if in_submenu { "sub" } else { "main" }
                    )))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(30.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .when(highlighted && !disabled, |d| d.bg(c(t.bg_hover)))
                    .child(
                        div()
                            .w(px(16.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(item.checked, |d| {
                                d.child(icon("check", 14., c(t.text_muted)))
                            }),
                    )
                    .child(
                        div()
                            .w(px(18.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .children(item.icon.as_ref().map(|name| {
                                icon(
                                    name,
                                    15.,
                                    c(if disabled {
                                        t.text_faint
                                    } else if item.danger {
                                        0xe5534b
                                    } else {
                                        t.text_muted
                                    }),
                                )
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(self.ui_fs() + 1.))
                            .text_color(c(if disabled {
                                t.text_faint
                            } else if item.danger {
                                0xe5534b
                            } else {
                                t.text
                            }))
                            .child(item.label.clone()),
                    );
                if let Some(shortcut) = &item.shortcut {
                    row = row.child(
                        div()
                            .flex_none()
                            .text_size(px(11.))
                            .text_color(c(t.text_faint))
                            .child(shortcut.clone()),
                    );
                }
                if has_sub {
                    row = row.child(icon("chevron-right", 14., c(t.text_faint)));
                }
                if disabled {
                    // Clicking a disabled item does nothing and must
                    // not close the menu (Obsidian).
                    row = row.on_click(cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }));
                }
                if !disabled {
                    row = row
                        .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
                            if let Some(menu) = &mut this.overlays.context_menu {
                                if in_submenu {
                                    if menu.sub_selected != Some(i) {
                                        menu.sub_selected = Some(i);
                                        cx.notify();
                                    }
                                } else if menu.selected != Some(i)
                                    || menu.submenu != if has_sub { Some(i) } else { None }
                                {
                                    menu.selected = Some(i);
                                    menu.submenu = if has_sub { Some(i) } else { None };
                                    menu.sub_selected = None;
                                    cx.notify();
                                }
                            }
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if has_sub {
                                if let Some(menu) = &mut this.overlays.context_menu {
                                    menu.submenu = Some(i);
                                    menu.selected = Some(i);
                                }
                                cx.notify();
                                return;
                            }
                            let action = this
                                .overlays
                                .context_menu
                                .as_ref()
                                .and_then(|m| m.actions.get(&id).cloned());
                            this.overlays.context_menu = None;
                            if let Some(action) = action {
                                this.run_menu_action(action, cx);
                            }
                            cx.notify();
                        }));
                }
                col = col.child(row);
            }
            col
        };

        let mut root = overlay_scrim("menu-scrim")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.overlays.context_menu = None;
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.overlays.context_menu = None;
                    cx.notify();
                }),
            )
            .child(
                overlay_panel(cx)
                    .absolute()
                    .left(px(mx))
                    .top(px(my))
                    .w(px(menu_w))
                    .rounded(px(10.))
                    .bg(c(t.modal_bg))
                    .border_1()
                    .border_color(c(t.modal_border))
                    .shadow_lg()
                    .child(render_items(
                        &open.items,
                        open.selected,
                        open.submenu,
                        false,
                        cx,
                    )),
            );
        if let Some(sub_idx) = open.submenu {
            if let Some(parent) = open.items.get(sub_idx) {
                if !parent.submenu.is_empty() {
                    // Parent row top edge (menu::item_offset_y is
                    // the single source for row geometry).
                    let item_y = my + menu::item_offset_y(&open.items, sub_idx);
                    let sub_w = 208.;
                    let sub_h = menu::menu_height(&parent.submenu);
                    let (sx, sy) =
                        menu::place_submenu(mx, menu_w, item_y - 6., sub_w, sub_h, win_w, win_h);
                    root = root.child(
                        overlay_panel(cx)
                            .absolute()
                            .left(px(sx))
                            .top(px(sy))
                            .w(px(sub_w))
                            .rounded(px(10.))
                            .bg(c(t.modal_bg))
                            .border_1()
                            .border_color(c(t.modal_border))
                            .shadow_lg()
                            .child(render_items(
                                &parent.submenu,
                                open.sub_selected,
                                None,
                                true,
                                cx,
                            )),
                    );
                }
            }
        }
        Some(root.into_any_element())
    }

    pub(crate) fn render_confirm(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let confirm = self.overlays.confirm.as_ref()?;
        let t = self.theme();
        Some(
            overlay_scrim("confirm-scrim")
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(0x000000).opacity(t.scrim))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        // Click outside a confirm = cancel.
                        this.overlays.confirm = None;
                        cx.notify();
                    }),
                )
                .child(
                    overlay_panel(cx)
                        .w(px(380.))
                        .p(px(20.))
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .rounded(px(12.))
                        .bg(c(t.modal_bg))
                        .border_1()
                        .border_color(c(t.modal_border))
                        .shadow_lg()
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(t.text))
                                .child(confirm.title.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(self.ui_fs()))
                                .text_color(c(t.text_muted))
                                .child(confirm.body.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .mt(px(6.))
                                .child(
                                    div()
                                        .id("confirm-cancel")
                                        .px(px(14.))
                                        .py(px(6.))
                                        .rounded(px(6.))
                                        .bg(c(t.bg_hover))
                                        .text_size(px(self.ui_fs()))
                                        .text_color(c(t.text))
                                        .child("取消")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.overlays.confirm = None;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    div()
                                        .id("confirm-ok")
                                        .px(px(14.))
                                        .py(px(6.))
                                        .rounded(px(6.))
                                        .bg(c(0xc93a32))
                                        .text_size(px(self.ui_fs()))
                                        .text_color(c(0xffffff))
                                        .child(confirm.confirm_label.clone())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.run_confirm(cx);
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Eight-dot spinner for the background index build; phase
    /// advances with wall time, repainted by the 120ms poll loop.
    pub(crate) fn index_spinner(&self) -> Div {
        let t = self.theme();
        let phase = self
            .sidebar
            .index_spin_start
            .map(|at| (at.elapsed().as_millis() / 100) as usize % 8)
            .unwrap_or(0);
        let mut spinner = div().relative().size(px(14.)).flex_none();
        for i in 0..8 {
            let angle = i as f32 * std::f32::consts::TAU / 8.;
            let x = 5.75 + 4.75 * angle.cos();
            let y = 5.75 + 4.75 * angle.sin();
            let behind = (phase + 8 - i) % 8;
            let opacity = 1. - behind as f32 * 0.11;
            spinner = spinner.child(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .size(px(2.5))
                    .rounded_full()
                    .bg(c(t.accent))
                    .opacity(opacity),
            );
        }
        spinner
    }

    pub(crate) fn render_status_bar(&self, cx: &mut Context<Self>) -> Div {
        let words = self
            .active_rel()
            .and_then(|rel| {
                self.edit
                    .editors
                    .get(&(self.space.focused_leaf, rel.clone()))
                    .map(|e| vault::word_count(&e.text))
                    .or_else(|| self.core.index.note(&rel).map(|n| n.word_count))
            })
            .unwrap_or(0);
        let mut bar = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .px(px(12.))
            .h(px(26.))
            .flex_none()
            .bg(c(self.theme().bg_primary_alt))
            .border_t_1()
            .border_color(c(self.theme().border))
            .text_size(px(12.))
            .text_color(c(self.theme().text_muted))
            .when(!self.core.index.ready, |d| d.child(self.index_spinner()))
            .child(div().child(if self.core.index.ready {
                format!("{} 篇笔记", self.core.index.len())
            } else {
                format!("{} 篇笔记 · 索引构建中…", self.core.index.len())
            }));
        bar = bar.child(div().flex_1());
        let when_ctx = self.when_context();
        for item in self
            .core
            .registry
            .status
            .clone()
            .into_iter()
            .filter(|item| self.when_visible(item.when.as_deref(), &when_ctx))
        {
            let text = self
                .plugins
                .plugin_status
                .get(&item.plugin_id)
                .cloned()
                .unwrap_or_else(|| item.text.clone());
            let mut el = div()
                .id(format!("status-{}", item.plugin_id))
                .flex()
                .items_center()
                .gap(px(5.))
                .child(text);
            if let Some(action) = item.action.clone() {
                el = el
                    .cursor_pointer()
                    .hover(|d| d.text_color(c(self.theme().text)))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.run_action(action.clone(), cx)),
                    );
            }
            bar = bar.child(el);
        }
        let cursor_count = self
            .active_rel()
            .and_then(|rel| self.edit.editors.get(&(self.space.focused_leaf, rel)))
            .map(|e| e.cursor_heads().len())
            .unwrap_or(1);
        if cursor_count > 1 {
            bar = bar.child(
                div()
                    .text_color(c(self.theme().accent))
                    .child(format!("{cursor_count} 个光标 · Esc 取消")),
            );
        }
        bar.child(div().child(format!("{words} 字")))
            .child(div().child({
                let dirty = self
                    .active_rel()
                    .and_then(|rel| self.edit.editors.get(&(self.space.focused_leaf, rel)))
                    .map(|e| e.dirty)
                    .unwrap_or(false);
                let truncated = self
                    .active_rel()
                    .and_then(|rel| self.core.index.note(&rel))
                    .map(|n| n.truncated)
                    .unwrap_or(false);
                if truncated {
                    "大文件 · 仅元数据索引".to_string()
                } else {
                    match self.mode_of(self.space.focused_leaf) {
                        EditorMode::Reading => "阅读模式".to_string(),
                        EditorMode::LivePreview if dirty => "实时预览 · 未保存".to_string(),
                        EditorMode::LivePreview => "实时预览".to_string(),
                        EditorMode::Source if dirty => "源码模式 · 未保存".to_string(),
                        EditorMode::Source => "源码模式".to_string(),
                    }
                }
            }))
    }
}

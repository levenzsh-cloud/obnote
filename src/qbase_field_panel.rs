//! Feishu-style field editor popover for 多维表: name, type
//! picker (all engine types, grouped), type-specific config
//! (select options with color/reorder, number/date formats,
//! formula with field references, lookup/link targets, default,
//! description, unique key), duplicate/delete. The draft lives
//! in `QBaseState::field_edit` and is only written on 确定;
//! cancelling (Esc / scrim / 取消) leaves the file untouched.

use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight, MouseButton, SharedString};

use crate::icons::icon;
use crate::qbase::table_model::{DateFmt, FieldGroup, FieldType, NumberStyle, Rollup};
use crate::qbase_ui::{field_icon, QBaseFieldEdit, QBaseFieldFocus, QBaseOptDrag, SELECT_COLORS};
use crate::*;

impl AppView {
    /// One text input row of the field editor.
    fn field_panel_input(
        &self,
        rel: &str,
        id: &str,
        value: &str,
        placeholder: &str,
        focus: QBaseFieldFocus,
        active: bool,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let rel_c = rel.to_string();
        let shown = if value.is_empty() {
            placeholder.to_string()
        } else if active && !selected {
            format!("{value}▏")
        } else {
            value.to_string()
        };
        div()
            .id(SharedString::from(format!("qbase-fe-{id}-{rel}")))
            .flex_1()
            .min_w(px(0.))
            .px(px(9.))
            .py(px(6.))
            .rounded(px(6.))
            .border_1()
            .border_color(c(if active { t.accent } else { t.border }))
            .bg(c(if selected { t.bg_active } else { t.bg_primary }))
            .text_size(px(13.))
            .text_color(c(if value.is_empty() {
                t.text_faint
            } else {
                t.text
            }))
            .overflow_hidden()
            .whitespace_nowrap()
            .child(shown)
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.set_active_input(ActiveInput::BaseCell);
                if let Some(s) = this.data.qbase_states.get_mut(&rel_c) {
                    if let Some(fe) = &mut s.field_edit {
                        fe.focus = focus;
                        if focus != QBaseFieldFocus::Name {
                            fe.name_selected = false;
                        }
                    }
                }
                cx.notify();
            }))
            .into_any_element()
    }

    fn field_panel_label(&self, text: &str) -> AnyElement {
        let t = self.theme();
        div()
            .pt(px(10.))
            .pb(px(5.))
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(c(t.text_muted))
            .child(text.to_string())
            .into_any_element()
    }

    /// Small toggle/chip button.
    fn field_panel_chip(
        &self,
        rel: &str,
        id: String,
        label: String,
        active: bool,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut QBaseFieldEdit) + 'static,
    ) -> AnyElement {
        let t = self.theme();
        let rel_c = rel.to_string();
        div()
            .id(SharedString::from(id))
            .px(px(8.))
            .py(px(3.))
            .rounded(px(6.))
            .border_1()
            .border_color(c(if active { t.accent } else { t.border }))
            .bg(c(if active { t.bg_active } else { t.bg_primary }))
            .text_size(px(12.5))
            .text_color(c(t.text))
            .hover(|s| s.border_color(c(t.accent)))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if let Some(s) = this.data.qbase_states.get_mut(&rel_c) {
                    if let Some(fe) = &mut s.field_edit {
                        on_click(fe);
                    }
                }
                cx.notify();
            }))
            .into_any_element()
    }

    pub fn render_qbase_field_editor(
        &mut self,
        win_w: f32,
        win_h: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (rel, fe) = self
            .data
            .qbase_states
            .iter()
            .find_map(|(r, s)| s.field_edit.clone().map(|fe| (r.clone(), fe)))?;
        let t = self.theme();
        let state = self.data.qbase_states.get(&rel)?;
        let doc = state.doc.as_ref()?;
        let table = doc.base.table(fe.tid)?;
        let is_primary = fe
            .fid
            .map(|fid| table.fields.first().map(|f| f.id) == Some(fid))
            .unwrap_or(false);
        let orig_ty = fe.fid.and_then(|fid| table.field(fid).map(|f| f.ty));
        let other_fields: Vec<(u64, String, FieldType)> = table
            .fields
            .iter()
            .filter(|f| Some(f.id) != fe.fid)
            .map(|f| (f.id, f.name.clone(), f.ty))
            .collect();
        let tables: Vec<(u64, String)> = doc
            .base
            .tables
            .iter()
            .map(|tb| (tb.id, tb.name.clone()))
            .collect();
        let draft = &fe.draft;
        let ty = draft.ty;

        let mut panel = div()
            .id(SharedString::from(format!("qbase-field-panel-{rel}")))
            .absolute()
            .left(px(fe.x.clamp(8., (win_w - 348.).max(8.))))
            .top(px((fe.y + 6.).clamp(8., (win_h - 620.).max(8.))))
            .w(px(332.))
            .max_h(px((win_h - 24.).max(200.)))
            .overflow_y_scroll()
            .occlude()
            .flex()
            .flex_col()
            .px(px(14.))
            .pb(px(14.))
            .rounded(px(10.))
            .bg(c(t.modal_bg))
            .border_1()
            .border_color(c(t.modal_border))
            .shadow_lg()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            );

        // Title row.
        let rel_close = rel.clone();
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .pt(px(12.))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(t.text))
                        .child(if fe.fid.is_some() {
                            "编辑字段"
                        } else {
                            "新建字段"
                        }),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("qbase-fe-close-{rel}")))
                        .p(px(4.))
                        .rounded(px(5.))
                        .hover(|s| s.bg(c(t.bg_hover)))
                        .child(icon("x", 14., c(t.text_muted)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(s) = this.data.qbase_states.get_mut(&rel_close) {
                                s.field_edit = None;
                            }
                            cx.notify();
                        })),
                ),
        );

        // Name.
        panel = panel.child(self.field_panel_label("字段名称"));
        panel = panel.child(div().flex().child(self.field_panel_input(
            &rel,
            "name",
            &draft.name,
            "输入字段名称",
            QBaseFieldFocus::Name,
            fe.focus == QBaseFieldFocus::Name,
            fe.name_selected,
            cx,
        )));

        // Type selector.
        panel = panel.child(self.field_panel_label("字段类型"));
        let rel_ty = rel.clone();
        panel = panel.child(
            div()
                .id(SharedString::from(format!("qbase-fe-type-{rel}")))
                .flex()
                .items_center()
                .gap(px(7.))
                .px(px(9.))
                .py(px(6.))
                .rounded(px(6.))
                .border_1()
                .border_color(c(if fe.type_open { t.accent } else { t.border }))
                .bg(c(t.bg_primary))
                .hover(|s| s.border_color(c(t.accent)))
                .child(icon(field_icon(ty), 14., c(t.text_muted)))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(13.))
                        .text_color(c(t.text))
                        .child(ty.label()),
                )
                .child(icon(
                    if fe.type_open {
                        "chevron-up"
                    } else {
                        "chevron-down"
                    },
                    13.,
                    c(t.text_faint),
                ))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if let Some(s) = this.data.qbase_states.get_mut(&rel_ty) {
                        if let Some(fe) = &mut s.field_edit {
                            fe.type_open = !fe.type_open;
                        }
                    }
                    cx.notify();
                })),
        );
        if is_primary {
            panel = panel.child(
                div()
                    .pt(px(4.))
                    .text_size(px(11.5))
                    .text_color(c(t.text_faint))
                    .child("主字段只能是可作标题的类型"),
            );
        }
        if fe.type_open {
            let mut list = div()
                .mt(px(6.))
                .flex()
                .flex_col()
                .rounded(px(8.))
                .border_1()
                .border_color(c(t.border))
                .bg(c(t.bg_primary))
                .py(px(4.));
            for group in [
                FieldGroup::General,
                FieldGroup::Business,
                FieldGroup::Advanced,
            ] {
                list = list.child(
                    div()
                        .px(px(10.))
                        .pt(px(6.))
                        .pb(px(2.))
                        .text_size(px(11.))
                        .text_color(c(t.text_faint))
                        .child(group.label()),
                );
                for cand in FieldType::ALL
                    .iter()
                    .copied()
                    .filter(|c| c.group() == group)
                {
                    let allowed = !is_primary
                        || cand.textual()
                        || matches!(
                            cand,
                            FieldType::Number
                                | FieldType::Date
                                | FieldType::Formula
                                | FieldType::AutoNumber
                                | FieldType::Currency
                        );
                    let rel_c = rel.clone();
                    let active = cand == ty;
                    list = list.child(
                        div()
                            .id(SharedString::from(format!(
                                "qbase-fe-ty-{}-{rel}",
                                cand.key()
                            )))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(10.))
                            .py(px(5.))
                            .when(active, |d| d.bg(c(t.bg_active)))
                            .when(allowed, |d| d.hover(|s| s.bg(c(t.bg_hover))))
                            .child(icon(
                                field_icon(cand),
                                14.,
                                c(if allowed { t.text_muted } else { t.text_faint }),
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(13.))
                                    .text_color(c(if allowed { t.text } else { t.text_faint }))
                                    .child(cand.label()),
                            )
                            .when(active, |d| d.child(icon("check", 13., c(t.accent))))
                            .when(allowed, |d| {
                                d.on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(s) = this.data.qbase_states.get_mut(&rel_c) {
                                        if let Some(fe) = &mut s.field_edit {
                                            fe.draft.ty = cand;
                                            fe.type_open = false;
                                            // Seed options when
                                            // switching into a select.
                                            if cand.select() && fe.draft.opts.options.is_empty() {
                                                fe.draft.opts.options = ["选项 1", "选项 2"]
                                                    .iter()
                                                    .enumerate()
                                                    .map(|(i, n)| {
                                                        crate::qbase::table_model::SelectOption {
                                                            id: 0,
                                                            name: n.to_string(),
                                                            color: i as u8,
                                                        }
                                                    })
                                                    .collect();
                                            }
                                            if cand == FieldType::Formula
                                                && fe.draft.opts.formula.is_empty()
                                            {
                                                fe.draft.opts.formula = "1 + 1".into();
                                            }
                                        }
                                    }
                                    cx.notify();
                                }))
                            }),
                    );
                }
            }
            panel = panel.child(list);
        }
        if let Some(orig) = orig_ty {
            if orig != ty {
                panel = panel.child(
                    div()
                        .mt(px(8.))
                        .px(px(9.))
                        .py(px(7.))
                        .rounded(px(6.))
                        .bg(rgb(0xd29922).opacity(0.14))
                        .text_size(px(12.))
                        .text_color(c(t.text))
                        .child(format!(
                            "类型将从「{}」改为「{}」：已有数据按新类型转换（数字/日期/选项尽量保留，无法解析的变为空），确定后可用撤销恢复。",
                            orig.label(),
                            ty.label()
                        )),
                );
            }
        }

        // Type-specific config.
        panel = self.field_panel_type_config(panel, &rel, &fe, &other_fields, &tables, cx);

        // Default value (not for computed types).
        if !ty.computed() {
            panel = panel.child(self.field_panel_label("默认值"));
            panel = panel.child(div().flex().child(self.field_panel_input(
                &rel,
                "default",
                &draft.opts.default,
                "新建记录时的默认值（可空）",
                QBaseFieldFocus::Default,
                fe.focus == QBaseFieldFocus::Default,
                false,
                cx,
            )));
        }
        // Description.
        panel = panel.child(self.field_panel_label("描述"));
        panel = panel.child(div().flex().child(self.field_panel_input(
            &rel,
            "desc",
            &draft.desc,
            "字段说明（可空）",
            QBaseFieldFocus::Desc,
            fe.focus == QBaseFieldFocus::Desc,
            false,
            cx,
        )));
        // Unique key.
        if ty.keyable() {
            let rel_u = rel.clone();
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .pt(px(12.))
                    .child(icon(
                        if draft.opts.unique {
                            "square-check"
                        } else {
                            "square"
                        },
                        15.,
                        c(if draft.opts.unique {
                            t.accent
                        } else {
                            t.text_faint
                        }),
                    ))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(c(t.text))
                            .child("设为唯一键"),
                    )
                    .id(SharedString::from(format!("qbase-fe-unique-{rel}")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(s) = this.data.qbase_states.get_mut(&rel_u) {
                            if let Some(fe) = &mut s.field_edit {
                                fe.draft.opts.unique = !fe.draft.opts.unique;
                            }
                        }
                        cx.notify();
                    })),
            );
        }

        // Footer: duplicate/delete left, cancel/confirm right.
        let mut footer = div().flex().items_center().gap(px(8.)).pt(px(16.));
        if let Some(fid) = fe.fid {
            let rel_dup = rel.clone();
            footer = footer.child(
                div()
                    .id(SharedString::from(format!("qbase-fe-dup-{rel}")))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(6.))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .child(icon("copy", 13., c(t.text_muted)))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(c(t.text_muted))
                            .child("复制字段"),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(s) = this.data.qbase_states.get_mut(&rel_dup) {
                            let tid = s.field_edit.as_ref().map(|fe| fe.tid);
                            if let (Some(doc), Some(tid)) = (&mut s.doc, tid) {
                                doc.duplicate_field(tid, fid);
                            }
                            s.field_edit = None;
                        }
                        this.qbase_save(&rel_dup);
                        cx.notify();
                    })),
            );
            if !is_primary {
                let rel_del = rel.clone();
                footer = footer.child(
                    div()
                        .id(SharedString::from(format!("qbase-fe-del-{rel}")))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .px(px(8.))
                        .py(px(5.))
                        .rounded(px(6.))
                        .hover(|s| s.bg(rgb(0xe5534b).opacity(0.12)))
                        .child(icon("trash", 13., c(0xe5534b)))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(c(0xe5534b))
                                .child("删除字段"),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(s) = this.data.qbase_states.get_mut(&rel_del) {
                                let tid = s.field_edit.as_ref().map(|fe| fe.tid);
                                if let (Some(doc), Some(tid)) = (&mut s.doc, tid) {
                                    doc.remove_field(tid, fid);
                                }
                                s.field_edit = None;
                            }
                            this.qbase_save(&rel_del);
                            cx.notify();
                        })),
                );
            }
        }
        let rel_cancel = rel.clone();
        let rel_ok = rel.clone();
        footer = footer
            .child(div().flex_1())
            .child(
                div()
                    .id(SharedString::from(format!("qbase-fe-cancel-{rel}")))
                    .px(px(14.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(c(t.border))
                    .text_size(px(13.))
                    .text_color(c(t.text))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .child("取消")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(s) = this.data.qbase_states.get_mut(&rel_cancel) {
                            s.field_edit = None;
                        }
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id(SharedString::from(format!("qbase-fe-ok-{rel}")))
                    .px(px(14.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .bg(c(t.accent))
                    .text_size(px(13.))
                    .text_color(c(0xffffff))
                    .hover(|s| s.bg(c(t.accent_deep)))
                    .child("确定")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.qbase_field_edit_confirm(&rel_ok);
                        cx.notify();
                    })),
            );
        panel = panel.child(footer);

        let rel_scrim = rel.clone();
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        if let Some(s) = this.data.qbase_states.get_mut(&rel_scrim) {
                            s.field_edit = None;
                        }
                        cx.notify();
                    }),
                )
                .child(panel)
                .into_any_element(),
        )
    }

    /// Type-specific section of the field editor.
    fn field_panel_type_config(
        &mut self,
        mut panel: gpui::Stateful<gpui::Div>,
        rel: &str,
        fe: &QBaseFieldEdit,
        other_fields: &[(u64, String, FieldType)],
        tables: &[(u64, String)],
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let t = self.theme();
        let draft = &fe.draft;
        let ty = draft.ty;
        match ty {
            FieldType::SingleSelect | FieldType::MultiSelect | FieldType::Person => {
                panel = panel.child(self.field_panel_label("选项（拖动排序，点色点换色）"));
                let (ghost_bg, ghost_border, ghost_text, ghost_accent) =
                    (t.modal_bg, t.modal_border, t.text, t.accent_deep);
                for (i, o) in draft.opts.options.iter().enumerate() {
                    let rel_color = rel.to_string();
                    let rel_del = rel.to_string();
                    let rel_drop = rel.to_string();
                    let rel_drag = rel.to_string();
                    panel = panel.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .py(px(2.))
                            .child(
                                div()
                                    .id(SharedString::from(format!("qbase-fe-opt-grip-{i}-{rel}")))
                                    .cursor_grab()
                                    .child(icon("grip-vertical", 13., c(t.text_faint)))
                                    .on_drag(
                                        QBaseOptDrag {
                                            rel: rel_drag,
                                            index: i,
                                            label: o.name.clone(),
                                        },
                                        move |drag, _offset, _window, cx| {
                                            cx.new(|_| {
                                                crate::qbase_ui::QBaseCardGhost::new(
                                                    drag.label.clone(),
                                                    ghost_bg,
                                                    ghost_border,
                                                    ghost_text,
                                                    ghost_accent,
                                                )
                                            })
                                        },
                                    ),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("qbase-fe-opt-color-{i}-{rel}")))
                                    .size(px(16.))
                                    .rounded_full()
                                    .flex_none()
                                    .bg(c(SELECT_COLORS[(o.color % 10) as usize]))
                                    .hover(|s| s.opacity(0.8))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(s) = this.data.qbase_states.get_mut(&rel_color)
                                        {
                                            if let Some(fe) = &mut s.field_edit {
                                                if let Some(o) = fe.draft.opts.options.get_mut(i) {
                                                    o.color = (o.color + 1) % 10;
                                                }
                                            }
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(self.field_panel_input(
                                rel,
                                &format!("opt-{i}"),
                                &o.name,
                                "选项名称",
                                QBaseFieldFocus::OptionName(i),
                                fe.focus == QBaseFieldFocus::OptionName(i),
                                false,
                                cx,
                            ))
                            .child(
                                div()
                                    .id(SharedString::from(format!("qbase-fe-opt-del-{i}-{rel}")))
                                    .p(px(3.))
                                    .rounded(px(4.))
                                    .hover(|s| s.bg(c(t.bg_hover)))
                                    .child(icon("x", 13., c(t.text_faint)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(s) = this.data.qbase_states.get_mut(&rel_del) {
                                            if let Some(fe) = &mut s.field_edit {
                                                if i < fe.draft.opts.options.len() {
                                                    fe.draft.opts.options.remove(i);
                                                }
                                            }
                                        }
                                        cx.notify();
                                    })),
                            )
                            .on_drop::<QBaseOptDrag>(cx.listener(
                                move |this, drag: &QBaseOptDrag, _, cx| {
                                    if drag.rel != rel_drop || drag.index == i {
                                        return;
                                    }
                                    if let Some(s) = this.data.qbase_states.get_mut(&rel_drop) {
                                        if let Some(fe) = &mut s.field_edit {
                                            if drag.index < fe.draft.opts.options.len()
                                                && i < fe.draft.opts.options.len()
                                            {
                                                let moved =
                                                    fe.draft.opts.options.remove(drag.index);
                                                fe.draft.opts.options.insert(i, moved);
                                            }
                                        }
                                    }
                                    cx.notify();
                                },
                            )),
                    );
                }
                panel = panel.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .py(px(2.))
                        .child(icon("plus", 13., c(t.text_faint)))
                        .child(self.field_panel_input(
                            rel,
                            "opt-new",
                            &fe.new_option,
                            "添加选项，回车确认",
                            QBaseFieldFocus::NewOption,
                            fe.focus == QBaseFieldFocus::NewOption,
                            false,
                            cx,
                        )),
                );
            }
            FieldType::Number | FieldType::Currency | FieldType::Progress => {
                panel = panel.child(self.field_panel_label("小数位数"));
                let mut row = div().flex().flex_wrap().gap(px(6.));
                for (label, prec) in [
                    ("自动", None),
                    ("0", Some(0u8)),
                    ("1", Some(1)),
                    ("2", Some(2)),
                    ("3", Some(3)),
                    ("4", Some(4)),
                ] {
                    row = row.child(self.field_panel_chip(
                        rel,
                        format!("qbase-fe-prec-{label}-{rel}"),
                        label.into(),
                        draft.opts.precision == prec,
                        cx,
                        move |fe| fe.draft.opts.precision = prec,
                    ));
                }
                panel = panel.child(row);
                if ty == FieldType::Number {
                    panel = panel.child(self.field_panel_label("数字格式"));
                    let mut row = div().flex().gap(px(6.));
                    for (label, style) in [
                        ("普通", NumberStyle::Plain),
                        ("千分位", NumberStyle::Thousands),
                        ("百分比", NumberStyle::Percent),
                    ] {
                        row = row.child(self.field_panel_chip(
                            rel,
                            format!("qbase-fe-style-{label}-{rel}"),
                            label.into(),
                            draft.opts.style == style,
                            cx,
                            move |fe| fe.draft.opts.style = style,
                        ));
                    }
                    panel = panel.child(row);
                }
                if ty == FieldType::Currency {
                    panel = panel.child(self.field_panel_label("货币符号"));
                    panel = panel.child(div().flex().child(self.field_panel_input(
                        rel,
                        "currency",
                        &draft.opts.currency,
                        "¥",
                        QBaseFieldFocus::Currency,
                        fe.focus == QBaseFieldFocus::Currency,
                        false,
                        cx,
                    )));
                }
            }
            FieldType::Rating => {
                panel = panel.child(self.field_panel_label("星数"));
                let mut row = div().flex().gap(px(6.));
                for n in [3u8, 5, 10] {
                    row = row.child(self.field_panel_chip(
                        rel,
                        format!("qbase-fe-stars-{n}-{rel}"),
                        format!("{n} 星"),
                        draft.stars() == n,
                        cx,
                        move |fe| fe.draft.opts.max = n,
                    ));
                }
                panel = panel.child(row);
            }
            FieldType::Date => {
                panel = panel.child(self.field_panel_label("日期格式"));
                let mut row = div().flex().flex_wrap().gap(px(6.));
                for fmt in DateFmt::ALL {
                    let fmt = *fmt;
                    row = row.child(self.field_panel_chip(
                        rel,
                        format!("qbase-fe-datefmt-{}-{rel}", fmt.sample()),
                        fmt.sample().into(),
                        draft.opts.date == fmt,
                        cx,
                        move |fe| fe.draft.opts.date = fmt,
                    ));
                }
                panel = panel.child(row);
                panel = panel.child(div().flex().gap(px(6.)).pt(px(8.)).child(
                    self.field_panel_chip(
                        rel,
                        format!("qbase-fe-time-{rel}"),
                        if draft.opts.time {
                            "显示时间 ✓".into()
                        } else {
                            "显示时间".into()
                        },
                        draft.opts.time,
                        cx,
                        |fe| fe.draft.opts.time = !fe.draft.opts.time,
                    ),
                ));
            }
            FieldType::Formula => {
                panel = panel.child(self.field_panel_label("公式"));
                panel = panel.child(div().flex().child(self.field_panel_input(
                    rel,
                    "formula",
                    &draft.opts.formula,
                    "如：工时 / 8",
                    QBaseFieldFocus::Formula,
                    fe.focus == QBaseFieldFocus::Formula,
                    false,
                    cx,
                )));
                if !other_fields.is_empty() {
                    panel = panel.child(self.field_panel_label("插入字段引用"));
                    let mut row = div().flex().flex_wrap().gap(px(6.));
                    for (_, name, _) in other_fields {
                        let name2 = name.clone();
                        row = row.child(self.field_panel_chip(
                            rel,
                            format!("qbase-fe-fref-{name}-{rel}"),
                            name.clone(),
                            false,
                            cx,
                            move |fe| {
                                if !fe.draft.opts.formula.is_empty()
                                    && !fe.draft.opts.formula.ends_with(' ')
                                {
                                    fe.draft.opts.formula.push(' ');
                                }
                                fe.draft.opts.formula.push_str(&name2);
                                fe.focus = QBaseFieldFocus::Formula;
                            },
                        ));
                    }
                    panel = panel.child(row);
                }
            }
            FieldType::Lookup => {
                let link_fields: Vec<(u64, String)> = other_fields
                    .iter()
                    .filter(|(_, _, t)| *t == FieldType::Link)
                    .map(|(id, n, _)| (*id, n.clone()))
                    .collect();
                panel = panel.child(self.field_panel_label("通过关联字段"));
                if link_fields.is_empty() {
                    panel = panel.child(
                        div()
                            .text_size(px(12.5))
                            .text_color(c(t.text_faint))
                            .child("先建一个「关联」字段，查找引用通过它取值"),
                    );
                } else {
                    let mut row = div().flex().flex_wrap().gap(px(6.));
                    for (fid, name) in &link_fields {
                        let fid = *fid;
                        row = row.child(self.field_panel_chip(
                            rel,
                            format!("qbase-fe-via-{fid}-{rel}"),
                            name.clone(),
                            draft.opts.via == Some(fid),
                            cx,
                            move |fe| fe.draft.opts.via = Some(fid),
                        ));
                    }
                    panel = panel.child(row);
                    panel = panel.child(self.field_panel_label("引用目标字段"));
                    let mut row = div().flex().flex_wrap().gap(px(6.));
                    for (fid, name, _) in other_fields {
                        let fid = *fid;
                        row = row.child(self.field_panel_chip(
                            rel,
                            format!("qbase-fe-target-{fid}-{rel}"),
                            name.clone(),
                            draft.opts.target == Some(fid),
                            cx,
                            move |fe| fe.draft.opts.target = Some(fid),
                        ));
                    }
                    panel = panel.child(row);
                    panel = panel.child(self.field_panel_label("汇总方式"));
                    let mut row = div().flex().flex_wrap().gap(px(6.));
                    for r in Rollup::ALL {
                        let r = *r;
                        row = row.child(self.field_panel_chip(
                            rel,
                            format!("qbase-fe-rollup-{}-{rel}", r.label()),
                            r.label().into(),
                            draft.opts.rollup == r,
                            cx,
                            move |fe| fe.draft.opts.rollup = r,
                        ));
                    }
                    panel = panel.child(row);
                }
            }
            FieldType::Link => {
                panel = panel.child(self.field_panel_label("关联到表"));
                let mut row = div().flex().flex_wrap().gap(px(6.));
                for (tid, name) in tables {
                    let tid = *tid;
                    row = row.child(self.field_panel_chip(
                        rel,
                        format!("qbase-fe-link-{tid}-{rel}"),
                        name.clone(),
                        draft.opts.link_table == Some(tid),
                        cx,
                        move |fe| fe.draft.opts.link_table = Some(tid),
                    ));
                }
                panel = panel.child(row);
                panel = panel.child(div().flex().gap(px(6.)).pt(px(8.)).child(
                    self.field_panel_chip(
                        rel,
                        format!("qbase-fe-single-{rel}"),
                        if draft.opts.single {
                            "只关联一条 ✓".into()
                        } else {
                            "只关联一条".into()
                        },
                        draft.opts.single,
                        cx,
                        |fe| fe.draft.opts.single = !fe.draft.opts.single,
                    ),
                ));
            }
            FieldType::AutoNumber => {
                panel = panel.child(self.field_panel_label("编号前缀"));
                panel = panel.child(div().flex().child(self.field_panel_input(
                    rel,
                    "prefix",
                    &draft.opts.prefix,
                    "如：NO-",
                    QBaseFieldFocus::Prefix,
                    fe.focus == QBaseFieldFocus::Prefix,
                    false,
                    cx,
                )));
            }
            FieldType::Attachment => {
                panel = panel.child(
                    div()
                        .pt(px(10.))
                        .text_size(px(12.5))
                        .text_color(c(t.text_faint))
                        .child("点击附件单元格可添加/删除/排序附件（首图为画廊封面）；文件存附件目录，删除只移除引用"),
                );
            }
            FieldType::Note => {
                panel = panel.child(
                    div()
                        .pt(px(10.))
                        .text_size(px(12.5))
                        .text_color(c(t.text_faint))
                        .child("笔记单元格指向库中一篇笔记，互链在后续刀"),
                );
            }
            _ => {}
        }
        panel
    }
}

//! 富文档评论面板 + 公式源码编辑浮层。
//!
//! 评论数据与锚点在核心（`qdoc::comments` + `Core::add_comment`
//! 等，DocxXML `<comments>`/`<span comment-ids>` 往返保真）；
//! 这里只做 UI：右侧面板列表/回复/解决/删除、失锚保留显示、
//! 新评论/回复草稿输入（打字经 qdoc_type 截流，不进文档）。

use gpui::{div, prelude::*, px, AnyElement, MouseButton, MouseDownEvent, SharedString};

use crate::icons::icon;
use crate::qdoc::comments::{anchored, spans, system_author};
use crate::qdoc::editor::core::{Pos, Selection};
use crate::qdoc::model::{BlockId, RichText};
use crate::*;

fn fmt_time(ms: u64) -> String {
    // 本地时区偏移未知时以 UTC 日期显示（与 iso 同源计算）。
    let iso = crate::qdoc::comments::iso(ms);
    format!("{} {}", &iso[..10], &iso[11..16])
}

impl AppView {
    /// 打开新评论草稿：锚点 = 当前选区（块菜单先把选区设到整块）。
    pub(crate) fn qdoc_comment_start(&mut self, rel: &str) {
        if let Some(s) = self.data.qdoc_states.get_mut(rel) {
            s.comment_panel = true;
            s.comment_draft = Some(String::new());
            s.reply_draft = None;
        }
    }

    /// 块菜单「评论」：选区设为整块后开草稿（整块锚点由核心判定）。
    pub(crate) fn qdoc_comment_start_block(&mut self, rel: &str, block: BlockId) {
        if let Some(s) = self.data.qdoc_states.get_mut(rel) {
            if let Some(core) = &mut s.core {
                let len = core.len_of(block);
                core.sel = Selection {
                    anchor: Pos::new(block, 0),
                    head: Pos::new(block, len),
                };
                if core.comment_targets().is_empty() {
                    // 空块/无文本块：整块评论走全文锚点兜底时仍开草稿，
                    // 提交时 add_comment 失败则转 page comment。
                    core.sel = Selection::caret(Pos::new(block, 0));
                }
            }
        }
        self.qdoc_comment_start(rel);
    }

    pub(crate) fn qdoc_comment_submit(&mut self, rel: &str) {
        let draft = self
            .data
            .qdoc_states
            .get_mut(rel)
            .and_then(|s| s.comment_draft.take());
        let Some(text) = draft.filter(|t| !t.trim().is_empty()) else {
            return;
        };
        let author = system_author();
        let mut new_id = None;
        if let Some(core) = self
            .data
            .qdoc_states
            .get_mut(rel)
            .and_then(|s| s.core.as_mut())
        {
            new_id = core
                .add_comment(&author, RichText::plain(&text))
                .or_else(|| Some(core.add_page_comment(&author, RichText::plain(&text))));
        }
        if let Some(s) = self.data.qdoc_states.get_mut(rel) {
            s.comment_focus = new_id;
            s.comment_panel = true;
        }
        self.qdoc_save(rel);
    }

    pub(crate) fn qdoc_reply_submit(&mut self, rel: &str) {
        let draft = self
            .data
            .qdoc_states
            .get_mut(rel)
            .and_then(|s| s.reply_draft.take());
        let Some((id, text)) = draft.filter(|(_, t)| !t.trim().is_empty()) else {
            return;
        };
        if let Some(core) = self
            .data
            .qdoc_states
            .get_mut(rel)
            .and_then(|s| s.core.as_mut())
        {
            core.reply_comment(&id, &system_author(), RichText::plain(&text));
        }
        self.qdoc_save(rel);
    }

    pub(crate) fn qdoc_equation_submit(&mut self, rel: &str) {
        let edit = self
            .data
            .qdoc_states
            .get_mut(rel)
            .and_then(|s| s.equation_edit.take());
        let Some((block, offset, src)) = edit else {
            return;
        };
        if let Some(core) = self
            .data
            .qdoc_states
            .get_mut(rel)
            .and_then(|s| s.core.as_mut())
        {
            core.set_equation_source(Pos::new(block, offset), src.trim());
        }
        self.qdoc_save(rel);
    }

    /// 评论面板（右侧浮层）：未解决在前，失锚串保留并标注。
    pub(crate) fn qdoc_comment_panel(
        &mut self,
        rel: &str,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let (threads, anchored_ids, focus, draft, reply_draft) = {
            let Some(s) = self.data.qdoc_states.get(rel) else {
                return div().into_any_element();
            };
            let Some(core) = &s.core else {
                return div().into_any_element();
            };
            (
                core.doc.comments.clone(),
                anchored(&core.doc),
                s.comment_focus.clone(),
                s.comment_draft.clone(),
                s.reply_draft.clone(),
            )
        };
        let rel_close = rel.to_string();
        let panel = div()
            .id(SharedString::from(format!("qdoc-comments-{rel}")))
            .absolute()
            .right(px(12.))
            .top(px(12.))
            .bottom(px(12.))
            .w(px(320.))
            .occlude()
            .rounded(px(12.))
            .border_1()
            .border_color(c(t.modal_border))
            .bg(c(t.modal_bg))
            .shadow_lg()
            .flex()
            .flex_col()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(14.))
                    .py(px(10.))
                    .border_b_1()
                    .border_color(c(t.border))
                    .child(icon("message-square", 15., c(t.text_muted)))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(13.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(t.text))
                            .child(format!("评论（{}）", threads.len())),
                    )
                    .child(
                        div()
                            .id("qdoc-comments-close")
                            .w(px(24.))
                            .h(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(t.bg_hover)))
                            .child(icon("x", 14., c(t.text_muted)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(s) = this.data.qdoc_states.get_mut(&rel_close) {
                                    s.comment_panel = false;
                                    s.comment_draft = None;
                                    s.reply_draft = None;
                                }
                                cx.notify();
                            })),
                    ),
            );
        let mut list = div()
            .id(SharedString::from(format!("qdoc-comments-list-{rel}")))
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(12.));
        if let Some(text) = &draft {
            let rel_submit = rel.to_string();
            let rel_cancel = rel.to_string();
            list = list.child(
                div()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(c(t.accent))
                    .p(px(10.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(div().text_size(px(13.)).text_color(c(t.text)).child(
                        if text.is_empty() {
                            "输入评论，Enter 发送，Esc 取消▏".to_string()
                        } else {
                            format!("{text}▏")
                        },
                    ))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(
                                div()
                                    .id("qdoc-comment-send")
                                    .px(px(10.))
                                    .py(px(4.))
                                    .rounded(px(6.))
                                    .bg(c(t.accent_deep))
                                    .text_size(px(12.5))
                                    .text_color(c(0xffffff))
                                    .cursor_pointer()
                                    .child("发送")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.qdoc_comment_submit(&rel_submit);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("qdoc-comment-cancel")
                                    .px(px(10.))
                                    .py(px(4.))
                                    .rounded(px(6.))
                                    .text_size(px(12.5))
                                    .text_color(c(t.text_muted))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(t.bg_hover)))
                                    .child("取消")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(s) = this.data.qdoc_states.get_mut(&rel_cancel)
                                        {
                                            s.comment_draft = None;
                                        }
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }
        if threads.is_empty() && draft.is_none() {
            list = list.child(
                div()
                    .text_size(px(13.))
                    .text_color(c(t.text_muted))
                    .child("暂无评论。选中文字后点浮动工具栏的评论按钮，或在块菜单里添加。"),
            );
        }
        // 未解决在前、已解决在后，各自按最近活动倒序。
        let mut ordered: Vec<_> = threads.iter().collect();
        ordered.sort_by_key(|th| (th.solved.is_some(), std::cmp::Reverse(th.touched())));
        for th in ordered {
            let lost = !th.whole && !anchored_ids.contains(&th.id);
            let focused = focus.as_deref() == Some(th.id.as_str());
            let id = th.id.clone();
            let rel_card = rel.to_string();
            let mut card = div()
                .id(SharedString::from(format!("qdoc-thread-{id}")))
                .rounded(px(8.))
                .border_1()
                .border_color(c(if focused { t.accent } else { t.border }))
                .p(px(10.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .when(th.solved.is_some(), |d| d.opacity(0.65))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.qdoc_comment_locate(&rel_card, &id);
                    cx.notify();
                }));
            if th.whole {
                card = card.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(c(t.text_faint))
                        .child("全文评论"),
                );
            } else if !th.quote.is_empty() {
                card = card.child(
                    div()
                        .border_l_2()
                        .border_color(c(t.accent))
                        .pl(px(8.))
                        .text_size(px(12.5))
                        .text_color(c(t.text_muted))
                        .child(th.quote.chars().take(80).collect::<String>()),
                );
            }
            if lost {
                card = card.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(c(0xd29922))
                        .child("锚点已失效（原文已删除），评论保留"),
                );
            }
            for r in &th.replies {
                card = card.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(c(t.text))
                                        .child(r.author.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(c(t.text_faint))
                                        .child(fmt_time(r.at)),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(c(t.text))
                                .child(r.text.plain_text()),
                        ),
                );
            }
            // 操作行：回复 / 解决·重开 / 删除
            let solved = th.solved.is_some();
            let rel_reply = rel.to_string();
            let id_reply = th.id.clone();
            let rel_solve = rel.to_string();
            let id_solve = th.id.clone();
            let rel_del = rel.to_string();
            let id_del = th.id.clone();
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .pt(px(2.))
                    .child(
                        div()
                            .id(SharedString::from(format!("qdoc-reply-btn-{}", th.id)))
                            .text_size(px(12.))
                            .text_color(c(t.accent))
                            .cursor_pointer()
                            .child("回复")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(s) = this.data.qdoc_states.get_mut(&rel_reply) {
                                    s.reply_draft = Some((id_reply.clone(), String::new()));
                                    s.comment_draft = None;
                                    s.comment_focus = Some(id_reply.clone());
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("qdoc-solve-btn-{}", th.id)))
                            .flex()
                            .items_center()
                            .gap(px(3.))
                            .text_size(px(12.))
                            .text_color(c(t.text_muted))
                            .cursor_pointer()
                            .child(icon("check", 12., c(t.text_muted)))
                            .child(if solved { "重新打开" } else { "解决" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(core) = this
                                    .data
                                    .qdoc_states
                                    .get_mut(&rel_solve)
                                    .and_then(|s| s.core.as_mut())
                                {
                                    if solved {
                                        core.solve_comment(&id_solve, None);
                                    } else {
                                        core.solve_comment(&id_solve, Some(&system_author()));
                                    }
                                }
                                this.qdoc_save(&rel_solve);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("qdoc-del-btn-{}", th.id)))
                            .flex()
                            .items_center()
                            .gap(px(3.))
                            .text_size(px(12.))
                            .text_color(c(0xe5534b))
                            .cursor_pointer()
                            .child(icon("trash", 12., c(0xe5534b)))
                            .child("删除")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(core) = this
                                    .data
                                    .qdoc_states
                                    .get_mut(&rel_del)
                                    .and_then(|s| s.core.as_mut())
                                {
                                    core.delete_comment(&id_del);
                                }
                                this.qdoc_save(&rel_del);
                                cx.notify();
                            })),
                    ),
            );
            if let Some((rid, text)) = &reply_draft {
                if rid == &th.id {
                    let rel_send = rel.to_string();
                    card = card.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(c(t.accent))
                            .px(px(8.))
                            .py(px(6.))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(13.))
                                    .text_color(c(t.text))
                                    .child(if text.is_empty() {
                                        "输入回复，Enter 发送▏".to_string()
                                    } else {
                                        format!("{text}▏")
                                    }),
                            )
                            .child(
                                div()
                                    .id("qdoc-reply-send")
                                    .text_size(px(12.5))
                                    .text_color(c(t.accent))
                                    .cursor_pointer()
                                    .child("发送")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.qdoc_reply_submit(&rel_send);
                                        cx.notify();
                                    })),
                            ),
                    );
                }
            }
            list = list.child(card);
        }
        panel.child(list).into_any_element()
    }

    /// 点评论卡/块旁标记：聚焦串并把选区移到锚点（失锚只聚焦）。
    pub(crate) fn qdoc_comment_locate(&mut self, rel: &str, id: &str) {
        let span = self
            .data
            .qdoc_states
            .get(rel)
            .and_then(|s| s.core.as_ref())
            .and_then(|core| spans(&core.doc).into_iter().find(|sp| sp.id == id));
        if let Some(s) = self.data.qdoc_states.get_mut(rel) {
            s.comment_panel = true;
            s.comment_focus = Some(id.to_string());
            if let (Some(sp), Some(core)) = (span, &mut s.core) {
                let (a, b) = match sp.range {
                    Some(r) => (r.start, r.end),
                    None => (0, core.len_of(sp.block)),
                };
                core.sel = Selection {
                    anchor: Pos::new(sp.block, a),
                    head: Pos::new(sp.block, b),
                };
                s.pending_jump = Some(sp.block);
            }
        }
    }

    /// 公式源码编辑浮层：源码输入 + 实时渲染预览，Enter 确认。
    pub(crate) fn qdoc_equation_editor(
        &mut self,
        rel: &str,
        x: f32,
        y: f32,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let draft = self
            .data
            .qdoc_states
            .get(rel)
            .and_then(|s| s.equation_edit.as_ref().map(|(_, _, d)| d.clone()))
            .unwrap_or_default();
        let rel_ok = rel.to_string();
        let rel_cancel = rel.to_string();
        div()
            .id(SharedString::from(format!("qdoc-equation-editor-{rel}")))
            .absolute()
            .left(px(x.max(8.)))
            .top(px(y.max(8.)))
            .w(px(380.))
            .occlude()
            .rounded(px(10.))
            .border_1()
            .border_color(c(t.modal_border))
            .bg(c(t.modal_bg))
            .shadow_lg()
            .p(px(12.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(c(t.text_faint))
                    .child("LaTeX 公式（Enter 确认，Esc 取消）"),
            )
            .child(
                div()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(c(t.accent))
                    .px(px(8.))
                    .py(px(6.))
                    .text_size(px(13.))
                    .text_color(c(t.text))
                    .child(if draft.is_empty() {
                        "如 \\frac{a}{b}▏".to_string()
                    } else {
                        format!("{draft}▏")
                    }),
            )
            .child(
                div()
                    .flex()
                    .justify_center()
                    .py(px(6.))
                    .child(crate::latex::element(&draft, 19., t.text)),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("qdoc-equation-ok")
                            .px(px(12.))
                            .py(px(4.))
                            .rounded(px(6.))
                            .bg(c(t.accent_deep))
                            .text_size(px(12.5))
                            .text_color(c(0xffffff))
                            .cursor_pointer()
                            .child("确定")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.qdoc_equation_submit(&rel_ok);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("qdoc-equation-cancel")
                            .px(px(12.))
                            .py(px(4.))
                            .rounded(px(6.))
                            .text_size(px(12.5))
                            .text_color(c(t.text_muted))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(t.bg_hover)))
                            .child("取消")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(s) = this.data.qdoc_states.get_mut(&rel_cancel) {
                                    s.equation_edit = None;
                                }
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }
}

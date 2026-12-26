//! 多维表画廊视图：卡片网格（封面图 + 标题 + 展示字段），
//! 封面字段/卡片大小/封面比例存视图 `_views` 配置；工具栏
//! 筛选/排序/搜索经 `query::gallery` 生效；点卡片开记录详情
//! 抽屉（字段行内编辑复用单元格编辑路径）。嵌入文档按视图
//! 类型渲染同一画廊（compact）。docs/qbase.md。

use gpui::{div, img, prelude::*, px, AnyElement, Context, FontWeight, MouseButton, SharedString};

use crate::icons::icon;
use crate::qbase::table::{field, query};
use crate::qbase::table_model::{Field, FieldType, RecId, TableId, Value, View, ViewKind};
use crate::qbase_ui::{editable, field_icon};
use crate::*;

/// Card width by the view's `card_size` ("" = m).
pub(crate) fn gallery_card_w(size: &str, compact: bool) -> f32 {
    match (size, compact) {
        ("s", false) => 200.,
        ("l", false) => 340.,
        ("s", true) => 168.,
        ("l", true) => 280.,
        (_, true) => 220.,
        _ => 264.,
    }
}

/// Cover height for a card width by the view's `cover_ratio` ("" = 16:9).
pub(crate) fn gallery_cover_h(card_w: f32, ratio: &str) -> f32 {
    let r = match ratio {
        "4:3" => 4. / 3.,
        "1:1" => 1.,
        "3:4" => 3. / 4.,
        _ => 16. / 9.,
    };
    (card_w / r).round()
}

/// Resolve a cover source to a vault file: relative to the table's
/// folder first (Note-field convention), then vault-relative.
/// Remote URLs and missing files resolve to None (placeholder;
/// covers never auto-download).
pub(crate) fn gallery_cover_path(
    root: &std::path::Path,
    table_rel: &str,
    source: &str,
) -> Option<std::path::PathBuf> {
    if source.contains("://") {
        return None;
    }
    let folder = table_rel.rsplit_once('/').map_or("", |(d, _)| d);
    if let Some(rel) = crate::qbase::paths::resolve_href(folder, source) {
        let p = root.join(&rel);
        if p.is_file() {
            return Some(p);
        }
    }
    let p = root.join(source);
    p.is_file().then_some(p)
}

impl AppView {
    pub(crate) fn qbase_gallery(
        &mut self,
        rel: &str,
        table_idx: usize,
        view: &View,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let Some(state) = self.data.qbase_states.get(rel) else {
            return div().into_any_element();
        };
        let Some(doc) = &state.doc else {
            return div().into_any_element();
        };
        let Some(table) = doc.base.tables.get(table_idx) else {
            return div().into_any_element();
        };
        let tid = table.id;
        let vid = view.id;
        let search = state.search.clone();
        let editing = state.editing.clone();
        let detail_rec = state.gallery_detail;
        let records = query::gallery(&doc.base, table, view, &search);
        let primary = table.fields.first().cloned();
        let cover_field = view
            .opts
            .cover
            .and_then(|fid| table.field(fid))
            .or_else(|| table.fields.iter().find(|f| f.ty == FieldType::Attachment))
            .cloned();
        // Card field lines: visible, non-primary, non-cover, max 4 shown.
        let card_fields: Vec<Field> = table
            .ordered_fields(view)
            .into_iter()
            .filter(|f| Some(f.id) != primary.as_ref().map(|p| p.id))
            .filter(|f| Some(f.id) != cover_field.as_ref().map(|c| c.id))
            .filter(|f| !view.opts.hidden.contains(&f.id))
            .take(8)
            .cloned()
            .collect();
        let card_w = gallery_card_w(&view.opts.card_size, compact);
        let cover_h = gallery_cover_h(card_w, &view.opts.cover_ratio);
        let root_dir = self.core.index.root.clone();

        // Header strip: cover field / card size / cover ratio.
        let seg = |label: &'static str,
                   id: String,
                   active: bool,
                   rel_s: String,
                   apply: fn(&mut View)|
         -> AnyElement {
            div()
                .id(SharedString::from(id))
                .px(px(8.))
                .py(px(3.))
                .rounded(px(6.))
                .text_size(px(12.))
                .text_color(c(if active { t.text } else { t.text_muted }))
                .when(active, |d| d.bg(c(t.bg_active)))
                .hover(|s| s.bg(c(t.bg_hover)))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.qbase_focus_table(&rel_s, tid);
                    if let Some(s) = this.data.qbase_states.get_mut(&rel_s) {
                        if let Some(doc) = &mut s.doc {
                            doc.edit_view(tid, vid, apply);
                        }
                    }
                    this.qbase_save(&rel_s);
                    cx.notify();
                }))
                .into_any_element()
        };
        let rel_head = rel.to_string();
        let cover_label = cover_field
            .as_ref()
            .map(|f| f.name.clone())
            .unwrap_or_else(|| "无附件字段".to_string());
        let mut head = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .px(px(14.))
            .py(px(6.))
            .flex_none()
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(c(t.text_faint))
                    .child("封面"),
            )
            .child(
                div()
                    .id(SharedString::from(format!("qbase-gallery-cover-{rel}")))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .bg(c(t.bg_secondary))
                    .border_1()
                    .border_color(c(t.border))
                    .text_size(px(12.5))
                    .text_color(c(t.text))
                    .hover(|s| s.border_color(c(t.accent)))
                    .child(icon("image", 13., c(t.text_muted)))
                    .child(cover_label)
                    .child(icon("chevron-down", 12., c(t.text_faint)))
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                        this.qbase_focus_table(&rel_head, tid);
                        let pos = event.position();
                        this.qbase_view_field_menu(
                            rel_head.clone(),
                            vid,
                            "cover",
                            f32::from(pos.x),
                            f32::from(pos.y),
                        );
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(c(t.text_faint))
                    .child("卡片"),
            );
        for (key, label) in [("s", "小"), ("m", "中"), ("l", "大")] {
            let active =
                view.opts.card_size == key || (key == "m" && view.opts.card_size.is_empty());
            head = head.child(seg(
                label,
                format!("qbase-gallery-size-{rel}-{key}"),
                active,
                rel.to_string(),
                match key {
                    "s" => |v: &mut View| v.opts.card_size = "s".into(),
                    "l" => |v: &mut View| v.opts.card_size = "l".into(),
                    _ => |v: &mut View| v.opts.card_size = "m".into(),
                },
            ));
        }
        head = head.child(
            div()
                .text_size(px(12.))
                .text_color(c(t.text_faint))
                .child("比例"),
        );
        for key in ["16:9", "4:3", "1:1", "3:4"] {
            let active =
                view.opts.cover_ratio == key || (key == "16:9" && view.opts.cover_ratio.is_empty());
            head = head.child(seg(
                key,
                format!("qbase-gallery-ratio-{rel}-{key}"),
                active,
                rel.to_string(),
                match key {
                    "4:3" => |v: &mut View| v.opts.cover_ratio = "4:3".into(),
                    "1:1" => |v: &mut View| v.opts.cover_ratio = "1:1".into(),
                    "3:4" => |v: &mut View| v.opts.cover_ratio = "3:4".into(),
                    _ => |v: &mut View| v.opts.cover_ratio = "16:9".into(),
                },
            ));
        }
        let rel_new_head = rel.to_string();
        head = head
            .child(div().flex_1())
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(c(t.text_faint))
                    .child(format!("{} 条", records.len())),
            )
            .child(
                div()
                    .id(SharedString::from(format!("qbase-gallery-new-{rel}")))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .text_size(px(12.5))
                    .text_color(c(t.text))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .child(icon("plus", 14., c(t.text_muted)))
                    .child("新建记录")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.qbase_gallery_new(&rel_new_head, tid);
                        cx.notify();
                    })),
            );

        // Card grid.
        let mut grid = div()
            .id(SharedString::from(format!("qbase-gallery-{rel}")))
            .flex_1()
            .min_h(px(0.))
            .min_w(px(0.))
            .overflow_y_scroll()
            .flex()
            .flex_wrap()
            .items_start()
            .content_start()
            .gap(px(14.))
            .p(px(14.))
            .bg(c(t.bg_primary_alt));
        if records.is_empty() {
            grid = grid.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .px(px(6.))
                    .py(px(18.))
                    .child(div().text_size(px(13.5)).text_color(c(t.text_muted)).child(
                        if search.trim().is_empty() {
                            "还没有记录"
                        } else {
                            "没有符合筛选/搜索的记录"
                        },
                    ))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(c(t.text_faint))
                            .child("点右上「新建记录」添加，封面取附件字段的第一张图片。"),
                    ),
            );
        }
        for &ri in &records {
            let rec = &table.records[ri];
            let title = primary
                .as_ref()
                .map(|p| field::display_in(&doc.base, p, rec.get(p.id)))
                .unwrap_or_default();
            let title = if title.trim().is_empty() {
                "（无标题）".to_string()
            } else {
                title
            };
            let cover_src = query::cover_source(table, view, rec);
            let cover_path = cover_src
                .as_deref()
                .and_then(|src| gallery_cover_path(&root_dir, rel, src));
            let selected = detail_rec == Some(rec.id);
            let mut card = div()
                .id(SharedString::from(format!("qbase-gcard-{rel}-{}", rec.id)))
                .w(px(card_w))
                .flex_none()
                .flex()
                .flex_col()
                .rounded(px(10.))
                .bg(c(t.bg_primary))
                .border_1()
                .border_color(c(if selected { t.accent } else { t.border }))
                .overflow_hidden()
                .cursor_pointer()
                .hover(|s| s.border_color(c(t.accent)));
            // Cover: image, or an elegant placeholder (initial + icon).
            card = card.child(match cover_path {
                Some(path) => img(path)
                    .w(px(card_w))
                    .h(px(cover_h))
                    .object_fit(gpui::ObjectFit::Cover)
                    .into_any_element(),
                None => {
                    let initial: String = title.chars().take(1).collect();
                    div()
                        .w(px(card_w))
                        .h(px(cover_h))
                        .bg(c(t.bg_secondary))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_size(px(30.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(t.text_faint))
                                .child(initial),
                        )
                        .child(icon("image", 16., c(t.text_faint)))
                        .into_any_element()
                }
            });
            let mut body = div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .px(px(12.))
                .py(px(10.))
                .child(
                    div()
                        .text_size(px(self.ui_fs()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(c(t.text))
                        .child(title.clone()),
                );
            let mut shown = 0;
            for f in &card_fields {
                if shown >= 4 {
                    break;
                }
                let v = rec.get(f.id);
                if v.is_empty() {
                    continue;
                }
                shown += 1;
                let text = field::display_in(&doc.base, f, v);
                body = body.child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .text_size(px(11.5))
                        .child(
                            div()
                                .flex_none()
                                .text_color(c(t.text_faint))
                                .child(f.name.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_color(c(t.text_muted))
                                .child(text),
                        ),
                );
            }
            card = card.child(body);
            let rec_id = rec.id;
            let rel_card = rel.to_string();
            card = card.on_click(cx.listener(move |this, _, _, cx| {
                this.qbase_commit_edit(&rel_card);
                this.qbase_focus_table(&rel_card, tid);
                if let Some(s) = this.data.qbase_states.get_mut(&rel_card) {
                    s.gallery_detail = Some(rec_id);
                }
                cx.notify();
            }));
            grid = grid.child(card);
        }
        // Dashed new-record card at the end of the grid.
        let rel_new_card = rel.to_string();
        grid = grid.child(
            div()
                .id(SharedString::from(format!("qbase-gcard-new-{rel}")))
                .w(px(card_w))
                .h(px(cover_h + 52.))
                .flex_none()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .rounded(px(10.))
                .border_1()
                .border_color(c(t.border))
                .text_size(px(12.5))
                .text_color(c(t.text_muted))
                .hover(|s| s.border_color(c(t.accent)).text_color(c(t.text)))
                .child(icon("plus", 18., c(t.text_faint)))
                .child("新建记录")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.qbase_gallery_new(&rel_new_card, tid);
                    cx.notify();
                })),
        );

        let mut root = div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .child(head)
            .child({
                let mut row = div().flex_1().min_h(px(0.)).flex().child(grid);
                if let Some(rec_id) = detail_rec {
                    if let Some(detail) =
                        self.qbase_gallery_detail(rel, table_idx, rec_id, &editing, compact, cx)
                    {
                        row = row.child(detail);
                    }
                }
                row
            });
        let _ = &mut root;
        root.into_any_element()
    }

    /// New record from the gallery: create, open its detail drawer,
    /// and put the title straight into inline edit.
    fn qbase_gallery_new(&mut self, rel: &str, tid: TableId) {
        self.qbase_commit_edit(rel);
        self.qbase_focus_table(rel, tid);
        let mut new_rec = None;
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            if let Some(doc) = &mut s.doc {
                new_rec = doc.add_records(tid, None, 1, &[]).first().copied();
            }
        }
        self.qbase_save(rel);
        if let Some(rec) = new_rec {
            let primary = self
                .data
                .qbase_states
                .get(rel)
                .and_then(|s| s.doc.as_ref())
                .and_then(|doc| doc.base.table(tid))
                .and_then(|tb| tb.fields.first().map(|f| f.id));
            self.set_active_input(ActiveInput::BaseCell);
            if let Some(s) = self.data.qbase_states.get_mut(rel) {
                s.gallery_detail = Some(rec);
                if let Some(pid) = primary {
                    s.editing = Some((rec, pid, String::new()));
                }
            }
        }
    }

    /// Record detail drawer: cover, title, every field (click an
    /// editable value to edit inline; Enter commits, Esc cancels),
    /// open-in-grid and delete actions.
    fn qbase_gallery_detail(
        &mut self,
        rel: &str,
        table_idx: usize,
        rec_id: RecId,
        editing: &Option<(RecId, u64, String)>,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = self.theme();
        let state = self.data.qbase_states.get(rel)?;
        let doc = state.doc.as_ref()?;
        let table = doc.base.tables.get(table_idx)?;
        let tid = table.id;
        let rec = table.record(rec_id)?;
        let primary = table.fields.first().cloned();
        let title = primary
            .as_ref()
            .map(|p| field::display_in(&doc.base, p, rec.get(p.id)))
            .unwrap_or_default();
        let title = if title.trim().is_empty() {
            "（无标题）".to_string()
        } else {
            title
        };
        // Cover from the first attachment field (detail is view-agnostic).
        let cover_src = table
            .fields
            .iter()
            .find(|f| f.ty == FieldType::Attachment)
            .and_then(|f| match rec.get(f.id) {
                Value::Files(fs) => fs
                    .iter()
                    .find(|a| query::is_image_name(&a.name) || query::is_image_name(&a.path))
                    .map(|a| a.path.clone()),
                _ => None,
            });
        let cover_path = cover_src
            .as_deref()
            .and_then(|src| gallery_cover_path(&self.core.index.root, rel, src));
        let rel_close = rel.to_string();
        let mut panel = div()
            .id(SharedString::from(format!("qbase-gallery-detail-{rel}")))
            .w(px(if compact { 260. } else { 320. }))
            .flex_none()
            .min_h(px(0.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(14.))
            .bg(c(t.bg_primary))
            .border_l_1()
            .border_color(c(t.border))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text))
                            .child(title),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("qbase-gdetail-close-{rel}")))
                            .px(px(5.))
                            .py(px(3.))
                            .rounded(px(6.))
                            .hover(|s| s.bg(c(t.bg_hover)))
                            .child(icon("x", 14., c(t.text_muted)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.qbase_commit_edit(&rel_close);
                                if let Some(s) = this.data.qbase_states.get_mut(&rel_close) {
                                    s.gallery_detail = None;
                                }
                                cx.notify();
                            })),
                    ),
            );
        if let Some(path) = cover_path {
            panel = panel.child(
                div()
                    .flex_none()
                    .h(px(160.))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .child(
                        img(path)
                            .w(px(if compact { 232. } else { 292. }))
                            .h(px(160.))
                            .object_fit(gpui::ObjectFit::Cover),
                    ),
            );
        }
        for f in &table.fields {
            let fid = f.id;
            let v = rec.get(fid);
            let is_editing = editing
                .as_ref()
                .map(|(r, ef, _)| *r == rec_id && *ef == fid)
                .unwrap_or(false);
            let text = if is_editing {
                format!(
                    "{}▏",
                    editing
                        .as_ref()
                        .map(|(_, _, b)| b.clone())
                        .unwrap_or_default()
                )
            } else {
                let shown = field::display_in(&doc.base, f, v);
                if shown.is_empty() {
                    "—".to_string()
                } else {
                    shown
                }
            };
            let can_edit = editable(f.ty);
            let is_attach = f.ty == FieldType::Attachment;
            let text = if is_attach && !is_editing {
                match v {
                    Value::Files(fs) if !fs.is_empty() => {
                        format!("{} 个附件（点击管理，首图为封面）", fs.len())
                    }
                    _ => "+ 添加附件".to_string(),
                }
            } else {
                text
            };
            let edit_text = field::display_in(&doc.base, f, v);
            let rel_f = rel.to_string();
            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(icon(field_icon(f.ty), 11., c(t.text_faint)))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(c(t.text_faint))
                                    .child(f.name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "qbase-gdetail-{rel}-{rec_id}-{fid}"
                            )))
                            .px(px(8.))
                            .py(px(5.))
                            .rounded(px(6.))
                            .bg(c(t.bg_secondary))
                            .border_1()
                            .border_color(c(if is_editing { t.accent } else { t.border }))
                            .text_size(px(12.5))
                            .text_color(c(if v.is_empty() && !is_editing {
                                t.text_faint
                            } else {
                                t.text
                            }))
                            .when(can_edit, |d| {
                                d.cursor_pointer().hover(|s| s.border_color(c(t.accent)))
                            })
                            .child(text)
                            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                                if !can_edit {
                                    return;
                                }
                                if is_attach {
                                    let pos = event.position();
                                    this.qbase_open_attach(
                                        &rel_f,
                                        rec_id,
                                        fid,
                                        f32::from(pos.x),
                                        f32::from(pos.y),
                                    );
                                    cx.notify();
                                    return;
                                }
                                this.qbase_commit_edit(&rel_f);
                                this.qbase_focus_table(&rel_f, tid);
                                this.set_active_input(ActiveInput::BaseCell);
                                if let Some(s) = this.data.qbase_states.get_mut(&rel_f) {
                                    s.editing = Some((rec_id, fid, edit_text.clone()));
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
        let rel_grid = rel.to_string();
        let rel_del = rel.to_string();
        panel = panel
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(c(t.text_faint))
                    .child("点字段值行内编辑，Enter 确认、Esc 取消。"),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        div()
                            .id(SharedString::from(format!("qbase-gdetail-grid-{rel}")))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .px(px(9.))
                            .py(px(5.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(c(t.border))
                            .text_size(px(12.5))
                            .text_color(c(t.text))
                            .hover(|s| s.border_color(c(t.accent)))
                            .child(icon("table", 13., c(t.text_muted)))
                            .child("在表格中打开")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.qbase_commit_edit(&rel_grid);
                                this.qbase_focus_table(&rel_grid, tid);
                                if let Some(s) = this.data.qbase_states.get_mut(&rel_grid) {
                                    s.gallery_detail = None;
                                    if let Some(doc) = &s.doc {
                                        if let Some(tb) = doc.base.table(tid) {
                                            if let Some(gv) =
                                                tb.views.iter().find(|v| v.kind == ViewKind::Grid)
                                            {
                                                s.view_sel.insert(tid, gv.id);
                                            }
                                            if let Some(p) = tb.fields.first() {
                                                s.cell_sel = Some(crate::qbase_ui::QBaseCellSel {
                                                    fid: p.id,
                                                    recs: vec![rec_id],
                                                });
                                            }
                                        }
                                    }
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("qbase-gdetail-del-{rel}")))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .px(px(9.))
                            .py(px(5.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(c(t.border))
                            .text_size(px(12.5))
                            .text_color(c(0xe5534b))
                            .hover(|s| s.bg(c(t.bg_hover)))
                            .child(icon("trash", 13., c(0xe5534b)))
                            .child("删除记录")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|_, _: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                }),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.qbase_commit_edit(&rel_del);
                                this.qbase_focus_table(&rel_del, tid);
                                if let Some(s) = this.data.qbase_states.get_mut(&rel_del) {
                                    s.gallery_detail = None;
                                    if let Some(doc) = &mut s.doc {
                                        doc.remove_records(tid, &[rec_id]);
                                    }
                                }
                                this.qbase_save(&rel_del);
                                cx.notify();
                            })),
                    ),
            );
        Some(panel.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gallery_card_sizes_and_ratios() {
        assert_eq!(gallery_card_w("", false), 264.);
        assert_eq!(gallery_card_w("s", false), 200.);
        assert_eq!(gallery_card_w("l", true), 280.);
        assert_eq!(gallery_cover_h(264., ""), 149.);
        assert_eq!(gallery_cover_h(264., "1:1"), 264.);
        assert_eq!(gallery_cover_h(240., "3:4"), 320.);
        assert_eq!(gallery_cover_h(240., "bogus"), 135.);
    }

    #[test]
    fn gallery_cover_path_resolution() {
        let dir = std::env::temp_dir().join(format!("obnote-gallery-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("项目")).unwrap();
        std::fs::create_dir_all(dir.join("附件")).unwrap();
        std::fs::write(dir.join("附件/a.png"), b"x").unwrap();
        std::fs::write(dir.join("项目/b.png"), b"x").unwrap();
        // Relative to the table folder.
        assert_eq!(
            gallery_cover_path(&dir, "项目/表.sqlite", "../附件/a.png"),
            Some(dir.join("附件/a.png"))
        );
        assert_eq!(
            gallery_cover_path(&dir, "项目/表.sqlite", "b.png"),
            Some(dir.join("项目/b.png"))
        );
        // Vault-relative fallback.
        assert_eq!(
            gallery_cover_path(&dir, "项目/表.sqlite", "附件/a.png"),
            Some(dir.join("附件/a.png"))
        );
        // Missing / remote / escaping: placeholder.
        assert_eq!(gallery_cover_path(&dir, "项目/表.sqlite", "no.png"), None);
        assert_eq!(
            gallery_cover_path(&dir, "项目/表.sqlite", "https://x.y/a.png"),
            None
        );
        assert_eq!(
            gallery_cover_path(&dir, "项目/表.sqlite", "../../etc/a.png"),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

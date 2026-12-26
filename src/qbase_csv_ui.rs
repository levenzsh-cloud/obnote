//! 多维表 long tail: 列统计 (footer aggregates), CSV import/export,
//! 冻结列 (frozen leading columns). Engine support already existed
//! (`ViewOpts::stats` / `ViewOpts::frozen`, `table::csv` import/export,
//! `query::stat`); this module is the UI wiring: stats-cell menu,
//! freeze menu, 更多-menu CSV entries, and the import dialog
//! (preview + per-column mapping to existing fields / new fields /
//! skip, or a whole new table with inferred types).

use std::collections::HashMap;

use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight, SharedString};

use crate::icons::icon;
use crate::qbase::table::{csv, field, query};
use crate::qbase::table_model::{FieldType, Stat, Value};
use crate::*;

/// Where one CSV column lands on import into the current table.
#[derive(Clone, Debug, PartialEq)]
pub enum CsvTarget {
    Skip,
    Existing(u64),
    /// New field, type inferred from the column's cells.
    New,
}

/// CSV import dialog draft: parsed preview + column mapping.
/// Nothing is written until 导入 is clicked.
#[derive(Clone)]
pub struct QBaseCsvImport {
    pub file_name: String,
    pub text: String,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub mapping: Vec<CsvTarget>,
    /// true = create a new table (engine type inference);
    /// false = append rows to the current table via `mapping`.
    pub new_table: bool,
    pub error: Option<String>,
}

/// Separator sniffing mirroring the engine's CSV import.
fn csv_separator(text: &str) -> char {
    let line = text.lines().next().unwrap_or("");
    let count = |c: char| line.matches(c).count();
    if count('\t') > count(',').max(count(';')) {
        '\t'
    } else if count(';') > count(',') {
        ';'
    } else {
        ','
    }
}

/// Parse CSV text into (headers, data rows), dropping blank rows
/// and a UTF-8 BOM (Excel exports carry one).
pub fn csv_preview(text: &str) -> (Vec<String>, Vec<Vec<String>>) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rows = csv::parse(text, csv_separator(text));
    rows.retain(|r| r.iter().any(|c| !c.trim().is_empty()));
    if rows.is_empty() {
        return (vec![], vec![]);
    }
    let headers = rows.remove(0);
    (headers, rows)
}

/// Default mapping: a header matching an existing (non-computed)
/// field name lands there; anything else becomes a new field.
pub fn csv_default_mapping(headers: &[String], fields: &[(u64, String, bool)]) -> Vec<CsvTarget> {
    headers
        .iter()
        .map(|h| {
            fields
                .iter()
                .find(|(_, name, computed)| !computed && name.eq_ignore_ascii_case(h.trim()))
                .map(|(fid, _, _)| CsvTarget::Existing(*fid))
                .unwrap_or(CsvTarget::New)
        })
        .collect()
}

/// Export text for a view grid: UTF-8 BOM (Excel) + CSV.
pub fn csv_export_text(rows: &[Vec<String>]) -> String {
    format!("\u{feff}{}", csv::write(rows, ','))
}

impl AppView {
    /// 更多 menu entries are built in `qbase_more_menu`; the import
    /// action needs `cx` for the native picker, so `run_menu_action`
    /// intercepts it before `qbase_menu_action`.
    pub fn qbase_csv_import_open(&mut self, rel: &str, cx: &mut Context<Self>) {
        self.qbase_ensure(rel);
        let rel_owned = rel.to_string();
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择 CSV 文件".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(path) = paths.first() {
                    let path = path.clone();
                    let _ = this.update(cx, |this, cx| {
                        this.qbase_csv_import_load(&rel_owned, &path);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn qbase_csv_import_load(&mut self, rel: &str, path: &std::path::Path) {
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "导入.csv".into());
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) => {
                self.core.status_msg = format!("读取 CSV 失败：{e}");
                return;
            }
        };
        let (headers, rows) = csv_preview(&text);
        if headers.is_empty() {
            self.core.status_msg = "CSV 是空的，没有可导入的列".into();
            return;
        }
        let fields: Vec<(u64, String, bool)> = self
            .data
            .qbase_states
            .get(rel)
            .and_then(|s| s.doc.as_ref())
            .and_then(|doc| doc.base.tables.get(self.qbase_table_idx(rel)))
            .map(|t| {
                t.fields
                    .iter()
                    .map(|f| (f.id, f.name.clone(), f.ty.computed()))
                    .collect()
            })
            .unwrap_or_default();
        let mapping = csv_default_mapping(&headers, &fields);
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            s.csv_import = Some(QBaseCsvImport {
                file_name,
                text,
                headers,
                rows,
                mapping,
                new_table: false,
                error: None,
            });
        }
    }

    pub(crate) fn qbase_table_idx(&self, rel: &str) -> usize {
        self.data
            .qbase_states
            .get(rel)
            .map(|s| s.table_idx)
            .unwrap_or(0)
    }

    /// Screenshot staging: import dialog open with sample data.
    pub fn qbase_demo_csv(&mut self, rel: &str) {
        self.qbase_ensure(rel);
        let text = "项目,状态,工时,负责人\n官网改版,进行中,64,阿赵\n移动端适配,未开始,40,小李\n数据迁移,已完成,16,阿赵\n";
        let (headers, rows) = csv_preview(text);
        let fields: Vec<(u64, String, bool)> = self
            .data
            .qbase_states
            .get(rel)
            .and_then(|s| s.doc.as_ref())
            .and_then(|doc| doc.base.tables.first())
            .map(|t| {
                t.fields
                    .iter()
                    .map(|f| (f.id, f.name.clone(), f.ty.computed()))
                    .collect()
            })
            .unwrap_or_default();
        let mapping = csv_default_mapping(&headers, &fields);
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            s.csv_import = Some(QBaseCsvImport {
                file_name: "项目清单.csv".into(),
                text: text.into(),
                headers,
                rows,
                mapping,
                new_table: false,
                error: None,
            });
        }
    }

    fn qbase_csv_import_apply(&mut self, rel: &str) {
        let Some(tid) = self.qbase_table_id(rel) else {
            return;
        };
        let Some(draft) = self
            .data
            .qbase_states
            .get_mut(rel)
            .and_then(|s| s.csv_import.take())
        else {
            return;
        };
        let mut msg = String::new();
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            if let Some(doc) = &mut s.doc {
                if draft.new_table {
                    let name = draft
                        .file_name
                        .trim_end_matches(".csv")
                        .trim_end_matches(".tsv")
                        .to_string();
                    let table = csv::import(&mut doc.base, &name, &draft.text);
                    let rows = table.records.len();
                    let tname = table.name.clone();
                    doc.insert_table(table);
                    s.table_idx = doc.base.tables.len() - 1;
                    msg = format!("已导入 {rows} 行到新表「{tname}」");
                } else {
                    // Resolve mapping: create new fields first
                    // (type inferred per column).
                    let mut targets: Vec<Option<u64>> = Vec::new();
                    for (ci, target) in draft.mapping.iter().enumerate() {
                        match target {
                            CsvTarget::Skip => targets.push(None),
                            CsvTarget::Existing(fid) => targets.push(Some(*fid)),
                            CsvTarget::New => {
                                let ty = field::infer_type(
                                    draft
                                        .rows
                                        .iter()
                                        .filter_map(|r| r.get(ci))
                                        .map(String::as_str),
                                );
                                let ty =
                                    if matches!(ty, FieldType::SingleSelect | FieldType::Checkbox)
                                        && doc
                                            .base
                                            .table(tid)
                                            .map(|t| t.fields.is_empty())
                                            .unwrap_or(false)
                                    {
                                        FieldType::Text
                                    } else {
                                        ty
                                    };
                                let name = draft
                                    .headers
                                    .get(ci)
                                    .cloned()
                                    .unwrap_or_else(|| format!("字段{}", ci + 1));
                                targets.push(doc.add_field(
                                    tid,
                                    None,
                                    &name,
                                    ty,
                                    field::default_opts(ty),
                                ));
                            }
                        }
                    }
                    let recs = doc.add_records(tid, None, draft.rows.len(), &[]);
                    // Parse cells; select fields may gain options.
                    let mut cells: Vec<(u64, u64, Value)> = Vec::new();
                    let mut grown: Vec<crate::qbase::table_model::Field> = Vec::new();
                    if let Some(table) = doc.base.table(tid).cloned() {
                        let mut ids = doc.base.ids.clone();
                        for (ci, target) in targets.iter().enumerate() {
                            let Some(fid) = target else { continue };
                            let Some(mut f) = table.fields.iter().find(|f| f.id == *fid).cloned()
                            else {
                                continue;
                            };
                            let before = f.opts.options.len();
                            for (ri, row) in draft.rows.iter().enumerate() {
                                let cell = row.get(ci).map(String::as_str).unwrap_or("");
                                if cell.trim().is_empty() {
                                    continue;
                                }
                                let v = field::parse_new(&mut f, cell, &mut ids);
                                if v != Value::Empty {
                                    cells.push((recs[ri], *fid, v));
                                }
                            }
                            if f.opts.options.len() != before {
                                grown.push(f);
                            }
                        }
                        doc.base.ids = ids;
                    }
                    for f in grown {
                        doc.change_field(tid, f);
                    }
                    doc.set_cells_joined(tid, cells);
                    msg = format!("已导入 {} 行到当前表", draft.rows.len());
                }
            }
        }
        self.qbase_save(rel);
        if !msg.is_empty() {
            self.core.status_msg = msg;
        }
    }

    /// Export the current view (visible columns, filtered/sorted
    /// rows) to a CSV beside the .sqlite file, UTF-8 BOM for Excel.
    pub fn qbase_csv_export(&mut self, rel: &str) {
        self.qbase_ensure(rel);
        let Some(tid) = self.qbase_table_id(rel) else {
            return;
        };
        let out = {
            let Some(state) = self.data.qbase_states.get(rel) else {
                return;
            };
            let Some(doc) = &state.doc else { return };
            let Some(table) = doc.base.table(tid) else {
                return;
            };
            let Some(view) = Self::qbase_selected_view(state, table) else {
                return;
            };
            let result = query::run(&doc.base, table, view);
            let rows = csv::export(&doc.base, table, view, &result.records);
            (
                table.name.clone(),
                rows.len().saturating_sub(1),
                csv_export_text(&rows),
            )
        };
        let (tname, nrows, text) = out;
        let dir = rel.rsplit_once('/').map(|(d, _)| d.to_string());
        let stem = rel
            .rsplit('/')
            .next()
            .unwrap_or(rel)
            .trim_end_matches(".sqlite");
        let base_name = if stem == tname {
            stem.to_string()
        } else {
            format!("{stem}-{tname}")
        };
        let mut name = format!("{base_name}.csv");
        let mut n = 1;
        let rel_of = |name: &str| match &dir {
            Some(d) => format!("{d}/{name}"),
            None => name.to_string(),
        };
        while self.core.index.root.join(rel_of(&name)).exists() {
            n += 1;
            name = format!("{base_name}-{n}.csv");
        }
        let target = rel_of(&name);
        match vaultfs::atomic_write(&self.core.index.root, &target, text.as_bytes()) {
            Ok(()) => {
                self.core.status_msg = format!("已导出 {nrows} 行到 {target}");
            }
            Err(e) => self.core.status_msg = format!("导出 CSV 失败：{e}"),
        }
    }

    /// Stats-cell click: menu of aggregates for the field type.
    pub fn qbase_stat_menu(
        &mut self,
        rel: String,
        vid: u64,
        fid: u64,
        ty: FieldType,
        current: Option<Stat>,
        x: f32,
        y: f32,
    ) {
        use menu::MenuItem as M;
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        let mut items = vec![];
        a.insert(
            "stat-none".into(),
            MenuAction::QBaseStat {
                rel: rel.clone(),
                vid,
                fid,
                stat: None,
            },
        );
        items.push(
            M::new("stat-none", "不统计")
                .icon("x")
                .checked(current.is_none()),
        );
        for s in query::stats_for(ty) {
            let id = format!("stat-{s:?}");
            a.insert(
                id.clone(),
                MenuAction::QBaseStat {
                    rel: rel.clone(),
                    vid,
                    fid,
                    stat: Some(*s),
                },
            );
            items.push(
                M::new(&id, s.label())
                    .icon("sigma")
                    .checked(current == Some(*s)),
            );
        }
        self.open_menu(x, y, items, a);
    }

    /// Import dialog overlay (preview + mapping). Rendered from
    /// render_root like the field editor; scrim click / Esc cancels
    /// without writing anything.
    pub fn render_qbase_csv_import(
        &mut self,
        _win_w: f32,
        _win_h: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (rel, draft) = self
            .data
            .qbase_states
            .iter()
            .find_map(|(r, s)| s.csv_import.clone().map(|d| (r.clone(), d)))?;
        let t = self.theme();
        let fields: Vec<(u64, String, FieldType)> = self
            .data
            .qbase_states
            .get(&rel)
            .and_then(|s| s.doc.as_ref())
            .and_then(|doc| doc.base.tables.get(self.qbase_table_idx(&rel)))
            .map(|tb| {
                tb.fields
                    .iter()
                    .filter(|f| !f.ty.computed())
                    .map(|f| (f.id, f.name.clone(), f.ty))
                    .collect()
            })
            .unwrap_or_default();
        let rel_scrim = rel.clone();
        let rel_cancel = rel.clone();
        let rel_apply = rel.clone();
        let rel_mode = rel.clone();
        let chip = |label: String, active: bool| {
            div()
                .px(px(10.))
                .py(px(4.))
                .rounded(px(6.))
                .border_1()
                .border_color(c(if active { t.accent } else { t.border }))
                .bg(c(if active { t.bg_active } else { t.bg_primary }))
                .text_size(px(12.5))
                .text_color(c(t.text))
                .hover(|s| s.border_color(c(t.accent)))
                .child(label)
        };
        let mut body =
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .p(px(20.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon("upload", 18., c(t.accent)))
                        .child(
                            div()
                                .text_size(px(16.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(t.text))
                                .child(format!("导入 CSV · {}", draft.file_name)),
                        )
                        .child(div().flex_1())
                        .child(
                            div()
                                .id("qbase-csv-close")
                                .child(icon("x", 16., c(t.text_muted)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(s) = this.data.qbase_states.get_mut(&rel_cancel) {
                                        s.csv_import = None;
                                    }
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .id("qbase-csv-mode-cur")
                                .child(chip("导入到当前表".into(), !draft.new_table))
                                .on_click(cx.listener({
                                    let rel_mode = rel_mode.clone();
                                    move |this, _, _, cx| {
                                        if let Some(s) = this.data.qbase_states.get_mut(&rel_mode) {
                                            if let Some(d) = &mut s.csv_import {
                                                d.new_table = false;
                                            }
                                        }
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            div()
                                .id("qbase-csv-mode-new")
                                .child(chip("新建表（自动推断类型）".into(), draft.new_table))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(s) = this.data.qbase_states.get_mut(&rel_mode) {
                                        if let Some(d) = &mut s.csv_import {
                                            d.new_table = true;
                                        }
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(div().text_size(px(12.5)).text_color(c(t.text_muted)).child(
                            format!("{} 行 · {} 列", draft.rows.len(), draft.headers.len()),
                        )),
                );
        if let Some(err) = &draft.error {
            body = body.child(
                div()
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(6.))
                    .bg(rgb(0xe5534b).opacity(0.12))
                    .text_size(px(12.5))
                    .text_color(c(0xe5534b))
                    .child(err.clone()),
            );
        }
        // Preview: first 5 data rows.
        let mut preview = div()
            .flex()
            .flex_col()
            .rounded(px(8.))
            .border_1()
            .border_color(c(t.border))
            .overflow_hidden();
        let mut head = div().flex().bg(c(t.bg_secondary));
        for h in &draft.headers {
            head = head.child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .px(px(10.))
                    .py(px(6.))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(t.text))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(h.clone()),
            );
        }
        preview = preview.child(head);
        for row in draft.rows.iter().take(5) {
            let mut r = div().flex().border_t_1().border_color(c(t.border));
            for ci in 0..draft.headers.len() {
                r = r.child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .px(px(10.))
                        .py(px(5.))
                        .text_size(px(12.5))
                        .text_color(c(t.text_muted))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(row.get(ci).cloned().unwrap_or_default()),
                );
            }
            preview = preview.child(r);
        }
        body = body.child(preview);
        if !draft.new_table {
            body = body.child(
                div()
                    .text_size(px(12.5))
                    .text_color(c(t.text_muted))
                    .child("列映射（点击右侧切换：新建字段 → 现有字段 → 忽略）："),
            );
            let mut mapping = div().flex().flex_col().gap(px(4.));
            for (ci, header) in draft.headers.iter().enumerate() {
                let inferred = field::infer_type(
                    draft
                        .rows
                        .iter()
                        .filter_map(|r| r.get(ci))
                        .map(String::as_str),
                );
                let label = match draft.mapping.get(ci) {
                    Some(CsvTarget::Skip) => "忽略".to_string(),
                    Some(CsvTarget::New) => {
                        format!("新建字段 · {}", inferred.label())
                    }
                    Some(CsvTarget::Existing(fid)) => fields
                        .iter()
                        .find(|(id, _, _)| id == fid)
                        .map(|(_, name, ty)| format!("{name} · {}", ty.label()))
                        .unwrap_or_else(|| "现有字段".into()),
                    None => "新建字段".into(),
                };
                let rel_c = rel.clone();
                let fields_c = fields.clone();
                mapping = mapping.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(10.))
                        .py(px(5.))
                        .rounded(px(6.))
                        .bg(c(t.bg_secondary))
                        .child(
                            div()
                                .w(px(160.))
                                .flex_none()
                                .text_size(px(12.5))
                                .text_color(c(t.text))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(header.clone()),
                        )
                        .child(icon("arrow-right", 13., c(t.text_faint)))
                        .child(
                            div()
                                .id(SharedString::from(format!("qbase-csv-map-{rel}-{ci}")))
                                .px(px(9.))
                                .py(px(3.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(c(t.border))
                                .bg(c(t.bg_primary))
                                .text_size(px(12.5))
                                .text_color(c(t.text))
                                .hover(|s| s.border_color(c(t.accent)))
                                .child(label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(s) = this.data.qbase_states.get_mut(&rel_c) {
                                        if let Some(d) = &mut s.csv_import {
                                            if let Some(m) = d.mapping.get_mut(ci) {
                                                *m = match m {
                                                    CsvTarget::New => fields_c
                                                        .first()
                                                        .map(|(fid, _, _)| {
                                                            CsvTarget::Existing(*fid)
                                                        })
                                                        .unwrap_or(CsvTarget::Skip),
                                                    CsvTarget::Existing(fid) => {
                                                        let pos = fields_c
                                                            .iter()
                                                            .position(|(id, _, _)| id == fid);
                                                        match pos.and_then(|p| fields_c.get(p + 1))
                                                        {
                                                            Some((next, _, _)) => {
                                                                CsvTarget::Existing(*next)
                                                            }
                                                            None => CsvTarget::Skip,
                                                        }
                                                    }
                                                    CsvTarget::Skip => CsvTarget::New,
                                                };
                                            }
                                        }
                                    }
                                    cx.notify();
                                })),
                        ),
                );
            }
            body = body.child(mapping);
        }
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1())
                .child(
                    div()
                        .id("qbase-csv-cancel")
                        .px(px(14.))
                        .py(px(6.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(c(t.border))
                        .text_size(px(13.))
                        .text_color(c(t.text))
                        .hover(|s| s.bg(c(t.bg_hover)))
                        .child("取消")
                        .on_click(cx.listener({
                            let rel_cancel = rel.clone();
                            move |this, _, _, cx| {
                                if let Some(s) = this.data.qbase_states.get_mut(&rel_cancel) {
                                    s.csv_import = None;
                                }
                                cx.notify();
                            }
                        })),
                )
                .child(
                    div()
                        .id("qbase-csv-apply")
                        .px(px(14.))
                        .py(px(6.))
                        .rounded(px(6.))
                        .bg(c(t.accent))
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(0xffffff))
                        .hover(|s| s.opacity(0.9))
                        .child(format!("导入 {} 行", draft.rows.len()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.qbase_csv_import_apply(&rel_apply);
                            cx.notify();
                        })),
                ),
        );
        Some(
            div()
                .id("qbase-csv-scrim")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(0x000000).opacity(0.35))
                .occlude()
                .child(
                    div()
                        .id("qbase-csv-panel")
                        .w(px(720.))
                        .max_h(px(640.))
                        .overflow_y_scroll()
                        .rounded(px(12.))
                        .bg(c(t.modal_bg))
                        .border_1()
                        .border_color(c(t.modal_border))
                        .shadow_lg()
                        .occlude()
                        .child(body),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(s) = this.data.qbase_states.get_mut(&rel_scrim) {
                        s.csv_import = None;
                    }
                    cx.notify();
                })),
        )
        .map(|d| d.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_preview_bom_quotes_newlines() {
        let text =
            "\u{feff}名称,备注,数量\n\"甲,乙\",\"第一行\n第二行\",3\n丙,\"含\"\"引号\"\"\",5\n\n";
        let (headers, rows) = csv_preview(text);
        assert_eq!(headers, vec!["名称", "备注", "数量"]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][0], "甲,乙");
        assert_eq!(rows[0][1], "第一行\n第二行");
        assert_eq!(rows[1][1], "含\"引号\"");
    }

    #[test]
    fn csv_round_trip_chinese() {
        let rows = vec![
            vec!["项目".into(), "备注".into()],
            vec!["官网,改版".into(), "多行\n备注\"引\"".into()],
        ];
        let text = csv_export_text(&rows);
        assert!(text.starts_with('\u{feff}'));
        let (headers, data) = csv_preview(&text);
        assert_eq!(headers, rows[0]);
        assert_eq!(data, vec![rows[1].clone()]);
    }

    /// 列统计按筛选后可见行算；stats/frozen 存视图配置并随
    /// _views 落盘往返。
    #[test]
    fn stats_and_frozen_round_trip() {
        use crate::qbase::table::{query, sqlite, Doc};
        use crate::qbase::table_model::{Base, Cond, DateRef, FieldOpts, FilterOp, Stat};
        let mut doc = Doc::new(Base::blank_named(field::now(), "项目管理", "项目"));
        let tid = doc.base.tables[0].id;
        let hours = doc
            .add_field(tid, None, "工时", FieldType::Number, FieldOpts::default())
            .unwrap();
        let seeded: Vec<u64> = doc.base.tables[0].records.iter().map(|r| r.id).collect();
        doc.remove_records(tid, &seeded);
        for h in [64., 32., 8.] {
            let rec = doc.add_records(tid, None, 1, &[])[0];
            doc.set_cells(tid, vec![(rec, hours, Value::Number(h))]);
        }
        let vid = doc.base.tables[0].views[0].id;
        doc.edit_view(tid, vid, |v| {
            v.opts.frozen = 2;
            v.opts.stats.insert(hours, Stat::Sum);
            // 筛选 工时 > 10：统计只算可见的 64+32。
            v.opts.filter.conds = vec![Cond {
                field: hours,
                op: FilterOp::Gt,
                value: "10".into(),
                date: DateRef::default(),
            }];
        });
        let table = &doc.base.tables[0];
        let view = table.view(vid).unwrap();
        let result = query::run(&doc.base, table, view);
        assert_eq!(result.records.len(), 2);
        let f = table.field(hours).unwrap();
        assert_eq!(
            query::stat(&doc.base, table, f, &result.records, Stat::Sum),
            "96"
        );
        // 落盘往返：frozen/stats/filter 都在 _views 里。
        let dir =
            std::env::temp_dir().join(format!("obnote-qbase-longtail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("项目管理.sqlite");
        sqlite::create(&path, &doc.base).unwrap();
        let loaded = sqlite::load(&path).unwrap();
        let lv = &loaded.tables[0].views[0];
        assert_eq!(lv.opts.frozen, 2);
        assert_eq!(lv.opts.stats.get(&hours), Some(&Stat::Sum));
        assert_eq!(lv.opts.filter.conds.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn csv_default_mapping_matches_existing() {
        let headers = vec!["项目".into(), "新列".into(), "工时".into()];
        let fields = vec![
            (1u64, "项目".to_string(), false),
            (2u64, "工时".to_string(), false),
            (3u64, "公式列".to_string(), true),
        ];
        assert_eq!(
            csv_default_mapping(&headers, &fields),
            vec![
                CsvTarget::Existing(1),
                CsvTarget::New,
                CsvTarget::Existing(2)
            ]
        );
    }
}

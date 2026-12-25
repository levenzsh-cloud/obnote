//! 多维表 (.sqlite) UI: table grid over the ported Quiet engine
//! (`crate::qbase`). Second data source beside `.base` — row-is-a-record,
//! data lives in the .sqlite file; the two never convert or double-write.
//! This slice: table view + cell editing + add row/field. Board/calendar/
//! gantt/form views, Note-field backlinks and plugin data.query `source`
//! are later slices (see docs/qbase.md).

use std::collections::HashMap;

use gpui::{
    div, prelude::*, px, AnyElement, Context, FontWeight, MouseButton, MouseDownEvent, SharedString,
};

use crate::icons::icon;
use crate::qbase::table::{field, sqlite, Doc};
use crate::qbase::table_model::{Base, Field, FieldOpts, FieldType, RecId, TableId, Value};
use crate::*;

/// Per-file UI state for one open 多维表.
#[derive(Default)]
pub struct QBaseState {
    pub doc: Option<Doc>,
    /// File stamp at load/last save; a different stamp on render means
    /// an external edit — reload (unless a cell edit is in flight).
    pub stamp: Option<u64>,
    pub table_idx: usize,
    /// (record, field, buffer) inline cell edit.
    pub editing: Option<(RecId, u64, String)>,
    pub error: Option<String>,
}

const SELECT_COLORS: [u32; 10] = [
    0x8a8f98, 0xe5534b, 0xd29922, 0x3fb950, 0x2f81f7, 0xa882ff, 0xf778ba, 0x39c5cf, 0xdb6d28,
    0xbc8cff,
];

fn field_icon(ty: FieldType) -> &'static str {
    match ty {
        FieldType::Text => "type",
        FieldType::Number | FieldType::Currency | FieldType::Progress => "hash",
        FieldType::SingleSelect | FieldType::MultiSelect => "list-checks",
        FieldType::Date | FieldType::CreatedTime | FieldType::ModifiedTime => "calendar",
        FieldType::Checkbox => "square-check",
        FieldType::Formula | FieldType::Lookup => "sigma",
        FieldType::Link | FieldType::Note => "link",
        FieldType::Attachment => "paperclip",
        FieldType::Person => "user",
        FieldType::Url => "globe",
        _ => "type",
    }
}

fn editable(ty: FieldType) -> bool {
    !matches!(
        ty,
        FieldType::Formula
            | FieldType::Lookup
            | FieldType::AutoNumber
            | FieldType::CreatedTime
            | FieldType::ModifiedTime
            | FieldType::Link
            | FieldType::Note
            | FieldType::Attachment
    )
}

impl AppView {
    /// Load (or externally-changed reload) the doc for `rel`.
    fn qbase_ensure(&mut self, rel: &str) {
        let path = self.index.root.join(rel);
        let stamp = sqlite::stamp(&path);
        let state = self.qbase_states.entry(rel.to_string()).or_default();
        if state.doc.is_some() && state.stamp == stamp {
            return;
        }
        if state.doc.is_some() && state.editing.is_some() {
            return; // don't yank an in-flight edit; reload after commit
        }
        if !sqlite::is_table_file(&path) {
            state.doc = None;
            state.stamp = stamp;
            state.error = Some(
                "不是多维表文件（无 _meta 表或不是 SQLite）。普通 .sqlite 不在此打开。".into(),
            );
            return;
        }
        match sqlite::load(&path) {
            Ok(base) => {
                let doc = Doc::new(base);
                // Doc::new recalcs computed columns; persist if that
                // changed anything so the file matches what we show.
                state.doc = Some(doc);
                state.error = None;
                state.stamp = stamp;
                if state.table_idx >= state.doc.as_ref().map(|d| d.base.tables.len()).unwrap_or(0) {
                    state.table_idx = 0;
                }
                self.qbase_save(rel);
            }
            Err(e) => {
                state.doc = None;
                state.stamp = stamp;
                state.error = Some(format!("打开多维表失败：{e:#}"));
            }
        }
    }

    /// Persist dirty ops; update stamp so our own write isn't an
    /// "external change" on the next render/watcher tick.
    pub(crate) fn qbase_save(&mut self, rel: &str) {
        let path = self.index.root.join(rel);
        let Some(state) = self.qbase_states.get_mut(rel) else {
            return;
        };
        let Some(doc) = &mut state.doc else { return };
        if doc.dirty.is_clean() {
            return;
        }
        match sqlite::save(&path, &doc.base, &doc.dirty) {
            Ok(()) => {
                doc.dirty = Default::default();
                state.stamp = sqlite::stamp(&path);
                state.error = None;
            }
            Err(e) => state.error = Some(format!("保存多维表失败：{e:#}")),
        }
    }

    fn qbase_table_id(&self, rel: &str) -> Option<TableId> {
        let state = self.qbase_states.get(rel)?;
        let doc = state.doc.as_ref()?;
        doc.base.tables.get(state.table_idx).map(|t| t.id)
    }

    /// Point the shared per-file state at table `tid` — embedded
    /// grids (qdoc DataTable / .md embed) may show a different table
    /// than the leaf's tab, and cell-edit/menu actions resolve
    /// through `table_idx`, so interacting with an embed focuses
    /// its table first.
    fn qbase_focus_table(&mut self, rel: &str, tid: TableId) {
        if let Some(state) = self.qbase_states.get_mut(rel) {
            if let Some(doc) = &state.doc {
                if let Some(i) = doc.base.tables.iter().position(|t| t.id == tid) {
                    state.table_idx = i;
                }
            }
        }
    }

    /// Table/view names of a 多维表 file (qdoc block menu pickers).
    /// Loads the file; empty when missing/not a table file.
    pub(crate) fn qbase_table_views(&mut self, rel: &str) -> Vec<(String, Vec<String>)> {
        self.qbase_ensure(rel);
        self.qbase_states
            .get(rel)
            .and_then(|s| s.doc.as_ref())
            .map(|doc| {
                doc.base
                    .tables
                    .iter()
                    .map(|t| {
                        (
                            t.name.clone(),
                            t.views.iter().map(|v| v.name.clone()).collect(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Create a blank 多维表 file in `dir`, return its vault rel.
    pub(crate) fn create_qbase_file(&mut self, dir: &str) -> Option<String> {
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let mut n = 1;
        let mut rel = format!("{prefix}未命名多维表.sqlite");
        while self.index.root.join(&rel).exists() {
            n += 1;
            rel = format!("{prefix}未命名多维表 {n}.sqlite");
        }
        let base = Base::blank(field::now());
        match sqlite::create(&self.index.root.join(&rel), &base) {
            Ok(()) => {
                self.index.upsert_other_file(&rel);
                Some(rel)
            }
            Err(e) => {
                self.status_msg = format!("新建多维表失败：{e:#}");
                None
            }
        }
    }

    pub(crate) fn qbase_commit_edit(&mut self, rel: &str) {
        let Some(state) = self.qbase_states.get_mut(rel) else {
            return;
        };
        let Some((rec, fid, buffer)) = state.editing.take() else {
            return;
        };
        let Some(tid) = self.qbase_table_id(rel) else {
            return;
        };
        let Some(state) = self.qbase_states.get_mut(rel) else {
            return;
        };
        let Some(doc) = &mut state.doc else { return };
        let Some(f) = doc.base.table(tid).and_then(|t| t.field(fid)).cloned() else {
            return;
        };
        // parse_new: a select typed by name gains the option.
        let mut f2 = f.clone();
        let mut ids = doc.base.ids.clone();
        let value = crate::qbase::table_model::field::parse_new(&mut f2, &buffer, &mut ids);
        doc.base.ids = ids;
        if f2.opts.options.len() != f.opts.options.len() {
            doc.change_field(tid, f2);
        }
        doc.set_cells(tid, vec![(rec, fid, value)]);
        self.qbase_save(rel);
    }

    /// Keyboard for qbase inline edit. Returns true when consumed.
    pub fn qbase_key(&mut self, ks: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        let secondary = ks.modifiers.control || ks.modifiers.platform;
        let Some(rel) = self
            .qbase_states
            .iter()
            .find(|(_, s)| s.editing.is_some())
            .map(|(r, _)| r.clone())
        else {
            return false;
        };
        match ks.key.as_str() {
            "escape" => {
                if let Some(s) = self.qbase_states.get_mut(&rel) {
                    s.editing = None;
                }
            }
            "enter" => self.qbase_commit_edit(&rel),
            "backspace" => {
                if let Some(s) = self.qbase_states.get_mut(&rel) {
                    if let Some((_, _, buf)) = &mut s.editing {
                        buf.pop();
                    }
                }
            }
            "z" if secondary && ks.modifiers.shift => {
                if let Some(s) = self.qbase_states.get_mut(&rel) {
                    if let Some(doc) = &mut s.doc {
                        doc.redo();
                    }
                }
                self.qbase_save(&rel);
            }
            "z" if secondary => {
                if let Some(s) = self.qbase_states.get_mut(&rel) {
                    if let Some(doc) = &mut s.doc {
                        doc.undo();
                    }
                }
                self.qbase_save(&rel);
            }
            _ => {
                if !secondary {
                    if let Some(ch) = &ks.key_char {
                        if let Some(s) = self.qbase_states.get_mut(&rel) {
                            if let Some((_, _, buf)) = &mut s.editing {
                                buf.push_str(ch);
                            }
                        }
                    }
                }
            }
        }
        cx.notify();
        true
    }

    /// Create a blank 多维表 in `dir` ("" = vault root) and open it.
    pub fn new_qbase_in(&mut self, dir: &str) {
        if let Some(rel) = self.create_qbase_file(dir) {
            self.open_note(&rel);
            self.status_msg = format!("已新建多维表 {rel}");
        }
    }

    /// Sample-vault demo 多维表, generated at runtime (binary .sqlite
    /// cannot ride the snapshot push). Only for the sample vault,
    /// recognized by its marker files; never touches user vaults.
    pub fn ensure_sample_qbase(&mut self) {
        let root = &self.index.root;
        let rel = "项目/项目管理.sqlite";
        if root.join(rel).exists()
            || !root.join("欢迎使用 obnote.md").exists()
            || !root.join("项目/项目数据库.base").exists()
        {
            return;
        }
        if sqlite::create(&root.join(rel), &demo_qbase()).is_ok() {
            self.index.upsert_other_file(rel);
        }
    }

    /// Embedded 多维表 (qdoc DataTable block / .md `![[x.sqlite]]`):
    /// header strip + the shared editable grid at `height`. A named
    /// table that no longer exists, a missing file or a non-table
    /// .sqlite renders an explicit placeholder — the referencing
    /// block/embed is never dropped. Non-grid views (kanban etc.,
    /// not yet in the leaf either) show as grid with their widths.
    pub fn render_qbase_embed(
        &mut self,
        rel: &str,
        table_name: Option<&str>,
        view_name: Option<&str>,
        height: f32,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        self.qbase_ensure(rel);
        let t = self.theme();
        let placeholder = |msg: String| {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(12.))
                .py(px(10.))
                .rounded(px(8.))
                .border_1()
                .border_color(c(t.border))
                .bg(c(t.bg_secondary))
                .text_size(px(13.))
                .text_color(c(t.text_muted))
                .child(icon("table", 15., c(t.text_faint)))
                .child(msg)
        };
        let Some(state) = self.qbase_states.get(rel) else {
            return placeholder(format!("多维表 {rel}（无法打开）"));
        };
        if state.doc.is_none() {
            let why = state
                .error
                .clone()
                .unwrap_or_else(|| "无法打开".to_string());
            return placeholder(format!("多维表 {rel}：{why}"));
        }
        let doc = state.doc.as_ref().unwrap();
        let table_idx = match table_name {
            Some(name) => match doc.base.tables.iter().position(|tb| tb.name == name) {
                Some(i) => i,
                None => {
                    let have: Vec<&str> =
                        doc.base.tables.iter().map(|tb| tb.name.as_str()).collect();
                    return placeholder(format!(
                        "多维表 {rel} 中没有表「{name}」（现有：{}）",
                        have.join("、")
                    ));
                }
            },
            None => 0,
        };
        let Some(table) = doc.base.tables.get(table_idx) else {
            return placeholder(format!("多维表 {rel} 里还没有表"));
        };
        let tid = table.id;
        let shown_table = table.name.clone();
        let shown_view = view_name
            .and_then(|n| table.views.iter().find(|v| v.name == n))
            .or_else(|| table.views.first())
            .map(|v| v.name.clone());
        let rows = table.records.len();
        let stem = rel
            .rsplit('/')
            .next()
            .unwrap_or(rel)
            .trim_end_matches(".sqlite")
            .to_string();
        let rel_open = rel.to_string();
        let rel_add = rel.to_string();
        let title = match &shown_view {
            Some(v) if stem == shown_table => format!("{stem} · {v}"),
            Some(v) if *v != shown_table => format!("{stem} · {shown_table} · {v}"),
            _ if stem == shown_table => stem.clone(),
            _ => format!("{stem} · {shown_table}"),
        };
        div()
            .rounded(px(8.))
            .border_1()
            .border_color(c(t.border))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(12.))
                    .py(px(7.))
                    .flex_none()
                    .bg(c(t.bg_secondary))
                    .border_b_1()
                    .border_color(c(t.border))
                    .child(icon("database", 14., c(t.text_muted)))
                    .child(
                        div()
                            .id(SharedString::from(format!("qbase-embed-open-{rel}")))
                            .text_size(px(self.ui_fs()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text))
                            .cursor_pointer()
                            .hover(|s| s.text_color(c(t.accent)))
                            .child(title)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.qbase_focus_table(&rel_open, tid);
                                this.open_note(&rel_open);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(t.text_faint))
                            .child(format!("{rows} 行")),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .id(SharedString::from(format!("qbase-embed-add-{rel}")))
                            .flex()
                            .items_center()
                            .gap(px(3.))
                            .px(px(8.))
                            .py(px(3.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(t.bg_hover)))
                            .child(icon("plus", 13., c(t.text_muted)))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(c(t.text_muted))
                                    .child("加行"),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.qbase_commit_edit(&rel_add);
                                this.qbase_focus_table(&rel_add, tid);
                                if let Some(s) = this.qbase_states.get_mut(&rel_add) {
                                    if let Some(doc) = &mut s.doc {
                                        doc.add_records(tid, None, 1, &[]);
                                    }
                                }
                                this.qbase_save(&rel_add);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!("qbase-embed-grid-{rel}")))
                    .h(px(height.clamp(160., 720.)))
                    .overflow_x_scroll()
                    .overflow_y_scroll()
                    .child(self.qbase_grid(rel, table_idx, view_name, true, cx)),
            )
    }

    pub fn render_qbase_view(&mut self, rel: &str, cx: &mut Context<Self>) -> AnyElement {
        self.qbase_ensure(rel);
        let t = self.theme();
        let Some(state) = self.qbase_states.get(rel) else {
            return div().into_any_element();
        };
        if let Some(err) = &state.error {
            if state.doc.is_none() {
                return div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .px(px(32.))
                    .text_size(px(13.5))
                    .text_color(c(t.text_muted))
                    .child(err.clone())
                    .into_any_element();
            }
        }
        let Some(doc) = &state.doc else {
            return div().into_any_element();
        };
        let table_idx = state.table_idx.min(doc.base.tables.len().saturating_sub(1));
        let Some(table) = doc.base.tables.get(table_idx) else {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.5))
                .text_color(c(t.text_muted))
                .child("这个多维表文件里还没有表")
                .into_any_element();
        };
        let rel_owned = rel.to_string();
        let can_undo = doc.can_undo();
        let can_redo = doc.can_redo();
        let error = state.error.clone();

        // Toolbar: table tabs + add table/row/field + undo/redo.
        let mut toolbar = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(14.))
            .py(px(8.))
            .flex_none()
            .border_b_1()
            .border_color(c(t.border));
        for (i, tb) in doc.base.tables.iter().enumerate() {
            let active = i == table_idx;
            let rel2 = rel_owned.clone();
            toolbar = toolbar.child(
                div()
                    .id(SharedString::from(format!("qbase-tab-{rel}-{i}")))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .px(px(9.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .when(active, |d| d.bg(c(t.bg_active)))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .child(icon(
                        "table",
                        14.,
                        c(if active { t.text } else { t.text_muted }),
                    ))
                    .child(
                        div()
                            .text_size(px(self.ui_fs()))
                            .text_color(c(if active { t.text } else { t.text_muted }))
                            .child(tb.name.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.qbase_commit_edit(&rel2);
                        if let Some(s) = this.qbase_states.get_mut(&rel2) {
                            s.table_idx = i;
                        }
                        cx.notify();
                    })),
            );
        }
        let rel_add_table = rel_owned.clone();
        toolbar = toolbar
            .child(
                div()
                    .id(SharedString::from(format!("qbase-add-table-{rel}")))
                    .px(px(6.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .child(icon("plus", 14., c(t.text_muted)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(s) = this.qbase_states.get_mut(&rel_add_table) {
                            if let Some(doc) = &mut s.doc {
                                let name = format!("表 {}", doc.base.tables.len() + 1);
                                doc.add_table(&name);
                                s.table_idx = doc.base.tables.len() - 1;
                            }
                        }
                        this.qbase_save(&rel_add_table);
                        cx.notify();
                    })),
            )
            .child(div().flex_1())
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(c(t.text_faint))
                    .child(format!("多维表 · {} 行", table.records.len())),
            );
        for (id, ic, enabled, is_undo) in [
            ("undo", "undo-2", can_undo, true),
            ("redo", "redo-2", can_redo, false),
        ] {
            let rel2 = rel_owned.clone();
            toolbar = toolbar.child(
                div()
                    .id(SharedString::from(format!("qbase-{id}-{rel}")))
                    .px(px(6.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .when(enabled, |d| d.hover(|s| s.bg(c(t.bg_hover))))
                    .child(icon(
                        ic,
                        14.,
                        c(if enabled { t.text_muted } else { t.text_faint }),
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(s) = this.qbase_states.get_mut(&rel2) {
                            if let Some(doc) = &mut s.doc {
                                if is_undo {
                                    doc.undo();
                                } else {
                                    doc.redo();
                                }
                            }
                        }
                        this.qbase_save(&rel2);
                        cx.notify();
                    })),
            );
        }
        let rel_add_row = rel_owned.clone();
        toolbar = toolbar.child(
            div()
                .id(SharedString::from(format!("qbase-add-row-{rel}")))
                .flex()
                .items_center()
                .gap(px(4.))
                .px(px(9.))
                .py(px(4.))
                .rounded(px(6.))
                .bg(c(t.accent))
                .child(icon("plus", 13., c(0xffffff)))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(c(0xffffff))
                        .child("加行"),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(tid) = this.qbase_table_id(&rel_add_row) {
                        if let Some(s) = this.qbase_states.get_mut(&rel_add_row) {
                            if let Some(doc) = &mut s.doc {
                                doc.add_records(tid, None, 1, &[]);
                            }
                        }
                        this.qbase_save(&rel_add_row);
                    }
                    cx.notify();
                })),
        );

        let mut root = div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .child(toolbar);
        if let Some(err) = error {
            root = root.child(
                div()
                    .px(px(14.))
                    .py(px(6.))
                    .flex_none()
                    .text_size(px(12.5))
                    .text_color(c(0xe5534b))
                    .child(err),
            );
        }
        root.child(
            div()
                .id(SharedString::from(format!("qbase-grid-{rel}")))
                .flex_1()
                .min_h(px(0.))
                .overflow_x_scroll()
                .overflow_y_scroll()
                .child(self.qbase_grid(rel, table_idx, None, false, cx)),
        )
        .into_any_element()
    }

    /// The editable grid (header + rows) for one table of `rel`.
    /// Shared by the full 多维表 leaf and embedded tables (qdoc
    /// DataTable blocks, .md `![[x.sqlite]]` embeds) — same state,
    /// same cell editing, writes land in the .sqlite file.
    fn qbase_grid(
        &mut self,
        rel: &str,
        table_idx: usize,
        view_name: Option<&str>,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let rel_owned = rel.to_string();
        let Some(state) = self.qbase_states.get(rel) else {
            return div().into_any_element();
        };
        let Some(doc) = &state.doc else {
            return div().into_any_element();
        };
        let Some(table) = doc.base.tables.get(table_idx) else {
            return div().into_any_element();
        };
        let tid = table.id;
        let view = view_name
            .and_then(|n| table.views.iter().find(|v| v.name == n))
            .or_else(|| table.views.first());
        let widths: Vec<f32> = table
            .fields
            .iter()
            .map(|f| {
                view.map(|v| table.width(v, f.id))
                    .unwrap_or(180.)
                    .clamp(80., 420.)
            })
            .collect();
        let total_w: f32 = widths.iter().sum::<f32>() + 44. + 120.;
        let mut header = div()
            .flex()
            .flex_none()
            .bg(c(t.bg_secondary))
            .border_b_1()
            .border_color(c(t.border));
        header = header.child(
            div()
                .w(px(44.))
                .flex_none()
                .border_r_1()
                .border_color(c(t.border)),
        );
        for (fi, f) in table.fields.iter().enumerate() {
            let rel_h = rel_owned.clone();
            let fid = f.id;
            let fname = f.name.clone();
            let is_primary = fi == 0;
            header = header.child(
                div()
                    .id(SharedString::from(format!("qbase-h-{rel}-{}", f.id)))
                    .w(px(widths[fi]))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .px(px(10.))
                    .py(px(7.))
                    .border_r_1()
                    .border_color(c(t.border))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .child(icon(field_icon(f.ty), 13., c(t.text_faint)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text_muted))
                            .child(f.name.clone()),
                    )
                    .when(!compact, |d| {
                        d.child(
                            div()
                                .text_size(px(11.))
                                .text_color(c(t.text_faint))
                                .child(f.ty.label()),
                        )
                    })
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.qbase_focus_table(&rel_h, tid);
                            if !is_primary {
                                this.qbase_field_menu(
                                    rel_h.clone(),
                                    fid,
                                    fname.clone(),
                                    f32::from(event.position.x),
                                    f32::from(event.position.y),
                                );
                            }
                            cx.notify();
                        }),
                    ),
            );
        }
        let rel_add_field = rel_owned.clone();
        header = header.child(
            div()
                .id(SharedString::from(format!("qbase-add-field-{rel}")))
                .w(px(120.))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.))
                .px(px(10.))
                .py(px(7.))
                .hover(|s| s.bg(c(t.bg_hover)))
                .child(icon("plus", 13., c(t.text_faint)))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(c(t.text_faint))
                        .child("加列"),
                )
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                    this.qbase_focus_table(&rel_add_field, tid);
                    let pos = event.position();
                    this.qbase_add_field_menu(
                        rel_add_field.clone(),
                        f32::from(pos.x),
                        f32::from(pos.y),
                    );
                    cx.notify();
                })),
        );

        let editing = state.editing.clone();
        let mut grid = div()
            .flex()
            .flex_col()
            .w(px(total_w.max(480.)))
            .child(header);
        for (ri, rec) in table.records.iter().enumerate() {
            let mut row = div()
                .flex()
                .border_b_1()
                .border_color(c(t.border))
                .hover(|s| s.bg(c(t.bg_hover)));
            let rel_row = rel_owned.clone();
            let rec_id = rec.id;
            row = row.child(
                div()
                    .id(SharedString::from(format!("qbase-gutter-{rel}-{}", rec.id)))
                    .w(px(44.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_r_1()
                    .border_color(c(t.border))
                    .text_size(px(11.5))
                    .text_color(c(t.text_faint))
                    .child(format!("{}", ri + 1))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.qbase_focus_table(&rel_row, tid);
                            this.qbase_row_menu(
                                rel_row.clone(),
                                rec_id,
                                f32::from(event.position.x),
                                f32::from(event.position.y),
                            );
                            cx.notify();
                        }),
                    ),
            );
            for (fi, f) in table.fields.iter().enumerate() {
                row = row.child(self.render_qbase_cell(
                    rel,
                    tid,
                    rec.id,
                    f,
                    rec.get(f.id),
                    widths[fi],
                    &editing,
                    cx,
                ));
            }
            row = row.child(div().w(px(120.)).flex_none());
            grid = grid.child(row);
        }
        if table.records.is_empty() {
            grid = grid.child(
                div()
                    .px(px(14.))
                    .py(px(18.))
                    .text_size(px(self.ui_fs()))
                    .text_color(c(t.text_faint))
                    .child("还没有记录，点「加行」开始"),
            );
        }

        grid.into_any_element()
    }

    fn render_qbase_cell(
        &self,
        rel: &str,
        tid: TableId,
        rec: RecId,
        f: &Field,
        value: &Value,
        w: f32,
        editing: &Option<(RecId, u64, String)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let is_editing = editing
            .as_ref()
            .map(|(r, fid, _)| *r == rec && *fid == f.id)
            .unwrap_or(false);
        let base_el = div()
            .id(SharedString::from(format!("qbase-c-{rel}-{rec}-{}", f.id)))
            .w(px(w))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(10.))
            .py(px(6.))
            .min_h(px(32.))
            .border_r_1()
            .border_color(c(t.border));
        if is_editing {
            let buffer = editing
                .as_ref()
                .map(|(_, _, b)| b.clone())
                .unwrap_or_default();
            return base_el
                .bg(c(t.bg_primary))
                .border_1()
                .border_color(c(t.accent))
                .text_size(px(self.ui_fs()))
                .text_color(c(t.text))
                .child(format!("{buffer}▏"))
                .into_any_element();
        }
        let rel_c = rel.to_string();
        let fid = f.id;
        let ty = f.ty;
        let display = {
            let state = self.qbase_states.get(rel);
            match state.and_then(|s| s.doc.as_ref()) {
                Some(doc) => field::display_in(&doc.base, f, value),
                None => String::new(),
            }
        };
        let content: AnyElement = match (ty, value) {
            (FieldType::Checkbox, Value::Bool(true)) => {
                icon("square-check", 16., c(t.accent)).into_any_element()
            }
            (FieldType::Checkbox, _) => icon("square", 16., c(t.text_faint)).into_any_element(),
            (FieldType::SingleSelect, Value::Select(ids)) if !ids.is_empty() => {
                let opt = f.opts.options.iter().find(|o| o.id == ids[0]);
                match opt {
                    Some(o) => div()
                        .px(px(7.))
                        .py(px(2.))
                        .rounded(px(9.))
                        .bg(c(SELECT_COLORS[(o.color % 10) as usize]))
                        .text_size(px(12.))
                        .text_color(c(0xffffff))
                        .child(o.name.clone())
                        .into_any_element(),
                    None => div()
                        .text_size(px(self.ui_fs()))
                        .text_color(c(t.text))
                        .child(display.clone())
                        .into_any_element(),
                }
            }
            (FieldType::MultiSelect, Value::Select(ids))
            | (FieldType::Person, Value::Select(ids)) => {
                let mut chips = div().flex().flex_wrap().gap(px(4.));
                for id in ids {
                    if let Some(o) = f.opts.options.iter().find(|o| o.id == *id) {
                        chips = chips.child(
                            div()
                                .px(px(7.))
                                .py(px(2.))
                                .rounded(px(9.))
                                .bg(c(SELECT_COLORS[(o.color % 10) as usize]))
                                .text_size(px(12.))
                                .text_color(c(0xffffff))
                                .child(o.name.clone()),
                        );
                    }
                }
                chips.into_any_element()
            }
            _ => div()
                .flex_1()
                .min_w(px(0.))
                .text_size(px(self.ui_fs()))
                .text_color(c(if matches!(value, Value::Error(_)) {
                    0xe5534b
                } else {
                    t.text
                }))
                .child(display.clone())
                .into_any_element(),
        };
        let edit_text = display.clone();
        base_el
            .child(content)
            .when(editable(ty), |d| {
                d.hover(|s| s.bg(c(t.bg_hover))).on_click(cx.listener(
                    move |this, event: &gpui::ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.qbase_commit_edit(&rel_c);
                        this.qbase_focus_table(&rel_c, tid);
                        match ty {
                            FieldType::Checkbox => {
                                let cur = this
                                    .qbase_states
                                    .get(&rel_c)
                                    .and_then(|s| s.doc.as_ref())
                                    .and_then(|doc| doc.base.table(tid))
                                    .and_then(|tb| tb.records.iter().find(|r| r.id == rec))
                                    .map(|r| matches!(r.get(fid), Value::Bool(true)))
                                    .unwrap_or(false);
                                if let Some(s) = this.qbase_states.get_mut(&rel_c) {
                                    if let Some(doc) = &mut s.doc {
                                        doc.set_cells(tid, vec![(rec, fid, Value::Bool(!cur))]);
                                    }
                                }
                                this.qbase_save(&rel_c);
                            }
                            FieldType::SingleSelect
                            | FieldType::MultiSelect
                            | FieldType::Person => {
                                let pos = event.position();
                                this.qbase_select_menu(
                                    rel_c.clone(),
                                    rec,
                                    fid,
                                    f32::from(pos.x),
                                    f32::from(pos.y),
                                );
                            }
                            _ => {
                                this.set_active_input(ActiveInput::BaseCell);
                                if let Some(s) = this.qbase_states.get_mut(&rel_c) {
                                    s.editing = Some((rec, fid, edit_text.clone()));
                                }
                            }
                        }
                        cx.notify();
                    },
                ))
            })
            .into_any_element()
    }

    fn qbase_select_menu(&mut self, rel: String, rec: RecId, fid: u64, x: f32, y: f32) {
        use menu::MenuItem as M;
        let Some(tid) = self.qbase_table_id(&rel) else {
            return;
        };
        let Some(f) = self
            .qbase_states
            .get(&rel)
            .and_then(|s| s.doc.as_ref())
            .and_then(|doc| doc.base.table(tid))
            .and_then(|tb| tb.field(fid))
            .cloned()
        else {
            return;
        };
        let current: Vec<u64> = self
            .qbase_states
            .get(&rel)
            .and_then(|s| s.doc.as_ref())
            .and_then(|doc| doc.base.table(tid))
            .and_then(|tb| tb.records.iter().find(|r| r.id == rec))
            .map(|r| match r.get(fid) {
                Value::Select(ids) => ids.clone(),
                _ => vec![],
            })
            .unwrap_or_default();
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        let mut items = Vec::new();
        for o in &f.opts.options {
            let id = format!("opt-{}", o.id);
            a.insert(
                id.clone(),
                MenuAction::QBaseSelect {
                    rel: rel.clone(),
                    rec,
                    fid,
                    opt: Some(o.id),
                },
            );
            let mut item = M::new(&id, &o.name);
            if current.contains(&o.id) {
                item = item.icon("check");
            }
            items.push(item);
        }
        a.insert(
            "opt-none".into(),
            MenuAction::QBaseSelect {
                rel: rel.clone(),
                rec,
                fid,
                opt: None,
            },
        );
        items.push(M::new("opt-none", "（清空）").sep());
        a.insert(
            "opt-new".into(),
            MenuAction::QBaseSelectNew {
                rel: rel.clone(),
                rec,
                fid,
            },
        );
        items.push(M::new("opt-new", "新建选项…").icon("plus"));
        self.open_menu(x, y, items, a);
    }

    fn qbase_add_field_menu(&mut self, rel: String, x: f32, y: f32) {
        use menu::MenuItem as M;
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        let mut items = Vec::new();
        for ty in [
            FieldType::Text,
            FieldType::Number,
            FieldType::SingleSelect,
            FieldType::MultiSelect,
            FieldType::Date,
            FieldType::Checkbox,
            FieldType::Url,
            FieldType::Formula,
        ] {
            let id = format!("add-{}", ty.key());
            a.insert(
                id.clone(),
                MenuAction::QBaseAddField {
                    rel: rel.clone(),
                    ty,
                },
            );
            items.push(M::new(&id, ty.label()).icon(field_icon(ty)));
        }
        self.open_menu(x, y, items, a);
    }

    fn qbase_field_menu(&mut self, rel: String, fid: u64, _name: String, x: f32, y: f32) {
        use menu::MenuItem as M;
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        a.insert("del".into(), MenuAction::QBaseDeleteField { rel, fid });
        self.open_menu(
            x,
            y,
            vec![M::new("del", "删除列").icon("trash").danger()],
            a,
        );
    }

    fn qbase_row_menu(&mut self, rel: String, rec: RecId, x: f32, y: f32) {
        use menu::MenuItem as M;
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        a.insert("del".into(), MenuAction::QBaseDeleteRow { rel, rec });
        self.open_menu(
            x,
            y,
            vec![M::new("del", "删除行").icon("trash").danger()],
            a,
        );
    }

    /// MenuAction dispatch for qbase menus.
    pub fn qbase_menu_action(&mut self, action: &MenuAction) -> bool {
        match action {
            MenuAction::QBaseSelect { rel, rec, fid, opt } => {
                let Some(tid) = self.qbase_table_id(rel) else {
                    return true;
                };
                if let Some(s) = self.qbase_states.get_mut(rel) {
                    if let Some(doc) = &mut s.doc {
                        let multi = doc
                            .base
                            .table(tid)
                            .and_then(|tb| tb.field(*fid))
                            .map(|f| matches!(f.ty, FieldType::MultiSelect | FieldType::Person))
                            .unwrap_or(false);
                        let value = match opt {
                            None => Value::Empty,
                            Some(id) if multi => {
                                let mut cur: Vec<u64> = doc
                                    .base
                                    .table(tid)
                                    .and_then(|tb| tb.records.iter().find(|r| r.id == *rec))
                                    .map(|r| match r.get(*fid) {
                                        Value::Select(ids) => ids.clone(),
                                        _ => vec![],
                                    })
                                    .unwrap_or_default();
                                if cur.contains(id) {
                                    cur.retain(|c| c != id);
                                } else {
                                    cur.push(*id);
                                }
                                if cur.is_empty() {
                                    Value::Empty
                                } else {
                                    Value::Select(cur)
                                }
                            }
                            Some(id) => Value::Select(vec![*id]),
                        };
                        doc.set_cells(tid, vec![(*rec, *fid, value)]);
                    }
                }
                self.qbase_save(rel);
                true
            }
            MenuAction::QBaseSelectNew { rel, rec, fid } => {
                // Inline-edit the cell as text; parse_new adds the option.
                self.set_active_input(ActiveInput::BaseCell);
                if let Some(s) = self.qbase_states.get_mut(rel) {
                    s.editing = Some((*rec, *fid, String::new()));
                }
                true
            }
            MenuAction::QBaseAddField { rel, ty } => {
                let Some(tid) = self.qbase_table_id(rel) else {
                    return true;
                };
                if let Some(s) = self.qbase_states.get_mut(rel) {
                    if let Some(doc) = &mut s.doc {
                        let name = doc
                            .base
                            .table(tid)
                            .map(|tb| tb.free_field_name(ty.label(), None))
                            .unwrap_or_else(|| ty.label().to_string());
                        let mut opts = FieldOpts::default();
                        if matches!(ty, FieldType::SingleSelect | FieldType::MultiSelect) {
                            opts.options = ["选项 1", "选项 2"]
                                .iter()
                                .enumerate()
                                .map(|(i, n)| crate::qbase::table_model::SelectOption {
                                    id: doc.base.new_id(),
                                    name: n.to_string(),
                                    color: i as u8,
                                })
                                .collect();
                        }
                        if *ty == FieldType::Formula {
                            opts.formula = "1 + 1".into();
                        }
                        doc.add_field(tid, None, &name, *ty, opts);
                    }
                }
                self.qbase_save(rel);
                true
            }
            MenuAction::QBaseDeleteField { rel, fid } => {
                let Some(tid) = self.qbase_table_id(rel) else {
                    return true;
                };
                if let Some(s) = self.qbase_states.get_mut(rel) {
                    if let Some(doc) = &mut s.doc {
                        doc.remove_field(tid, *fid);
                    }
                }
                self.qbase_save(rel);
                true
            }
            MenuAction::QBaseDeleteRow { rel, rec } => {
                let Some(tid) = self.qbase_table_id(rel) else {
                    return true;
                };
                if let Some(s) = self.qbase_states.get_mut(rel) {
                    if let Some(doc) = &mut s.doc {
                        doc.remove_records(tid, &[*rec]);
                    }
                }
                self.qbase_save(rel);
                true
            }
            _ => false,
        }
    }
}

/// Resolve a DataTable block's `src` to a vault-relative .sqlite
/// path. Candidates: vault-root relative (Quiet's library-relative
/// form, what our slash picker writes), then relative to the
/// document's folder. Lexical `..` normalization must stay inside
/// the vault; remote/absolute/data srcs and non-.sqlite targets
/// reject. The file must exist and no path component may be a
/// symlink (shared resolver). None = placeholder, block kept.
pub(crate) fn resolve_qbase_src(
    root: &std::path::Path,
    doc_rel: &str,
    src: &str,
) -> Option<String> {
    let src = src.trim();
    if src.is_empty()
        || crate::schema_ui::is_remote_src(src)
        || src.starts_with("data:")
        || src.starts_with('/')
        || src.contains("://")
        || !src.to_lowercase().ends_with(".sqlite")
    {
        return None;
    }
    let doc_dir = doc_rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    for base in ["", doc_dir] {
        let joined = if base.is_empty() {
            src.to_string()
        } else {
            format!("{base}/{src}")
        };
        let mut parts: Vec<&str> = Vec::new();
        let mut ok = true;
        for part in joined.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    if parts.pop().is_none() {
                        ok = false;
                        break;
                    }
                }
                p => parts.push(p),
            }
        }
        if ok && !parts.is_empty() {
            let rel = parts.join("/");
            if crate::schema_ui::resolve_vault_image(Some(root), &rel).is_some() {
                return Some(rel);
            }
        }
    }
    None
}

/// Demo 多维表 for the sample vault: 项目管理 with select/date/checkbox/
/// number/formula columns.
pub fn demo_qbase() -> Base {
    let mut doc = Doc::new(Base::blank_named(field::now(), "项目管理", "项目"));
    let tid = doc.base.tables[0].id;
    // Rename blank columns by replacing the table wholesale is complex;
    // instead add typed fields and drop trailing blank text columns.
    let blank_fields: Vec<u64> = doc.base.tables[0]
        .fields
        .iter()
        .skip(1)
        .map(|f| f.id)
        .collect();
    for fid in blank_fields {
        doc.remove_field(tid, fid);
    }
    let status_opts: Vec<crate::qbase::table_model::SelectOption> =
        [("进行中", 4u8), ("已完成", 3), ("已暂停", 2)]
            .iter()
            .map(|(n, c)| crate::qbase::table_model::SelectOption {
                id: doc.base.new_id(),
                name: n.to_string(),
                color: *c,
            })
            .collect();
    let status = doc
        .add_field(
            tid,
            None,
            "状态",
            FieldType::SingleSelect,
            FieldOpts {
                options: status_opts,
                ..Default::default()
            },
        )
        .unwrap();
    let due = doc
        .add_field(tid, None, "截止日期", FieldType::Date, FieldOpts::default())
        .unwrap();
    let hours = doc
        .add_field(tid, None, "工时", FieldType::Number, FieldOpts::default())
        .unwrap();
    let done = doc
        .add_field(
            tid,
            None,
            "已交付",
            FieldType::Checkbox,
            FieldOpts::default(),
        )
        .unwrap();
    let _formula = doc
        .add_field(
            tid,
            None,
            "工时天数",
            FieldType::Formula,
            FieldOpts {
                formula: "工时 / 8".into(),
                ..Default::default()
            },
        )
        .unwrap();
    let primary = doc.base.tables[0].fields[0].id;
    // Primary column is 项目 (blank seeds it as 项目 1).
    let mut pf = doc.base.tables[0].fields[0].clone();
    pf.name = "项目".into();
    doc.change_field(tid, pf);
    // Demo column widths so the formula column is in sight.
    if let Some(view) = doc.base.tables[0].views.first().cloned() {
        let mut view = view;
        for (fid, w) in [
            (primary, 200.),
            (status, 120.),
            (due, 130.),
            (hours, 90.),
            (done, 115.),
        ] {
            view.opts.widths.insert(fid, w);
        }
        doc.set_view(tid, view);
    }
    let opt_id = |doc: &Doc, name: &str| {
        doc.base.tables[0]
            .field(status)
            .and_then(|f| f.opts.options.iter().find(|o| o.name == name))
            .map(|o| o.id)
            .unwrap()
    };
    let rows: [(&str, &str, &str, f64, bool); 4] = [
        ("GPUI 复刻计划", "进行中", "2026-12-31", 64., false),
        ("数据层设计", "进行中", "2026-12-29", 40., false),
        ("插件系统设计", "已完成", "2026-12-26", 32., true),
        ("日历插件验收", "已暂停", "2027-01-05", 8., false),
    ];
    // Clear blank seeded rows first.
    let seeded: Vec<RecId> = doc.base.tables[0].records.iter().map(|r| r.id).collect();
    doc.remove_records(tid, &seeded);
    for (name, st, date, h, d) in rows {
        let ids = doc.add_records(tid, None, 1, &[]);
        let rec = ids[0];
        let date_v = field::parse_date(date)
            .map(Value::Date)
            .unwrap_or(Value::Empty);
        doc.set_cells(
            tid,
            vec![
                (rec, primary, Value::Text(name.into())),
                (rec, status, Value::Select(vec![opt_id(&doc, st)])),
                (rec, due, date_v),
                (rec, hours, Value::Number(h)),
                (rec, done, Value::Bool(d)),
            ],
        );
    }
    doc.base
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_qbase_round_trips_through_sqlite_file() {
        let dir = std::env::temp_dir().join(format!("obnote-qbase-demo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("项目管理.sqlite");
        sqlite::create(&path, &demo_qbase()).unwrap();
        assert!(sqlite::is_table_file(&path));
        let loaded = Doc::new(sqlite::load(&path).unwrap());
        let table = &loaded.base.tables[0];
        assert_eq!(table.name, "项目管理");
        assert_eq!(table.records.len(), 4);
        let names: Vec<&str> = table.fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            ["项目", "状态", "截止日期", "工时", "已交付", "工时天数"]
        );
        // Formula column computed: 64 / 8 = 8.
        let formula = table.field_named("工时天数").unwrap();
        assert_eq!(table.records[0].get(formula.id), &Value::Number(8.));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_qbase_src_fences_and_candidates() {
        let dir = std::env::temp_dir().join(format!("obnote-qbase-src-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("项目")).unwrap();
        std::fs::create_dir_all(dir.join("数据")).unwrap();
        sqlite::create(&dir.join("项目/项目管理.sqlite"), &demo_qbase()).unwrap();
        sqlite::create(&dir.join("数据/表.sqlite"), &demo_qbase()).unwrap();
        let doc = "项目/富文档演示.xml";
        // Vault-root relative (what the slash picker writes).
        assert_eq!(
            resolve_qbase_src(&dir, doc, "项目/项目管理.sqlite").as_deref(),
            Some("项目/项目管理.sqlite")
        );
        // Document-folder relative.
        assert_eq!(
            resolve_qbase_src(&dir, doc, "项目管理.sqlite").as_deref(),
            Some("项目/项目管理.sqlite")
        );
        // ../ that stays inside the vault.
        assert_eq!(
            resolve_qbase_src(&dir, doc, "../数据/表.sqlite").as_deref(),
            Some("数据/表.sqlite")
        );
        // Escapes, absolutes, remote, wrong type, missing: reject.
        for bad in [
            "../../etc/passwd.sqlite",
            "/etc/passwd.sqlite",
            "https://example.com/t.sqlite",
            "项目/富文档演示.xml",
            "项目/不存在.sqlite",
            "",
        ] {
            assert_eq!(resolve_qbase_src(&dir, doc, bad), None, "{bad}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn embed_cell_edit_writes_back_to_sqlite() {
        // The embedded grid shares the leaf's Doc + save path:
        // set_cells -> sqlite::save(dirty) -> reload sees the edit
        // (what an external sqlite3 reader would see too).
        let dir = std::env::temp_dir().join(format!("obnote-qbase-embed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("项目管理.sqlite");
        sqlite::create(&path, &demo_qbase()).unwrap();
        let mut doc = Doc::new(sqlite::load(&path).unwrap());
        let tid = doc.base.tables[0].id;
        let rec = doc.base.tables[0].records[0].id;
        let hours = doc.base.tables[0].field_named("工时").unwrap().id;
        doc.set_cells(tid, vec![(rec, hours, Value::Number(80.))]);
        sqlite::save(&path, &doc.base, &doc.dirty).unwrap();
        let reloaded = Doc::new(sqlite::load(&path).unwrap());
        let table = &reloaded.base.tables[0];
        assert_eq!(table.records[0].get(hours), &Value::Number(80.));
        // Formula column followed: 80 / 8 = 10.
        let formula = table.field_named("工时天数").unwrap();
        assert_eq!(table.records[0].get(formula.id), &Value::Number(10.));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ordinary_sqlite_is_not_a_table_file() {
        let dir = std::env::temp_dir().join(format!("obnote-qbase-plain-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("plain.sqlite");
        std::fs::write(&path, b"SQLite format 3\0not-a-real-db").unwrap();
        assert!(!sqlite::is_table_file(&path));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

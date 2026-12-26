//! 多维表 (.sqlite) UI: grid / kanban / calendar / gantt / form
//! views over the ported Quiet engine (`crate::qbase`). Second
//! data source beside `.base` — row-is-a-record, data lives in
//! the .sqlite file; the two never convert or double-write. View
//! configs live in the file's `_views` (Quiet format; gantt/form
//! extras are additive keys Quiet ignores). Note-field linking
//! (picker/backlinks/rename sync) and plugin data.query `source`
//! live in `crate::qbase_query` + this file (docs/qbase.md).

use std::collections::HashMap;

use gpui::{
    div, img, prelude::*, px, AnyElement, Context, FontWeight, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, SharedString,
};

use crate::icons::icon;
use crate::qbase::table::{field, query, sqlite, Doc};
use crate::qbase::table_model::{
    Base, Field, FieldOpts, FieldType, RecId, TableId, Value, View, ViewId, ViewKind,
};
use crate::*;

/// Per-file UI state for one open 多维表.
#[derive(Default)]
pub struct QBaseState {
    pub doc: Option<Doc>,
    /// File stamp at load/last save; a different stamp on render means
    /// an external edit — reload (unless a cell edit is in flight).
    pub stamp: Option<u64>,
    pub table_idx: usize,
    /// Selected view per table (absent = first view).
    pub view_sel: HashMap<TableId, ViewId>,
    /// (record, field, buffer) inline cell edit.
    pub editing: Option<(RecId, u64, String)>,
    /// (view, buffer) inline view rename in the view bar.
    pub renaming_view: Option<(ViewId, String)>,
    /// Calendar view state (per file; anchor/mode/selected day).
    pub cal_anchor: Option<String>,
    pub cal_mode: Option<String>,
    pub cal_selected: Option<String>,
    /// Undated record picked for click-to-schedule.
    pub cal_pick: Option<RecId>,
    /// Open toolbar panel: fields/filter/group/sort/rowheight/color/search.
    pub panel: Option<&'static str>,
    pub search: String,
    pub search_active: bool,
    /// Row checkbox selection (batch delete).
    pub selected: std::collections::HashSet<RecId>,
    /// (field, buffer) inline field rename in the header.
    pub renaming_field: Option<(u64, String)>,
    /// (cond index, buffer) filter value edit; color rule value
    /// edit reuses it when the color panel is open.
    pub filter_edit: Option<(usize, String)>,
    /// (field, start_x, start_w, current_w) column resize preview;
    /// committed to the view's widths on mouse-up (one undo step).
    pub col_resize: Option<(u64, f32, f32, f32)>,
    /// Selected cell range in one column (click / Shift+click);
    /// its bottom-right corner carries the fill handle.
    pub cell_sel: Option<QBaseCellSel>,
    /// Fill-handle drag in flight (preview only until mouse-up).
    pub fill_drag: Option<QBaseFillDrag>,
    /// Feishu-style field editor popover draft.
    pub field_edit: Option<QBaseFieldEdit>,
    /// Gantt bar drag in flight (preview until mouse-up).
    pub gantt_drag: Option<QBaseGanttDrag>,
    /// Form view draft values, keyed (view, field).
    pub form_text: HashMap<(ViewId, u64), String>,
    pub form_checks: HashMap<(ViewId, u64), bool>,
    pub form_selects: HashMap<(ViewId, u64), Vec<u64>>,
    /// Form attachment drafts (stored to the vault only at submit).
    pub form_attach: HashMap<(ViewId, u64), Vec<crate::qbase_attach_ui::FormAttachDraft>>,
    /// Form attachment control owning Cmd+V paste, if clicked.
    pub form_attach_focus: Option<(ViewId, u64)>,
    pub form_focus: Option<QBaseFormFocus>,
    pub form_done: Option<ViewId>,
    pub form_error: Option<String>,
    pub form_config: bool,
    /// Note-field picker popover (search + select/clear).
    pub note_pick: Option<QBaseNotePick>,
    /// Attachment cell editor popover.
    pub attach_edit: Option<QBaseAttachEdit>,
    /// CSV import dialog draft (preview + column mapping).
    pub csv_import: Option<crate::qbase_csv_ui::QBaseCsvImport>,
    /// Gallery record detail drawer (record id), if open.
    pub gallery_detail: Option<RecId>,
    /// Frozen-pane scroll handles (left frozen / right rest),
    /// created lazily; vertical offsets are kept in sync.
    pub scroll_l: Option<gpui::ScrollHandle>,
    pub scroll_r: Option<gpui::ScrollHandle>,
    /// Last synced vertical offset of the frozen panes.
    pub scroll_y: f32,
    pub error: Option<String>,
}

/// Note-field picker state: which cell, search query, highlight.
#[derive(Clone)]
pub struct QBaseNotePick {
    pub rec: RecId,
    pub fid: u64,
    pub query: String,
    pub index: usize,
    pub anchor_x: f32,
    pub anchor_y: f32,
}

/// Attachment editor state: which cell, anchored where.
#[derive(Clone)]
pub struct QBaseAttachEdit {
    pub rec: RecId,
    pub fid: u64,
    pub anchor_x: f32,
    pub anchor_y: f32,
}

/// Which gantt bar part is being dragged.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum QBaseGanttMode {
    Move,
    Start,
    End,
}

#[derive(Clone)]
pub struct QBaseGanttDrag {
    pub rec: RecId,
    pub mode: QBaseGanttMode,
    pub start_x: f32,
    pub px_per_day: f32,
    pub delta_days: i64,
    pub orig_start: i64,
    pub orig_end: i64,
}

/// Which form input owns typing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum QBaseFormFocus {
    Value(ViewId, u64),
    Help(ViewId, u64),
    Title(ViewId),
    Desc(ViewId),
}

/// Gantt drag result dates (ms): move shifts both, resize clamps
/// so end never precedes start.
pub fn gantt_drag_dates(
    start_ms: i64,
    end_ms: i64,
    mode: QBaseGanttMode,
    delta_days: i64,
) -> (i64, i64) {
    let d = delta_days * 86_400_000;
    match mode {
        QBaseGanttMode::Move => (start_ms + d, end_ms + d),
        QBaseGanttMode::Start => ((start_ms + d).min(end_ms), end_ms),
        QBaseGanttMode::End => (start_ms, (end_ms + d).max(start_ms)),
    }
}

/// Names of required form fields left empty (text blank, no
/// select picked, no attachment drafted; checkbox never blocks).
pub fn form_missing_required(
    config: &[crate::qbase::table_model::FormField],
    fields: &[Field],
    text: &HashMap<(ViewId, u64), String>,
    selects: &HashMap<(ViewId, u64), Vec<u64>>,
    attach: &HashMap<(ViewId, u64), Vec<crate::qbase_attach_ui::FormAttachDraft>>,
    vid: ViewId,
) -> Vec<String> {
    let mut missing = Vec::new();
    for cf in config.iter().filter(|c| c.required) {
        let Some(f) = fields.iter().find(|f| f.id == cf.field) else {
            continue;
        };
        let empty = match f.ty {
            FieldType::SingleSelect | FieldType::MultiSelect | FieldType::Person => selects
                .get(&(vid, f.id))
                .map(|v| v.is_empty())
                .unwrap_or(true),
            FieldType::Attachment => attach
                .get(&(vid, f.id))
                .map(|v| v.is_empty())
                .unwrap_or(true),
            FieldType::Checkbox => false,
            _ => text
                .get(&(vid, f.id))
                .map(|v| v.trim().is_empty())
                .unwrap_or(true),
        };
        if empty {
            missing.push(f.name.clone());
        }
    }
    missing
}

/// A contiguous run of cells in one column, display order.
#[derive(Clone)]
pub struct QBaseCellSel {
    pub fid: u64,
    pub recs: Vec<RecId>,
}

/// Fill-handle drag: source range + row delta from the grab point.
#[derive(Clone)]
pub struct QBaseFillDrag {
    pub fid: u64,
    pub src: Vec<RecId>,
    pub displayed: Vec<RecId>,
    pub start_y: f32,
    pub row_h: f32,
    /// Rows dragged: >0 fills below, <0 fills above.
    pub delta: i32,
}

/// Form fields to show: the view config, or (empty config = a
/// Quiet-made form) all editable fields, primary required.
pub fn effective_form_config(
    table: &crate::qbase::table_model::Table,
    view: &View,
) -> Vec<crate::qbase::table_model::FormField> {
    if !view.opts.form.is_empty() {
        return view
            .opts
            .form
            .iter()
            .filter(|cf| table.field(cf.field).is_some())
            .cloned()
            .collect();
    }
    table
        .fields
        .iter()
        .filter(|f| !f.ty.computed())
        .enumerate()
        .map(|(i, f)| crate::qbase::table_model::FormField {
            field: f.id,
            required: i == 0,
            help: String::new(),
        })
        .collect()
}

/// Reserved form_text keys for title/desc/help drafts.
pub const FORM_TITLE_KEY: u64 = u64::MAX - 1;
pub const FORM_DESC_KEY: u64 = u64::MAX - 2;
pub const FORM_HELP_BASE: u64 = u64::MAX / 2;

fn form_focus_buffer(state: &mut QBaseState, focus: QBaseFormFocus) -> Option<&mut String> {
    let key = match focus {
        QBaseFormFocus::Value(vid, fid) => (vid, fid),
        QBaseFormFocus::Help(vid, fid) => (vid, FORM_HELP_BASE + fid),
        QBaseFormFocus::Title(vid) => (vid, FORM_TITLE_KEY),
        QBaseFormFocus::Desc(vid) => (vid, FORM_DESC_KEY),
    };
    Some(state.form_text.entry(key).or_default())
}

/// Which text input of the field editor owns typing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum QBaseFieldFocus {
    Name,
    Desc,
    Default,
    Formula,
    Prefix,
    Currency,
    OptionName(usize),
    NewOption,
}

/// Field editor draft. `fid: None` creates a field at `at`
/// (None = end); the draft is only written on 确定 (or Enter in
/// the name box for a new field, which then reopens blank for
/// continuous adding). Cancelling leaves the file untouched.
#[derive(Clone)]
pub struct QBaseFieldEdit {
    pub tid: TableId,
    pub fid: Option<u64>,
    pub at: Option<usize>,
    pub draft: Field,
    pub focus: QBaseFieldFocus,
    /// Name starts selected (new field): first keystroke replaces.
    pub name_selected: bool,
    pub type_open: bool,
    pub new_option: String,
    pub x: f32,
    pub y: f32,
}

/// Fill targets for a handle drag, in display space: existing
/// destination records (nearest the source first, as
/// `Doc::fill_series` expects) plus how many fresh rows a
/// downward drag past the last row must create (Feishu creates
/// them). Upward drags clamp at the first row.
pub fn fill_targets(displayed: &[RecId], src: &[RecId], delta: i32) -> (Vec<RecId>, usize, bool) {
    let idx: Vec<usize> = src
        .iter()
        .filter_map(|r| displayed.iter().position(|d| d == r))
        .collect();
    if idx.is_empty() || delta == 0 {
        return (vec![], 0, delta < 0);
    }
    let (lo, hi) = (*idx.iter().min().unwrap(), *idx.iter().max().unwrap());
    if delta > 0 {
        let n = delta as usize;
        let dst: Vec<RecId> = displayed.iter().skip(hi + 1).take(n).copied().collect();
        let overflow = n - dst.len();
        (dst, overflow, false)
    } else {
        let n = (-delta as usize).min(lo);
        let dst: Vec<RecId> = displayed[lo - n..lo].iter().rev().copied().collect();
        (dst, 0, true)
    }
}

/// The string a field-editor focus target edits.
fn field_edit_buffer(fe: &mut QBaseFieldEdit) -> Option<&mut String> {
    use QBaseFieldFocus as F;
    match fe.focus {
        F::Name => Some(&mut fe.draft.name),
        F::Desc => Some(&mut fe.draft.desc),
        F::Default => Some(&mut fe.draft.opts.default),
        F::Formula => Some(&mut fe.draft.opts.formula),
        F::Prefix => Some(&mut fe.draft.opts.prefix),
        F::Currency => Some(&mut fe.draft.opts.currency),
        F::OptionName(i) => fe.draft.opts.options.get_mut(i).map(|o| &mut o.name),
        F::NewOption => Some(&mut fe.new_option),
    }
}

fn field_edit_type(fe: &mut QBaseFieldEdit, ch: &str) {
    if fe.focus == QBaseFieldFocus::Name && fe.name_selected {
        fe.draft.name.clear();
        fe.name_selected = false;
    }
    if let Some(buf) = field_edit_buffer(fe) {
        buf.push_str(ch);
    }
}

fn field_edit_backspace(fe: &mut QBaseFieldEdit) {
    if fe.focus == QBaseFieldFocus::Name && fe.name_selected {
        fe.draft.name.clear();
        fe.name_selected = false;
        return;
    }
    if let Some(buf) = field_edit_buffer(fe) {
        buf.pop();
    }
}

/// GPUI drag payload for kanban cards. Never leaves the window.
#[derive(Clone)]
struct QBaseCardDrag {
    rel: String,
    rec: RecId,
    label: String,
}

pub(crate) struct QBaseCardGhost {
    label: String,
    bg: u32,
    border: u32,
    text: u32,
    accent: u32,
}

impl QBaseCardGhost {
    pub(crate) fn new(label: String, bg: u32, border: u32, text: u32, accent: u32) -> Self {
        Self {
            label,
            bg,
            border,
            text,
            accent,
        }
    }
}

impl Render for QBaseCardGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .py(px(5.))
            .rounded(px(6.))
            .bg(rgb(self.bg).opacity(0.92))
            .border_1()
            .border_color(c(self.border))
            .shadow_lg()
            .child(div().size(px(7.)).rounded_full().bg(c(self.accent)))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(c(self.text))
                    .child(self.label.clone()),
            )
    }
}

/// GPUI drag payload for select-option reorder in the field editor.
#[derive(Clone)]
pub(crate) struct QBaseOptDrag {
    pub(crate) rel: String,
    pub(crate) index: usize,
    pub(crate) label: String,
}

/// GPUI drag payload for column reorder.
#[derive(Clone)]
struct QBaseColDrag {
    rel: String,
    fid: u64,
    label: String,
}

fn view_icon(kind: ViewKind) -> &'static str {
    match kind {
        ViewKind::Kanban => "layout-dashboard",
        ViewKind::Calendar => "calendar",
        ViewKind::Gantt => "columns",
        ViewKind::Form => "list-checks",
        ViewKind::Gallery => "layout-grid",
        ViewKind::Grid => "table",
    }
}

/// Wall-clock ms (Value::Date) -> "YYYY-MM-DD" or "YYYY-MM-DDTHH:mm"
/// for the Calendar component (midnight = all-day).
fn date_value_text(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let mins = ms.rem_euclid(86_400_000) / 60_000;
    let day = crate::schema_calendar::format_day(days);
    if mins == 0 {
        day
    } else {
        format!("{day}T{:02}:{:02}", mins / 60, mins % 60)
    }
}

/// Calendar drop text -> wall-clock ms.
fn date_text_ms(text: &str) -> Option<i64> {
    let (days, mins) = crate::schema_calendar::parse_day(text)?;
    Some(days * 86_400_000 + mins.unwrap_or(0) as i64 * 60_000)
}

pub(crate) const SELECT_COLORS: [u32; 10] = [
    0x8a8f98, 0xe5534b, 0xd29922, 0x3fb950, 0x2f81f7, 0xa882ff, 0xf778ba, 0x39c5cf, 0xdb6d28,
    0xbc8cff,
];

pub(crate) fn field_icon(ty: FieldType) -> &'static str {
    match ty {
        FieldType::Text => "type",
        FieldType::Number => "hash",
        FieldType::Currency => "circle-dollar-sign",
        FieldType::Progress => "chart-bar",
        FieldType::Rating => "star",
        FieldType::SingleSelect | FieldType::MultiSelect => "list-checks",
        FieldType::Date | FieldType::CreatedTime | FieldType::ModifiedTime => "calendar",
        FieldType::Checkbox => "square-check",
        FieldType::Formula => "sigma",
        FieldType::Lookup => "search",
        FieldType::Link => "link",
        FieldType::Note => "file-text",
        FieldType::Attachment => "paperclip",
        FieldType::Person => "user",
        FieldType::Url => "globe",
        FieldType::Phone => "phone",
        FieldType::Email => "mail",
        FieldType::Location => "map-pin",
        FieldType::Barcode => "barcode",
        FieldType::AutoNumber => "list-ordered",
    }
}

pub(crate) fn editable(ty: FieldType) -> bool {
    !matches!(
        ty,
        FieldType::Formula
            | FieldType::Lookup
            | FieldType::AutoNumber
            | FieldType::CreatedTime
            | FieldType::ModifiedTime
            | FieldType::Link
    )
}

impl AppView {
    /// Load (or externally-changed reload) the doc for `rel`.
    pub(crate) fn qbase_ensure(&mut self, rel: &str) {
        let path = self.core.index.root.join(rel);
        let stamp = sqlite::stamp(&path);
        let state = self.data.qbase_states.entry(rel.to_string()).or_default();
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
        let path = self.core.index.root.join(rel);
        let Some(state) = self.data.qbase_states.get_mut(rel) else {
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

    pub(crate) fn qbase_table_id(&self, rel: &str) -> Option<TableId> {
        let state = self.data.qbase_states.get(rel)?;
        let doc = state.doc.as_ref()?;
        doc.base.tables.get(state.table_idx).map(|t| t.id)
    }

    /// The view shown for table `tid` in the leaf (selection, else first).
    pub(crate) fn qbase_selected_view<'a>(
        state: &'a QBaseState,
        table: &'a crate::qbase::table_model::Table,
    ) -> Option<&'a View> {
        state
            .view_sel
            .get(&table.id)
            .and_then(|vid| table.view(*vid))
            .or_else(|| table.views.first())
    }

    fn qbase_commit_view_rename(&mut self, rel: &str) {
        let Some(tid) = self.qbase_table_id(rel) else {
            return;
        };
        let taken = self
            .data
            .qbase_states
            .get_mut(rel)
            .and_then(|s| s.renaming_view.take());
        if let Some((vid, name)) = taken {
            if let Some(s) = self.data.qbase_states.get_mut(rel) {
                if let Some(doc) = &mut s.doc {
                    if !doc.rename_view(tid, vid, &name) {
                        self.core.status_msg = "视图名为空或与已有视图重名，未改名".into();
                    }
                }
            }
            self.qbase_save(rel);
        }
    }

    fn qbase_add_view_menu(&mut self, rel: String, x: f32, y: f32) {
        use menu::MenuItem as M;
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        let mut items = Vec::new();
        for kind in ViewKind::ALL.iter().copied() {
            let id = format!("view-{}", kind.short());
            a.insert(
                id.clone(),
                MenuAction::QBaseAddView {
                    rel: rel.clone(),
                    kind,
                },
            );
            items.push(M::new(&id, kind.label()).icon(view_icon(kind)));
        }
        self.open_menu(x, y, items, a);
    }

    fn qbase_view_menu(&mut self, rel: String, vid: ViewId, can_delete: bool, x: f32, y: f32) {
        use menu::MenuItem as M;
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        a.insert(
            "rename".into(),
            MenuAction::QBaseRenameView {
                rel: rel.clone(),
                vid,
            },
        );
        a.insert(
            "dup".into(),
            MenuAction::QBaseDuplicateView {
                rel: rel.clone(),
                vid,
            },
        );
        let mut items = vec![
            M::new("rename", "重命名视图").icon("pen"),
            M::new("dup", "复制视图").icon("copy"),
        ];
        if can_delete {
            a.insert("del".into(), MenuAction::QBaseDeleteView { rel, vid });
            items.push(M::new("del", "删除视图").icon("trash").danger().sep());
        }
        self.open_menu(x, y, items, a);
    }

    /// Pick the field a view slot points at: kanban `stack`,
    /// calendar `date` / `end`.
    pub(crate) fn qbase_view_field_menu(
        &mut self,
        rel: String,
        vid: ViewId,
        slot: &'static str,
        x: f32,
        y: f32,
    ) {
        use menu::MenuItem as M;
        let Some(tid) = self.qbase_table_id(&rel) else {
            return;
        };
        let Some(table) = self
            .data
            .qbase_states
            .get(&rel)
            .and_then(|s| s.doc.as_ref())
            .and_then(|doc| doc.base.table(tid))
            .cloned()
        else {
            return;
        };
        let current = table.view(vid).and_then(|v| match slot {
            "stack" => v.opts.stack,
            "end" => v.opts.end,
            "progress" => v.opts.progress,
            "group" => v.opts.group,
            "cover" => v.opts.cover,
            _ => v.opts.date,
        });
        let want = |ty: FieldType| match slot {
            "stack" | "group" => matches!(ty, FieldType::SingleSelect | FieldType::Person),
            "progress" => matches!(ty, FieldType::Progress | FieldType::Number),
            "cover" => matches!(ty, FieldType::Attachment | FieldType::Url | FieldType::Text),
            _ => ty == FieldType::Date,
        };
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        let mut items = Vec::new();
        for f in table.fields.iter().filter(|f| want(f.ty)) {
            let id = format!("vf-{}", f.id);
            a.insert(
                id.clone(),
                MenuAction::QBaseViewField {
                    rel: rel.clone(),
                    vid,
                    slot,
                    fid: Some(f.id),
                },
            );
            let mut item = M::new(&id, &f.name).icon(field_icon(f.ty));
            if current == Some(f.id) {
                item = item.icon("check");
            }
            items.push(item);
        }
        if items.is_empty() {
            items.push(M::new(
                "none",
                match slot {
                    "stack" | "group" => "还没有单选字段，先在表格加一列单选",
                    "progress" => "还没有进度/数字字段，先在表格加一列",
                    "cover" => "还没有附件字段，先在表格加一列附件",
                    _ => "还没有日期字段，先在表格加一列日期",
                },
            ));
        }
        if matches!(slot, "end" | "progress" | "group" | "cover") {
            a.insert(
                "vf-none".into(),
                MenuAction::QBaseViewField {
                    rel,
                    vid,
                    slot,
                    fid: None,
                },
            );
            items.push(
                M::new(
                    "vf-none",
                    match slot {
                        "end" => "（无结束日期）",
                        "progress" => "（不显示进度）",
                        "cover" => "（自动：首个附件字段）",
                        _ => "（不分组）",
                    },
                )
                .sep(),
            );
        }
        self.open_menu(x, y, items, a);
    }

    fn qbase_commit_field_rename(&mut self, rel: &str) {
        let Some(tid) = self.qbase_table_id(rel) else {
            return;
        };
        let taken = self
            .data
            .qbase_states
            .get_mut(rel)
            .and_then(|s| s.renaming_field.take());
        if let Some((fid, name)) = taken {
            if name.trim().is_empty() {
                self.core.status_msg = "字段名不能为空".into();
                return;
            }
            if let Some(s) = self.data.qbase_states.get_mut(rel) {
                if let Some(doc) = &mut s.doc {
                    if let Some(mut f) = doc.base.table(tid).and_then(|t| t.field(fid)).cloned() {
                        f.name = name.trim().to_string();
                        doc.change_field(tid, f);
                    }
                }
            }
            self.qbase_save(rel);
        }
    }

    /// Open the Feishu-style field editor for an existing field.
    fn qbase_open_field_edit(&mut self, rel: &str, fid: u64, x: f32, y: f32) {
        let Some(tid) = self.qbase_table_id(rel) else {
            return;
        };
        let Some(draft) = self
            .data
            .qbase_states
            .get(rel)
            .and_then(|s| s.doc.as_ref())
            .and_then(|doc| doc.base.table(tid))
            .and_then(|tb| tb.field(fid))
            .cloned()
        else {
            return;
        };
        self.qbase_commit_edit(rel);
        self.set_active_input(ActiveInput::BaseCell);
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            s.field_edit = Some(QBaseFieldEdit {
                tid,
                fid: Some(fid),
                at: None,
                draft,
                focus: QBaseFieldFocus::Name,
                name_selected: false,
                type_open: false,
                new_option: String::new(),
                x,
                y,
            });
        }
    }

    /// Open the field editor for a new field (`at`: insert index,
    /// None = end). Name pre-filled and selected, Feishu-style.
    fn qbase_open_new_field(&mut self, rel: &str, at: Option<usize>, x: f32, y: f32) {
        let Some(tid) = self.qbase_table_id(rel) else {
            return;
        };
        let name = self
            .data
            .qbase_states
            .get(rel)
            .and_then(|s| s.doc.as_ref())
            .and_then(|doc| doc.base.table(tid))
            .map(|tb| tb.free_field_name("文本", None))
            .unwrap_or_else(|| "文本".into());
        self.qbase_commit_edit(rel);
        self.set_active_input(ActiveInput::BaseCell);
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            s.field_edit = Some(QBaseFieldEdit {
                tid,
                fid: None,
                at,
                draft: Field {
                    id: 0,
                    name,
                    ty: FieldType::Text,
                    opts: FieldOpts::default(),
                    desc: String::new(),
                },
                focus: QBaseFieldFocus::Name,
                name_selected: true,
                type_open: false,
                new_option: String::new(),
                x,
                y,
            });
        }
    }

    /// Write the field-editor draft. Returns false (panel stays
    /// open) on an empty name. Type changes go through the
    /// engine's `change_field`, which converts cell values
    /// (numbers/dates/selects carried over, the rest parsed from
    /// their display text; unparseable becomes empty).
    pub(crate) fn qbase_field_edit_confirm(&mut self, rel: &str) -> bool {
        let Some(fe) = self
            .data
            .qbase_states
            .get(rel)
            .and_then(|s| s.field_edit.clone())
        else {
            return true;
        };
        if fe.draft.name.trim().is_empty() {
            self.core.status_msg = "字段名不能为空".into();
            return false;
        }
        let mut draft = fe.draft.clone();
        draft.name = draft.name.trim().to_string();
        // A pending new-option text counts as an option too.
        if draft.ty.select() && !fe.new_option.trim().is_empty() {
            let color = (draft.opts.options.len() % 10) as u8;
            draft
                .opts
                .options
                .push(crate::qbase::table_model::SelectOption {
                    id: 0,
                    name: fe.new_option.trim().to_string(),
                    color,
                });
        }
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            if let Some(doc) = &mut s.doc {
                // Fresh option ids for options created in the panel.
                for o in &mut draft.opts.options {
                    if o.id == 0 {
                        o.id = doc.base.new_id();
                    }
                }
                match fe.fid {
                    Some(_) => {
                        doc.change_field(fe.tid, draft);
                    }
                    None => {
                        doc.add_field(fe.tid, fe.at, &draft.name, draft.ty, draft.opts.clone());
                        // desc is not part of add_field; set it after.
                        if !draft.desc.is_empty() {
                            if let Some(mut f) = doc
                                .base
                                .table(fe.tid)
                                .and_then(|tb| tb.fields.iter().find(|f| f.name == draft.name))
                                .cloned()
                            {
                                f.desc = draft.desc.clone();
                                doc.change_field(fe.tid, f);
                            }
                        }
                    }
                }
            }
            s.field_edit = None;
        }
        self.qbase_save(rel);
        true
    }

    /// Enter inside the field editor: in the new-option box it
    /// adds the option; for a new field it confirms and reopens
    /// a blank editor (continuous adding); otherwise confirms.
    fn qbase_field_edit_enter(&mut self, rel: &str) {
        let Some(fe) = self
            .data
            .qbase_states
            .get(rel)
            .and_then(|s| s.field_edit.clone())
        else {
            return;
        };
        if fe.focus == QBaseFieldFocus::NewOption {
            if !fe.new_option.trim().is_empty() {
                if let Some(s) = self.data.qbase_states.get_mut(rel) {
                    if let Some(fe) = &mut s.field_edit {
                        let color = (fe.draft.opts.options.len() % 10) as u8;
                        fe.draft
                            .opts
                            .options
                            .push(crate::qbase::table_model::SelectOption {
                                id: 0,
                                name: fe.new_option.trim().to_string(),
                                color,
                            });
                        fe.new_option.clear();
                    }
                }
            }
            return;
        }
        let continuous = fe.fid.is_none();
        let (x, y) = (fe.x, fe.y);
        if self.qbase_field_edit_confirm(rel) && continuous {
            self.qbase_open_new_field(rel, None, x, y);
        }
    }

    /// Fill-handle drag tracking (root/grid mouse-move).
    fn qbase_fill_move(&mut self, rel: &str, y: f32) -> bool {
        let Some(s) = self.data.qbase_states.get_mut(rel) else {
            return false;
        };
        let Some(fd) = &mut s.fill_drag else {
            return false;
        };
        let delta = ((y - fd.start_y) / fd.row_h.max(1.)).round() as i32;
        if delta != fd.delta {
            fd.delta = delta;
            true
        } else {
            false
        }
    }

    /// Fill-handle release: write the series (creating rows when
    /// dragged past the end), one undo step, selection grows to
    /// cover source + filled range.
    fn qbase_fill_up(&mut self, rel: &str) {
        let Some(fd) = self
            .data
            .qbase_states
            .get_mut(rel)
            .and_then(|s| s.fill_drag.take())
        else {
            return;
        };
        if fd.delta == 0 {
            return;
        }
        let Some(tid) = self.qbase_table_id(rel) else {
            return;
        };
        let (dst, overflow, up) = fill_targets(&fd.displayed, &fd.src, fd.delta);
        if dst.is_empty() && overflow == 0 {
            return;
        }
        self.qbase_commit_edit(rel);
        let mut filled: Vec<RecId> = vec![];
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            if let Some(doc) = &mut s.doc {
                let mut all_dst = dst.clone();
                if overflow > 0 {
                    // Feishu creates the rows a downward fill runs
                    // past; joined so the whole fill undoes once.
                    let new = doc.add_records(tid, None, overflow, &[]);
                    all_dst.extend(new);
                    doc.fill_series_joined(
                        tid,
                        &fd.src,
                        &all_dst,
                        &[fd.fid],
                        up,
                        crate::qbase::table_model::fill::Fill::Series,
                    );
                } else {
                    doc.fill_series(
                        tid,
                        &fd.src,
                        &all_dst,
                        &[fd.fid],
                        up,
                        crate::qbase::table_model::fill::Fill::Series,
                    );
                }
                filled = all_dst;
            }
        }
        self.qbase_save(rel);
        // Selection covers source + filled, in display order.
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            let mut recs: Vec<RecId> = fd.src.clone();
            recs.extend(filled.iter().copied());
            let order: Vec<RecId> = s
                .doc
                .as_ref()
                .and_then(|doc| doc.base.table(tid))
                .map(|tb| tb.records.iter().map(|r| r.id).collect())
                .unwrap_or_default();
            recs.sort_by_key(|r| order.iter().position(|o| o == r).unwrap_or(usize::MAX));
            recs.dedup();
            s.cell_sel = Some(QBaseCellSel { fid: fd.fid, recs });
        }
        self.core.status_msg = "已填充（⌘Z 撤销）".into();
    }

    /// Commit a filter/color-rule value edit into the selected view.
    fn qbase_commit_filter_edit(&mut self, rel: &str) {
        let Some(tid) = self.qbase_table_id(rel) else {
            return;
        };
        let (taken, panel, vid) = {
            let Some(s) = self.data.qbase_states.get_mut(rel) else {
                return;
            };
            let vid = s
                .doc
                .as_ref()
                .and_then(|doc| doc.base.table(tid))
                .and_then(|tb| Self::qbase_selected_view(s, tb).map(|v| v.id));
            (s.filter_edit.take(), s.panel, vid)
        };
        if let (Some((idx, value)), Some(vid)) = (taken, vid) {
            if let Some(s) = self.data.qbase_states.get_mut(rel) {
                if let Some(doc) = &mut s.doc {
                    doc.edit_view(tid, vid, |v| {
                        if panel == Some("color") {
                            if let Some(rule) = v.opts.colors.get_mut(idx) {
                                if let Some(cond) = rule.filter.conds.first_mut() {
                                    cond.value = value;
                                }
                            }
                        } else if let Some(cond) = v.opts.filter.conds.get_mut(idx) {
                            cond.value = value;
                        }
                    });
                }
            }
            self.qbase_save(rel);
        }
    }

    /// Add a record (toolbar / bottom row), optionally with defaults,
    /// and start editing its title.
    fn qbase_add_record(&mut self, rel: &str, tid: TableId) {
        self.qbase_commit_edit(rel);
        self.qbase_focus_table(rel, tid);
        let mut new_rec = None;
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            if let Some(doc) = &mut s.doc {
                new_rec = doc.add_records(tid, None, 1, &[]).first().copied();
            }
        }
        self.qbase_save(rel);
        if let (Some(rec), Some(pid)) = (
            new_rec,
            self.data
                .qbase_states
                .get(rel)
                .and_then(|s| s.doc.as_ref())
                .and_then(|doc| doc.base.table(tid))
                .and_then(|tb| tb.fields.first().map(|f| f.id)),
        ) {
            self.set_active_input(ActiveInput::BaseCell);
            if let Some(s) = self.data.qbase_states.get_mut(rel) {
                s.editing = Some((rec, pid, String::new()));
            }
        }
    }

    /// Point the shared per-file state at table `tid` — embedded
    /// grids (qdoc DataTable / .md embed) may show a different table
    /// than the leaf's tab, and cell-edit/menu actions resolve
    /// through `table_idx`, so interacting with an embed focuses
    /// its table first.
    pub(crate) fn qbase_focus_table(&mut self, rel: &str, tid: TableId) {
        if let Some(state) = self.data.qbase_states.get_mut(rel) {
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
        self.data
            .qbase_states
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
        while self.core.index.root.join(&rel).exists() {
            n += 1;
            rel = format!("{prefix}未命名多维表 {n}.sqlite");
        }
        let base = Base::blank(field::now());
        match sqlite::create(&self.core.index.root.join(&rel), &base) {
            Ok(()) => {
                self.core.index.upsert_other_file(&rel);
                Some(rel)
            }
            Err(e) => {
                self.core.status_msg = format!("新建多维表失败：{e:#}");
                None
            }
        }
    }

    pub(crate) fn qbase_commit_edit(&mut self, rel: &str) {
        let Some(state) = self.data.qbase_states.get_mut(rel) else {
            return;
        };
        let Some((rec, fid, buffer)) = state.editing.take() else {
            return;
        };
        let Some(tid) = self.qbase_table_id(rel) else {
            return;
        };
        let Some(state) = self.data.qbase_states.get_mut(rel) else {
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

    /// Leave a form input; title/desc/help drafts commit to the
    /// view config in `_views`.
    pub(crate) fn qbase_form_blur(&mut self, rel: &str) {
        let Some(tid) = self.qbase_table_id(rel) else {
            return;
        };
        let focus = self
            .data
            .qbase_states
            .get_mut(rel)
            .and_then(|s| s.form_focus.take());
        let Some(focus) = focus else { return };
        let (vid, key) = match focus {
            QBaseFormFocus::Value(_, _) => return,
            QBaseFormFocus::Help(vid, fid) => (vid, FORM_HELP_BASE + fid),
            QBaseFormFocus::Title(vid) => (vid, FORM_TITLE_KEY),
            QBaseFormFocus::Desc(vid) => (vid, FORM_DESC_KEY),
        };
        let draft = self
            .data
            .qbase_states
            .get_mut(rel)
            .and_then(|s| s.form_text.remove(&(vid, key)))
            .unwrap_or_default();
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            if let Some(doc) = &mut s.doc {
                doc.edit_view(tid, vid, |v| match focus {
                    QBaseFormFocus::Title(_) => v.opts.form_title = draft.clone(),
                    QBaseFormFocus::Desc(_) => v.opts.form_desc = draft.clone(),
                    QBaseFormFocus::Help(_, fid) => {
                        if let Some(cf) = v.opts.form.iter_mut().find(|c| c.field == fid) {
                            cf.help = draft.clone();
                        }
                    }
                    QBaseFormFocus::Value(_, _) => {}
                });
            }
        }
        self.qbase_save(rel);
    }

    /// Submit a form view: required check (attachments included),
    /// store attachment drafts into the vault, then create the
    /// record with the draft values (one undo step) and show
    /// success. Any failure rolls the stored files back and keeps
    /// the drafts, so a failed submit leaves no orphan files.
    pub(crate) fn qbase_form_submit(&mut self, rel: &str, tid: TableId, vid: ViewId) {
        self.qbase_form_blur(rel);
        let Some(state) = self.data.qbase_states.get(rel) else {
            return;
        };
        let Some(doc) = &state.doc else { return };
        let Some(table) = doc.base.table(tid).cloned() else {
            return;
        };
        let Some(view) = table.view(vid).cloned() else {
            return;
        };
        let config = effective_form_config(&table, &view);
        let missing = form_missing_required(
            &config,
            &table.fields,
            &state.form_text,
            &state.form_selects,
            &state.form_attach,
            vid,
        );
        if !missing.is_empty() {
            if let Some(s) = self.data.qbase_states.get_mut(rel) {
                s.form_error = Some(format!("必填项未填：{}", missing.join("、")));
                s.form_done = None;
            }
            return;
        }
        // Snapshot drafts; storing attachments needs &mut self.
        let form_text = state.form_text.clone();
        let form_checks = state.form_checks.clone();
        let form_selects = state.form_selects.clone();
        let form_attach = state.form_attach.clone();
        let base_ids = doc.base.ids.clone();
        // Store attachment drafts first; a failure here (or in the
        // record save below) deletes everything stored so far.
        let mut attach_values: HashMap<u64, Value> = HashMap::new();
        let mut stored_all: Vec<String> = Vec::new();
        for cf in &config {
            let Some(f) = table.field(cf.field) else {
                continue;
            };
            if f.ty != FieldType::Attachment {
                continue;
            }
            let drafts = form_attach.get(&(vid, f.id)).cloned().unwrap_or_default();
            if drafts.is_empty() {
                continue;
            }
            match self.qbase_form_attach_store(rel, &drafts) {
                Ok((files, stored)) => {
                    stored_all.extend(stored);
                    attach_values.insert(f.id, crate::qbase_attach_ui::attach_value(files));
                }
                Err(e) => {
                    self.qbase_form_attach_rollback(&stored_all);
                    if let Some(s) = self.data.qbase_states.get_mut(rel) {
                        s.form_error =
                            Some(format!("附件保存失败：{e}（已选附件保留，可移除后重试）"));
                        s.form_done = None;
                    }
                    return;
                }
            }
        }
        // Parse draft values by field type.
        let mut cells: Vec<(u64, Value)> = Vec::new();
        for cf in &config {
            let Some(f) = table.field(cf.field) else {
                continue;
            };
            let value = match f.ty {
                FieldType::Attachment => attach_values.remove(&f.id).unwrap_or(Value::Empty),
                FieldType::SingleSelect | FieldType::MultiSelect | FieldType::Person => {
                    let ids = form_selects.get(&(vid, f.id)).cloned().unwrap_or_default();
                    if ids.is_empty() {
                        Value::Empty
                    } else {
                        Value::Select(ids)
                    }
                }
                FieldType::Checkbox => {
                    Value::Bool(form_checks.get(&(vid, f.id)).copied().unwrap_or(false))
                }
                _ => {
                    let text = form_text.get(&(vid, f.id)).cloned().unwrap_or_default();
                    if text.trim().is_empty() {
                        Value::Empty
                    } else {
                        let mut f2 = f.clone();
                        let mut ids = base_ids.clone();
                        crate::qbase::table_model::field::parse_new(&mut f2, text.trim(), &mut ids)
                    }
                }
            };
            if !value.is_empty() {
                cells.push((f.id, value));
            }
        }
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            if let Some(doc) = &mut s.doc {
                doc.add_records(tid, None, 1, &cells);
            }
        }
        self.qbase_save(rel);
        let save_error = self
            .data
            .qbase_states
            .get(rel)
            .and_then(|s| s.error.clone());
        if let Some(e) = save_error {
            // Record did not land: undo it and delete the stored
            // attachments; drafts stay so the user can retry.
            if let Some(s) = self.data.qbase_states.get_mut(rel) {
                if let Some(doc) = &mut s.doc {
                    doc.undo();
                }
                s.form_error = Some(format!("{e}（附件未保留，可重试提交）"));
                s.form_done = None;
            }
            self.qbase_form_attach_rollback(&stored_all);
            self.qbase_save(rel);
            return;
        }
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            s.form_text.retain(|(v, _), _| *v != vid);
            s.form_checks.retain(|(v, _), _| *v != vid);
            s.form_selects.retain(|(v, _), _| *v != vid);
            s.form_attach.retain(|(v, _), _| *v != vid);
            s.form_attach_focus = None;
            s.form_error = None;
            s.form_done = Some(vid);
            s.form_focus = None;
        }
    }

    /// Keyboard for qbase inline edit. Returns true when consumed.
    /// A qbase inline input (cell edit / rename / filter / search)
    /// owns typing via key_char. While true the platform text-input
    /// handler must decline (accepts_text_input = false) or macOS
    /// consumes the characters before key_down ever sees them —
    /// critical inside a qdoc DataTable embed, where the block
    /// editor now registers its handler.
    pub(crate) fn qbase_keyboard_active(&self) -> bool {
        self.data.qbase_states.values().any(|s| {
            s.editing.is_some()
                || s.renaming_view.is_some()
                || s.renaming_field.is_some()
                || s.filter_edit.is_some()
                || s.search_active
                || s.field_edit.is_some()
                || s.form_focus.is_some()
                || s.form_attach_focus.is_some()
                || s.note_pick.is_some()
                || s.attach_edit.is_some()
        })
    }

    pub fn qbase_key(&mut self, ks: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        let secondary = ks.modifiers.control || ks.modifiers.platform;
        let Some(rel) = self
            .data
            .qbase_states
            .iter()
            .find(|(_, s)| {
                s.editing.is_some()
                    || s.renaming_view.is_some()
                    || s.renaming_field.is_some()
                    || s.filter_edit.is_some()
                    || s.search_active
                    || s.field_edit.is_some()
                    || s.form_focus.is_some()
                    || s.form_attach_focus.is_some()
                    || s.note_pick.is_some()
                    || s.attach_edit.is_some()
                    || (ks.key == "escape" && s.csv_import.is_some())
                    || (ks.key == "escape" && s.cal_pick.is_some())
            })
            .map(|(r, _)| r.clone())
        else {
            return false;
        };
        if ks.key == "escape"
            && self
                .data
                .qbase_states
                .get(&rel)
                .map(|s| s.csv_import.is_some())
                .unwrap_or(false)
        {
            if let Some(s) = self.data.qbase_states.get_mut(&rel) {
                s.csv_import = None;
            }
            return true;
        }
        // Note picker owns the keyboard while open.
        if self
            .data
            .qbase_states
            .get(&rel)
            .map(|s| s.note_pick.is_some())
            .unwrap_or(false)
        {
            match ks.key.as_str() {
                "escape" => {
                    if let Some(s) = self.data.qbase_states.get_mut(&rel) {
                        s.note_pick = None;
                    }
                }
                "enter" => {
                    let (index, query) = self
                        .data
                        .qbase_states
                        .get(&rel)
                        .and_then(|s| s.note_pick.as_ref().map(|p| (p.index, p.query.clone())))
                        .unwrap_or_default();
                    if let Some(target) = self.qbase_note_candidates(&query).get(index).cloned() {
                        self.qbase_note_pick_apply(&rel, Some(&target));
                    }
                }
                "up" | "down" => {
                    let query = self
                        .data
                        .qbase_states
                        .get(&rel)
                        .and_then(|s| s.note_pick.as_ref().map(|p| p.query.clone()))
                        .unwrap_or_default();
                    let count = self.qbase_note_candidates(&query).len();
                    if let Some(s) = self.data.qbase_states.get_mut(&rel) {
                        if let Some(p) = &mut s.note_pick {
                            if count > 0 {
                                p.index = if ks.key == "down" {
                                    (p.index + 1).min(count - 1)
                                } else {
                                    p.index.saturating_sub(1)
                                };
                            }
                        }
                    }
                }
                "backspace" => {
                    if let Some(s) = self.data.qbase_states.get_mut(&rel) {
                        if let Some(p) = &mut s.note_pick {
                            p.query.pop();
                            p.index = 0;
                        }
                    }
                }
                _ => {
                    if !secondary {
                        if let Some(ch) = &ks.key_char {
                            if let Some(s) = self.data.qbase_states.get_mut(&rel) {
                                if let Some(p) = &mut s.note_pick {
                                    p.query.push_str(ch);
                                    p.index = 0;
                                }
                            }
                        }
                    }
                }
            }
            cx.notify();
            return true;
        }
        // Attachment editor: Cmd+V pastes a clipboard image into
        // the cell; other keys fall through (Esc closes below).
        if secondary && ks.key == "v" {
            if let Some(edit) = self
                .data
                .qbase_states
                .get(&rel)
                .and_then(|s| s.attach_edit.clone())
            {
                let image = cx.read_from_clipboard().and_then(|item| {
                    item.entries().iter().find_map(|e| match e {
                        gpui::ClipboardEntry::Image(img) => Some(img.clone()),
                        _ => None,
                    })
                });
                if let Some(img) = image {
                    self.qbase_attach_add_image(&rel, edit.rec, edit.fid, &img.bytes);
                } else {
                    self.core.status_msg = "剪贴板里没有图片".into();
                }
                cx.notify();
                return true;
            }
            // Form attachment control focused: paste into the draft.
            if let Some((vid, fid)) = self
                .data
                .qbase_states
                .get(&rel)
                .and_then(|s| s.form_attach_focus)
            {
                let image = cx.read_from_clipboard().and_then(|item| {
                    item.entries().iter().find_map(|e| match e {
                        gpui::ClipboardEntry::Image(img) => Some(img.clone()),
                        _ => None,
                    })
                });
                if let Some(img) = image {
                    self.qbase_form_attach_add_image(&rel, vid, fid, &img.bytes);
                } else {
                    self.core.status_msg = "剪贴板里没有图片".into();
                }
                cx.notify();
                return true;
            }
        }
        match ks.key.as_str() {
            "escape" => {
                // Field editor: Esc first closes the type picker,
                // then cancels the whole draft (nothing written).
                let fe_open = self
                    .data
                    .qbase_states
                    .get(&rel)
                    .and_then(|s| s.field_edit.as_ref())
                    .map(|fe| fe.type_open);
                if let Some(type_open) = fe_open {
                    if let Some(s) = self.data.qbase_states.get_mut(&rel) {
                        if type_open {
                            if let Some(fe) = &mut s.field_edit {
                                fe.type_open = false;
                            }
                        } else {
                            s.field_edit = None;
                        }
                    }
                    cx.notify();
                    return true;
                }
                if let Some(s) = self.data.qbase_states.get_mut(&rel) {
                    s.editing = None;
                    s.renaming_view = None;
                    s.renaming_field = None;
                    s.filter_edit = None;
                    s.search_active = false;
                    s.search.clear();
                    s.cal_pick = None;
                    s.form_focus = None;
                    s.form_attach_focus = None;
                    s.attach_edit = None;
                }
            }
            "enter" => {
                if self
                    .data
                    .qbase_states
                    .get(&rel)
                    .map(|s| s.field_edit.is_some())
                    .unwrap_or(false)
                {
                    self.qbase_field_edit_enter(&rel);
                    cx.notify();
                    return true;
                }
                let st = self.data.qbase_states.get(&rel);
                if st.map(|s| s.form_focus.is_some()).unwrap_or(false) {
                    self.qbase_form_blur(&rel);
                } else if st.map(|s| s.renaming_view.is_some()).unwrap_or(false) {
                    self.qbase_commit_view_rename(&rel);
                } else if st.map(|s| s.renaming_field.is_some()).unwrap_or(false) {
                    self.qbase_commit_field_rename(&rel);
                } else if st.map(|s| s.filter_edit.is_some()).unwrap_or(false) {
                    self.qbase_commit_filter_edit(&rel);
                } else if st.map(|s| s.search_active).unwrap_or(false) {
                    if let Some(s) = self.data.qbase_states.get_mut(&rel) {
                        s.search_active = false;
                    }
                } else {
                    self.qbase_commit_edit(&rel);
                }
            }
            "backspace" => {
                if let Some(s) = self.data.qbase_states.get_mut(&rel) {
                    if let Some(fe) = &mut s.field_edit {
                        field_edit_backspace(fe);
                    } else if let Some((_, _, buf)) = &mut s.editing {
                        buf.pop();
                    } else if let Some((_, buf)) = &mut s.renaming_view {
                        buf.pop();
                    } else if let Some((_, buf)) = &mut s.renaming_field {
                        buf.pop();
                    } else if let Some((_, buf)) = &mut s.filter_edit {
                        buf.pop();
                    } else if s.search_active {
                        s.search.pop();
                    } else if let Some(focus) = s.form_focus {
                        if let Some(buf) = form_focus_buffer(s, focus) {
                            buf.pop();
                        }
                    }
                }
            }
            "z" if secondary && ks.modifiers.shift => {
                if let Some(s) = self.data.qbase_states.get_mut(&rel) {
                    if let Some(doc) = &mut s.doc {
                        doc.redo();
                    }
                }
                self.qbase_save(&rel);
            }
            "z" if secondary => {
                if let Some(s) = self.data.qbase_states.get_mut(&rel) {
                    if let Some(doc) = &mut s.doc {
                        doc.undo();
                    }
                }
                self.qbase_save(&rel);
            }
            _ => {
                if !secondary {
                    if let Some(ch) = &ks.key_char {
                        if let Some(s) = self.data.qbase_states.get_mut(&rel) {
                            if let Some(fe) = &mut s.field_edit {
                                field_edit_type(fe, ch);
                            } else if let Some((_, _, buf)) = &mut s.editing {
                                buf.push_str(ch);
                            } else if let Some((_, buf)) = &mut s.renaming_view {
                                buf.push_str(ch);
                            } else if let Some((_, buf)) = &mut s.renaming_field {
                                buf.push_str(ch);
                            } else if let Some((_, buf)) = &mut s.filter_edit {
                                buf.push_str(ch);
                            } else if s.search_active {
                                s.search.push_str(ch);
                            } else if let Some(focus) = s.form_focus {
                                if let Some(buf) = form_focus_buffer(s, focus) {
                                    buf.push_str(ch);
                                }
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
            self.core.status_msg = format!("已新建多维表 {rel}");
        }
    }

    /// Sample-vault demo 多维表, generated at runtime (binary .sqlite
    /// cannot ride the snapshot push). Only for the sample vault,
    /// recognized by its marker files; never touches user vaults.
    pub fn ensure_sample_qbase(&mut self) {
        let root = &self.core.index.root;
        let rel = "项目/项目管理.sqlite";
        if !root.join("欢迎使用 obnote.md").exists() || !root.join("项目/项目数据库.base").exists()
        {
            return;
        }
        ensure_demo_covers(root);
        if root.join(rel).exists() {
            // Demo file generated by an older build: top up the
            // board/calendar views (sample vault + demo table only).
            if let Ok(base) = sqlite::load(&root.join(rel)) {
                let mut doc = Doc::new(base);
                if let Some(table) = doc.base.tables.first().cloned() {
                    let tid = table.id;
                    if table.name == "项目管理" {
                        let mut changed = false;
                        for (kind, name) in [
                            (ViewKind::Kanban, "看板"),
                            (ViewKind::Calendar, "日历"),
                            (ViewKind::Gantt, "甘特"),
                            (ViewKind::Form, "表单"),
                            (ViewKind::Gallery, "画廊"),
                        ] {
                            if !table.views.iter().any(|v| v.kind == kind) {
                                doc.add_view(tid, kind, name);
                                changed = true;
                            }
                        }
                        // Top up the Note field for demo files
                        // generated before Note linking landed.
                        if !table.fields.iter().any(|f| f.ty == FieldType::Note) {
                            if let Some(note_fid) = doc.add_field(
                                tid,
                                None,
                                "关联笔记",
                                FieldType::Note,
                                FieldOpts::default(),
                            ) {
                                let hrefs = [
                                    "GPUI 复刻计划.md",
                                    "数据层设计.md",
                                    "插件系统设计.md",
                                    "日历插件验收.md",
                                    "富文档演示.xml",
                                    "已删除的笔记.md",
                                ];
                                let recs: Vec<RecId> = table.records.iter().map(|r| r.id).collect();
                                let cells: Vec<(RecId, u64, Value)> = recs
                                    .iter()
                                    .zip(hrefs.iter())
                                    .map(|(rec, href)| {
                                        (*rec, note_fid, Value::Text(href.to_string()))
                                    })
                                    .collect();
                                doc.set_cells(tid, cells);
                                changed = true;
                            }
                        }
                        // Top up the cover field for demo files
                        // generated before the gallery view landed.
                        if !table.fields.iter().any(|f| f.ty == FieldType::Attachment) {
                            if let Some(cover_fid) = doc.add_field(
                                tid,
                                None,
                                "封面",
                                FieldType::Attachment,
                                FieldOpts::default(),
                            ) {
                                let paths = [
                                    "../附件/画廊封面/cover-1.png",
                                    "../附件/画廊封面/cover-2.png",
                                    "../附件/画廊封面/cover-3.png",
                                    "../附件/画廊封面/cover-4.png",
                                    "../附件/架构图.svg",
                                ];
                                let recs: Vec<RecId> = table.records.iter().map(|r| r.id).collect();
                                let cells: Vec<(RecId, u64, Value)> = recs
                                    .iter()
                                    .zip(paths.iter())
                                    .map(|(rec, path)| {
                                        (
                                            *rec,
                                            cover_fid,
                                            Value::Files(vec![
                                                crate::qbase::table_model::Attachment {
                                                    name: path
                                                        .rsplit('/')
                                                        .next()
                                                        .unwrap_or(path)
                                                        .into(),
                                                    path: path.to_string(),
                                                },
                                            ]),
                                        )
                                    })
                                    .collect();
                                doc.set_cells(tid, cells);
                                // The form view predates the cover
                                // field; add it so the upload
                                // control shows in the demo form.
                                if let Some(form) =
                                    table.views.iter().find(|v| v.kind == ViewKind::Form)
                                {
                                    let form_id = form.id;
                                    doc.edit_view(tid, form_id, |v| {
                                        if !v.opts.form.iter().any(|c| c.field == cover_fid) {
                                            v.opts.form.push(
                                                crate::qbase::table_model::FormField {
                                                    field: cover_fid,
                                                    required: false,
                                                    help: String::new(),
                                                },
                                            );
                                        }
                                    });
                                }
                                changed = true;
                            }
                        }
                        if changed {
                            let _ = sqlite::save(&root.join(rel), &doc.base, &doc.dirty);
                        }
                    }
                }
            }
            return;
        }
        if sqlite::create(&root.join(rel), &demo_qbase()).is_ok() {
            self.core.index.upsert_other_file(rel);
        }
    }

    /// Open a 多维表 from a note backlink and locate the record:
    /// table tab + first grid view + cell selection on the row.
    pub fn qbase_open_backlink(&mut self, file: &str, table_idx: usize, rec: RecId) {
        self.open_note(file);
        self.qbase_ensure(file);
        if let Some(s) = self.data.qbase_states.get_mut(file) {
            s.table_idx = table_idx;
            if let Some(doc) = &s.doc {
                if let Some(table) = doc.base.tables.get(table_idx) {
                    if let Some(view) = table.views.iter().find(|v| v.kind == ViewKind::Grid) {
                        s.view_sel.insert(table.id, view.id);
                    }
                    if let Some(primary) = table.primary() {
                        s.cell_sel = Some(QBaseCellSel {
                            fid: primary.id,
                            recs: vec![rec],
                        });
                    }
                }
            }
        }
    }

    /// Screenshot staging: open a toolbar panel (+ search text).
    pub fn qbase_demo_panel(&mut self, rel: &str, panel: &'static str, search: &str) {
        self.qbase_ensure(rel);
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            s.panel = Some(panel);
            s.search = search.to_string();
            s.search_active = false;
            // Pre-select two rows so the batch bar shows.
            if let Some(table) = s.doc.as_ref().and_then(|d| d.base.tables.first()) {
                for rec in table.records.iter().take(2) {
                    s.selected.insert(rec.id);
                }
            }
        }
    }

    /// Screenshot staging: select the first view of `kind` and pin
    /// the calendar anchor inside the demo data's range.
    pub fn qbase_demo_view(&mut self, rel: &str, kind: ViewKind) {
        self.qbase_ensure(rel);
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            s.cal_anchor = Some("2026-12-24".to_string());
            s.cal_selected = Some("2026-12-24".to_string());
            if let Some(doc) = &s.doc {
                if let Some(table) = doc.base.tables.first() {
                    if let Some(v) = table.views.iter().find(|v| v.kind == kind) {
                        s.view_sel.insert(table.id, v.id);
                    }
                    if kind == ViewKind::Gallery {
                        // Stage the record detail drawer open.
                        s.gallery_detail = table.records.first().map(|r| r.id);
                    }
                }
            }
        }
    }

    /// Screenshot staging: fill-handle drag preview over 工时
    /// (64, 40 selected, dragged down 3: 16, -8, ghost -32).
    pub fn qbase_demo_fill(&mut self, rel: &str) {
        self.qbase_ensure(rel);
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            if let Some(doc) = &s.doc {
                if let Some(table) = doc.base.tables.first() {
                    if let Some(hours) = table.field_named("工时") {
                        let recs: Vec<RecId> = table.records.iter().map(|r| r.id).collect();
                        s.cell_sel = Some(QBaseCellSel {
                            fid: hours.id,
                            recs: recs[0..2].to_vec(),
                        });
                        s.fill_drag = Some(QBaseFillDrag {
                            fid: hours.id,
                            src: recs[0..2].to_vec(),
                            displayed: recs,
                            start_y: 0.,
                            row_h: 37.,
                            delta: 3,
                        });
                    }
                }
            }
        }
    }

    /// Screenshot staging: Note picker open on the first record's
    /// 关联笔记 cell.
    pub fn qbase_demo_note(&mut self, rel: &str) {
        self.qbase_ensure(rel);
        let target = self.data.qbase_states.get(rel).and_then(|s| {
            s.doc.as_ref().and_then(|doc| {
                doc.base.tables.first().and_then(|tb| {
                    let fid = tb.fields.iter().find(|f| f.ty == FieldType::Note)?.id;
                    let rec = tb.records.first()?.id;
                    Some((rec, fid))
                })
            })
        });
        if let Some((rec, fid)) = target {
            self.qbase_open_note_pick(rel, rec, fid, 980., 210.);
        }
    }

    /// Screenshot staging: field editor open on 状态 (options),
    /// optionally with the type picker expanded.
    pub fn qbase_demo_field(&mut self, rel: &str, type_open: bool) {
        self.qbase_ensure(rel);
        let fid = self
            .data
            .qbase_states
            .get(rel)
            .and_then(|s| s.doc.as_ref())
            .and_then(|doc| doc.base.tables.first())
            .and_then(|tb| tb.field_named("状态"))
            .map(|f| f.id);
        if let Some(fid) = fid {
            self.qbase_open_field_edit(rel, fid, 640., 180.);
            if type_open {
                if let Some(s) = self.data.qbase_states.get_mut(rel) {
                    if let Some(fe) = &mut s.field_edit {
                        fe.type_open = true;
                    }
                }
            }
        }
    }

    /// Screenshot staging: 列统计 footer + 冻结前两列 with the
    /// right pane scrolled sideways (in-memory only, not saved).
    pub fn qbase_demo_longtail(&mut self, rel: &str) {
        self.qbase_ensure(rel);
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            if let Some(doc) = &mut s.doc {
                if let Some(table) = doc.base.tables.first_mut() {
                    let stats: Vec<(u64, crate::qbase::table_model::Stat)> = table
                        .fields
                        .iter()
                        .filter_map(|f| {
                            let st = match f.name.as_str() {
                                "工时" => Some(crate::qbase::table_model::Stat::Sum),
                                "状态" => Some(crate::qbase::table_model::Stat::Unique),
                                "已交付" => Some(crate::qbase::table_model::Stat::Checked),
                                "截止日期" => Some(crate::qbase::table_model::Stat::Latest),
                                _ => None,
                            };
                            st.map(|st| (f.id, st))
                        })
                        .collect();
                    if let Some(view) = table.views.iter_mut().find(|v| v.kind == ViewKind::Grid) {
                        view.opts.frozen = 2;
                        for (fid, st) in stats {
                            view.opts.stats.insert(fid, st);
                        }
                    }
                }
            }
        }
    }

    /// Embedded 多维表 (qdoc DataTable block / .md `![[x.sqlite]]`):
    /// header strip + the named view at `height`, rendered by kind —
    /// grid/kanban/calendar/gantt all stay editable/draggable in
    /// the embed and form embeds stay fillable (same shared state
    /// as the leaf; a read-only embed would fork behavior for no
    /// safety gain since writes already land in the same file).
    /// A named
    /// table that no longer exists, a missing file or a non-table
    /// .sqlite renders an explicit placeholder — the referencing
    /// block/embed is never dropped.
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
        let Some(state) = self.data.qbase_states.get(rel) else {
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
        let shown = view_name
            .and_then(|n| table.views.iter().find(|v| v.name == n))
            .or_else(|| table.views.first())
            .cloned();
        let shown_view = shown.as_ref().map(|v| v.name.clone());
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
                                if let Some(s) = this.data.qbase_states.get_mut(&rel_add) {
                                    if let Some(doc) = &mut s.doc {
                                        doc.add_records(tid, None, 1, &[]);
                                    }
                                }
                                this.qbase_save(&rel_add);
                                cx.notify();
                            })),
                    ),
            )
            .child({
                let body: AnyElement = match &shown {
                    Some(v) if v.kind == ViewKind::Kanban => {
                        self.qbase_board(rel, table_idx, v, true, cx)
                    }
                    Some(v) if v.kind == ViewKind::Calendar => {
                        self.qbase_calendar(rel, table_idx, v, true, cx)
                    }
                    Some(v) if v.kind == ViewKind::Gantt => {
                        self.qbase_gantt(rel, table_idx, v, true, cx)
                    }
                    Some(v) if v.kind == ViewKind::Form => {
                        self.qbase_form(rel, table_idx, v, true, cx)
                    }
                    Some(v) if v.kind == ViewKind::Gallery => {
                        self.qbase_gallery(rel, table_idx, v, true, cx)
                    }
                    _ => self.qbase_grid(rel, table_idx, view_name, true, cx),
                };
                let rel_move = rel.to_string();
                let rel_up = rel.to_string();
                div()
                    .id(SharedString::from(format!("qbase-embed-grid-{rel}")))
                    .h(px(height.clamp(160., 720.)))
                    .flex()
                    .flex_col()
                    .child(body)
                    .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                        if let Some(s) = this.data.qbase_states.get_mut(&rel_move) {
                            if let Some(drag) = &mut s.gantt_drag {
                                let dx = f32::from(event.position.x) - drag.start_x;
                                drag.delta_days = (dx / drag.px_per_day).round() as i64;
                                cx.notify();
                            }
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseUpEvent, _, cx| {
                            this.qbase_gantt_up(&rel_up);
                            cx.notify();
                        }),
                    )
            })
    }

    pub fn render_qbase_view(&mut self, rel: &str, cx: &mut Context<Self>) -> AnyElement {
        self.qbase_ensure(rel);
        let t = self.theme();
        let Some(state) = self.data.qbase_states.get(rel) else {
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
        let view = Self::qbase_selected_view(state, table).cloned();
        let renaming = state.renaming_view.clone();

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
                        if let Some(s) = this.data.qbase_states.get_mut(&rel2) {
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
                        if let Some(s) = this.data.qbase_states.get_mut(&rel_add_table) {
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
        // View bar: view tabs (right-click rename/duplicate/delete)
        // + new-view menu. Configs persist in the file's `_views`.
        let tid = table.id;
        let mut view_bar = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(14.))
            .py(px(5.))
            .flex_none()
            .border_b_1()
            .border_color(c(t.border))
            .bg(c(t.bg_secondary));
        for v in &table.views {
            let active = view.as_ref().map(|sv| sv.id) == Some(v.id);
            let vid = v.id;
            let can_delete = table.views.len() > 1;
            let rel_v = rel_owned.clone();
            let rel_menu = rel_owned.clone();
            let label = match &renaming {
                Some((rv, buf)) if *rv == vid => format!("{buf}▏"),
                _ => v.name.clone(),
            };
            view_bar = view_bar.child(
                div()
                    .id(SharedString::from(format!("qbase-view-{rel}-{vid}")))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .px(px(9.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .when(active, |d| d.bg(c(t.bg_active)))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .child(icon(
                        view_icon(v.kind),
                        13.,
                        c(if active { t.text } else { t.text_muted }),
                    ))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(c(if active { t.text } else { t.text_muted }))
                            .child(label),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.qbase_commit_edit(&rel_v);
                        this.qbase_commit_view_rename(&rel_v);
                        if let Some(s) = this.data.qbase_states.get_mut(&rel_v) {
                            s.view_sel.insert(tid, vid);
                        }
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.qbase_view_menu(
                                rel_menu.clone(),
                                vid,
                                can_delete,
                                f32::from(event.position.x),
                                f32::from(event.position.y),
                            );
                            cx.notify();
                        }),
                    ),
            );
        }
        let rel_add_view = rel_owned.clone();
        view_bar = view_bar.child(
            div()
                .id(SharedString::from(format!("qbase-add-view-{rel}")))
                .flex()
                .items_center()
                .gap(px(3.))
                .px(px(7.))
                .py(px(3.))
                .rounded(px(6.))
                .hover(|s| s.bg(c(t.bg_hover)))
                .child(icon("plus", 13., c(t.text_muted)))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(c(t.text_muted))
                        .child("视图"),
                )
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                    let pos = event.position();
                    this.qbase_add_view_menu(
                        rel_add_view.clone(),
                        f32::from(pos.x),
                        f32::from(pos.y),
                    );
                    cx.notify();
                })),
        );

        let action_bar = view
            .as_ref()
            .map(|v| self.qbase_toolbar(rel, tid, v, can_undo, can_redo, cx));
        let panel_el = view
            .as_ref()
            .and_then(|v| self.qbase_panel(rel, table_idx, v, cx));
        let mut root = div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .child(toolbar)
            .child(view_bar);
        if let Some(bar) = action_bar {
            root = root.child(bar);
        }
        if let Some(panel) = panel_el {
            root = root.child(panel);
        }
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
        let body: AnyElement = match &view {
            Some(v) if v.kind == ViewKind::Kanban => self.qbase_board(rel, table_idx, v, false, cx),
            Some(v) if v.kind == ViewKind::Calendar => {
                self.qbase_calendar(rel, table_idx, v, false, cx)
            }
            Some(v) if v.kind == ViewKind::Gantt => self.qbase_gantt(rel, table_idx, v, false, cx),
            Some(v) if v.kind == ViewKind::Form => self.qbase_form(rel, table_idx, v, false, cx),
            Some(v) if v.kind == ViewKind::Gallery => {
                self.qbase_gallery(rel, table_idx, v, false, cx)
            }
            _ => self.qbase_grid(
                rel,
                table_idx,
                view.as_ref().map(|v| v.name.as_str()),
                false,
                cx,
            ),
        };
        let rel_move = rel_owned.clone();
        let rel_up = rel_owned.clone();
        let view_id = view.as_ref().map(|v| v.id);
        root.child(body)
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if this.qbase_fill_move(&rel_move, f32::from(event.position.y)) {
                    cx.notify();
                }
                if let Some(s) = this.data.qbase_states.get_mut(&rel_move) {
                    if let Some(drag) = &mut s.gantt_drag {
                        let dx = f32::from(event.position.x) - drag.start_x;
                        drag.delta_days = (dx / drag.px_per_day).round() as i64;
                        cx.notify();
                    }
                }
                let x = f32::from(event.position.x);
                if let Some(s) = this.data.qbase_states.get_mut(&rel_move) {
                    if let Some((fid, start_x, start_w, cur)) = &mut s.col_resize {
                        let _ = fid;
                        *cur = (*start_w + x - *start_x).clamp(60., 640.);
                        cx.notify();
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseUpEvent, _, cx| {
                    this.qbase_gantt_up(&rel_up);
                    this.qbase_fill_up(&rel_up);
                    let taken = this
                        .data
                        .qbase_states
                        .get_mut(&rel_up)
                        .and_then(|s| s.col_resize.take());
                    if let (Some((fid, _, _, w)), Some(vid)) = (taken, view_id) {
                        if let Some(s) = this.data.qbase_states.get_mut(&rel_up) {
                            if let Some(doc) = &mut s.doc {
                                doc.edit_view(tid, vid, |v| {
                                    v.opts.widths.insert(fid, w);
                                });
                            }
                        }
                        this.qbase_save(&rel_up);
                        cx.notify();
                    }
                }),
            )
            .into_any_element()
    }

    /// Feishu-style action toolbar: 添加记录 | undo/redo |
    /// 字段配置 筛选 分组 排序 行高 填色 | 搜索 更多.
    fn qbase_toolbar(
        &mut self,
        rel: &str,
        tid: TableId,
        view: &View,
        can_undo: bool,
        can_redo: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let panel = self.data.qbase_states.get(rel).and_then(|s| s.panel);
        let selected_n = self
            .data
            .qbase_states
            .get(rel)
            .map(|s| s.selected.len())
            .unwrap_or(0);
        let rel_add = rel.to_string();
        let mut bar = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(10.))
            .py(px(5.))
            .flex_none()
            .border_b_1()
            .border_color(c(t.border))
            .child(
                div()
                    .id(SharedString::from(format!("qbase-add-rec-{rel}")))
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
                    .child("添加记录")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.qbase_add_record(&rel_add, tid);
                        cx.notify();
                    })),
            );
        if selected_n > 0 {
            let rel_del = rel.to_string();
            let rel_clear = rel.to_string();
            bar = bar
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(c(t.text_muted))
                        .child(format!("已选 {selected_n} 条")),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("qbase-del-sel-{rel}")))
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(6.))
                        .text_size(px(12.5))
                        .text_color(c(0xe5534b))
                        .hover(|s| s.bg(c(t.bg_hover)))
                        .child("删除")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.qbase_menu_action(&MenuAction::QBaseDeleteSelected {
                                rel: rel_del.clone(),
                            });
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("qbase-clear-sel-{rel}")))
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(6.))
                        .text_size(px(12.5))
                        .text_color(c(t.text_muted))
                        .hover(|s| s.bg(c(t.bg_hover)))
                        .child("取消选择")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(s) = this.data.qbase_states.get_mut(&rel_clear) {
                                s.selected.clear();
                            }
                            cx.notify();
                        })),
                );
        }
        bar = bar.child(div().flex_1());
        for (id, ic, enabled, is_undo) in [
            ("undo", "undo-2", can_undo, true),
            ("redo", "redo-2", can_redo, false),
        ] {
            let rel2 = rel.to_string();
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("qbase-tb-{id}-{rel}")))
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
                        if let Some(s) = this.data.qbase_states.get_mut(&rel2) {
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
        bar = bar.child(div().w(px(1.)).h(px(16.)).bg(c(t.border)).mx(px(4.)));
        // Panel toggles with active-state badges (filter/group/sort counts).
        let badges: [(&'static str, usize); 3] = [
            ("filter", view.opts.filter.conds.len()),
            ("group", view.opts.groups.len()),
            ("sort", view.opts.sorts.len()),
        ];
        for (key, ic, label) in [
            ("fields", "sliders", "字段配置"),
            ("filter", "filter", "筛选"),
            ("group", "list", "分组"),
            ("sort", "arrow-up-down", "排序"),
            ("rowheight", "rows", "行高"),
            ("color", "palette", "填色"),
        ] {
            let active = panel == Some(key);
            let badge = badges
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, n)| *n)
                .unwrap_or(0);
            let rel_p = rel.to_string();
            bar =
                bar.child(
                    div()
                        .id(SharedString::from(format!("qbase-tb-{key}-{rel}")))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(6.))
                        .when(active || badge > 0, |d| d.bg(c(t.bg_active)))
                        .hover(|s| s.bg(c(t.bg_hover)))
                        .child(icon(ic, 14., c(t.text_muted)))
                        .child(div().text_size(px(12.5)).text_color(c(t.text)).child(
                            if badge > 0 {
                                format!("{label} {badge}")
                            } else {
                                label.to_string()
                            },
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.qbase_commit_filter_edit(&rel_p);
                            if let Some(s) = this.data.qbase_states.get_mut(&rel_p) {
                                s.panel = if s.panel == Some(key) {
                                    None
                                } else {
                                    Some(key)
                                };
                            }
                            cx.notify();
                        })),
                );
        }
        bar = bar.child(div().w(px(1.)).h(px(16.)).bg(c(t.border)).mx(px(4.)));
        let rel_search = rel.to_string();
        let search_active = panel == Some("search");
        bar = bar.child(
            div()
                .id(SharedString::from(format!("qbase-tb-search-{rel}")))
                .px(px(6.))
                .py(px(4.))
                .rounded(px(6.))
                .when(search_active, |d| d.bg(c(t.bg_active)))
                .hover(|s| s.bg(c(t.bg_hover)))
                .child(icon("search", 14., c(t.text_muted)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(s) = this.data.qbase_states.get_mut(&rel_search) {
                        if s.panel == Some("search") {
                            s.panel = None;
                            s.search_active = false;
                            s.search.clear();
                        } else {
                            s.panel = Some("search");
                            s.search_active = true;
                        }
                    }
                    this.set_active_input(ActiveInput::BaseCell);
                    cx.notify();
                })),
        );
        let rel_more = rel.to_string();
        bar = bar.child(
            div()
                .id(SharedString::from(format!("qbase-tb-more-{rel}")))
                .px(px(6.))
                .py(px(4.))
                .rounded(px(6.))
                .hover(|s| s.bg(c(t.bg_hover)))
                .child(icon("ellipsis", 14., c(t.text_muted)))
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                    let pos = event.position();
                    this.qbase_more_menu(rel_more.clone(), f32::from(pos.x), f32::from(pos.y));
                    cx.notify();
                })),
        );
        bar.into_any_element()
    }

    fn qbase_more_menu(&mut self, rel: String, x: f32, y: f32) {
        use menu::MenuItem as M;
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        for (id, kind) in [
            ("add-grid", ViewKind::Grid),
            ("add-kanban", ViewKind::Kanban),
            ("add-cal", ViewKind::Calendar),
            ("add-gantt", ViewKind::Gantt),
            ("add-form", ViewKind::Form),
            ("add-gallery", ViewKind::Gallery),
        ] {
            a.insert(
                id.into(),
                MenuAction::QBaseAddView {
                    rel: rel.clone(),
                    kind,
                },
            );
        }
        a.insert(
            "csv-import".into(),
            MenuAction::QBaseCsvImport { rel: rel.clone() },
        );
        a.insert(
            "csv-export".into(),
            MenuAction::QBaseCsvExport { rel: rel.clone() },
        );
        a.insert("del-sel".into(), MenuAction::QBaseDeleteSelected { rel });
        self.open_menu(
            x,
            y,
            vec![
                M::new("add-grid", "新建表格视图").icon("table"),
                M::new("add-kanban", "新建看板视图").icon("layout-dashboard"),
                M::new("add-cal", "新建日历视图").icon("calendar"),
                M::new("add-gantt", "新建甘特视图").icon("columns"),
                M::new("add-form", "新建表单视图").icon("list-checks"),
                M::new("add-gallery", "新建画廊视图").icon("layout-grid"),
                M::new("csv-import", "导入 CSV…").icon("upload").sep(),
                M::new("csv-export", "导出 CSV（当前视图）").icon("download"),
                M::new("del-sel", "删除已选记录")
                    .icon("trash")
                    .danger()
                    .sep(),
            ],
            a,
        );
    }

    /// Inline panel strip under the toolbar (fields/filter/group/
    /// sort/row-height/color/search). All edits write the view
    /// config in `_views` via edit_view (one undo step each).
    fn qbase_panel(
        &mut self,
        rel: &str,
        table_idx: usize,
        view: &View,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = self.theme();
        let state = self.data.qbase_states.get(rel)?;
        let panel = state.panel?;
        let doc = state.doc.as_ref()?;
        let table = doc.base.tables.get(table_idx)?;
        let tid = table.id;
        let vid = view.id;
        let mut strip = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .px(px(14.))
            .py(px(8.))
            .flex_none()
            .bg(c(t.bg_secondary))
            .border_b_1()
            .border_color(c(t.border));
        let chip = |label: String, id: String, active: bool| {
            div()
                .id(SharedString::from(id))
                .flex()
                .items_center()
                .gap(px(4.))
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
        };
        let edit = move |this: &mut Self, rel: &str, f: &dyn Fn(&mut View)| {
            if let Some(s) = this.data.qbase_states.get_mut(rel) {
                if let Some(doc) = &mut s.doc {
                    doc.edit_view(tid, vid, |v| f(v));
                }
            }
            this.qbase_save(rel);
        };
        match panel {
            "fields" => {
                let ordered = table.ordered_fields(view);
                for (i, f) in ordered.iter().enumerate() {
                    let hidden = view.opts.hidden.contains(&f.id);
                    let fid = f.id;
                    let rel_t = rel.to_string();
                    let rel_eye = rel.to_string();
                    let rel_up = rel.to_string();
                    let rel_dn = rel.to_string();
                    let order_now: Vec<u64> = ordered.iter().map(|x| x.id).collect();
                    let order_up = order_now.clone();
                    strip = strip.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .child(
                                chip(
                                    format!("{} {}", if hidden { "○" } else { "●" }, f.name),
                                    format!("qbase-fld-{rel}-{fid}"),
                                    !hidden,
                                )
                                .child(icon(field_icon(f.ty), 12., c(t.text_faint)))
                                .on_click(cx.listener(
                                    move |this, event: &gpui::ClickEvent, _, cx| {
                                        let pos = event.position();
                                        this.qbase_open_field_edit(
                                            &rel_t,
                                            fid,
                                            f32::from(pos.x),
                                            f32::from(pos.y),
                                        );
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("qbase-fld-eye-{rel}-{fid}")))
                                    .px(px(3.))
                                    .rounded(px(4.))
                                    .hover(|s| s.bg(c(t.bg_hover)))
                                    .child(icon(
                                        "eye",
                                        12.,
                                        c(if hidden { t.accent } else { t.text_faint }),
                                    ))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        edit(this, &rel_eye, &|v: &mut View| {
                                            if !v.opts.hidden.remove(&fid) {
                                                v.opts.hidden.insert(fid);
                                            }
                                        });
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("qbase-fld-up-{rel}-{fid}")))
                                    .px(px(3.))
                                    .rounded(px(4.))
                                    .hover(|s| s.bg(c(t.bg_hover)))
                                    .child(icon("chevron-up", 12., c(t.text_faint)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if i > 1 {
                                            let mut order = order_up.clone();
                                            order.swap(i, i - 1);
                                            edit(this, &rel_up, &move |v: &mut View| {
                                                v.opts.order = order.clone();
                                            });
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("qbase-fld-dn-{rel}-{fid}")))
                                    .px(px(3.))
                                    .rounded(px(4.))
                                    .hover(|s| s.bg(c(t.bg_hover)))
                                    .child(icon("chevron-down", 12., c(t.text_faint)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if i + 1 < order_now.len() && i >= 1 {
                                            let mut order = order_now.clone();
                                            order.swap(i, i + 1);
                                            edit(this, &rel_dn, &move |v: &mut View| {
                                                v.opts.order = order.clone();
                                            });
                                        }
                                        cx.notify();
                                    })),
                            ),
                    );
                }
                let rel_all = rel.to_string();
                strip = strip.child(
                    chip("显示全部".into(), format!("qbase-fld-all-{rel}"), false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            edit(this, &rel_all, &|v: &mut View| v.opts.hidden.clear());
                            cx.notify();
                        }),
                    ),
                );
                // 冻结列: freeze the first N visible columns.
                let frozen = view.opts.frozen;
                let vis_count = table.visible_fields(view).len();
                strip = strip.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(icon("pin", 12., c(t.text_faint)))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(c(t.text_muted))
                                .child("冻结列"),
                        ),
                );
                for n in 0..=vis_count.min(4) {
                    let rel_fz = rel.to_string();
                    let label = if n == 0 {
                        "不冻结".to_string()
                    } else {
                        format!("前 {n} 列")
                    };
                    strip = strip.child(
                        chip(label, format!("qbase-frozen-{rel}-{n}"), frozen == n).on_click(
                            cx.listener(move |this, _, _, cx| {
                                edit(this, &rel_fz, &move |v: &mut View| {
                                    v.opts.frozen = n;
                                });
                                cx.notify();
                            }),
                        ),
                    );
                }
            }
            "filter" => {
                let all = view.opts.filter.all;
                let rel_mode = rel.to_string();
                strip = strip.child(
                    chip(
                        if all {
                            "满足全部条件".into()
                        } else {
                            "满足任一条件".into()
                        },
                        format!("qbase-flt-mode-{rel}"),
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        edit(this, &rel_mode, &|v: &mut View| {
                            v.opts.filter.all = !v.opts.filter.all
                        });
                        cx.notify();
                    })),
                );
                for (i, cond) in view.opts.filter.conds.iter().enumerate() {
                    let fname = table
                        .field(cond.field)
                        .map(|f| f.name.clone())
                        .unwrap_or_else(|| "?".into());
                    let editing_val = state
                        .filter_edit
                        .as_ref()
                        .filter(|(idx, _)| *idx == i)
                        .map(|(_, b)| format!("{b}▏"));
                    let rel_f = rel.to_string();
                    let rel_o = rel.to_string();
                    let rel_v = rel.to_string();
                    let rel_x = rel.to_string();
                    let fields_now: Vec<(u64, String, FieldType)> = table
                        .fields
                        .iter()
                        .map(|f| (f.id, f.name.clone(), f.ty))
                        .collect();
                    let cond_now = cond.clone();
                    let fields_op = fields_now.clone();
                    let cond_op = cond.clone();
                    strip = strip.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .child(
                                chip(fname, format!("qbase-flt-f-{rel}-{i}"), false).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        // Cycle to the next field.
                                        let pos = fields_now
                                            .iter()
                                            .position(|(id, _, _)| *id == cond_now.field)
                                            .unwrap_or(0);
                                        let (nf, _, nty) =
                                            fields_now[(pos + 1) % fields_now.len()].clone();
                                        edit(this, &rel_f, &move |v: &mut View| {
                                            if let Some(c) = v.opts.filter.conds.get_mut(i) {
                                                c.field = nf;
                                                c.op = query::ops_for(nty)[0];
                                            }
                                        });
                                        cx.notify();
                                    }),
                                ),
                            )
                            .child(
                                chip(
                                    cond.op.label().to_string(),
                                    format!("qbase-flt-o-{rel}-{i}"),
                                    false,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        let ty = fields_op
                                            .iter()
                                            .find(|(id, _, _)| *id == cond_op.field)
                                            .map(|(_, _, ty)| *ty)
                                            .unwrap_or(FieldType::Text);
                                        let ops = query::ops_for(ty);
                                        let pos =
                                            ops.iter().position(|o| *o == cond_op.op).unwrap_or(0);
                                        let nop = ops[(pos + 1) % ops.len()];
                                        edit(this, &rel_o, &move |v: &mut View| {
                                            if let Some(c) = v.opts.filter.conds.get_mut(i) {
                                                c.op = nop;
                                            }
                                        });
                                        cx.notify();
                                    },
                                )),
                            )
                            .when(cond.op.needs_value(), |d| {
                                d.child(
                                    chip(
                                        editing_val.clone().unwrap_or_else(|| {
                                            if cond.value.is_empty() {
                                                "输入值…".into()
                                            } else {
                                                cond.value.clone()
                                            }
                                        }),
                                        format!("qbase-flt-v-{rel}-{i}"),
                                        editing_val.is_some(),
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.qbase_commit_filter_edit(&rel_v);
                                            let cur = this
                                                .data
                                                .qbase_states
                                                .get(&rel_v)
                                                .and_then(|s| s.doc.as_ref())
                                                .and_then(|doc| doc.base.table(tid))
                                                .and_then(|tb| tb.view(vid))
                                                .and_then(|v| v.opts.filter.conds.get(i))
                                                .map(|c| c.value.clone())
                                                .unwrap_or_default();
                                            this.set_active_input(ActiveInput::BaseCell);
                                            if let Some(s) = this.data.qbase_states.get_mut(&rel_v)
                                            {
                                                s.filter_edit = Some((i, cur));
                                            }
                                            cx.notify();
                                        },
                                    )),
                                )
                            })
                            .child(
                                div()
                                    .id(SharedString::from(format!("qbase-flt-x-{rel}-{i}")))
                                    .px(px(3.))
                                    .rounded(px(4.))
                                    .hover(|s| s.bg(c(t.bg_hover)))
                                    .child(icon("x", 12., c(t.text_faint)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        edit(this, &rel_x, &move |v: &mut View| {
                                            if i < v.opts.filter.conds.len() {
                                                v.opts.filter.conds.remove(i);
                                            }
                                        });
                                        cx.notify();
                                    })),
                            ),
                    );
                }
                let rel_add = rel.to_string();
                let first_field = table.fields.first().map(|f| f.id);
                strip = strip.child(
                    chip("+ 添加条件".into(), format!("qbase-flt-add-{rel}"), false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            if let Some(fid) = first_field {
                                edit(this, &rel_add, &move |v: &mut View| {
                                    v.opts.filter.conds.push(crate::qbase::table_model::Cond {
                                        field: fid,
                                        op: crate::qbase::table_model::FilterOp::Contains,
                                        value: String::new(),
                                        date: Default::default(),
                                    });
                                });
                            }
                            cx.notify();
                        }),
                    ),
                );
                if !view.opts.filter.conds.is_empty() {
                    let rel_clr = rel.to_string();
                    strip = strip.child(
                        chip("清空".into(), format!("qbase-flt-clr-{rel}"), false).on_click(
                            cx.listener(move |this, _, _, cx| {
                                edit(this, &rel_clr, &|v: &mut View| v.opts.filter.conds.clear());
                                cx.notify();
                            }),
                        ),
                    );
                }
            }
            "group" => {
                let cur = view.opts.groups.first().map(|g| g.field);
                for f in &table.fields {
                    let fid = f.id;
                    let rel_g = rel.to_string();
                    strip = strip.child(
                        chip(
                            f.name.clone(),
                            format!("qbase-grp-{rel}-{fid}"),
                            cur == Some(fid),
                        )
                        .child(icon(field_icon(f.ty), 12., c(t.text_faint)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            edit(this, &rel_g, &move |v: &mut View| {
                                v.opts.groups = vec![crate::qbase::table_model::SortBy {
                                    field: fid,
                                    desc: false,
                                }];
                                v.opts.folded.clear();
                            });
                            cx.notify();
                        })),
                    );
                }
                let rel_clr = rel.to_string();
                strip = strip.child(
                    chip(
                        "不分组".into(),
                        format!("qbase-grp-none-{rel}"),
                        cur.is_none(),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        edit(this, &rel_clr, &|v: &mut View| {
                            v.opts.groups.clear();
                            v.opts.folded.clear();
                        });
                        cx.notify();
                    })),
                );
            }
            "sort" => {
                for (i, srt) in view.opts.sorts.iter().enumerate() {
                    let fname = table
                        .field(srt.field)
                        .map(|f| f.name.clone())
                        .unwrap_or_else(|| "?".into());
                    let rel_d = rel.to_string();
                    let rel_x = rel.to_string();
                    let desc = srt.desc;
                    strip = strip.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .child(
                                chip(
                                    format!("{} {}", fname, if desc { "↓" } else { "↑" }),
                                    format!("qbase-srt-{rel}-{i}"),
                                    true,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        edit(this, &rel_d, &move |v: &mut View| {
                                            if let Some(s) = v.opts.sorts.get_mut(i) {
                                                s.desc = !s.desc;
                                            }
                                        });
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("qbase-srt-x-{rel}-{i}")))
                                    .px(px(3.))
                                    .rounded(px(4.))
                                    .hover(|s| s.bg(c(t.bg_hover)))
                                    .child(icon("x", 12., c(t.text_faint)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        edit(this, &rel_x, &move |v: &mut View| {
                                            if i < v.opts.sorts.len() {
                                                v.opts.sorts.remove(i);
                                            }
                                        });
                                        cx.notify();
                                    })),
                            ),
                    );
                }
                for f in &table.fields {
                    if view.opts.sorts.iter().any(|s| s.field == f.id) {
                        continue;
                    }
                    let fid = f.id;
                    let rel_s = rel.to_string();
                    strip = strip.child(
                        chip(
                            format!("+ {}", f.name),
                            format!("qbase-srt-add-{rel}-{fid}"),
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            edit(this, &rel_s, &move |v: &mut View| {
                                v.opts.sorts.push(crate::qbase::table_model::SortBy {
                                    field: fid,
                                    desc: false,
                                });
                            });
                            cx.notify();
                        })),
                    );
                }
            }
            "rowheight" => {
                for rh in crate::qbase::table_model::RowHeight::ALL {
                    let rel_r = rel.to_string();
                    let rh = *rh;
                    strip = strip.child(
                        chip(
                            rh.label().to_string(),
                            format!("qbase-rh-{rel}-{}", rh.label()),
                            view.opts.row_height == rh,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            edit(this, &rel_r, &move |v: &mut View| {
                                v.opts.row_height = rh;
                            });
                            cx.notify();
                        })),
                    );
                }
            }
            "color" => {
                for (i, rule) in view.opts.colors.iter().enumerate() {
                    let cond = rule.filter.conds.first();
                    let fname = cond
                        .and_then(|c| table.field(c.field))
                        .map(|f| f.name.clone())
                        .unwrap_or_else(|| "?".into());
                    let editing_val = state
                        .filter_edit
                        .as_ref()
                        .filter(|(idx, _)| *idx == i)
                        .map(|(_, b)| format!("{b}▏"));
                    let rel_f = rel.to_string();
                    let rel_v = rel.to_string();
                    let rel_x = rel.to_string();
                    let fields_now: Vec<u64> = table.fields.iter().map(|f| f.id).collect();
                    let cur_field = cond.map(|c| c.field).unwrap_or(0);
                    let mut rule_el = div()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .child(
                            div()
                                .size(px(12.))
                                .rounded(px(3.))
                                .bg(c(SELECT_COLORS[(rule.color % 10) as usize])),
                        )
                        .child(
                            chip(fname, format!("qbase-col-f-{rel}-{i}"), false).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    let pos = fields_now
                                        .iter()
                                        .position(|id| *id == cur_field)
                                        .unwrap_or(0);
                                    let nf = fields_now[(pos + 1) % fields_now.len()];
                                    edit(this, &rel_f, &move |v: &mut View| {
                                        if let Some(r) = v.opts.colors.get_mut(i) {
                                            if let Some(c) = r.filter.conds.first_mut() {
                                                c.field = nf;
                                            }
                                        }
                                    });
                                    cx.notify();
                                }),
                            ),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(c(t.text_faint))
                                .child("等于"),
                        )
                        .child(
                            chip(
                                editing_val.clone().unwrap_or_else(|| {
                                    let v = cond.map(|c| c.value.clone()).unwrap_or_default();
                                    if v.is_empty() {
                                        "输入值…".into()
                                    } else {
                                        v
                                    }
                                }),
                                format!("qbase-col-v-{rel}-{i}"),
                                editing_val.is_some(),
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.qbase_commit_filter_edit(&rel_v);
                                    let cur = this
                                        .data
                                        .qbase_states
                                        .get(&rel_v)
                                        .and_then(|s| s.doc.as_ref())
                                        .and_then(|doc| doc.base.table(tid))
                                        .and_then(|tb| tb.view(vid))
                                        .and_then(|v| v.opts.colors.get(i))
                                        .and_then(|r| r.filter.conds.first())
                                        .map(|c| c.value.clone())
                                        .unwrap_or_default();
                                    this.set_active_input(ActiveInput::BaseCell);
                                    if let Some(s) = this.data.qbase_states.get_mut(&rel_v) {
                                        s.filter_edit = Some((i, cur));
                                    }
                                    cx.notify();
                                },
                            )),
                        );
                    for (ci, color) in SELECT_COLORS.iter().enumerate() {
                        let rel_c = rel.to_string();
                        rule_el = rule_el.child(
                            div()
                                .id(SharedString::from(format!("qbase-col-c-{rel}-{i}-{ci}")))
                                .size(px(14.))
                                .rounded_full()
                                .bg(c(*color))
                                .border_1()
                                .border_color(c(if rule.color as usize == ci {
                                    t.text
                                } else {
                                    t.border
                                }))
                                .hover(|s| s.border_color(c(t.accent)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    edit(this, &rel_c, &move |v: &mut View| {
                                        if let Some(r) = v.opts.colors.get_mut(i) {
                                            r.color = ci as u8;
                                        }
                                    });
                                    cx.notify();
                                })),
                        );
                    }
                    rule_el = rule_el.child(
                        div()
                            .id(SharedString::from(format!("qbase-col-x-{rel}-{i}")))
                            .px(px(3.))
                            .rounded(px(4.))
                            .hover(|s| s.bg(c(t.bg_hover)))
                            .child(icon("x", 12., c(t.text_faint)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                edit(this, &rel_x, &move |v: &mut View| {
                                    if i < v.opts.colors.len() {
                                        v.opts.colors.remove(i);
                                    }
                                });
                                cx.notify();
                            })),
                    );
                    strip = strip.child(rule_el);
                }
                let rel_add = rel.to_string();
                let first_field = table.fields.first().map(|f| f.id);
                strip = strip.child(
                    chip(
                        "+ 添加填色规则".into(),
                        format!("qbase-col-add-{rel}"),
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(fid) = first_field {
                            edit(this, &rel_add, &move |v: &mut View| {
                                v.opts.colors.push(crate::qbase::table_model::ColorRule {
                                    filter: crate::qbase::table_model::Filter {
                                        all: true,
                                        conds: vec![crate::qbase::table_model::Cond {
                                            field: fid,
                                            op: crate::qbase::table_model::FilterOp::Is,
                                            value: String::new(),
                                            date: Default::default(),
                                        }],
                                    },
                                    color: 3,
                                });
                            });
                        }
                        cx.notify();
                    })),
                );
                strip = strip.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(c(t.text_faint))
                        .child("命中规则的行整行填色"),
                );
            }
            "search" => {
                let q = state.search.clone();
                let hits = if q.is_empty() {
                    0
                } else {
                    let ql = q.to_lowercase();
                    table
                        .records
                        .iter()
                        .flat_map(|r| table.fields.iter().map(move |f| (r, f)))
                        .filter(|(r, f)| {
                            field::display_in(&doc.base, f, r.get(f.id))
                                .to_lowercase()
                                .contains(&ql)
                        })
                        .count()
                };
                strip = strip
                    .child(icon("search", 14., c(t.text_faint)))
                    .child(
                        div()
                            .min_w(px(180.))
                            .px(px(8.))
                            .py(px(3.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(c(t.accent))
                            .bg(c(t.bg_primary))
                            .text_size(px(12.5))
                            .text_color(c(t.text))
                            .child(if q.is_empty() {
                                "输入关键词，高亮命中单元格▏".to_string()
                            } else {
                                format!("{q}▏")
                            }),
                    )
                    .child(div().text_size(px(12.)).text_color(c(t.text_muted)).child(
                        if q.is_empty() {
                            String::new()
                        } else {
                            format!("{hits} 处命中")
                        },
                    ));
            }
            _ => return None,
        }
        Some(strip.into_any_element())
    }

    /// 看板视图：按单选字段分组列（query::kanban），卡片可拖到
    /// 其他列改分组写回；无分组字段时引导选择/新建单选列。
    fn qbase_board(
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
        let stack = view
            .opts
            .stack
            .and_then(|fid| table.field(fid))
            .filter(|f| matches!(f.ty, FieldType::SingleSelect | FieldType::Person))
            .cloned();
        let Some(stack) = stack else {
            // Guide: pick an existing select field, or say what's missing.
            let selects: Vec<Field> = table
                .fields
                .iter()
                .filter(|f| matches!(f.ty, FieldType::SingleSelect | FieldType::Person))
                .cloned()
                .collect();
            let mut col = div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .px(px(32.))
                .child(
                    div()
                        .text_size(px(13.5))
                        .text_color(c(t.text_muted))
                        .child("看板按单选字段分组，先选一个分组字段："),
                );
            if selects.is_empty() {
                col = col.child(div().text_size(px(12.5)).text_color(c(t.text_faint)).child(
                    "这张表还没有单选字段——切到表格视图「加列」建一列单选（如状态），再回来。",
                ));
            }
            let mut row = div().flex().gap(px(8.));
            for f in selects {
                let rel_b = rel.to_string();
                let fid = f.id;
                row = row.child(
                    div()
                        .id(SharedString::from(format!("qbase-board-pick-{rel}-{fid}")))
                        .px(px(12.))
                        .py(px(5.))
                        .rounded(px(7.))
                        .border_1()
                        .border_color(c(t.border))
                        .bg(c(t.bg_secondary))
                        .text_size(px(12.5))
                        .text_color(c(t.text))
                        .hover(|s| s.border_color(c(t.accent)))
                        .child(f.name.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.qbase_focus_table(&rel_b, tid);
                            if let Some(s) = this.data.qbase_states.get_mut(&rel_b) {
                                if let Some(doc) = &mut s.doc {
                                    doc.edit_view(tid, vid, |v| v.opts.stack = Some(fid));
                                }
                            }
                            this.qbase_save(&rel_b);
                            cx.notify();
                        })),
                );
            }
            return col.child(row).into_any_element();
        };

        let cols = query::kanban(&doc.base, table, view);
        let primary = table.fields.first().cloned();
        let editing = state.editing.clone();
        // Card field lines: non-primary, non-stack, non-empty, max 4.
        let card_fields: Vec<Field> = table
            .fields
            .iter()
            .filter(|f| Some(f.id) != primary.as_ref().map(|p| p.id) && f.id != stack.id)
            .filter(|f| !view.opts.hidden.contains(&f.id))
            .take(6)
            .cloned()
            .collect();

        let rel_head = rel.to_string();
        let mut root = div().flex_1().min_h(px(0.)).flex().flex_col().child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(14.))
                .py(px(6.))
                .flex_none()
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(c(t.text_faint))
                        .child("分组"),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("qbase-board-stack-{rel}")))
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
                        .child(stack.name.clone())
                        .child(icon("chevron-down", 12., c(t.text_faint)))
                        .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                            this.qbase_focus_table(&rel_head, tid);
                            let pos = event.position();
                            this.qbase_view_field_menu(
                                rel_head.clone(),
                                vid,
                                "stack",
                                f32::from(pos.x),
                                f32::from(pos.y),
                            );
                            cx.notify();
                        })),
                ),
        );

        let mut board = div()
            .id(SharedString::from(format!("qbase-board-{rel}")))
            .flex_1()
            .min_h(px(0.))
            .overflow_x_scroll()
            .flex()
            .items_start()
            .gap(px(12.))
            .p(px(14.))
            .bg(c(t.bg_primary_alt));
        for (opt, recs) in &cols {
            let (col_name, col_color) = match opt {
                Some(oid) => stack
                    .opts
                    .options
                    .iter()
                    .find(|o| o.id == *oid)
                    .map(|o| (o.name.clone(), SELECT_COLORS[(o.color % 10) as usize]))
                    .unwrap_or_else(|| ("（已删选项）".into(), SELECT_COLORS[0])),
                None => ("未分类".to_string(), SELECT_COLORS[0]),
            };
            let mut column = div()
                .id(SharedString::from(format!(
                    "qbase-board-col-{rel}-{}",
                    opt.map(|o| o.to_string()).unwrap_or_else(|| "none".into())
                )))
                .w(px(if compact { 220. } else { 264. }))
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(10.))
                .rounded(px(10.))
                .bg(c(t.bg_secondary))
                .border_1()
                .border_color(c(t.border))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(div().size(px(8.)).rounded_full().bg(c(col_color)))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(t.text))
                                .child(col_name),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(c(t.text_faint))
                                .child(format!("{}", recs.len())),
                        ),
                );
            for &ri in recs {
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
                let is_editing_title = editing
                    .as_ref()
                    .map(|(r, fid, _)| *r == rec.id && Some(*fid) == primary.as_ref().map(|p| p.id))
                    .unwrap_or(false);
                let mut card = div()
                    .id(SharedString::from(format!("qbase-card-{rel}-{}", rec.id)))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .bg(c(t.bg_primary))
                    .border_1()
                    .border_color(c(t.border))
                    .cursor_grab()
                    .hover(|s| s.border_color(c(t.accent)));
                // Card cover (view `cover` field's first image), if any.
                if let Some(path) = query::cover_source(table, view, rec).and_then(|src| {
                    crate::qbase_gallery_ui::gallery_cover_path(&self.core.index.root, rel, &src)
                }) {
                    card = card.child(
                        div()
                            .flex_none()
                            .h(px(110.))
                            .rounded(px(6.))
                            .overflow_hidden()
                            .child(
                                img(path)
                                    .w_full()
                                    .h(px(110.))
                                    .object_fit(gpui::ObjectFit::Cover),
                            ),
                    );
                }

                if is_editing_title {
                    let buffer = editing
                        .as_ref()
                        .map(|(_, _, b)| b.clone())
                        .unwrap_or_default();
                    card = card.child(
                        div()
                            .text_size(px(self.ui_fs()))
                            .text_color(c(t.text))
                            .child(format!("{buffer}▏")),
                    );
                } else {
                    card = card.child(
                        div()
                            .text_size(px(self.ui_fs()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(t.text))
                            .child(title.clone()),
                    );
                }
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
                    card = card.child(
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
                let rec_id = rec.id;
                let rel_card = rel.to_string();
                let primary_id = primary.as_ref().map(|p| p.id);
                let title_edit = if title == "（无标题）" {
                    String::new()
                } else {
                    title.clone()
                };
                let (ghost_bg, ghost_border, ghost_text, ghost_accent) =
                    (t.modal_bg, t.modal_border, t.text, t.accent_deep);
                card = card
                    .on_drag(
                        QBaseCardDrag {
                            rel: rel.to_string(),
                            rec: rec_id,
                            label: title.clone(),
                        },
                        move |drag, _offset, _window, cx| {
                            cx.new(|_| QBaseCardGhost {
                                label: drag.label.clone(),
                                bg: ghost_bg,
                                border: ghost_border,
                                text: ghost_text,
                                accent: ghost_accent,
                            })
                        },
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Click a card: edit its title inline.
                        if let Some(pid) = primary_id {
                            this.qbase_commit_edit(&rel_card);
                            this.qbase_focus_table(&rel_card, tid);
                            this.set_active_input(ActiveInput::BaseCell);
                            if let Some(s) = this.data.qbase_states.get_mut(&rel_card) {
                                s.editing = Some((rec_id, pid, title_edit.clone()));
                            }
                            cx.notify();
                        }
                    }));
                column = column.child(card);
            }
            let rel_new = rel.to_string();
            let opt_new = *opt;
            let stack_id = stack.id;
            column = column.child(
                div()
                    .id(SharedString::from(format!(
                        "qbase-board-new-{rel}-{}",
                        opt.map(|o| o.to_string()).unwrap_or_else(|| "none".into())
                    )))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(6.))
                    .text_size(px(12.5))
                    .text_color(c(t.text_muted))
                    .hover(|s| s.bg(c(t.bg_hover)).text_color(c(t.text)))
                    .child(icon("plus", 13., c(t.text_faint)))
                    .child("新建卡片")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.qbase_commit_edit(&rel_new);
                        this.qbase_focus_table(&rel_new, tid);
                        let mut new_rec = None;
                        if let Some(s) = this.data.qbase_states.get_mut(&rel_new) {
                            if let Some(doc) = &mut s.doc {
                                let with: Vec<(u64, Value)> = match opt_new {
                                    Some(oid) => vec![(stack_id, Value::Select(vec![oid]))],
                                    None => vec![],
                                };
                                new_rec = doc.add_records(tid, None, 1, &with).first().copied();
                            }
                        }
                        this.qbase_save(&rel_new);
                        // Straight into title edit for the new card.
                        if let (Some(rec), Some(pid)) = (
                            new_rec,
                            this.data
                                .qbase_states
                                .get(&rel_new)
                                .and_then(|s| s.doc.as_ref())
                                .and_then(|doc| doc.base.table(tid))
                                .and_then(|tb| tb.fields.first().map(|f| f.id)),
                        ) {
                            this.set_active_input(ActiveInput::BaseCell);
                            if let Some(s) = this.data.qbase_states.get_mut(&rel_new) {
                                s.editing = Some((rec, pid, String::new()));
                            }
                        }
                        cx.notify();
                    })),
            );
            // Drop target: drag a card here to regroup (write stack cell).
            let rel_drop = rel.to_string();
            let rel_over = rel_drop.clone();
            let opt_drop = *opt;
            let accent = t.accent;
            column = column
                .drag_over::<QBaseCardDrag>(move |style, drag, _window, _cx| {
                    if drag.rel == rel_over {
                        style.border_color(c(accent))
                    } else {
                        style
                    }
                })
                .on_drop::<QBaseCardDrag>(cx.listener(move |this, drag: &QBaseCardDrag, _, cx| {
                    if drag.rel != rel_drop {
                        return;
                    }
                    this.qbase_focus_table(&rel_drop, tid);
                    if let Some(s) = this.data.qbase_states.get_mut(&rel_drop) {
                        if let Some(doc) = &mut s.doc {
                            let value = match opt_drop {
                                Some(oid) => Value::Select(vec![oid]),
                                None => Value::Empty,
                            };
                            doc.set_cells(tid, vec![(drag.rec, stack_id, value)]);
                        }
                    }
                    this.qbase_save(&rel_drop);
                    cx.notify();
                }));
            board = board.child(column);
        }
        root = root.child(board);
        root.into_any_element()
    }

    /// Commit a gantt bar drag: write start/end dates back.
    pub(crate) fn qbase_gantt_up(&mut self, rel: &str) {
        let drag = self
            .data
            .qbase_states
            .get_mut(rel)
            .and_then(|s| s.gantt_drag.take());
        let Some(drag) = drag else { return };
        if drag.delta_days == 0 {
            return;
        }
        let Some(tid) = self.qbase_table_id(rel) else {
            return;
        };
        let (start, end) =
            gantt_drag_dates(drag.orig_start, drag.orig_end, drag.mode, drag.delta_days);
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            if let Some(doc) = &mut s.doc {
                let view = doc
                    .base
                    .table(tid)
                    .and_then(|tb| {
                        s.view_sel
                            .get(&tid)
                            .and_then(|vid| tb.view(*vid))
                            .or_else(|| tb.views.iter().find(|v| v.kind == ViewKind::Gantt))
                    })
                    .cloned();
                if let Some(view) = view {
                    let mut cells = Vec::new();
                    if let Some(fid) = view.opts.date {
                        cells.push((drag.rec, fid, Value::Date(start)));
                    }
                    if let Some(fid) = view.opts.end {
                        cells.push((drag.rec, fid, Value::Date(end)));
                    }
                    if !cells.is_empty() {
                        doc.set_cells(tid, cells);
                    }
                }
            }
        }
        self.qbase_save(rel);
    }

    /// 甘特视图：左记录列表 + 右时间轴（日/周/月缩放），条拖拽
    /// 改期、两端拖拽改起止、里程碑菱形、今日线、周末底纹、
    /// 无日期记录在底部。配置（起止/进度/分组/缩放）存 `_views`。
    fn qbase_gantt(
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
        let date_f = view
            .opts
            .date
            .and_then(|fid| table.field(fid))
            .filter(|f| f.ty == FieldType::Date)
            .cloned();
        let Some(date_f) = date_f else {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .px(px(32.))
                .text_size(px(13.))
                .text_color(c(t.text_muted))
                .child("甘特按日期字段排期——这张表还没有日期字段，先在表格视图加一列日期。")
                .into_any_element();
        };
        let end_f = view
            .opts
            .end
            .and_then(|fid| table.field(fid))
            .filter(|f| f.ty == FieldType::Date)
            .cloned();
        let progress_f = view.opts.progress.and_then(|fid| table.field(fid)).cloned();
        let group_f = view.opts.group.and_then(|fid| table.field(fid)).cloned();
        let scale = match view.opts.scale.as_str() {
            "day" => "day",
            "month" => "month",
            _ => "week",
        };
        let px_per_day: f32 = match scale {
            "day" => 36.,
            "month" => 5.,
            _ => 14.,
        };
        let primary = table.fields.first().cloned();
        let drag = state.gantt_drag.clone();
        let today_ms = field::today();
        let today_day = today_ms.div_euclid(86_400_000);

        // Rows in view order (filter/sort respected).
        let result = query::run(&doc.base, table, view);
        struct GRow {
            rec: RecId,
            title: String,
            start: Option<i64>,
            end: Option<i64>,
            progress: Option<f32>,
            group: String,
            color: u32,
        }
        let mut rows: Vec<GRow> = Vec::new();
        for &ri in &result.records {
            let rec = &table.records[ri];
            let title = primary
                .as_ref()
                .map(|p| field::display_in(&doc.base, p, rec.get(p.id)))
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "（无标题）".into());
            let start = match rec.get(date_f.id) {
                Value::Date(ms) => Some(*ms),
                _ => None,
            };
            let end = end_f.as_ref().and_then(|f| match rec.get(f.id) {
                Value::Date(ms) => Some(*ms),
                _ => None,
            });
            let progress = progress_f.as_ref().and_then(|f| match rec.get(f.id) {
                Value::Number(n) => Some(if *n > 1. {
                    (*n as f32 / 100.).clamp(0., 1.)
                } else {
                    (*n as f32).clamp(0., 1.)
                }),
                _ => None,
            });
            let (group, color) = match &group_f {
                Some(gf) => {
                    let label = field::display_in(&doc.base, gf, rec.get(gf.id));
                    let color = match rec.get(gf.id) {
                        Value::Select(ids) => ids
                            .first()
                            .and_then(|oid| gf.opts.options.iter().find(|o| o.id == *oid))
                            .map(|o| SELECT_COLORS[(o.color % 10) as usize])
                            .unwrap_or(t.accent_deep),
                        _ => t.accent_deep,
                    };
                    (
                        if label.trim().is_empty() {
                            "未分组".into()
                        } else {
                            label
                        },
                        color,
                    )
                }
                None => (String::new(), t.accent_deep),
            };
            rows.push(GRow {
                rec: rec.id,
                title,
                start,
                end,
                progress,
                group,
                color,
            });
        }
        if let Some(gf) = &group_f {
            let order: Vec<String> = gf.opts.options.iter().map(|o| o.name.clone()).collect();
            rows.sort_by_key(|r| {
                order
                    .iter()
                    .position(|n| n == &r.group)
                    .unwrap_or(usize::MAX)
            });
        }
        let dated: Vec<&GRow> = rows.iter().filter(|r| r.start.is_some()).collect();
        let undated: Vec<&GRow> = rows.iter().filter(|r| r.start.is_none()).collect();
        // Timeline range: data ± padding, today inside.
        let mut min_day = today_day;
        let mut max_day = today_day;
        for r in &dated {
            let s = r.start.unwrap().div_euclid(86_400_000);
            let e = r.end.unwrap_or(r.start.unwrap()).div_euclid(86_400_000);
            min_day = min_day.min(s);
            max_day = max_day.max(e);
        }
        let pad = match scale {
            "day" => 3,
            "month" => 20,
            _ => 7,
        };
        min_day -= pad;
        max_day += pad;
        let total_days = (max_day - min_day + 1).max(1);
        let timeline_w = total_days as f32 * px_per_day;
        let list_w: f32 = if compact { 150. } else { 210. };
        let row_h: f32 = 34.;

        // Header controls: field pickers + scale segmented.
        let picker =
            |label: &str, value: String, slot: &'static str, rel: &str, cx: &mut Context<Self>| {
                let rel_b = rel.to_string();
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(t.text_faint))
                            .child(label.to_string()),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("qbase-gantt-pick-{slot}-{rel}")))
                            .flex()
                            .items_center()
                            .gap(px(3.))
                            .px(px(7.))
                            .py(px(2.))
                            .rounded(px(6.))
                            .bg(c(t.bg_secondary))
                            .border_1()
                            .border_color(c(t.border))
                            .text_size(px(12.))
                            .text_color(c(t.text))
                            .hover(|s| s.border_color(c(t.accent)))
                            .child(value)
                            .child(icon("chevron-down", 11., c(t.text_faint)))
                            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                                this.qbase_focus_table(&rel_b, tid);
                                let pos = event.position();
                                this.qbase_view_field_menu(
                                    rel_b.clone(),
                                    vid,
                                    slot,
                                    f32::from(pos.x),
                                    f32::from(pos.y),
                                );
                                cx.notify();
                            })),
                    )
            };
        let mut header = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(14.))
            .py(px(6.))
            .flex_none()
            .flex_wrap()
            .child(picker("开始", date_f.name.clone(), "date", rel, cx))
            .child(picker(
                "结束",
                end_f
                    .as_ref()
                    .map(|f| f.name.clone())
                    .unwrap_or_else(|| "（无）".into()),
                "end",
                rel,
                cx,
            ))
            .child(picker(
                "进度",
                progress_f
                    .as_ref()
                    .map(|f| f.name.clone())
                    .unwrap_or_else(|| "（无）".into()),
                "progress",
                rel,
                cx,
            ))
            .child(picker(
                "分组",
                group_f
                    .as_ref()
                    .map(|f| f.name.clone())
                    .unwrap_or_else(|| "（无）".into()),
                "group",
                rel,
                cx,
            ))
            .child(div().flex_1());
        let mut seg = div()
            .flex()
            .rounded(px(7.))
            .border_1()
            .border_color(c(t.border))
            .overflow_hidden();
        for (key, label) in [("day", "日"), ("week", "周"), ("month", "月")] {
            let rel_b = rel.to_string();
            let active = scale == key;
            seg = seg.child(
                div()
                    .id(SharedString::from(format!("qbase-gantt-scale-{key}-{rel}")))
                    .px(px(10.))
                    .py(px(3.))
                    .text_size(px(12.))
                    .text_color(c(if active { t.text } else { t.text_muted }))
                    .when(active, |d| d.bg(c(t.bg_active)))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.qbase_focus_table(&rel_b, tid);
                        if let Some(s) = this.data.qbase_states.get_mut(&rel_b) {
                            if let Some(doc) = &mut s.doc {
                                doc.edit_view(tid, vid, |v| v.opts.scale = key.to_string());
                            }
                        }
                        this.qbase_save(&rel_b);
                        cx.notify();
                    })),
            );
        }
        header = header.child(seg);

        // Timeline header labels.
        let mut axis = div()
            .relative()
            .h(px(26.))
            .w(px(timeline_w))
            .flex_none()
            .border_b_1()
            .border_color(c(t.border));
        let mut day = min_day;
        while day <= max_day {
            let (y, m, d) = crate::schema_calendar::civil_from_days(day);
            let show = match scale {
                "day" => true,
                "month" => d == 1,
                _ => crate::schema_calendar::weekday(day) == 1,
            };
            if show {
                let label = match scale {
                    "month" => format!("{y}年{m}月"),
                    "day" => format!("{m}/{d}"),
                    _ => format!("{m}月{d}日"),
                };
                axis = axis.child(
                    div()
                        .absolute()
                        .left(px((day - min_day) as f32 * px_per_day + 3.))
                        .top(px(5.))
                        .text_size(px(11.))
                        .whitespace_nowrap()
                        .text_color(c(t.text_faint))
                        .child(label),
                );
            }
            day += 1;
        }

        // Body: left list + timeline, grouped headers interleaved.
        let mut list = div()
            .w(px(list_w))
            .flex_none()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(c(t.border))
            .bg(c(t.bg_secondary));
        list = list.child(
            div()
                .h(px(26.))
                .flex_none()
                .border_b_1()
                .border_color(c(t.border)),
        );
        let mut lanes = div()
            .relative()
            .w(px(timeline_w))
            .flex_none()
            .flex()
            .flex_col();
        lanes = lanes.child(axis);
        // Weekend shading + today line (absolute over lanes body).
        let body_h = (dated.len() as f32
            + if group_f.is_some() {
                dated
                    .iter()
                    .map(|r| r.group.clone())
                    .collect::<std::collections::HashSet<_>>()
                    .len() as f32
            } else {
                0.
            })
            * row_h;
        let mut day = min_day;
        while day <= max_day {
            let wd = crate::schema_calendar::weekday(day);
            if wd == 0 || wd == 6 {
                lanes = lanes.child(
                    div()
                        .absolute()
                        .left(px((day - min_day) as f32 * px_per_day))
                        .top(px(26.))
                        .w(px(px_per_day))
                        .h(px(body_h))
                        .bg(c(t.bg_primary_alt)),
                );
            }
            day += 1;
        }
        if today_day >= min_day && today_day <= max_day {
            lanes = lanes.child(
                div()
                    .absolute()
                    .left(px(
                        (today_day - min_day) as f32 * px_per_day + px_per_day / 2.
                    ))
                    .top(px(26.))
                    .w(px(1.5))
                    .h(px(body_h))
                    .bg(c(0xe5534b)),
            );
        }

        let mut last_group = String::new();
        for r in &dated {
            if group_f.is_some() && r.group != last_group {
                last_group = r.group.clone();
                list = list.child(
                    div()
                        .h(px(row_h))
                        .flex_none()
                        .flex()
                        .items_center()
                        .px(px(10.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(t.text_muted))
                        .child(r.group.clone()),
                );
                lanes = lanes.child(div().h(px(row_h)).flex_none());
            }
            let rel_row = rel.to_string();
            let rec_id = r.rec;
            list = list.child(
                div()
                    .id(SharedString::from(format!(
                        "qbase-gantt-row-{rel}-{}",
                        r.rec
                    )))
                    .h(px(row_h))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(10.))
                    .border_b_1()
                    .border_color(c(t.border))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .child(div().size(px(7.)).rounded_full().bg(c(r.color)).flex_none())
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(12.5))
                            .text_color(c(t.text))
                            .child(r.title.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.qbase_gantt_jump(&rel_row, tid, rec_id);
                        cx.notify();
                    })),
            );
            // Bar (drag preview offsets applied).
            let (mut start_ms, mut end_ms) = (r.start.unwrap(), r.end.unwrap_or(r.start.unwrap()));
            if let Some(d) = &drag {
                if d.rec == r.rec {
                    let (s2, e2) = gantt_drag_dates(d.orig_start, d.orig_end, d.mode, d.delta_days);
                    start_ms = s2;
                    end_ms = e2;
                }
            }
            let s_day = start_ms.div_euclid(86_400_000);
            let e_day = end_ms.div_euclid(86_400_000);
            let milestone = s_day == e_day;
            let left = (s_day - min_day) as f32 * px_per_day;
            let width = ((e_day - s_day + 1) as f32 * px_per_day).max(10.);
            let mut lane = div()
                .relative()
                .h(px(row_h))
                .flex_none()
                .border_b_1()
                .border_color(c(t.border));
            if milestone {
                let rel_bar = rel.to_string();
                let (orig_start, orig_end) = (r.start.unwrap(), r.end.unwrap_or(r.start.unwrap()));
                lane = lane.child(
                    div()
                        .id(SharedString::from(format!(
                            "qbase-gantt-ms-{rel}-{}",
                            r.rec
                        )))
                        .absolute()
                        .left(px(left + px_per_day / 2. - 7.))
                        .top(px(7.))
                        .text_size(px(15.))
                        .text_color(c(r.color))
                        .cursor_grab()
                        .child("◆")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                this.qbase_focus_table(&rel_bar, tid);
                                if let Some(s) = this.data.qbase_states.get_mut(&rel_bar) {
                                    s.gantt_drag = Some(QBaseGanttDrag {
                                        rec: rec_id,
                                        mode: QBaseGanttMode::Move,
                                        start_x: f32::from(event.position.x),
                                        px_per_day,
                                        delta_days: 0,
                                        orig_start,
                                        orig_end,
                                    });
                                }
                                cx.notify();
                            }),
                        ),
                );
            } else {
                let mut bar = div()
                    .id(SharedString::from(format!(
                        "qbase-gantt-bar-{rel}-{}",
                        r.rec
                    )))
                    .absolute()
                    .left(px(left))
                    .top(px(7.))
                    .w(px(width))
                    .h(px(20.))
                    .rounded(px(5.))
                    .bg(rgb(r.color).opacity(0.35))
                    .border_1()
                    .border_color(c(r.color))
                    .overflow_hidden()
                    .cursor_grab();
                if let Some(p) = r.progress {
                    bar = bar.child(
                        div()
                            .absolute()
                            .left(px(0.))
                            .top(px(0.))
                            .h(px(20.))
                            .w(px(width * p))
                            .bg(rgb(r.color).opacity(0.75)),
                    );
                }
                let bar_label = match r.progress {
                    Some(p) => format!("{} {}%", r.title, (p * 100.).round() as i32),
                    None => r.title.clone(),
                };
                // Drag handles: left edge / body / right edge.
                for (mode, hl, hw, cursor) in [
                    (QBaseGanttMode::Start, 0., 8., "ew"),
                    (QBaseGanttMode::Move, 8., (width - 16.).max(4.), "grab"),
                    (QBaseGanttMode::End, width - 8., 8., "ew"),
                ] {
                    let rel_bar = rel.to_string();
                    let (orig_start, orig_end) =
                        (r.start.unwrap(), r.end.unwrap_or(r.start.unwrap()));
                    let mut handle = div()
                        .id(SharedString::from(format!(
                            "qbase-gantt-h-{:?}-{rel}-{}",
                            mode as u8, r.rec
                        )))
                        .absolute()
                        .left(px(hl))
                        .top(px(0.))
                        .w(px(hw))
                        .h(px(20.));
                    handle = if cursor == "ew" {
                        handle.cursor_ew_resize()
                    } else {
                        handle.cursor_grab()
                    };
                    bar = bar.child(handle.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.qbase_focus_table(&rel_bar, tid);
                            if let Some(s) = this.data.qbase_states.get_mut(&rel_bar) {
                                s.gantt_drag = Some(QBaseGanttDrag {
                                    rec: rec_id,
                                    mode,
                                    start_x: f32::from(event.position.x),
                                    px_per_day,
                                    delta_days: 0,
                                    orig_start,
                                    orig_end,
                                });
                            }
                            cx.notify();
                        }),
                    ));
                }
                lane = lane.child(bar).child(
                    div()
                        .absolute()
                        .left(px(left + width + 7.))
                        .top(px(10.))
                        .text_size(px(11.))
                        .whitespace_nowrap()
                        .text_color(c(t.text_muted))
                        .child(bar_label),
                );
            }
            lanes = lanes.child(lane);
        }

        let mut root = div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .id(SharedString::from(format!("qbase-gantt-{rel}")))
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_x_scroll()
                    .overflow_y_scroll()
                    .flex()
                    .items_start()
                    .child(list)
                    .child(lanes),
            );
        if !undated.is_empty() {
            let mut strip = div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(14.))
                .py(px(7.))
                .flex_none()
                .flex_wrap()
                .border_t_1()
                .border_color(c(t.border))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(c(t.text_faint))
                        .child(format!("无日期（{}）", undated.len())),
                );
            for r in &undated {
                let rel_chip = rel.to_string();
                let rec_id = r.rec;
                strip = strip.child(
                    div()
                        .id(SharedString::from(format!(
                            "qbase-gantt-und-{rel}-{}",
                            r.rec
                        )))
                        .px(px(8.))
                        .py(px(2.))
                        .rounded(px(6.))
                        .bg(c(t.bg_secondary))
                        .border_1()
                        .border_color(c(t.border))
                        .text_size(px(12.))
                        .text_color(c(t.text_muted))
                        .hover(|s| s.border_color(c(t.accent)))
                        .child(r.title.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.qbase_gantt_jump(&rel_chip, tid, rec_id);
                            cx.notify();
                        })),
                );
            }
            root = root.child(strip);
        }
        root.into_any_element()
    }

    /// Gantt row/bar click: jump to the grid view editing the title.
    fn qbase_gantt_jump(&mut self, rel: &str, tid: TableId, rec: RecId) {
        self.qbase_commit_edit(rel);
        self.qbase_focus_table(rel, tid);
        let (grid_vid, primary) = self
            .data
            .qbase_states
            .get(rel)
            .and_then(|s| s.doc.as_ref())
            .and_then(|doc| doc.base.table(tid))
            .map(|tb| {
                (
                    tb.views
                        .iter()
                        .find(|v| v.kind == ViewKind::Grid)
                        .map(|v| v.id),
                    tb.fields.first().map(|f| f.id),
                )
            })
            .unwrap_or((None, None));
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            if let Some(vid) = grid_vid {
                s.view_sel.insert(tid, vid);
            }
            if let Some(pid) = primary {
                s.editing = Some((rec, pid, String::new()));
            }
        }
        self.set_active_input(ActiveInput::BaseCell);
    }

    /// 表单视图：配置（显示字段/必填/说明/顺序）+ 填写提交建行。
    /// 嵌入同样可填（与叶共用状态，提交写同一文件）。
    fn qbase_form(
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
        let config = effective_form_config(table, view);
        let done = state.form_done == Some(vid);
        let error = state.form_error.clone();
        let config_open = state.form_config && !compact;
        let focus = state.form_focus;

        let mut card = div()
            .w(px(if compact { 460. } else { 560. }))
            .max_w(px(640.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .p(px(22.))
            .rounded(px(12.))
            .bg(c(t.bg_primary))
            .border_1()
            .border_color(c(t.border));
        // Title / desc (click to edit in config mode).
        let title_text = match focus {
            Some(QBaseFormFocus::Title(v)) if v == vid => format!(
                "{}▏",
                state
                    .form_text
                    .get(&(vid, FORM_TITLE_KEY))
                    .cloned()
                    .unwrap_or_default()
            ),
            _ if !view.opts.form_title.is_empty() => view.opts.form_title.clone(),
            _ => format!("{}登记表", table.name),
        };
        let desc_text = match focus {
            Some(QBaseFormFocus::Desc(v)) if v == vid => format!(
                "{}▏",
                state
                    .form_text
                    .get(&(vid, FORM_DESC_KEY))
                    .cloned()
                    .unwrap_or_default()
            ),
            _ => view.opts.form_desc.clone(),
        };
        card = card.child(
            div()
                .flex()
                .items_start()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .id(SharedString::from(format!("qbase-form-title-{rel}")))
                                .text_size(px(19.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(c(t.text))
                                .child(title_text),
                        )
                        .when(!desc_text.is_empty() || config_open, |d| {
                            d.child(
                                div()
                                    .id(SharedString::from(format!("qbase-form-desc-{rel}")))
                                    .text_size(px(12.5))
                                    .text_color(c(t.text_muted))
                                    .child(if desc_text.is_empty() {
                                        "点击添加表单说明".to_string()
                                    } else {
                                        desc_text.clone()
                                    }),
                            )
                        }),
                )
                .when(!compact, |d| {
                    let rel_b = rel.to_string();
                    d.child(
                        div()
                            .id(SharedString::from(format!("qbase-form-cfg-{rel}")))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .px(px(8.))
                            .py(px(3.))
                            .rounded(px(6.))
                            .text_size(px(12.))
                            .text_color(c(if config_open { t.accent } else { t.text_muted }))
                            .hover(|s| s.bg(c(t.bg_hover)))
                            .child(icon("settings", 13., c(t.text_muted)))
                            .child("配置")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.qbase_form_blur(&rel_b);
                                if let Some(s) = this.data.qbase_states.get_mut(&rel_b) {
                                    s.form_config = !s.form_config;
                                }
                                cx.notify();
                            })),
                    )
                }),
        );

        if done && !config_open {
            let rel_b = rel.to_string();
            card = card
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.))
                        .py(px(18.))
                        .child(icon("square-check", 34., c(0x3fb950)))
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(t.text))
                                .child("提交成功"),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(c(t.text_muted))
                                .child("记录已写入多维表，可在表格视图查看。"),
                        ),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("qbase-form-again-{rel}")))
                        .flex()
                        .justify_center()
                        .px(px(16.))
                        .py(px(8.))
                        .rounded(px(8.))
                        .bg(c(t.accent_deep))
                        .text_size(px(13.))
                        .text_color(c(0xffffff))
                        .hover(|s| s.opacity(0.9))
                        .child("继续填写")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(s) = this.data.qbase_states.get_mut(&rel_b) {
                                s.form_done = None;
                            }
                            cx.notify();
                        })),
                );
        } else {
            for (idx, cf) in config.iter().enumerate() {
                let Some(f) = table.field(cf.field).cloned() else {
                    continue;
                };
                let mut block = div().flex().flex_col().gap(px(5.));
                let mut label_row = div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(icon(field_icon(f.ty), 13., c(t.text_faint)))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(t.text))
                            .child(f.name.clone()),
                    );
                if cf.required {
                    label_row = label_row
                        .child(div().text_size(px(13.)).text_color(c(0xe5534b)).child("*"));
                }
                if config_open {
                    // Required toggle, move up/down, remove.
                    let rel_b = rel.to_string();
                    let fid = f.id;
                    label_row = label_row.child(div().flex_1()).child(
                        div()
                            .id(SharedString::from(format!("qbase-form-req-{rel}-{fid}")))
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(5.))
                            .text_size(px(11.5))
                            .text_color(c(if cf.required { 0xe5534b } else { t.text_faint }))
                            .bg(c(t.bg_secondary))
                            .child(if cf.required { "必填" } else { "选填" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.qbase_form_config_edit(&rel_b, tid, vid, |cfg| {
                                    if let Some(c) = cfg.iter_mut().find(|c| c.field == fid) {
                                        c.required = !c.required;
                                    }
                                });
                                cx.notify();
                            })),
                    );
                    for (dir, glyph) in [(-1isize, "chevron-up"), (1isize, "chevron-down")] {
                        let rel_b = rel.to_string();
                        label_row = label_row.child(
                            div()
                                .id(SharedString::from(format!(
                                    "qbase-form-mv-{rel}-{fid}-{dir}"
                                )))
                                .px(px(3.))
                                .py(px(1.))
                                .rounded(px(5.))
                                .hover(|s| s.bg(c(t.bg_hover)))
                                .child(icon(glyph, 12., c(t.text_muted)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.qbase_form_config_edit(&rel_b, tid, vid, |cfg| {
                                        if let Some(pos) = cfg.iter().position(|c| c.field == fid) {
                                            let to = pos as isize + dir;
                                            if to >= 0 && (to as usize) < cfg.len() {
                                                cfg.swap(pos, to as usize);
                                            }
                                        }
                                    });
                                    cx.notify();
                                })),
                        );
                    }
                    let rel_b = rel.to_string();
                    label_row = label_row.child(
                        div()
                            .id(SharedString::from(format!("qbase-form-rm-{rel}-{fid}")))
                            .px(px(3.))
                            .py(px(1.))
                            .rounded(px(5.))
                            .hover(|s| s.bg(c(t.bg_hover)))
                            .child(icon("x", 12., c(t.text_muted)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.qbase_form_config_edit(&rel_b, tid, vid, |cfg| {
                                    cfg.retain(|c| c.field != fid);
                                });
                                cx.notify();
                            })),
                    );
                    let _ = idx;
                }
                block = block.child(label_row);
                let help_text = match focus {
                    Some(QBaseFormFocus::Help(v, fid)) if v == vid && fid == f.id => format!(
                        "{}▏",
                        state
                            .form_text
                            .get(&(vid, FORM_HELP_BASE + f.id))
                            .cloned()
                            .unwrap_or_default()
                    ),
                    _ => cf.help.clone(),
                };
                if !help_text.is_empty() || config_open {
                    let rel_b = rel.to_string();
                    let fid = f.id;
                    let seed = cf.help.clone();
                    block = block.child(
                        div()
                            .id(SharedString::from(format!("qbase-form-help-{rel}-{fid}")))
                            .text_size(px(12.))
                            .text_color(c(t.text_faint))
                            .child(if help_text.is_empty() {
                                "点击添加填写说明".to_string()
                            } else {
                                help_text
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !config_open {
                                    return;
                                }
                                this.qbase_form_blur(&rel_b);
                                this.set_active_input(ActiveInput::BaseCell);
                                if let Some(s) = this.data.qbase_states.get_mut(&rel_b) {
                                    s.form_text
                                        .insert((vid, FORM_HELP_BASE + fid), seed.clone());
                                    s.form_focus = Some(QBaseFormFocus::Help(vid, fid));
                                }
                                cx.notify();
                            })),
                    );
                }
                // Control by field type.
                let control: AnyElement = match f.ty {
                    FieldType::Attachment => {
                        let drafts = state
                            .form_attach
                            .get(&(vid, f.id))
                            .cloned()
                            .unwrap_or_default();
                        let focused = state.form_attach_focus == Some((vid, f.id));
                        Self::qbase_form_attach_control(t, rel, vid, f.id, drafts, focused, cx)
                    }
                    FieldType::Checkbox => {
                        let checked = state
                            .form_checks
                            .get(&(vid, f.id))
                            .copied()
                            .unwrap_or(false);
                        let rel_b = rel.to_string();
                        let fid = f.id;
                        div()
                            .id(SharedString::from(format!("qbase-form-check-{rel}-{fid}")))
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .cursor_pointer()
                            .child(
                                div()
                                    .size(px(17.))
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(c(if checked { t.accent_deep } else { t.border }))
                                    .when(checked, |d| d.bg(c(t.accent_deep)))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(checked, |d| d.child(icon("check", 12., c(0xffffff)))),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(c(t.text_muted))
                                    .child(if checked { "是" } else { "否" }),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(s) = this.data.qbase_states.get_mut(&rel_b) {
                                    s.form_attach_focus = None;
                                    let e = s.form_checks.entry((vid, fid)).or_insert(false);
                                    *e = !*e;
                                }
                                cx.notify();
                            }))
                            .into_any_element()
                    }
                    FieldType::SingleSelect | FieldType::MultiSelect | FieldType::Person => {
                        let picked = state
                            .form_selects
                            .get(&(vid, f.id))
                            .cloned()
                            .unwrap_or_default();
                        let multi = f.ty != FieldType::SingleSelect;
                        let mut row = div().flex().flex_wrap().gap(px(6.));
                        for opt in &f.opts.options {
                            let on = picked.contains(&opt.id);
                            let rel_b = rel.to_string();
                            let (fid, oid) = (f.id, opt.id);
                            row = row.child(
                                div()
                                    .id(SharedString::from(format!(
                                        "qbase-form-opt-{rel}-{fid}-{oid}"
                                    )))
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .px(px(9.))
                                    .py(px(3.))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(c(if on {
                                        SELECT_COLORS[(opt.color % 10) as usize]
                                    } else {
                                        t.border
                                    }))
                                    .when(on, |d| {
                                        d.bg(rgb(SELECT_COLORS[(opt.color % 10) as usize])
                                            .opacity(0.18))
                                    })
                                    .child(
                                        div()
                                            .size(px(7.))
                                            .rounded_full()
                                            .bg(c(SELECT_COLORS[(opt.color % 10) as usize])),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .text_color(c(t.text))
                                            .child(opt.name.clone()),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(s) = this.data.qbase_states.get_mut(&rel_b) {
                                            s.form_attach_focus = None;
                                            let e = s.form_selects.entry((vid, fid)).or_default();
                                            if multi {
                                                if let Some(pos) = e.iter().position(|x| *x == oid)
                                                {
                                                    e.remove(pos);
                                                } else {
                                                    e.push(oid);
                                                }
                                            } else if e.contains(&oid) {
                                                e.clear();
                                            } else {
                                                *e = vec![oid];
                                            }
                                        }
                                        cx.notify();
                                    })),
                            );
                        }
                        if f.opts.options.is_empty() {
                            row = row.child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(c(t.text_faint))
                                    .child("（还没有选项，先在表格里加）"),
                            );
                        }
                        row.into_any_element()
                    }
                    _ => {
                        let value = state
                            .form_text
                            .get(&(vid, f.id))
                            .cloned()
                            .unwrap_or_default();
                        let focused = focus == Some(QBaseFormFocus::Value(vid, f.id));
                        let placeholder = match f.ty {
                            FieldType::Date => "YYYY-MM-DD",
                            FieldType::Number | FieldType::Currency | FieldType::Progress => {
                                "请输入数字"
                            }
                            _ => "请输入",
                        };
                        let rel_b = rel.to_string();
                        let fid = f.id;
                        div()
                            .id(SharedString::from(format!("qbase-form-in-{rel}-{fid}")))
                            .px(px(10.))
                            .py(px(7.))
                            .rounded(px(7.))
                            .border_1()
                            .border_color(c(if focused { t.accent } else { t.border }))
                            .bg(c(t.bg_secondary))
                            .text_size(px(13.))
                            .text_color(c(if value.is_empty() && !focused {
                                t.text_faint
                            } else {
                                t.text
                            }))
                            .child(if focused {
                                format!("{value}▏")
                            } else if value.is_empty() {
                                placeholder.to_string()
                            } else {
                                value
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.qbase_form_blur(&rel_b);
                                this.set_active_input(ActiveInput::BaseCell);
                                if let Some(s) = this.data.qbase_states.get_mut(&rel_b) {
                                    s.form_focus = Some(QBaseFormFocus::Value(vid, fid));
                                    s.form_attach_focus = None;
                                    s.form_done = None;
                                }
                                cx.notify();
                            }))
                            .into_any_element()
                    }
                };
                block = block.child(control);
                card = card.child(block);
            }
            if config_open {
                // Add back hidden fields.
                let shown: std::collections::HashSet<u64> =
                    config.iter().map(|c| c.field).collect();
                let hidden: Vec<Field> = table
                    .fields
                    .iter()
                    .filter(|f| !f.ty.computed() && !shown.contains(&f.id))
                    .cloned()
                    .collect();
                if !hidden.is_empty() {
                    let mut row = div().flex().flex_wrap().gap(px(6.)).child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(t.text_faint))
                            .child("添加字段："),
                    );
                    for f in hidden {
                        let rel_b = rel.to_string();
                        let fid = f.id;
                        row = row.child(
                            div()
                                .id(SharedString::from(format!("qbase-form-add-{rel}-{fid}")))
                                .px(px(8.))
                                .py(px(2.))
                                .rounded_full()
                                .border_1()
                                .border_color(c(t.border))
                                .text_size(px(12.))
                                .text_color(c(t.text_muted))
                                .hover(|s| s.border_color(c(t.accent)))
                                .child(format!("+ {}", f.name))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.qbase_form_config_edit(&rel_b, tid, vid, |cfg| {
                                        cfg.push(crate::qbase::table_model::FormField {
                                            field: fid,
                                            required: false,
                                            help: String::new(),
                                        });
                                    });
                                    cx.notify();
                                })),
                        );
                    }
                    card = card.child(row);
                }
                // Title/desc edit entries.
                let rel_t = rel.to_string();
                let seed_t = view.opts.form_title.clone();
                let rel_d = rel.to_string();
                let seed_d = view.opts.form_desc.clone();
                card = card.child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(
                            div()
                                .id(SharedString::from(format!("qbase-form-edt-{rel}")))
                                .px(px(8.))
                                .py(px(3.))
                                .rounded(px(6.))
                                .bg(c(t.bg_secondary))
                                .text_size(px(12.))
                                .text_color(c(t.text_muted))
                                .child("编辑标题")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.qbase_form_blur(&rel_t);
                                    this.set_active_input(ActiveInput::BaseCell);
                                    if let Some(s) = this.data.qbase_states.get_mut(&rel_t) {
                                        s.form_text.insert((vid, FORM_TITLE_KEY), seed_t.clone());
                                        s.form_focus = Some(QBaseFormFocus::Title(vid));
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("qbase-form-edd-{rel}")))
                                .px(px(8.))
                                .py(px(3.))
                                .rounded(px(6.))
                                .bg(c(t.bg_secondary))
                                .text_size(px(12.))
                                .text_color(c(t.text_muted))
                                .child("编辑说明")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.qbase_form_blur(&rel_d);
                                    this.set_active_input(ActiveInput::BaseCell);
                                    if let Some(s) = this.data.qbase_states.get_mut(&rel_d) {
                                        s.form_text.insert((vid, FORM_DESC_KEY), seed_d.clone());
                                        s.form_focus = Some(QBaseFormFocus::Desc(vid));
                                    }
                                    cx.notify();
                                })),
                        ),
                );
            }
            if let Some(err) = error {
                card = card.child(
                    div()
                        .px(px(10.))
                        .py(px(7.))
                        .rounded(px(7.))
                        .bg(rgb(0xe5534b).opacity(0.12))
                        .text_size(px(12.5))
                        .text_color(c(0xe5534b))
                        .child(err),
                );
            }
            let rel_b = rel.to_string();
            card = card.child(
                div()
                    .id(SharedString::from(format!("qbase-form-submit-{rel}")))
                    .flex()
                    .justify_center()
                    .px(px(16.))
                    .py(px(9.))
                    .rounded(px(8.))
                    .bg(c(t.accent_deep))
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(0xffffff))
                    .hover(|s| s.opacity(0.9))
                    .child("提交")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.qbase_form_submit(&rel_b, tid, vid);
                        cx.notify();
                    })),
            );
        }

        div()
            .id(SharedString::from(format!("qbase-form-{rel}")))
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .flex()
            .justify_center()
            .items_start()
            .p(px(18.))
            .bg(c(t.bg_primary_alt))
            .child(card)
            .into_any_element()
    }

    /// Edit a form view's field config (materializing the default
    /// config first so Quiet-made forms become explicit).
    fn qbase_form_config_edit(
        &mut self,
        rel: &str,
        tid: TableId,
        vid: ViewId,
        f: impl FnOnce(&mut Vec<crate::qbase::table_model::FormField>),
    ) {
        self.qbase_form_blur(rel);
        self.qbase_focus_table(rel, tid);
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            if let Some(doc) = &mut s.doc {
                let table = doc.base.table(tid).cloned();
                if let Some(table) = table {
                    doc.edit_view(tid, vid, |v| {
                        if v.opts.form.is_empty() {
                            v.opts.form = effective_form_config(&table, v);
                        }
                        f(&mut v.opts.form);
                    });
                }
            }
        }
        self.qbase_save(rel);
    }

    /// 日历视图：按日期字段（起止可选）复用宿主 Calendar 组件，
    /// 拖拽改期/无日期侧栏排期/双击建行都写回 .sqlite。
    fn qbase_calendar(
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
        let date_field = view
            .opts
            .date
            .and_then(|fid| table.field(fid))
            .filter(|f| f.ty == FieldType::Date)
            .cloned();
        let Some(date_field) = date_field else {
            let dates: Vec<Field> = table
                .fields
                .iter()
                .filter(|f| f.ty == FieldType::Date)
                .cloned()
                .collect();
            let mut col = div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .px(px(32.))
                .child(
                    div()
                        .text_size(px(13.5))
                        .text_color(c(t.text_muted))
                        .child("日历按日期字段排期，先选一个开始日期字段："),
                );
            if dates.is_empty() {
                col = col.child(div().text_size(px(12.5)).text_color(c(t.text_faint)).child(
                    "这张表还没有日期字段——切到表格视图「加列」建一列日期（如截止日期），再回来。",
                ));
            }
            let mut row = div().flex().gap(px(8.));
            for f in dates {
                let rel_b = rel.to_string();
                let fid = f.id;
                row = row.child(
                    div()
                        .id(SharedString::from(format!("qbase-cal-pick-{rel}-{fid}")))
                        .px(px(12.))
                        .py(px(5.))
                        .rounded(px(7.))
                        .border_1()
                        .border_color(c(t.border))
                        .bg(c(t.bg_secondary))
                        .text_size(px(12.5))
                        .text_color(c(t.text))
                        .hover(|s| s.border_color(c(t.accent)))
                        .child(f.name.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.qbase_focus_table(&rel_b, tid);
                            if let Some(s) = this.data.qbase_states.get_mut(&rel_b) {
                                if let Some(doc) = &mut s.doc {
                                    doc.edit_view(tid, vid, |v| v.opts.date = Some(fid));
                                }
                            }
                            this.qbase_save(&rel_b);
                            cx.notify();
                        })),
                );
            }
            return col.child(row).into_any_element();
        };
        let end_field = view
            .opts
            .end
            .and_then(|fid| table.field(fid))
            .filter(|f| f.ty == FieldType::Date && f.id != date_field.id)
            .cloned();
        let primary = table.fields.first().cloned();
        // Entry color: first single-select field's option color.
        let color_field = table
            .fields
            .iter()
            .find(|f| f.ty == FieldType::SingleSelect)
            .cloned();
        let result = query::run(&doc.base, table, view);
        let mut entries = Vec::new();
        let mut undated: Vec<(RecId, String)> = Vec::new();
        for &ri in &result.records {
            let rec = &table.records[ri];
            let title = primary
                .as_ref()
                .map(|p| field::display_in(&doc.base, p, rec.get(p.id)))
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "（无标题）".to_string());
            match rec.get(date_field.id) {
                Value::Date(ms) => {
                    let mut item = serde_json::json!({
                        "id": rec.id.to_string(),
                        "title": title,
                        "start": date_value_text(*ms),
                        "draggable": true,
                    });
                    if let Some(ef) = &end_field {
                        if let Value::Date(end_ms) = rec.get(ef.id) {
                            if end_ms >= ms {
                                item["end"] = serde_json::json!(date_value_text(*end_ms));
                            }
                        }
                    }
                    if let Some(cf) = &color_field {
                        if let Value::Select(ids) = rec.get(cf.id) {
                            if let Some(o) = ids
                                .first()
                                .and_then(|id| cf.opts.options.iter().find(|o| o.id == *id))
                            {
                                item["color"] = serde_json::json!(format!(
                                    "#{:06x}",
                                    SELECT_COLORS[(o.color % 10) as usize]
                                ));
                            }
                        }
                    }
                    entries.push(item);
                }
                _ => undated.push((rec.id, title)),
            }
        }
        let today = date_value_text(field::today());
        let anchor = state.cal_anchor.clone().unwrap_or_else(|| today.clone());
        let mode = state
            .cal_mode
            .clone()
            .unwrap_or_else(|| "month".to_string());
        let selected = state.cal_selected.clone();
        let pick = state.cal_pick;
        let owner = format!("qbase:{rel}");
        let handler = self.qbase_calendar_handler(rel, tid, vid, cx);
        let node = serde_json::json!({
            "type": "calendar",
            "view": mode,
            "anchor": anchor,
            "today": today,
            "selected": selected,
            "weekStart": 1,
            "entries": entries,
            "eventOpen": "open",
            "eventNavigate": "navigate",
            "eventView": "view",
            "eventSelect": "select",
            "eventDouble": "double",
            "eventDrop": "drop",
        });
        let schema_theme = self.schema_theme();
        let calendar = crate::schema_calendar::render_calendar(
            &node,
            &schema_theme,
            &handler,
            crate::schema_ui::SchemaScope {
                plugin: &owner,
                view: "qbase-calendar",
            },
            &format!("qbase-{rel}"),
        );

        // Field pickers row.
        let chip = |label: String, id: String| {
            div()
                .id(SharedString::from(id))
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
                .child(label)
                .child(icon("chevron-down", 12., c(t.text_faint)))
        };
        let rel_df = rel.to_string();
        let rel_ef = rel.to_string();
        let mut main_col = div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(t.text_faint))
                            .child("开始"),
                    )
                    .child(
                        chip(date_field.name.clone(), format!("qbase-cal-date-{rel}")).on_click(
                            cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                                this.qbase_focus_table(&rel_df, tid);
                                let pos = event.position();
                                this.qbase_view_field_menu(
                                    rel_df.clone(),
                                    vid,
                                    "date",
                                    f32::from(pos.x),
                                    f32::from(pos.y),
                                );
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(t.text_faint))
                            .child("结束"),
                    )
                    .child(
                        chip(
                            end_field
                                .as_ref()
                                .map(|f| f.name.clone())
                                .unwrap_or_else(|| "（无）".into()),
                            format!("qbase-cal-end-{rel}"),
                        )
                        .on_click(cx.listener(
                            move |this, event: &gpui::ClickEvent, _, cx| {
                                this.qbase_focus_table(&rel_ef, tid);
                                let pos = event.position();
                                this.qbase_view_field_menu(
                                    rel_ef.clone(),
                                    vid,
                                    "end",
                                    f32::from(pos.x),
                                    f32::from(pos.y),
                                );
                                cx.notify();
                            },
                        )),
                    ),
            );
        main_col = main_col.child(calendar);

        let mut root = div()
            .id(SharedString::from(format!("qbase-calendar-{rel}")))
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .flex()
            .items_start()
            .gap(px(12.))
            .p(px(14.))
            .child(main_col);
        if !undated.is_empty() {
            let mut side = div()
                .w(px(if compact { 180. } else { 220. }))
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(10.))
                .rounded(px(10.))
                .bg(c(t.bg_secondary))
                .border_1()
                .border_color(c(t.border))
                .child(
                    div()
                        .text_size(px(self.ui_fs()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(t.text))
                        .child(format!("无日期（{}）", undated.len())),
                )
                .child(div().text_size(px(11.5)).text_color(c(t.text_faint)).child(
                    if pick.is_some() {
                        "已选中，点日历上的日期排期（Esc 取消）"
                    } else {
                        "拖到日历排期，或点选后再点日期"
                    },
                ));
            for (rec_id, title) in &undated {
                let is_pick = pick == Some(*rec_id);
                let rel_pick = rel.to_string();
                let rec_pick = *rec_id;
                let chip = div()
                    .id(SharedString::from(format!(
                        "qbase-cal-undated-{rel}-{rec_id}"
                    )))
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(6.))
                    .bg(c(if is_pick { t.bg_active } else { t.bg_primary }))
                    .border_1()
                    .border_color(c(if is_pick { t.accent } else { t.border }))
                    .text_size(px(12.5))
                    .text_color(c(t.text))
                    .hover(|s| s.border_color(c(t.accent)))
                    .child(title.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(s) = this.data.qbase_states.get_mut(&rel_pick) {
                            s.cal_pick = if is_pick { None } else { Some(rec_pick) };
                        }
                        cx.notify();
                    }));
                let chip = crate::schema_drag::make_draggable(
                    chip,
                    crate::schema_drag::SchemaDrag::generic(
                        &owner,
                        serde_json::json!({"__baseUndated": rec_id.to_string()}),
                        title.clone(),
                    ),
                    crate::schema_drag::DragEvents {
                        view_id: "qbase-calendar".to_string(),
                        start_event: String::new(),
                        end_event: String::new(),
                        handler: handler.clone(),
                    },
                    &schema_theme,
                );
                side = side.child(chip);
            }
            root = root.child(side);
        }
        root.into_any_element()
    }

    fn qbase_calendar_handler(
        &self,
        rel: &str,
        tid: TableId,
        vid: ViewId,
        cx: &mut Context<Self>,
    ) -> crate::schema_ui::EventHandler {
        let weak = cx.weak_entity();
        let rel = rel.to_string();
        std::rc::Rc::new(move |event, payload, _window, cx| {
            let rel = rel.clone();
            let _ = weak.update(cx, |this, cx| {
                this.qbase_calendar_event(&rel, tid, vid, &event, &payload);
                cx.notify();
            });
        })
    }

    /// Write a calendar drop/schedule into the date (+end) cells.
    fn qbase_cal_write(
        &mut self,
        rel: &str,
        tid: TableId,
        vid: ViewId,
        rec: RecId,
        to_start: &str,
        to_end: Option<&str>,
        had_end: bool,
    ) {
        let Some(start_ms) = date_text_ms(to_start) else {
            return;
        };
        let (date_fid, end_fid) = {
            let Some(table) = self
                .data
                .qbase_states
                .get(rel)
                .and_then(|s| s.doc.as_ref())
                .and_then(|doc| doc.base.table(tid))
            else {
                return;
            };
            let Some(view) = table.view(vid) else { return };
            (view.opts.date, view.opts.end)
        };
        let Some(date_fid) = date_fid else { return };
        let mut cells = vec![(rec, date_fid, Value::Date(start_ms))];
        // End: only when an end field is configured and the entry
        // had an end or the drop spans past the start (never invent
        // an end for a plain single-day move).
        if let (Some(end_fid), Some(to_end)) = (end_fid, to_end) {
            if end_fid != date_fid && (had_end || to_end != to_start) {
                if let Some(end_ms) = date_text_ms(to_end) {
                    cells.push((rec, end_fid, Value::Date(end_ms.max(start_ms))));
                }
            }
        }
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            if let Some(doc) = &mut s.doc {
                doc.set_cells(tid, cells);
            }
        }
        self.qbase_save(rel);
    }

    pub fn qbase_calendar_event(
        &mut self,
        rel: &str,
        tid: TableId,
        vid: ViewId,
        event: &str,
        payload: &serde_json::Value,
    ) {
        let get_str = |key: &str| {
            payload
                .get(key)
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        };
        self.qbase_focus_table(rel, tid);
        match event {
            "open" => {
                // Click an entry: jump to the grid view and edit
                // the record's title there.
                if let Some(rec) = get_str("entryId").and_then(|s| s.parse::<RecId>().ok()) {
                    let (grid_vid, primary) = {
                        let table = self
                            .data
                            .qbase_states
                            .get(rel)
                            .and_then(|s| s.doc.as_ref())
                            .and_then(|doc| doc.base.table(tid));
                        (
                            table.and_then(|tb| {
                                tb.views
                                    .iter()
                                    .find(|v| v.kind == ViewKind::Grid)
                                    .map(|v| v.id)
                            }),
                            table.and_then(|tb| {
                                tb.fields.first().map(|f| {
                                    let title = tb
                                        .records
                                        .iter()
                                        .find(|r| r.id == rec)
                                        .map(|r| {
                                            field::display_in(
                                                &self
                                                    .data
                                                    .qbase_states
                                                    .get(rel)
                                                    .and_then(|s| s.doc.as_ref())
                                                    .unwrap()
                                                    .base,
                                                f,
                                                r.get(f.id),
                                            )
                                        })
                                        .unwrap_or_default();
                                    (f.id, title)
                                })
                            }),
                        )
                    };
                    if let Some(s) = self.data.qbase_states.get_mut(rel) {
                        if let Some(gv) = grid_vid {
                            s.view_sel.insert(tid, gv);
                        }
                        if let Some((pid, title)) = primary {
                            s.editing = Some((rec, pid, title));
                        }
                    }
                    self.set_active_input(ActiveInput::BaseCell);
                }
            }
            "navigate" => {
                if let Some(anchor) = get_str("anchor") {
                    if let Some(s) = self.data.qbase_states.get_mut(rel) {
                        s.cal_anchor = Some(anchor);
                    }
                }
            }
            "view" => {
                if let Some(mode) = get_str("view") {
                    if let Some(s) = self.data.qbase_states.get_mut(rel) {
                        s.cal_mode = Some(mode);
                    }
                }
            }
            "select" => {
                let Some(date) = get_str("date") else { return };
                let pick = self.data.qbase_states.get_mut(rel).and_then(|s| {
                    s.cal_selected = Some(date.clone());
                    s.cal_pick.take()
                });
                if let Some(rec) = pick {
                    self.qbase_cal_write(rel, tid, vid, rec, &date, None, false);
                }
            }
            "double" => {
                // Double-click a day: new record dated that day,
                // straight into title edit in the grid view.
                let Some(date) = get_str("date") else { return };
                let Some(ms) = date_text_ms(&date) else {
                    return;
                };
                let date_fid = self
                    .data
                    .qbase_states
                    .get(rel)
                    .and_then(|s| s.doc.as_ref())
                    .and_then(|doc| doc.base.table(tid))
                    .and_then(|tb| tb.view(vid))
                    .and_then(|v| v.opts.date);
                let Some(date_fid) = date_fid else { return };
                let mut new_rec = None;
                if let Some(s) = self.data.qbase_states.get_mut(rel) {
                    if let Some(doc) = &mut s.doc {
                        new_rec = doc
                            .add_records(tid, None, 1, &[(date_fid, Value::Date(ms))])
                            .first()
                            .copied();
                    }
                }
                self.qbase_save(rel);
                if let Some(rec) = new_rec {
                    self.core.status_msg = format!("已新建记录（{date}），在表格视图改标题");
                    let primary = self
                        .data
                        .qbase_states
                        .get(rel)
                        .and_then(|s| s.doc.as_ref())
                        .and_then(|doc| doc.base.table(tid))
                        .and_then(|tb| tb.fields.first().map(|f| f.id));
                    if let Some(s) = self.data.qbase_states.get_mut(rel) {
                        if let Some(pid) = primary {
                            s.editing = Some((rec, pid, String::new()));
                        }
                    }
                    self.set_active_input(ActiveInput::BaseCell);
                }
            }
            "drop" => {
                let (Some(entry), Some(to)) = (get_str("entryId"), payload.get("to")) else {
                    return;
                };
                let Some(rec) = entry.parse::<RecId>().ok() else {
                    return;
                };
                let to_start = to.get("start").and_then(|v| v.as_str()).unwrap_or("");
                let to_end = to.get("end").and_then(|v| v.as_str());
                let had_end = payload
                    .get("from")
                    .and_then(|f| f.get("hadEnd"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if !to_start.is_empty() {
                    self.qbase_cal_write(rel, tid, vid, rec, to_start, to_end, had_end);
                }
            }
            _ => {}
        }
    }

    /// The editable grid (header + rows) for one table of `rel`.
    /// Shared by the full 多维表 leaf and embedded tables (qdoc
    /// DataTable blocks, .md `![[x.sqlite]]` embeds) — same state,
    /// same cell editing, writes land in the .sqlite file. Honors
    /// the view config: field order/hidden, widths, filter, sorts,
    /// groups (foldable headers), row height, color rules.
    fn qbase_grid(
        &mut self,
        rel: &str,
        table_idx: usize,
        view_name: Option<&str>,
        _compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let rel_owned = rel.to_string();
        let (scroll_l, scroll_r) = match self.data.qbase_states.get_mut(rel) {
            Some(st) => (
                st.scroll_l
                    .get_or_insert_with(gpui::ScrollHandle::new)
                    .clone(),
                st.scroll_r
                    .get_or_insert_with(gpui::ScrollHandle::new)
                    .clone(),
            ),
            None => return div().into_any_element(),
        };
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
        let view = view_name
            .and_then(|n| table.views.iter().find(|v| v.name == n))
            .or_else(|| Self::qbase_selected_view(state, table))
            .cloned();
        let Some(view) = view else {
            return div().into_any_element();
        };
        let vid = view.id;
        let fields: Vec<Field> = table.visible_fields(&view).into_iter().cloned().collect();
        let resize_preview = state.col_resize;
        let widths: Vec<f32> = fields
            .iter()
            .map(|f| {
                if let Some((fid, _, _, w)) = resize_preview {
                    if fid == f.id {
                        return w;
                    }
                }
                table.width(&view, f.id).clamp(60., 640.)
            })
            .collect();
        let total_w: f32 = widths.iter().sum::<f32>() + 64. + 64.;
        // 冻结列: gutter + first `frozen_n` visible fields stay in
        // the left pane; the rest scrolls horizontally. Both panes
        // share vertical scrolling via synced ScrollHandles.
        let frozen_n = view.opts.frozen.min(fields.len());
        let frozen_w: f32 = 64. + widths.iter().take(frozen_n).sum::<f32>();
        let rest_w: f32 = (total_w - frozen_w).max(64.);

        let row_h = view.opts.row_height.px();
        let result = query::run(&doc.base, table, &view);
        let selected = state.selected.clone();
        let cell_sel = state.cell_sel.clone();
        let displayed_ids: Vec<RecId> = result
            .records
            .iter()
            .map(|&ri| table.records[ri].id)
            .collect();
        // Fill-handle preview: predicted values for destination
        // cells (dashed) + ghost rows past the last record.
        let mut fill_preview: HashMap<RecId, String> = HashMap::new();
        let mut fill_ghosts: Vec<String> = vec![];
        let mut fill_fid: Option<u64> = None;
        if let Some(fd) = &state.fill_drag {
            if fd.delta != 0 {
                if let Some(f) = table.field(fd.fid) {
                    let (dst, overflow, up) = fill_targets(&fd.displayed, &fd.src, fd.delta);
                    let from: Vec<Value> = fd
                        .src
                        .iter()
                        .filter_map(|r| table.record(*r))
                        .map(|r| r.get(fd.fid).clone())
                        .collect();
                    let vals = crate::qbase::table_model::fill::series(
                        f,
                        &from,
                        dst.len() + overflow,
                        up,
                        crate::qbase::table_model::fill::Fill::Series,
                    );
                    fill_fid = Some(fd.fid);
                    for (i, v) in vals.iter().enumerate() {
                        let text = field::display_in(&doc.base, f, v);
                        if i < dst.len() {
                            fill_preview.insert(dst[i], text);
                        } else {
                            fill_ghosts.push(text);
                        }
                    }
                }
            }
        }
        let all_selected = !result.records.is_empty()
            && result
                .records
                .iter()
                .all(|&ri| selected.contains(&table.records[ri].id));

        // Header: select-all gutter + field headers (drag to
        // reorder, right edge drag to resize, right-click menu,
        // chevron menu) + trailing "+" new-field column.
        let rel_all = rel_owned.clone();
        let rec_ids: Vec<RecId> = result
            .records
            .iter()
            .map(|&ri| table.records[ri].id)
            .collect();
        let header_style = |d: gpui::Div| {
            d.flex()
                .flex_none()
                .h(px(34.))
                .overflow_hidden()
                .bg(c(t.bg_secondary))
                .border_b_1()
                .border_color(c(t.border))
        };
        let mut header_l = header_style(div());
        let mut header_r = header_style(div());
        header_l = header_l.child(
            div()
                .id(SharedString::from(format!("qbase-selall-{rel}")))
                .w(px(64.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .border_r_1()
                .border_color(c(t.border))
                .hover(|s| s.bg(c(t.bg_hover)))
                .child(icon(
                    if all_selected {
                        "square-check"
                    } else {
                        "square"
                    },
                    15.,
                    c(if all_selected { t.accent } else { t.text_faint }),
                ))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(s) = this.data.qbase_states.get_mut(&rel_all) {
                        if all_selected {
                            for id in &rec_ids {
                                s.selected.remove(id);
                            }
                        } else {
                            for id in &rec_ids {
                                s.selected.insert(*id);
                            }
                        }
                    }
                    cx.notify();
                })),
        );
        for (fi, f) in fields.iter().enumerate() {
            let rel_h = rel_owned.clone();
            let rel_menu = rel_owned.clone();
            let rel_drop = rel_owned.clone();
            let rel_over = rel_owned.clone();
            let rel_resize = rel_owned.clone();
            let fid = f.id;
            let fname = f.name.clone();
            let is_primary = table.fields.first().map(|p| p.id) == Some(fid);
            let renaming = state
                .renaming_field
                .as_ref()
                .filter(|(id, _)| *id == fid)
                .map(|(_, b)| format!("{b}▏"));
            let ordered_ids: Vec<u64> = table.ordered_fields(&view).iter().map(|x| x.id).collect();
            let accent = t.accent;
            let (ghost_bg, ghost_border, ghost_text, ghost_accent) =
                (t.modal_bg, t.modal_border, t.text, t.accent_deep);
            let header_cell = div()
                .id(SharedString::from(format!("qbase-h-{rel}-{}", f.id)))
                .relative()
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
                        .whitespace_nowrap()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(t.text))
                        .child(renaming.unwrap_or_else(|| f.name.clone())),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("qbase-hmenu-{rel}-{}", f.id)))
                        .px(px(2.))
                        .rounded(px(4.))
                        .hover(|s| s.bg(c(t.bg_active)))
                        .child(icon("chevron-down", 12., c(t.text_faint)))
                        .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.qbase_focus_table(&rel_menu, tid);
                            let _ = &fname;
                            let pos = event.position();
                            this.qbase_open_field_edit(
                                &rel_menu,
                                fid,
                                f32::from(pos.x),
                                f32::from(pos.y),
                            );
                            cx.notify();
                        })),
                )
                // Resize handle on the right edge.
                .child(
                    div()
                        .id(SharedString::from(format!("qbase-hresize-{rel}-{}", f.id)))
                        .absolute()
                        .right(px(-3.))
                        .top(px(0.))
                        .bottom(px(0.))
                        .w(px(6.))
                        .cursor_col_resize()
                        .hover(|s| s.bg(c(t.accent)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                let w = this
                                    .data
                                    .qbase_states
                                    .get(&rel_resize)
                                    .and_then(|s| s.doc.as_ref())
                                    .and_then(|doc| doc.base.table(tid))
                                    .and_then(|tb| tb.view(vid))
                                    .map(|v| {
                                        this.data
                                            .qbase_states
                                            .get(&rel_resize)
                                            .and_then(|s| s.doc.as_ref())
                                            .and_then(|doc| doc.base.table(tid))
                                            .map(|tb| tb.width(v, fid))
                                            .unwrap_or(180.)
                                    })
                                    .unwrap_or(180.);
                                if let Some(s) = this.data.qbase_states.get_mut(&rel_resize) {
                                    s.col_resize = Some((fid, f32::from(event.position.x), w, w));
                                }
                                cx.notify();
                            }),
                        ),
                )
                .on_drag(
                    QBaseColDrag {
                        rel: rel.to_string(),
                        fid,
                        label: f.name.clone(),
                    },
                    move |drag, _offset, _window, cx| {
                        cx.new(|_| QBaseCardGhost {
                            label: drag.label.clone(),
                            bg: ghost_bg,
                            border: ghost_border,
                            text: ghost_text,
                            accent: ghost_accent,
                        })
                    },
                )
                .drag_over::<QBaseColDrag>(move |style, drag, _window, _cx| {
                    if drag.rel == rel_over && drag.fid != fid {
                        style.border_color(c(accent))
                    } else {
                        style
                    }
                })
                .on_drop::<QBaseColDrag>(cx.listener(move |this, drag: &QBaseColDrag, _, cx| {
                    if drag.rel != rel_drop || drag.fid == fid {
                        return;
                    }
                    // Reorder in the view's field order
                    // (primary always leads, never moves).
                    let mut order = ordered_ids.clone();
                    if let (Some(from), Some(to)) = (
                        order.iter().position(|id| *id == drag.fid),
                        order.iter().position(|id| *id == fid),
                    ) {
                        if from > 0 && to > 0 {
                            let moved = order.remove(from);
                            order.insert(to, moved);
                            this.qbase_focus_table(&rel_drop, tid);
                            if let Some(s) = this.data.qbase_states.get_mut(&rel_drop) {
                                if let Some(doc) = &mut s.doc {
                                    doc.edit_view(tid, vid, |v| {
                                        v.opts.order = order.clone();
                                    });
                                }
                            }
                            this.qbase_save(&rel_drop);
                        }
                    }
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.qbase_focus_table(&rel_h, tid);
                        let _ = is_primary;
                        this.qbase_field_menu(
                            rel_h.clone(),
                            fid,
                            String::new(),
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                        );
                        cx.notify();
                    }),
                );
            if fi < frozen_n {
                header_l = header_l.child(header_cell);
            } else {
                header_r = header_r.child(header_cell);
            }
        }
        let rel_add_field = rel_owned.clone();
        header_r = header_r.child(
            div()
                .id(SharedString::from(format!("qbase-add-field-{rel}")))
                .w(px(64.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .py(px(7.))
                .hover(|s| s.bg(c(t.bg_hover)))
                .child(icon("plus", 15., c(t.text_faint)))
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                    this.qbase_focus_table(&rel_add_field, tid);
                    let pos = event.position();
                    this.qbase_open_new_field(
                        &rel_add_field,
                        None,
                        f32::from(pos.x),
                        f32::from(pos.y),
                    );
                    cx.notify();
                })),
        );

        let editing = state.editing.clone();
        let search = state.search.clone();
        let mut col_l = div().flex().flex_col().w(px(frozen_w)).child(header_l);
        let mut col_r = div().flex().flex_col().w(px(rest_w)).child(header_r);
        // Row segment style shared by both panes (same height/bg).
        let seg_style = |d: gpui::Div, selected: bool, color: Option<u8>| {
            d.flex()
                .h(px(row_h))
                .overflow_hidden()
                .border_b_1()
                .border_color(c(t.border))
                .when(selected, |d| d.bg(c(t.bg_active)))
                .when(color.is_some() && !selected, |d| {
                    d.bg(rgb(SELECT_COLORS[(color.unwrap() % 10) as usize]).opacity(0.16))
                })
                .hover(|s| s.bg(c(t.bg_hover)))
        };
        let mut shown_idx = 0usize;
        for row in &result.rows {
            match row {
                query::Row::Group(g) => {
                    let rel_g = rel_owned.clone();
                    let key = g.key.clone();
                    let folded = g.folded;
                    let label = if g.label.is_empty() {
                        "（空）".to_string()
                    } else {
                        g.label.clone()
                    };
                    col_r = col_r.child(
                        div()
                            .w(px(rest_w))
                            .h(px(32.))
                            .overflow_hidden()
                            .px(px(12.))
                            .py(px(6.))
                            .bg(c(t.bg_secondary))
                            .border_b_1()
                            .border_color(c(t.border))
                            .text_size(px(12.5))
                            .child(" "),
                    );
                    col_l = col_l.child(
                        div()
                            .id(SharedString::from(format!("qbase-group-{rel}-{}", g.key)))
                            .w(px(frozen_w))
                            .h(px(32.))
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .px(px(12.))
                            .py(px(6.))
                            .bg(c(t.bg_secondary))
                            .border_b_1()
                            .border_color(c(t.border))
                            .hover(|s| s.bg(c(t.bg_hover)))
                            .child(icon(
                                if folded {
                                    "chevron-right"
                                } else {
                                    "chevron-down"
                                },
                                13.,
                                c(t.text_muted),
                            ))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(t.text))
                                    .child(label),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(c(t.text_faint))
                                    .child(format!("{} 条", g.count)),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(s) = this.data.qbase_states.get_mut(&rel_g) {
                                    if let Some(doc) = &mut s.doc {
                                        let key = key.clone();
                                        doc.edit_view(tid, vid, |v| {
                                            if !v.opts.folded.remove(&key) {
                                                v.opts.folded.insert(key);
                                            }
                                        });
                                    }
                                }
                                this.qbase_save(&rel_g);
                                cx.notify();
                            })),
                    );
                }
                query::Row::Record(ri) => {
                    shown_idx += 1;
                    let rec = &table.records[*ri];
                    let row_color = query::row_color(&doc.base, table, rec, &view, field::today());
                    let is_selected = selected.contains(&rec.id);
                    let mut row_l = seg_style(div(), is_selected, row_color);
                    let mut row_r = seg_style(div(), is_selected, row_color);
                    let rel_row = rel_owned.clone();
                    let rel_check = rel_owned.clone();
                    let rec_id = rec.id;
                    row_l = row_l.child(
                        div()
                            .id(SharedString::from(format!("qbase-gutter-{rel}-{}", rec.id)))
                            .w(px(64.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(5.))
                            .border_r_1()
                            .border_color(c(t.border))
                            .child(
                                div()
                                    .id(SharedString::from(format!("qbase-check-{rel}-{}", rec.id)))
                                    .hover(|s| s.bg(c(t.bg_hover)))
                                    .rounded(px(3.))
                                    .child(icon(
                                        if is_selected {
                                            "square-check"
                                        } else {
                                            "square"
                                        },
                                        14.,
                                        c(if is_selected { t.accent } else { t.text_faint }),
                                    ))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(s) = this.data.qbase_states.get_mut(&rel_check)
                                        {
                                            if !s.selected.remove(&rec_id) {
                                                s.selected.insert(rec_id);
                                            }
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(c(t.text_faint))
                                    .child(format!("{shown_idx}")),
                            )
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
                    for (fi, f) in fields.iter().enumerate() {
                        let in_sel = cell_sel
                            .as_ref()
                            .map(|s| s.fid == f.id && s.recs.contains(&rec.id))
                            .unwrap_or(false);
                        let is_handle = cell_sel
                            .as_ref()
                            .map(|s| {
                                s.fid == f.id && s.recs.last() == Some(&rec.id) && editable(f.ty)
                            })
                            .unwrap_or(false);
                        let preview = if fill_fid == Some(f.id) {
                            fill_preview.get(&rec.id).cloned()
                        } else {
                            None
                        };
                        let cell_el = self.render_qbase_cell(
                            rel,
                            tid,
                            rec.id,
                            f,
                            rec.get(f.id),
                            widths[fi],
                            row_h,
                            &search,
                            &editing,
                            in_sel,
                            is_handle,
                            preview,
                            &displayed_ids,
                            cx,
                        );
                        if fi < frozen_n {
                            row_l = row_l.child(cell_el);
                        } else {
                            row_r = row_r.child(cell_el);
                        }
                    }
                    row_r = row_r.child(div().w(px(64.)).flex_none());
                    col_l = col_l.child(row_l);
                    col_r = col_r.child(row_r);
                }
            }
        }
        if result.records.is_empty() {
            col_l = col_l.child(div().w(px(frozen_w)).h(px(56.)).child(" "));
            col_r = col_r.child(
                div()
                    .h(px(56.))
                    .px(px(14.))
                    .py(px(18.))
                    .text_size(px(self.ui_fs()))
                    .text_color(c(t.text_faint))
                    .child(if table.records.is_empty() {
                        "还没有记录，点「添加记录」开始"
                    } else {
                        "没有符合筛选条件的记录"
                    }),
            );
        }
        // Ghost rows a downward fill past the end will create.
        for ghost in &fill_ghosts {
            let mut row_l = div()
                .flex()
                .h(px(row_h))
                .overflow_hidden()
                .border_b_1()
                .border_color(c(t.border));
            let mut row_r = div()
                .flex()
                .h(px(row_h))
                .overflow_hidden()
                .border_b_1()
                .border_color(c(t.border));
            row_l = row_l.child(
                div()
                    .w(px(64.))
                    .flex_none()
                    .border_r_1()
                    .border_color(c(t.border)),
            );
            for (fi, f) in fields.iter().enumerate() {
                let is_fill_col = fill_fid == Some(f.id);
                let ghost_cell = div()
                    .w(px(widths[fi]))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px(px(10.))
                    .py(px(6.))
                    .min_h(px(row_h))
                    .border_r_1()
                    .border_color(c(t.border))
                    .when(is_fill_col, |d| {
                        d.border_1()
                            .border_dashed()
                            .border_color(c(t.accent))
                            .bg(rgb(t.accent).opacity(0.08))
                    })
                    .text_size(px(self.ui_fs()))
                    .text_color(c(t.text_muted))
                    .child(if is_fill_col {
                        ghost.clone()
                    } else {
                        String::new()
                    });
                if fi < frozen_n {
                    row_l = row_l.child(ghost_cell);
                } else {
                    row_r = row_r.child(ghost_cell);
                }
            }
            row_r = row_r.child(div().w(px(64.)).flex_none());
            col_l = col_l.child(row_l);
            col_r = col_r.child(row_r);
        }
        // Bottom "+ 添加记录" row (Feishu style), in the right
        // pane; the left pane gets a same-height blank segment.
        let rel_bottom = rel_owned.clone();
        col_l = col_l.child(
            div()
                .w(px(frozen_w))
                .h(px(34.))
                .overflow_hidden()
                .py(px(8.))
                .border_b_1()
                .border_color(c(t.border))
                .text_size(px(12.5))
                .child(" "),
        );
        col_r = col_r.child(
            div()
                .id(SharedString::from(format!("qbase-bottom-add-{rel}")))
                .h(px(34.))
                .overflow_hidden()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(14.))
                .py(px(8.))
                .border_b_1()
                .border_color(c(t.border))
                .text_size(px(12.5))
                .text_color(c(t.text_muted))
                .hover(|s| s.bg(c(t.bg_hover)).text_color(c(t.text)))
                .child(icon("plus", 14., c(t.text_faint)))
                .child("添加记录")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.qbase_add_record(&rel_bottom, tid);
                    cx.notify();
                })),
        );

        // 列统计 footer row: per-column aggregate over the visible
        // (filtered) records; click a cell to pick the aggregate.
        // Stored in the view config (`opts.stats`, Quiet format).
        {
            let mut stats_l = div()
                .flex()
                .flex_none()
                .h(px(34.))
                .overflow_hidden()
                .bg(c(t.bg_secondary))
                .border_t_1()
                .border_color(c(t.border));
            let mut stats_r = div()
                .flex()
                .flex_none()
                .h(px(34.))
                .overflow_hidden()
                .bg(c(t.bg_secondary))
                .border_t_1()
                .border_color(c(t.border));
            stats_l = stats_l.child(
                div()
                    .w(px(64.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(3.))
                    .py(px(7.))
                    .border_r_1()
                    .border_color(c(t.border))
                    .child(icon("sigma", 12., c(t.text_faint)))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(c(t.text_faint))
                            .child("统计"),
                    ),
            );
            for (fi, f) in fields.iter().enumerate() {
                let current = view.opts.stats.get(&f.id).copied();
                let label = match current {
                    Some(s) => format!(
                        "{} {}",
                        s.label(),
                        query::stat(&doc.base, table, f, &result.records, s)
                    ),
                    None => "—".to_string(),
                };
                let rel_stat = rel_owned.clone();
                let (fid, ty) = (f.id, f.ty);
                let cell = div()
                    .id(SharedString::from(format!("qbase-stat-{rel}-{fid}")))
                    .w(px(widths[fi]))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px(px(10.))
                    .py(px(7.))
                    .border_r_1()
                    .border_color(c(t.border))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(px(12.5))
                            .when(current.is_some(), |d| {
                                d.font_weight(FontWeight::SEMIBOLD).text_color(c(t.text))
                            })
                            .when(current.is_none(), |d| d.text_color(c(t.text_faint)))
                            .child(label),
                    )
                    .child(icon("chevron-down", 11., c(t.text_faint)))
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                        let pos = event.position();
                        this.qbase_stat_menu(
                            rel_stat.clone(),
                            vid,
                            fid,
                            ty,
                            current,
                            f32::from(pos.x),
                            f32::from(pos.y),
                        );
                        cx.notify();
                    }));
                if fi < frozen_n {
                    stats_l = stats_l.child(cell);
                } else {
                    stats_r = stats_r.child(cell);
                }
            }
            stats_r = stats_r.child(div().w(px(64.)).flex_none());
            col_l = col_l.child(stats_l);
            col_r = col_r.child(stats_r);
        }

        // Panes: frozen left (vertical scroll only) + rest
        // (horizontal + vertical), vertical offsets synced.
        let rel_fill_move = rel_owned.clone();
        let rel_fill_up = rel_owned.clone();
        let rel_sync_l = rel_owned.clone();
        let rel_sync_r = rel_owned.clone();
        let sync = |this: &mut Self, rel: &str, cx: &mut Context<Self>| {
            let rel = rel.to_string();
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(16))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(s) = this.data.qbase_states.get_mut(&rel) {
                        if let (Some(l), Some(r)) = (&s.scroll_l, &s.scroll_r) {
                            let (ly, ry) = (f32::from(l.offset().y), f32::from(r.offset().y));
                            if (ly - s.scroll_y).abs() > 0.5 {
                                let x = r.offset().x;
                                r.set_offset(gpui::point(x, px(ly)));
                                s.scroll_y = ly;
                            } else if (ry - s.scroll_y).abs() > 0.5 {
                                l.set_offset(gpui::point(px(0.), px(ry)));
                                s.scroll_y = ry;
                            }
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
            let _ = this;
        };
        div()
            .flex()
            .flex_1()
            .min_h(px(0.))
            .child(
                div()
                    .id(SharedString::from(format!("qbase-pane-l-{rel}")))
                    .w(px(frozen_w))
                    .flex_none()
                    .overflow_y_scroll()
                    .overflow_x_hidden()
                    .track_scroll(&scroll_l)
                    .border_r_1()
                    .border_color(c(t.border))
                    .child(col_l)
                    .on_scroll(cx.listener(move |this, _, _, cx| {
                        sync(this, &rel_sync_l, cx);
                    })),
            )
            .child(
                div()
                    .id(SharedString::from(format!("qbase-pane-r-{rel}")))
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_x_scroll()
                    .overflow_y_scroll()
                    .track_scroll(&scroll_r)
                    .child(col_r)
                    .on_scroll(cx.listener(move |this, _, _, cx| {
                        sync(this, &rel_sync_r, cx);
                    })),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if this.qbase_fill_move(&rel_fill_move, f32::from(event.position.y)) {
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseUpEvent, _, cx| {
                    this.qbase_fill_up(&rel_fill_up);
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    fn render_qbase_cell(
        &self,
        rel: &str,
        tid: TableId,
        rec: RecId,
        f: &Field,
        value: &Value,
        w: f32,
        row_h: f32,
        search: &str,
        editing: &Option<(RecId, u64, String)>,
        in_sel: bool,
        is_handle: bool,
        preview: Option<String>,
        displayed: &[RecId],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let is_editing = editing
            .as_ref()
            .map(|(r, fid, _)| *r == rec && *fid == f.id)
            .unwrap_or(false);
        let base_el = div()
            .id(SharedString::from(format!("qbase-c-{rel}-{rec}-{}", f.id)))
            .relative()
            .w(px(w))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(10.))
            .py(px(6.))
            .min_h(px(row_h))
            .border_r_1()
            .border_color(c(t.border))
            .when(in_sel, |d| {
                d.border_1()
                    .border_color(c(t.accent))
                    .bg(rgb(t.accent).opacity(0.07))
            })
            .when(preview.is_some(), |d| {
                d.border_1()
                    .border_color(c(t.accent))
                    .bg(rgb(t.accent).opacity(0.13))
            });
        // Fill handle: small square on the selection's
        // bottom-right corner; drag up/down to fill the series.
        let handle_el: Option<AnyElement> = if is_handle {
            let rel_h = rel.to_string();
            let fid_h = f.id;
            let displayed_h: Vec<RecId> = displayed.to_vec();
            Some(
                div()
                    .id(SharedString::from(format!(
                        "qbase-fill-{rel}-{rec}-{}",
                        f.id
                    )))
                    .absolute()
                    .right(px(-4.))
                    .bottom(px(-4.))
                    .size(px(8.))
                    .bg(c(t.accent))
                    .border_1()
                    .border_color(c(t.bg_primary))
                    .cursor_crosshair()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.qbase_commit_edit(&rel_h);
                            this.qbase_focus_table(&rel_h, tid);
                            let src = this
                                .data
                                .qbase_states
                                .get(&rel_h)
                                .and_then(|s| s.cell_sel.clone())
                                .filter(|s| s.fid == fid_h)
                                .map(|s| s.recs)
                                .unwrap_or_else(|| vec![rec]);
                            if let Some(s) = this.data.qbase_states.get_mut(&rel_h) {
                                s.fill_drag = Some(QBaseFillDrag {
                                    fid: fid_h,
                                    src,
                                    displayed: displayed_h.clone(),
                                    start_y: f32::from(event.position.y),
                                    row_h,
                                    delta: 0,
                                });
                            }
                            cx.notify();
                        }),
                    )
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }))
                    .into_any_element(),
            )
        } else {
            None
        };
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
                .children(handle_el)
                .into_any_element();
        }
        let rel_c = rel.to_string();
        let fid = f.id;
        let ty = f.ty;
        let display = {
            let state = self.data.qbase_states.get(rel);
            match state.and_then(|s| s.doc.as_ref()) {
                Some(doc) => field::display_in(&doc.base, f, value),
                None => String::new(),
            }
        };
        let hit = !search.is_empty() && display.to_lowercase().contains(&search.to_lowercase());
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
            (FieldType::Note, Value::Text(href)) if !href.is_empty() => {
                // Resolved: title chip, click opens the note.
                // Unresolved (deleted/renamed outside): greyed
                // title + 未解析, value kept — never dropped.
                let target = field::note_rel(rel, href);
                let resolved = target
                    .as_ref()
                    .map(|t| self.core.index.entries.contains_key(t))
                    .unwrap_or(false);
                let title = target
                    .as_ref()
                    .and_then(|t| self.core.index.entries.get(t))
                    .map(|e| e.title.clone())
                    .unwrap_or_else(|| field::note_title(href).to_string());
                let rel_pick = rel.to_string();
                let mut chip = div()
                    .id(SharedString::from(format!("qbase-note-{rel}-{rec}-{fid}")))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .flex_1()
                    .min_w(px(0.))
                    .child(icon(
                        "file-text",
                        13.,
                        c(if resolved { t.accent } else { t.text_faint }),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(self.ui_fs()))
                            .text_color(c(if resolved { t.accent } else { t.text_faint }))
                            .child(if resolved {
                                title
                            } else {
                                format!("{title}（未解析）")
                            }),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "qbase-note-pick-{rel}-{rec}-{fid}"
                            )))
                            .flex_none()
                            .rounded(px(4.))
                            .px(px(3.))
                            .hover(|s| s.bg(c(t.bg_hover)))
                            .child(icon("chevron-down", 12., c(t.text_faint)))
                            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                                cx.stop_propagation();
                                let pos = event.position();
                                this.qbase_open_note_pick(
                                    &rel_pick,
                                    rec,
                                    fid,
                                    f32::from(pos.x),
                                    f32::from(pos.y),
                                );
                                cx.notify();
                            })),
                    );
                if resolved {
                    let target = target.unwrap();
                    chip = chip.cursor_pointer().on_click(cx.listener(
                        move |this, event: &gpui::ClickEvent, _, cx| {
                            cx.stop_propagation();
                            let mods = event.modifiers();
                            this.open_note_click(&target, mods.control || mods.platform);
                            cx.notify();
                        },
                    ));
                }
                chip.into_any_element()
            }
            (FieldType::Attachment, Value::Files(files)) if !files.is_empty() => {
                // Thumbnails (first 3) + overflow count; click opens
                // the attachment editor, drop adds files directly.
                let root_dir = self.core.index.root.clone();
                let mut row = div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .flex_1()
                    .min_w(px(0.));
                for a in files.iter().take(3) {
                    let thumb = if query::is_image_name(&a.name) || query::is_image_name(&a.path) {
                        crate::qbase_gallery_ui::gallery_cover_path(&root_dir, rel, &a.path)
                    } else {
                        None
                    };
                    row = row.child(match thumb {
                        Some(p) => div()
                            .flex_none()
                            .size(px(26.))
                            .rounded(px(5.))
                            .overflow_hidden()
                            .child(img(p).size(px(26.)).object_fit(gpui::ObjectFit::Cover))
                            .into_any_element(),
                        None => div()
                            .flex_none()
                            .size(px(26.))
                            .rounded(px(5.))
                            .bg(c(t.bg_active))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("paperclip", 12., c(t.text_muted)))
                            .into_any_element(),
                    });
                }
                if files.len() > 3 {
                    row = row.child(
                        div()
                            .text_size(px(11.5))
                            .text_color(c(t.text_muted))
                            .child(format!("+{}", files.len() - 3)),
                    );
                }
                row = row.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(c(t.text_faint))
                        .child(format!("{} 个", files.len())),
                );
                row.into_any_element()
            }
            (FieldType::Attachment, _) => div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(px(12.5))
                .text_color(c(t.text_faint))
                .child(icon("paperclip", 12., c(t.text_faint)))
                .child("+ 添加附件")
                .into_any_element(),
            (FieldType::Note, _) => div()
                .flex_1()
                .min_w(px(0.))
                .text_size(px(12.5))
                .text_color(c(t.text_faint))
                .child("+ 选择笔记")
                .into_any_element(),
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
        let content: AnyElement = match &preview {
            Some(p) => div()
                .flex_1()
                .min_w(px(0.))
                .text_size(px(self.ui_fs()))
                .text_color(c(t.text_muted))
                .child(p.clone())
                .into_any_element(),
            None => content,
        };
        let displayed_c: Vec<RecId> = displayed.to_vec();
        base_el
            .when(hit, |d| d.bg(rgb(0xf2c94c).opacity(0.35)))
            .child(content)
            .children(handle_el)
            .when(editable(ty), |d| {
                d.hover(|s| s.bg(c(t.bg_hover))).on_click(cx.listener(
                    move |this, event: &gpui::ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.qbase_commit_edit(&rel_c);
                        this.qbase_focus_table(&rel_c, tid);
                        // Selection (fill-handle source): click
                        // selects, Shift+click extends the range
                        // in this column (series step source).
                        let shift = event.modifiers().shift;
                        if let Some(s) = this.data.qbase_states.get_mut(&rel_c) {
                            if shift {
                                if let Some(sel) = &s.cell_sel {
                                    if sel.fid == fid {
                                        if let (Some(a), Some(b)) = (
                                            sel.recs.first().and_then(|r| {
                                                displayed_c.iter().position(|d| d == r)
                                            }),
                                            displayed_c.iter().position(|d| *d == rec),
                                        ) {
                                            let (lo, hi) = (a.min(b), a.max(b));
                                            s.cell_sel = Some(QBaseCellSel {
                                                fid,
                                                recs: displayed_c[lo..=hi].to_vec(),
                                            });
                                            cx.notify();
                                            return;
                                        }
                                    }
                                }
                            }
                            s.cell_sel = Some(QBaseCellSel {
                                fid,
                                recs: vec![rec],
                            });
                        }
                        match ty {
                            FieldType::Checkbox => {
                                let cur = this
                                    .data
                                    .qbase_states
                                    .get(&rel_c)
                                    .and_then(|s| s.doc.as_ref())
                                    .and_then(|doc| doc.base.table(tid))
                                    .and_then(|tb| tb.records.iter().find(|r| r.id == rec))
                                    .map(|r| matches!(r.get(fid), Value::Bool(true)))
                                    .unwrap_or(false);
                                if let Some(s) = this.data.qbase_states.get_mut(&rel_c) {
                                    if let Some(doc) = &mut s.doc {
                                        doc.set_cells(tid, vec![(rec, fid, Value::Bool(!cur))]);
                                    }
                                }
                                this.qbase_save(&rel_c);
                            }
                            FieldType::Attachment => {
                                let pos = event.position();
                                this.qbase_open_attach(
                                    &rel_c,
                                    rec,
                                    fid,
                                    f32::from(pos.x),
                                    f32::from(pos.y),
                                );
                            }
                            FieldType::Note => {
                                let pos = event.position();
                                this.qbase_open_note_pick(
                                    &rel_c,
                                    rec,
                                    fid,
                                    f32::from(pos.x),
                                    f32::from(pos.y),
                                );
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
                                if let Some(s) = this.data.qbase_states.get_mut(&rel_c) {
                                    s.editing = Some((rec, fid, edit_text.clone()));
                                }
                            }
                        }
                        cx.notify();
                    },
                ))
            })
            .when(ty == FieldType::Attachment, |d| {
                let rel_drop = rel.to_string();
                d.on_drop(
                    cx.listener(move |this, paths: &gpui::ExternalPaths, _, cx| {
                        let paths: Vec<std::path::PathBuf> = paths.paths().to_vec();
                        this.qbase_attach_add_paths(&rel_drop, rec, fid, &paths);
                        cx.notify();
                    }),
                )
            })
            .when(!editable(ty), |d| {
                let rel_ro = rel.to_string();
                d.on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(s) = this.data.qbase_states.get_mut(&rel_ro) {
                        s.cell_sel = Some(QBaseCellSel {
                            fid,
                            recs: vec![rec],
                        });
                    }
                    cx.notify();
                }))
            })
            .into_any_element()
    }

    /// Note picker candidates: .md/.xml notes matching the query
    /// (title or path substring), shortest path first, capped.
    pub fn qbase_note_candidates(&self, query: &str) -> Vec<String> {
        let q = query.trim().to_lowercase();
        let mut out: Vec<String> = self
            .core
            .index
            .entries
            .values()
            .filter(|e| e.rel_path.ends_with(".md") || e.rel_path.ends_with(".xml"))
            .filter(|e| {
                q.is_empty()
                    || e.title.to_lowercase().contains(&q)
                    || e.rel_path.to_lowercase().contains(&q)
            })
            .map(|e| e.rel_path.clone())
            .collect();
        out.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
        out.truncate(50);
        out
    }

    fn qbase_open_note_pick(&mut self, rel: &str, rec: RecId, fid: u64, x: f32, y: f32) {
        self.qbase_commit_edit(rel);
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            s.note_pick = Some(QBaseNotePick {
                rec,
                fid,
                query: String::new(),
                index: 0,
                anchor_x: x,
                anchor_y: y,
            });
        }
    }

    /// Apply the picker: Some(note) writes its href (relative to
    /// the table folder, Quiet format), None clears the cell.
    pub fn qbase_note_pick_apply(&mut self, rel: &str, note: Option<&str>) {
        let Some(pick) = self
            .data
            .qbase_states
            .get_mut(rel)
            .and_then(|s| s.note_pick.take())
        else {
            return;
        };
        let Some(tid) = self.qbase_table_id(rel) else {
            return;
        };
        let value = match note {
            Some(note) => Value::Text(field::note_href(rel, note)),
            None => Value::Empty,
        };
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            if let Some(doc) = &mut s.doc {
                doc.set_cells(tid, vec![(pick.rec, pick.fid, value)]);
            }
        }
        self.qbase_save(rel);
    }

    /// Note picker overlay (search + list + clear), mounted beside
    /// the field editor. Scrim and panel both occlude (menu-click
    /// dispatch lesson).
    pub fn render_qbase_note_picker(
        &mut self,
        win_w: f32,
        win_h: f32,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some((rel, pick)) = self
            .data
            .qbase_states
            .iter()
            .find_map(|(rel, s)| s.note_pick.clone().map(|p| (rel.clone(), p)))
        else {
            return Vec::new();
        };
        let t = self.theme();
        let candidates = self.qbase_note_candidates(&pick.query);
        let current = self
            .data
            .qbase_states
            .get(&rel)
            .and_then(|s| s.doc.as_ref())
            .and_then(|doc| {
                doc.base.tables.iter().find_map(|tb| {
                    tb.records.iter().find(|r| r.id == pick.rec).and_then(|r| {
                        match r.get(pick.fid) {
                            Value::Text(href) => field::note_rel(&rel, href),
                            _ => None,
                        }
                    })
                })
            });
        let (x, y) =
            crate::menu::place_menu(pick.anchor_x, pick.anchor_y + 8., 320., 380., win_w, win_h);
        let rel_close = rel.clone();
        let mut list = div()
            .id("qbase-note-list")
            .flex()
            .flex_col()
            .max_h(px(280.))
            .overflow_y_scroll();
        if candidates.is_empty() {
            list = list.child(
                div()
                    .px(px(12.))
                    .py(px(14.))
                    .text_size(px(12.5))
                    .text_color(c(t.text_faint))
                    .child("没有匹配的笔记"),
            );
        }
        for (i, cand) in candidates.iter().enumerate() {
            let entry = self.core.index.entries.get(cand);
            let title = entry
                .map(|e| e.title.clone())
                .unwrap_or_else(|| cand.clone());
            let folder = cand
                .rsplit_once('/')
                .map(|(d, _)| d.to_string())
                .unwrap_or_default();
            let is_current = current.as_deref() == Some(cand.as_str());
            let rel_pick = rel.clone();
            let cand_pick = cand.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("qbase-note-cand-{cand}")))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(6.))
                    .when(i == pick.index, |d| d.bg(c(t.bg_active)))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .child(icon(
                        if cand.ends_with(".xml") {
                            "layout-grid"
                        } else {
                            "file-text"
                        },
                        13.,
                        c(t.text_faint),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(13.)).text_color(c(t.text)).child(title))
                            .when(!folder.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(c(t.text_faint))
                                        .child(folder),
                                )
                            }),
                    )
                    .when(is_current, |d| d.child(icon("check", 13., c(t.accent))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.qbase_note_pick_apply(&rel_pick, Some(&cand_pick));
                        cx.notify();
                    })),
            );
        }
        let rel_clear = rel.clone();
        vec![
            overlay_scrim("qbase-note-scrim")
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                        if let Some(s) = this.data.qbase_states.get_mut(&rel_close) {
                            s.note_pick = None;
                        }
                        cx.notify();
                    }),
                )
                .into_any_element(),
            overlay_panel(cx)
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(320.))
                .flex()
                .flex_col()
                .rounded(px(10.))
                .bg(c(t.bg_secondary))
                .border_1()
                .border_color(c(t.border))
                .shadow_lg()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(12.))
                        .py(px(9.))
                        .border_b_1()
                        .border_color(c(t.border))
                        .child(icon("search", 13., c(t.text_faint)))
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(c(if pick.query.is_empty() {
                                    t.text_faint
                                } else {
                                    t.text
                                }))
                                .child(if pick.query.is_empty() {
                                    "搜索笔记…▏".to_string()
                                } else {
                                    format!("{}▏", pick.query)
                                }),
                        ),
                )
                .child(list)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(8.))
                        .border_t_1()
                        .border_color(c(t.border))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(c(t.text_muted))
                                .child("↑↓ 选择 · Enter 确定 · Esc 关闭"),
                        )
                        .child(div().flex_1())
                        .child(
                            div()
                                .id("qbase-note-clear")
                                .px(px(8.))
                                .py(px(3.))
                                .rounded(px(6.))
                                .text_size(px(12.5))
                                .text_color(c(t.text_muted))
                                .hover(|s| s.bg(c(t.bg_hover)))
                                .child("清除")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.qbase_note_pick_apply(&rel_clear, None);
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element(),
        ]
    }

    fn qbase_select_menu(&mut self, rel: String, rec: RecId, fid: u64, x: f32, y: f32) {
        use menu::MenuItem as M;
        let Some(tid) = self.qbase_table_id(&rel) else {
            return;
        };
        let Some(f) = self
            .data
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
            .data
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

    fn qbase_field_menu(&mut self, rel: String, fid: u64, _name: String, x: f32, y: f32) {
        use menu::MenuItem as M;
        let Some(tid) = self.qbase_table_id(&rel) else {
            return;
        };
        let (at, is_primary, vid, vis_idx, frozen, cur_stat, fty) = {
            let Some(s) = self.data.qbase_states.get(&rel) else {
                return;
            };
            let Some(table) = s.doc.as_ref().and_then(|doc| doc.base.table(tid)) else {
                return;
            };
            let view = Self::qbase_selected_view(s, table);
            (
                table.fields.iter().position(|f| f.id == fid).unwrap_or(0),
                table.fields.first().map(|f| f.id) == Some(fid),
                view.map(|v| v.id),
                view.and_then(|v| table.visible_fields(v).iter().position(|f| f.id == fid))
                    .unwrap_or(0),
                view.map(|v| v.opts.frozen).unwrap_or(0),
                view.and_then(|v| v.opts.stats.get(&fid).copied()),
                table.field(fid).map(|f| f.ty).unwrap_or(FieldType::Text),
            )
        };
        let types = [
            FieldType::Text,
            FieldType::Number,
            FieldType::SingleSelect,
            FieldType::MultiSelect,
            FieldType::Date,
            FieldType::Checkbox,
            FieldType::Url,
            FieldType::Formula,
        ];
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        a.insert(
            "edit".into(),
            MenuAction::QBaseFieldEdit {
                rel: rel.clone(),
                fid,
                x,
                y,
            },
        );
        a.insert(
            "rename".into(),
            MenuAction::QBaseFieldRename {
                rel: rel.clone(),
                fid,
            },
        );
        let mut type_items = Vec::new();
        for ty in types {
            let id = format!("ty-{}", ty.key());
            a.insert(
                id.clone(),
                MenuAction::QBaseFieldType {
                    rel: rel.clone(),
                    fid,
                    ty,
                },
            );
            type_items.push(M::new(&id, ty.label()).icon(field_icon(ty)));
        }
        let mut left_items = Vec::new();
        let mut right_items = Vec::new();
        for ty in types {
            let id = format!("ins-l-{}", ty.key());
            a.insert(
                id.clone(),
                MenuAction::QBaseFieldInsert {
                    rel: rel.clone(),
                    at,
                    ty,
                },
            );
            left_items.push(M::new(&id, ty.label()).icon(field_icon(ty)));
            let id = format!("ins-r-{}", ty.key());
            a.insert(
                id.clone(),
                MenuAction::QBaseFieldInsert {
                    rel: rel.clone(),
                    at: at + 1,
                    ty,
                },
            );
            right_items.push(M::new(&id, ty.label()).icon(field_icon(ty)));
        }
        let mut items = vec![
            M::new("edit", "编辑字段…").icon("sliders"),
            M::new("rename", "重命名").icon("pen"),
            M::new("type", "更改字段类型")
                .icon("refresh-cw")
                .submenu(type_items),
            M::new("ins-l", "在左侧插入字段")
                .icon("plus")
                .submenu(left_items),
            M::new("ins-r", "在右侧插入字段")
                .icon("plus")
                .submenu(right_items),
        ];
        if let Some(vid) = vid {
            // 冻结列: freeze up to and including this column, or clear.
            let freeze_to = vis_idx + 1;
            a.insert(
                "freeze".into(),
                MenuAction::QBaseFreeze {
                    rel: rel.clone(),
                    vid,
                    count: if frozen == freeze_to { 0 } else { freeze_to },
                },
            );
            items.push(
                M::new(
                    "freeze",
                    if frozen == freeze_to {
                        "取消冻结列"
                    } else if vis_idx == 0 {
                        "冻结首列"
                    } else {
                        "冻结到此列"
                    },
                )
                .icon("pin")
                .checked(frozen >= freeze_to),
            );
            // 列统计 submenu.
            let mut stat_items = Vec::new();
            a.insert(
                "stat-none".into(),
                MenuAction::QBaseStat {
                    rel: rel.clone(),
                    vid,
                    fid,
                    stat: None,
                },
            );
            stat_items.push(
                M::new("stat-none", "不统计")
                    .icon("x")
                    .checked(cur_stat.is_none()),
            );
            for st in query::stats_for(fty) {
                let id = format!("stat-{st:?}");
                a.insert(
                    id.clone(),
                    MenuAction::QBaseStat {
                        rel: rel.clone(),
                        vid,
                        fid,
                        stat: Some(*st),
                    },
                );
                stat_items.push(
                    M::new(&id, st.label())
                        .icon("sigma")
                        .checked(cur_stat == Some(*st)),
                );
            }
            items.push(M::new("stat", "列统计").icon("sigma").submenu(stat_items));
        }
        if !is_primary {
            if let Some(vid) = vid {
                a.insert(
                    "hide".into(),
                    MenuAction::QBaseFieldHide {
                        rel: rel.clone(),
                        vid,
                        fid,
                    },
                );
                items.push(M::new("hide", "隐藏字段").icon("eye"));
            }
            a.insert("del".into(), MenuAction::QBaseDeleteField { rel, fid });
            items.push(M::new("del", "删除字段").icon("trash").danger().sep());
        }
        self.open_menu(x, y, items, a);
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
                if let Some(s) = self.data.qbase_states.get_mut(rel) {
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
                if let Some(s) = self.data.qbase_states.get_mut(rel) {
                    s.editing = Some((*rec, *fid, String::new()));
                }
                true
            }
            MenuAction::QBaseDeleteField { rel, fid } => {
                let Some(tid) = self.qbase_table_id(rel) else {
                    return true;
                };
                if let Some(s) = self.data.qbase_states.get_mut(rel) {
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
                if let Some(s) = self.data.qbase_states.get_mut(rel) {
                    if let Some(doc) = &mut s.doc {
                        doc.remove_records(tid, &[*rec]);
                    }
                }
                self.qbase_save(rel);
                true
            }
            MenuAction::QBaseAddView { rel, kind } => {
                let Some(tid) = self.qbase_table_id(rel) else {
                    return true;
                };
                if let Some(s) = self.data.qbase_states.get_mut(rel) {
                    if let Some(doc) = &mut s.doc {
                        if let Some(vid) = doc.add_view(tid, *kind, "") {
                            s.view_sel.insert(tid, vid);
                        }
                    }
                }
                self.qbase_save(rel);
                true
            }
            MenuAction::QBaseRenameView { rel, vid } => {
                let name = self
                    .data
                    .qbase_states
                    .get(rel)
                    .and_then(|s| s.doc.as_ref())
                    .and_then(|doc| {
                        doc.base
                            .tables
                            .iter()
                            .find_map(|t| t.view(*vid).map(|v| v.name.clone()))
                    })
                    .unwrap_or_default();
                self.set_active_input(ActiveInput::BaseCell);
                if let Some(s) = self.data.qbase_states.get_mut(rel) {
                    s.renaming_view = Some((*vid, name));
                }
                true
            }
            MenuAction::QBaseDuplicateView { rel, vid } => {
                let Some(tid) = self.qbase_table_id(rel) else {
                    return true;
                };
                if let Some(s) = self.data.qbase_states.get_mut(rel) {
                    if let Some(doc) = &mut s.doc {
                        if let Some(new_vid) = doc.duplicate_view(tid, *vid) {
                            s.view_sel.insert(tid, new_vid);
                        }
                    }
                }
                self.qbase_save(rel);
                true
            }
            MenuAction::QBaseDeleteView { rel, vid } => {
                let Some(tid) = self.qbase_table_id(rel) else {
                    return true;
                };
                if let Some(s) = self.data.qbase_states.get_mut(rel) {
                    if let Some(doc) = &mut s.doc {
                        if doc.remove_view(tid, *vid) {
                            if s.view_sel.get(&tid) == Some(vid) {
                                s.view_sel.remove(&tid);
                            }
                        } else {
                            self.core.status_msg = "至少保留一个视图".into();
                        }
                    }
                }
                self.qbase_save(rel);
                true
            }
            MenuAction::QBaseViewField {
                rel,
                vid,
                slot,
                fid,
            } => {
                let Some(tid) = self.qbase_table_id(rel) else {
                    return true;
                };
                if let Some(s) = self.data.qbase_states.get_mut(rel) {
                    if let Some(doc) = &mut s.doc {
                        let slot = *slot;
                        let fid = *fid;
                        doc.edit_view(tid, *vid, |v| match slot {
                            "stack" => v.opts.stack = fid,
                            "end" => v.opts.end = fid,
                            "progress" => v.opts.progress = fid,
                            "group" => v.opts.group = fid,
                            "cover" => v.opts.cover = fid,
                            _ => v.opts.date = fid,
                        });
                    }
                }
                self.qbase_save(rel);
                true
            }
            MenuAction::QBaseFieldEdit { rel, fid, x, y } => {
                self.qbase_open_field_edit(rel, *fid, *x, *y);
                true
            }
            MenuAction::QBaseFieldRename { rel, fid } => {
                let name = self
                    .data
                    .qbase_states
                    .get(rel)
                    .and_then(|s| s.doc.as_ref())
                    .and_then(|doc| {
                        doc.base
                            .tables
                            .iter()
                            .find_map(|t| t.field(*fid).map(|f| f.name.clone()))
                    })
                    .unwrap_or_default();
                self.set_active_input(ActiveInput::BaseCell);
                if let Some(s) = self.data.qbase_states.get_mut(rel) {
                    s.renaming_field = Some((*fid, name));
                }
                true
            }
            MenuAction::QBaseFieldType { rel, fid, ty } => {
                let Some(tid) = self.qbase_table_id(rel) else {
                    return true;
                };
                if let Some(s) = self.data.qbase_states.get_mut(rel) {
                    if let Some(doc) = &mut s.doc {
                        if let Some(mut f) =
                            doc.base.table(tid).and_then(|t| t.field(*fid)).cloned()
                        {
                            f.ty = *ty;
                            if matches!(ty, FieldType::SingleSelect | FieldType::MultiSelect)
                                && f.opts.options.is_empty()
                            {
                                f.opts.options = ["选项 1", "选项 2"]
                                    .iter()
                                    .enumerate()
                                    .map(|(i, n)| crate::qbase::table_model::SelectOption {
                                        id: doc.base.new_id(),
                                        name: n.to_string(),
                                        color: i as u8,
                                    })
                                    .collect();
                            }
                            if *ty == FieldType::Formula && f.opts.formula.is_empty() {
                                f.opts.formula = "1 + 1".into();
                            }
                            doc.change_field(tid, f);
                        }
                    }
                }
                self.qbase_save(rel);
                true
            }
            MenuAction::QBaseFieldHide { rel, vid, fid } => {
                let Some(tid) = self.qbase_table_id(rel) else {
                    return true;
                };
                if let Some(s) = self.data.qbase_states.get_mut(rel) {
                    if let Some(doc) = &mut s.doc {
                        let fid = *fid;
                        doc.edit_view(tid, *vid, |v| {
                            v.opts.hidden.insert(fid);
                        });
                    }
                }
                self.qbase_save(rel);
                true
            }
            MenuAction::QBaseFieldInsert { rel, at, ty } => {
                let Some(tid) = self.qbase_table_id(rel) else {
                    return true;
                };
                if let Some(s) = self.data.qbase_states.get_mut(rel) {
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
                        doc.add_field(tid, Some(*at), &name, *ty, opts);
                    }
                }
                self.qbase_save(rel);
                true
            }
            MenuAction::QBaseDeleteSelected { rel } => {
                let Some(tid) = self.qbase_table_id(rel) else {
                    return true;
                };
                let ids: Vec<RecId> = self
                    .data
                    .qbase_states
                    .get_mut(rel)
                    .map(|s| s.selected.drain().collect())
                    .unwrap_or_default();
                if !ids.is_empty() {
                    if let Some(s) = self.data.qbase_states.get_mut(rel) {
                        if let Some(doc) = &mut s.doc {
                            doc.remove_records(tid, &ids);
                        }
                    }
                    self.core.status_msg = format!("已删除 {} 条记录（可撤销）", ids.len());
                    self.qbase_save(rel);
                }
                true
            }
            MenuAction::QBaseStat {
                rel,
                vid,
                fid,
                stat,
            } => {
                let Some(tid) = self.qbase_table_id(rel) else {
                    return true;
                };
                let (vid, fid, stat) = (*vid, *fid, *stat);
                if let Some(s) = self.data.qbase_states.get_mut(rel) {
                    if let Some(doc) = &mut s.doc {
                        doc.edit_view(tid, vid, |v| match stat {
                            Some(st) => {
                                v.opts.stats.insert(fid, st);
                            }
                            None => {
                                v.opts.stats.remove(&fid);
                            }
                        });
                    }
                }
                self.qbase_save(rel);
                true
            }
            MenuAction::QBaseFreeze { rel, vid, count } => {
                let Some(tid) = self.qbase_table_id(rel) else {
                    return true;
                };
                let (vid, count) = (*vid, *count);
                if let Some(s) = self.data.qbase_states.get_mut(rel) {
                    if let Some(doc) = &mut s.doc {
                        doc.edit_view(tid, vid, |v| v.opts.frozen = count);
                    }
                }
                self.qbase_save(rel);
                true
            }
            MenuAction::QBaseCsvExport { rel } => {
                self.qbase_csv_export(rel);
                true
            }
            MenuAction::QBaseCsvImport { .. } => true, // intercepted in run_menu_action (needs cx)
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

/// Sample-vault gallery covers: four gradient PNGs generated at
/// runtime into 附件/画廊封面 (binary images don't ride the repo
/// snapshot; existing files are left alone). Sample vault only —
/// called from `ensure_sample_qbase` after its marker check.
fn ensure_demo_covers(root: &std::path::Path) {
    let dir = root.join("附件/画廊封面");
    let palettes: [((u8, u8, u8), (u8, u8, u8)); 4] = [
        ((124, 58, 237), (59, 130, 246)),
        ((16, 185, 129), (20, 184, 166)),
        ((245, 158, 11), (239, 68, 68)),
        ((236, 72, 153), (168, 85, 247)),
    ];
    for (i, (a, b)) in palettes.iter().enumerate() {
        let path = dir.join(format!("cover-{}.png", i + 1));
        if path.exists() {
            continue;
        }
        if std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        let (w, h) = (640u32, 360u32);
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            let t = (x + y) as f32 / (w + h) as f32;
            let mix = |u: u8, v: u8| (u as f32 + (v as f32 - u as f32) * t) as u8;
            // Soft diagonal bands for texture.
            let band = (((x + y) / 48) % 2) as f32 * 10.;
            image::Rgb([
                (mix(a.0, b.0) as f32 + band).min(255.) as u8,
                (mix(a.1, b.1) as f32 + band).min(255.) as u8,
                (mix(a.2, b.2) as f32 + band).min(255.) as u8,
            ])
        });
        let _ = img.save(&path);
    }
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
    let start = doc
        .add_field(tid, None, "开始日期", FieldType::Date, FieldOpts::default())
        .unwrap();
    let due = doc
        .add_field(tid, None, "截止日期", FieldType::Date, FieldOpts::default())
        .unwrap();
    let progress = doc
        .add_field(tid, None, "进度", FieldType::Progress, FieldOpts::default())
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
    let note = doc
        .add_field(tid, None, "关联笔记", FieldType::Note, FieldOpts::default())
        .unwrap();
    let cover = doc
        .add_field(
            tid,
            None,
            "封面",
            FieldType::Attachment,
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
            (start, 130.),
            (due, 130.),
            (progress, 110.),
            (hours, 90.),
            (done, 115.),
            (note, 170.),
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
    // (name, status, start, due, progress, hours, delivered, note href)
    // Note hrefs are relative to the table folder （项目/); the
    // last row is deliberately unresolved (deleted-note state).
    let rows: [(&str, &str, &str, &str, f64, f64, bool, &str, &str); 6] = [
        (
            "GPUI 复刻计划",
            "进行中",
            "2026-12-23",
            "2026-12-31",
            0.65,
            64.,
            false,
            "GPUI 复刻计划.md",
            "../附件/画廊封面/cover-1.png",
        ),
        (
            "数据层设计",
            "进行中",
            "2026-12-24",
            "2026-12-29",
            0.4,
            40.,
            false,
            "数据层设计.md",
            "../附件/画廊封面/cover-2.png",
        ),
        (
            "插件系统设计",
            "已完成",
            "2026-12-23",
            "2026-12-26",
            1.,
            32.,
            true,
            "插件系统设计.md",
            "../附件/画廊封面/cover-3.png",
        ),
        (
            "日历插件验收",
            "已暂停",
            "2026-12-28",
            "2027-01-05",
            0.1,
            8.,
            false,
            "日历插件验收.md",
            "../附件/画廊封面/cover-4.png",
        ),
        // Milestone: start == due renders as a diamond in gantt.
        (
            "里程碑：首个可用版",
            "进行中",
            "2027-01-01",
            "2027-01-01",
            0.,
            0.,
            false,
            "富文档演示.xml",
            "../附件/架构图.svg",
        ),
        // No dates: calendar undated sidebar + gantt undated strip.
        (
            "多维表看板与日历",
            "进行中",
            "",
            "",
            0.2,
            16.,
            false,
            "已删除的笔记.md",
            "",
        ),
    ];
    // Clear blank seeded rows first.
    let seeded: Vec<RecId> = doc.base.tables[0].records.iter().map(|r| r.id).collect();
    doc.remove_records(tid, &seeded);
    for (name, st, start_s, date, prog, h, d, href, cover_path) in rows {
        let ids = doc.add_records(tid, None, 1, &[]);
        let rec = ids[0];
        let start_v = field::parse_date(start_s)
            .map(Value::Date)
            .unwrap_or(Value::Empty);
        let date_v = field::parse_date(date)
            .map(Value::Date)
            .unwrap_or(Value::Empty);
        doc.set_cells(
            tid,
            vec![
                (rec, primary, Value::Text(name.into())),
                (rec, status, Value::Select(vec![opt_id(&doc, st)])),
                (rec, start, start_v),
                (rec, due, date_v),
                (rec, progress, Value::Number(prog)),
                (rec, hours, Value::Number(h)),
                (rec, done, Value::Bool(d)),
                (rec, note, Value::Text(href.into())),
                (
                    rec,
                    cover,
                    if cover_path.is_empty() {
                        Value::Empty
                    } else {
                        Value::Files(vec![crate::qbase::table_model::Attachment {
                            name: cover_path.rsplit('/').next().unwrap_or(cover_path).into(),
                            path: cover_path.into(),
                        }])
                    },
                ),
            ],
        );
    }
    // Board/calendar/gantt/form views out of the box; configs
    // persist in `_views`. Gantt: 开始→截止 + 进度, grouped by 状态.
    doc.add_view(tid, ViewKind::Kanban, "看板");
    if let Some(cid) = doc.add_view(tid, ViewKind::Calendar, "日历") {
        doc.edit_view(tid, cid, |v| v.opts.date = Some(due));
    }
    if let Some(gid) = doc.add_view(tid, ViewKind::Gantt, "甘特") {
        doc.edit_view(tid, gid, |v| {
            v.opts.date = Some(start);
            v.opts.end = Some(due);
            v.opts.progress = Some(progress);
            v.opts.group = Some(status);
        });
    }
    if let Some(fid) = doc.add_view(tid, ViewKind::Form, "表单") {
        doc.edit_view(tid, fid, |v| {
            v.opts.form_title = "项目登记表".into();
            v.opts.form_desc = "填写后提交，记录会写入项目管理表。".into();
            for cf in v.opts.form.iter_mut() {
                if cf.field == status {
                    cf.help = "选一个当前状态".into();
                }
            }
        });
    }
    if let Some(gid) = doc.add_view(tid, ViewKind::Gallery, "画廊") {
        doc.edit_view(tid, gid, |v| v.opts.cover = Some(cover));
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
        assert_eq!(table.records.len(), 6);
        // All six views round-trip through `_views`.
        let kinds: Vec<ViewKind> = table.views.iter().map(|v| v.kind).collect();
        assert_eq!(
            kinds,
            [
                ViewKind::Grid,
                ViewKind::Kanban,
                ViewKind::Calendar,
                ViewKind::Gantt,
                ViewKind::Form,
                ViewKind::Gallery
            ]
        );
        let gantt = &table.views[3];
        assert_eq!(gantt.opts.date, table.field_named("开始日期").map(|f| f.id));
        assert_eq!(gantt.opts.end, table.field_named("截止日期").map(|f| f.id));
        assert_eq!(gantt.opts.progress, table.field_named("进度").map(|f| f.id));
        assert_eq!(gantt.opts.group, table.field_named("状态").map(|f| f.id));
        let form = &table.views[4];
        assert_eq!(form.opts.form_title, "项目登记表");
        assert!(form.opts.form.iter().any(|c| c.required));
        assert!(form.opts.form.iter().any(|c| !c.help.is_empty()));
        let gallery = &table.views[5];
        assert_eq!(
            gallery.opts.cover,
            table.field_named("封面").map(|f| f.id),
            "gallery cover defaults to the attachment field"
        );
        assert_eq!(
            query::cover_source(table, gallery, &table.records[0]).as_deref(),
            Some("../附件/画廊封面/cover-1.png")
        );
        assert_eq!(
            query::cover_source(table, gallery, &table.records[5]),
            None,
            "no cover = placeholder"
        );
        let board = &table.views[1];
        assert_eq!(
            board.opts.stack,
            table.field_named("状态").map(|f| f.id),
            "kanban stacks by the first single-select field"
        );
        let cal = &table.views[2];
        assert_eq!(cal.opts.date, table.field_named("截止日期").map(|f| f.id));
        let names: Vec<&str> = table.fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "项目",
                "状态",
                "开始日期",
                "截止日期",
                "进度",
                "工时",
                "已交付",
                "关联笔记",
                "封面",
                "工时天数"
            ]
        );
        // Formula column computed: 64 / 8 = 8.
        let formula = table.field_named("工时天数").unwrap();
        assert_eq!(table.records[0].get(formula.id), &Value::Number(8.));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gallery_filter_sort_search_and_cover_pick() {
        let mut doc = Doc::new(demo_qbase());
        let tid = doc.base.tables[0].id;
        let gallery = doc.base.tables[0]
            .views
            .iter()
            .find(|v| v.kind == ViewKind::Gallery)
            .unwrap()
            .clone();
        // Search narrows by any field's shown text.
        let hits = query::gallery(&doc.base, &doc.base.tables[0], &gallery, "插件");
        let titles: Vec<String> = hits
            .iter()
            .map(|&i| {
                let t = &doc.base.tables[0];
                field::display_in(&doc.base, &t.fields[0], t.records[i].get(t.fields[0].id))
            })
            .collect();
        assert_eq!(titles, ["插件系统设计", "日历插件验收"]);
        // Filter (状态 = 进行中) + sort by 工时 desc via view config.
        let status = doc.base.tables[0].field_named("状态").unwrap().clone();
        let hours = doc.base.tables[0].field_named("工时").unwrap().id;
        doc.edit_view(tid, gallery.id, |v| {
            v.opts.filter = crate::qbase::table_model::Filter {
                all: true,
                conds: vec![crate::qbase::table_model::Cond {
                    field: status.id,
                    op: crate::qbase::table_model::FilterOp::Is,
                    value: "进行中".into(),
                    date: Default::default(),
                }],
            };
            v.opts.sorts = vec![crate::qbase::table_model::SortBy {
                field: hours,
                desc: true,
            }];
            v.opts.card_size = "l".into();
            v.opts.cover_ratio = "1:1".into();
        });
        let view = doc.base.tables[0].view(gallery.id).unwrap().clone();
        let rows = query::gallery(&doc.base, &doc.base.tables[0], &view, "");
        let got: Vec<String> = rows
            .iter()
            .map(|&i| {
                let t = &doc.base.tables[0];
                field::display_in(&doc.base, &t.fields[0], t.records[i].get(t.fields[0].id))
            })
            .collect();
        assert_eq!(
            got,
            [
                "GPUI 复刻计划",
                "数据层设计",
                "多维表看板与日历",
                "里程碑：首个可用版"
            ]
        );
        // Config round-trips through _views JSON.
        let json = serde_json::to_string(&view).unwrap();
        let back: View = serde_json::from_str(&json).unwrap();
        assert_eq!(back.kind, ViewKind::Gallery);
        assert_eq!(back.opts.card_size, "l");
        assert_eq!(back.opts.cover_ratio, "1:1");
        assert_eq!(back.opts.cover, view.opts.cover);
        // Cover pick: first image wins, non-images skipped, text path ok.
        let t = &doc.base.tables[0];
        let mut rec = t.records[0].clone();
        let cover_fid = t.field_named("封面").unwrap().id;
        rec.cells.insert(
            cover_fid,
            Value::Files(vec![
                crate::qbase::table_model::Attachment {
                    name: "说明.pdf".into(),
                    path: "说明.pdf".into(),
                },
                crate::qbase::table_model::Attachment {
                    name: "b.JPG".into(),
                    path: "img/b.JPG".into(),
                },
            ]),
        );
        assert_eq!(
            query::cover_source(t, &view, &rec).as_deref(),
            Some("img/b.JPG")
        );
        assert!(query::is_image_name("a.PNG?v=1"));
        assert!(!query::is_image_name("a.pdf"));
    }

    #[test]
    fn gantt_drag_dates_move_and_clamp() {
        let day = 86_400_000i64;
        let (s, e) = (10 * day, 15 * day);
        assert_eq!(
            gantt_drag_dates(s, e, QBaseGanttMode::Move, 3),
            (13 * day, 18 * day)
        );
        assert_eq!(
            gantt_drag_dates(s, e, QBaseGanttMode::Start, -2),
            (8 * day, e)
        );
        // Resize never crosses: start clamps at end, end at start.
        assert_eq!(gantt_drag_dates(s, e, QBaseGanttMode::Start, 99), (e, e));
        assert_eq!(gantt_drag_dates(s, e, QBaseGanttMode::End, -99), (s, s));
        assert_eq!(
            gantt_drag_dates(s, e, QBaseGanttMode::End, 2),
            (s, 17 * day)
        );
    }

    #[test]
    fn form_required_validation_and_submit_creates_record() {
        let mut doc = Doc::new(demo_qbase());
        let table = doc.base.tables[0].clone();
        let form = table
            .views
            .iter()
            .find(|v| v.kind == ViewKind::Form)
            .unwrap()
            .clone();
        let config = effective_form_config(&table, &form);
        let text: HashMap<(ViewId, u64), String> = HashMap::new();
        let selects: HashMap<(ViewId, u64), Vec<u64>> = HashMap::new();
        let attach: HashMap<(ViewId, u64), Vec<crate::qbase_attach_ui::FormAttachDraft>> =
            HashMap::new();
        let missing =
            form_missing_required(&config, &table.fields, &text, &selects, &attach, form.id);
        assert_eq!(missing, ["项目"], "primary is required by default");
        // Fill the required field: no longer missing, submit path
        // (add_records with parsed cells) creates the row.
        let primary = table.fields[0].id;
        let mut text = text;
        text.insert((form.id, primary), "新项目".into());
        assert!(
            form_missing_required(&config, &table.fields, &text, &selects, &attach, form.id)
                .is_empty()
        );
        let before = doc.base.tables[0].records.len();
        let ids = doc.add_records(
            table.id,
            None,
            1,
            &[(primary, Value::Text("新项目".into()))],
        );
        assert_eq!(doc.base.tables[0].records.len(), before + 1);
        let rec = doc.base.tables[0].record(ids[0]).unwrap();
        assert_eq!(rec.get(primary), &Value::Text("新项目".into()));
        // Undo removes the submitted record in one step.
        doc.undo();
        assert_eq!(doc.base.tables[0].records.len(), before);
    }

    #[test]
    fn form_attachment_required_and_submit_value_roundtrip() {
        use crate::qbase_attach_ui::{attach_value, FormAttachDraft};
        let mut doc = Doc::new(demo_qbase());
        let table = doc.base.tables[0].clone();
        let form = table
            .views
            .iter()
            .find(|v| v.kind == ViewKind::Form)
            .unwrap()
            .clone();
        let cover = table.field_named("封面").unwrap().id;
        // Make the attachment field required in the config.
        let mut config = effective_form_config(&table, &form);
        for cf in config.iter_mut() {
            cf.required = cf.field == cover;
        }
        let text: HashMap<(ViewId, u64), String> = HashMap::new();
        let selects: HashMap<(ViewId, u64), Vec<u64>> = HashMap::new();
        let mut attach: HashMap<(ViewId, u64), Vec<FormAttachDraft>> = HashMap::new();
        // No draft -> required attachment blocks submit.
        assert_eq!(
            form_missing_required(&config, &table.fields, &text, &selects, &attach, form.id),
            ["封面"]
        );
        attach.insert(
            (form.id, cover),
            vec![FormAttachDraft::Path("/tmp/封面图.png".into())],
        );
        assert!(
            form_missing_required(&config, &table.fields, &text, &selects, &attach, form.id)
                .is_empty()
        );
        // Submit stores the file and writes Files with the href
        // relative to the table folder (same as the cell editor).
        let stored = crate::qbase::table_model::Attachment {
            path: crate::qbase::table::field::note_href("项目/项目管理.sqlite", "附件/封面图.png"),
            name: "封面图.png".into(),
        };
        assert_eq!(stored.path, "../附件/封面图.png");
        let before = doc.base.tables[0].records.len();
        let ids = doc.add_records(
            table.id,
            None,
            1,
            &[(cover, attach_value(vec![stored.clone()]))],
        );
        assert_eq!(doc.base.tables[0].records.len(), before + 1);
        let rec = doc.base.tables[0].record(ids[0]).unwrap();
        assert_eq!(rec.get(cover), &Value::Files(vec![stored]));
        // Empty draft list spells Empty, never an empty Files.
        assert_eq!(attach_value(Vec::new()), Value::Empty);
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
    fn kanban_drag_and_calendar_drop_write_back() {
        // Model-level proof of the two drag write-backs the UI
        // performs: card drop = set_cells(stack), calendar drop =
        // set_cells(date) with date_text_ms conversion; both
        // persist through sqlite save/reload.
        let dir = std::env::temp_dir().join(format!("obnote-qbase-views-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("项目管理.sqlite");
        sqlite::create(&path, &demo_qbase()).unwrap();
        let mut doc = Doc::new(sqlite::load(&path).unwrap());
        let tid = doc.base.tables[0].id;
        let table = &doc.base.tables[0];
        let board = table.views[1].clone();
        let cols = query::kanban(&doc.base, table, &board);
        // 未分类 + 进行中/已完成/已暂停; 进行中 has 4 cards.
        assert_eq!(cols.len(), 4);
        assert_eq!(cols[1].1.len(), 4);
        assert_eq!(cols[2].1.len(), 1);
        // Drag GPUI 复刻计划 (record 0) to 已完成.
        let stack = board.opts.stack.unwrap();
        let done_opt = doc.base.tables[0]
            .field(stack)
            .unwrap()
            .opts
            .options
            .iter()
            .find(|o| o.name == "已完成")
            .unwrap()
            .id;
        let rec = doc.base.tables[0].records[0].id;
        doc.set_cells(tid, vec![(rec, stack, Value::Select(vec![done_opt]))]);
        // Calendar drop: move its due date to 2027-01-10 09:30.
        let due = doc.base.tables[0].field_named("截止日期").unwrap().id;
        let ms = date_text_ms("2027-01-10T09:30").unwrap();
        assert_eq!(date_value_text(ms), "2027-01-10T09:30");
        assert_eq!(
            date_value_text(date_text_ms("2027-01-10").unwrap()),
            "2027-01-10"
        );
        doc.set_cells(tid, vec![(rec, due, Value::Date(ms))]);
        sqlite::save(&path, &doc.base, &doc.dirty).unwrap();
        let reloaded = Doc::new(sqlite::load(&path).unwrap());
        let table = &reloaded.base.tables[0];
        assert_eq!(table.records[0].get(stack), &Value::Select(vec![done_opt]));
        assert_eq!(table.records[0].get(due), &Value::Date(ms));
        let cols = query::kanban(&reloaded.base, table, &table.views[1].clone());
        assert_eq!(cols[1].1.len(), 3, "进行中 lost the dragged card");
        assert_eq!(cols[2].1.len(), 2, "已完成 gained it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn view_opts_round_trip_through_sqlite() {
        use crate::qbase::table_model::{ColorRule, Cond, Filter, FilterOp, RowHeight, SortBy};
        let mut doc = Doc::new(demo_qbase());
        let tid = doc.base.tables[0].id;
        let vid = doc.base.tables[0].views[0].id;
        let status = doc.base.tables[0]
            .fields
            .iter()
            .find(|f| f.name == "状态")
            .unwrap()
            .id;
        let due = doc.base.tables[0]
            .fields
            .iter()
            .find(|f| f.name == "截止日期")
            .unwrap()
            .id;
        let owner = doc.base.tables[0]
            .fields
            .iter()
            .find(|f| f.name == "工时")
            .unwrap()
            .id;
        let mut order: Vec<u64> = doc.base.tables[0].fields.iter().map(|f| f.id).collect();
        order.swap(1, 2);
        doc.edit_view(tid, vid, |v| {
            v.opts.order = order.clone();
            v.opts.hidden.insert(owner);
            v.opts.widths.insert(status, 222.);
            v.opts.row_height = RowHeight::Tall;
            v.opts.filter = Filter {
                all: true,
                conds: vec![Cond {
                    field: status,
                    op: FilterOp::Is,
                    value: "进行中".into(),
                    date: Default::default(),
                }],
            };
            v.opts.groups = vec![SortBy {
                field: status,
                desc: false,
            }];
            v.opts.sorts = vec![SortBy {
                field: due,
                desc: true,
            }];
            v.opts.colors = vec![ColorRule {
                filter: Filter {
                    all: true,
                    conds: vec![Cond {
                        field: status,
                        op: FilterOp::Is,
                        value: "已完成".into(),
                        date: Default::default(),
                    }],
                },
                color: 3,
            }];
        });
        // Query honors filter+group: only 进行中 rows, grouped.
        let view = doc.base.tables[0].views[0].clone();
        let result = query::run(&doc.base, &doc.base.tables[0], &view);
        assert_eq!(result.records.len(), 4);
        assert!(matches!(result.rows.first(), Some(query::Row::Group(_))));
        // Persist + reload: every opt survives in `_views`.
        let path =
            std::env::temp_dir().join(format!("obnote-qbase-opts-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        sqlite::create(&path, &doc.base).unwrap();
        let loaded = Doc::new(sqlite::load(&path).unwrap());
        let v = &loaded.base.tables[0].views[0];
        assert_eq!(v.opts.order, order);
        assert!(v.opts.hidden.contains(&owner));
        assert_eq!(v.opts.widths.get(&status), Some(&222.));
        assert_eq!(v.opts.row_height, RowHeight::Tall);
        assert_eq!(v.opts.filter.conds.len(), 1);
        assert_eq!(v.opts.filter.conds[0].value, "进行中");
        assert_eq!(v.opts.groups.len(), 1);
        assert_eq!(v.opts.sorts.len(), 1);
        assert!(v.opts.sorts[0].desc);
        assert_eq!(v.opts.colors.len(), 1);
        assert_eq!(v.opts.colors[0].color, 3);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn view_crud_and_last_view_guard() {
        let mut doc = Doc::new(demo_qbase());
        let tid = doc.base.tables[0].id;
        // Rename + duplicate + delete round-trip in memory.
        let board = doc.base.tables[0].views[1].id;
        assert!(doc.rename_view(tid, board, "项目看板"));
        assert!(
            !doc.rename_view(tid, board, "日历"),
            "duplicate name refused"
        );
        let dup = doc.duplicate_view(tid, board).unwrap();
        assert_eq!(doc.base.tables[0].views.len(), 7);
        assert!(doc.remove_view(tid, dup));
        assert_eq!(doc.base.tables[0].views.len(), 6);
        // Down to one view: the last one cannot be deleted.
        let ids: Vec<ViewId> = doc.base.tables[0].views.iter().map(|v| v.id).collect();
        for id in &ids[1..] {
            assert!(doc.remove_view(tid, *id));
        }
        assert!(!doc.remove_view(tid, ids[0]), "last view is kept");
        assert_eq!(doc.base.tables[0].views.len(), 1);
    }

    #[test]
    fn fill_targets_down_up_and_overflow() {
        let d: Vec<RecId> = vec![10, 11, 12, 13, 14];
        // Down 2 from rows 11..12.
        assert_eq!(fill_targets(&d, &[11, 12], 2), (vec![13, 14], 0, false));
        // Down past the end: overflow creates rows.
        assert_eq!(fill_targets(&d, &[13, 14], 3), (vec![], 3, false));
        assert_eq!(fill_targets(&d, &[12], 4), (vec![13, 14], 2, false));
        // Up: nearest first, clamped at the first row.
        assert_eq!(fill_targets(&d, &[13], -2), (vec![12, 11], 0, true));
        assert_eq!(fill_targets(&d, &[11], -5), (vec![10], 0, true));
        assert_eq!(fill_targets(&d, &[12], 0), (vec![], 0, false));
    }

    #[test]
    fn fill_series_inference_and_undo() {
        // UI fill path: fill_targets + Doc::fill_series(_joined).
        let mut doc = Doc::new(demo_qbase());
        let tid = doc.base.tables[0].id;
        let hours = doc.base.tables[0].field_named("工时").unwrap().id;
        let recs: Vec<RecId> = doc.base.tables[0].records.iter().map(|r| r.id).collect();
        // 工时 64, 40 -> step -24: fill next two = 16, -8.
        let (dst, overflow, up) = fill_targets(&recs, &recs[0..2], 2);
        assert_eq!(overflow, 0);
        assert!(doc.fill_series(
            tid,
            &recs[0..2],
            &dst,
            &[hours],
            up,
            crate::qbase::table_model::fill::Fill::Series,
        ));
        let t = &doc.base.tables[0];
        assert_eq!(t.records[2].get(hours), &Value::Number(16.));
        assert_eq!(t.records[3].get(hours), &Value::Number(-8.));
        // One undo restores both.
        assert!(doc.undo());
        let t = &doc.base.tables[0];
        assert_eq!(t.records[2].get(hours), &Value::Number(32.));
        assert_eq!(t.records[3].get(hours), &Value::Number(8.));
        // Text tail-number + date + copy semantics via series().
        let primary = doc.base.tables[0].fields[0].clone();
        let vals = crate::qbase::table_model::fill::series(
            &primary,
            &[Value::Text("文本 2".into())],
            2,
            false,
            crate::qbase::table_model::fill::Fill::Series,
        );
        assert_eq!(
            vals,
            vec![Value::Text("文本 3".into()), Value::Text("文本 4".into())]
        );
        let due = doc.base.tables[0].field_named("截止日期").unwrap().clone();
        let d0 = field::parse_date("2026-12-31").unwrap();
        let vals = crate::qbase::table_model::fill::series(
            &due,
            &[Value::Date(d0)],
            1,
            false,
            crate::qbase::table_model::fill::Fill::Series,
        );
        assert_eq!(
            vals,
            vec![Value::Date(field::parse_date("2027-01-01").unwrap())]
        );
        // Overflow: create rows + fill, one undo removes both.
        let n0 = doc.base.tables[0].records.len();
        let (dst, overflow, up) = fill_targets(&recs, &recs[4..6], 2);
        assert!(dst.is_empty() && overflow == 2);
        let new = doc.add_records(tid, None, overflow, &[]);
        assert!(doc.fill_series_joined(
            tid,
            &recs[4..6],
            &new,
            &[hours],
            up,
            crate::qbase::table_model::fill::Fill::Series,
        ));
        assert_eq!(doc.base.tables[0].records.len(), n0 + 2);
        // 工时 0, 16 -> 32, 48 in the fresh rows.
        let t = &doc.base.tables[0];
        assert_eq!(t.records[n0].get(hours), &Value::Number(32.));
        assert_eq!(t.records[n0 + 1].get(hours), &Value::Number(48.));
        assert!(doc.undo(), "create+fill is one undo step");
        assert_eq!(doc.base.tables[0].records.len(), n0);
    }

    #[test]
    fn field_panel_draft_round_trip() {
        // Model-level proof of the panel confirm path: rename +
        // retype + option edit via change_field, persisted.
        let dir = std::env::temp_dir().join(format!("obnote-qbase-field-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("项目管理.sqlite");
        sqlite::create(&path, &demo_qbase()).unwrap();
        let mut doc = Doc::new(sqlite::load(&path).unwrap());
        let tid = doc.base.tables[0].id;
        // Rename 状态 -> 阶段, recolor + rename an option, add one.
        let mut f = doc.base.tables[0].field_named("状态").unwrap().clone();
        f.name = "阶段".into();
        f.opts.options[0].name = "推进中".into();
        f.opts.options[0].color = 5;
        f.opts
            .options
            .push(crate::qbase::table_model::SelectOption {
                id: doc.base.new_id(),
                name: "待评审".into(),
                color: 6,
            });
        f.desc = "项目所处阶段".into();
        assert!(doc.change_field(tid, f));
        // Retype 工时 Number -> Text keeps values as text.
        let mut h = doc.base.tables[0].field_named("工时").unwrap().clone();
        h.ty = FieldType::Text;
        assert!(doc.change_field(tid, h));
        sqlite::save(&path, &doc.base, &doc.dirty).unwrap();
        let reloaded = Doc::new(sqlite::load(&path).unwrap());
        let t = &reloaded.base.tables[0];
        let stage = t.field_named("阶段").unwrap();
        assert_eq!(stage.opts.options.len(), 4);
        assert_eq!(stage.opts.options[0].name, "推进中");
        assert_eq!(stage.opts.options[0].color, 5);
        assert_eq!(stage.desc, "项目所处阶段");
        let hours = t.field_named("工时").unwrap();
        assert_eq!(hours.ty, FieldType::Text);
        assert_eq!(t.records[0].get(hours.id), &Value::Text("64".into()));
        // Formula field referencing the renamed field still parses.
        let formula = t.field_named("工时天数").unwrap();
        assert_eq!(formula.ty, FieldType::Formula);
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

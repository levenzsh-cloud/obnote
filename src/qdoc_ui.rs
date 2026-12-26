//! 富文档 (.xml) UI: block editor over the ported Quiet core
//! (`crate::qdoc`). Second document form beside `.md` — the block tree
//! is the truth here, DocxXML on disk; the two editors coexist and
//! never convert each other. Core blocks render + edit
//! (typing/enter/backspace/arrows/selection/undo/IME/markdown
//! shortcuts), slash menu, hover block handles with drag reorder +
//! block menu, vault-local image rendering, grid columns (ratio
//! layout, divider drag, add/remove) and tables (merged cells via
//! GPUI grid spans, cell-range selection, row/column bars, toolbar,
//! column-width drag). Board blocks and plugin editor
//! block-addressing are later slices (see docs/qdoc.md).

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    canvas, div, img, point, prelude::*, px, AnyElement, Bounds, ClipboardItem, Context,
    DragMoveEvent, FontWeight, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Render, ScrollHandle, SharedString, TextAlign, TextRun, UnderlineStyle, Window,
    WrappedLine,
};

use crate::icons::icon;
use crate::qdoc::editor::core::{
    next_grapheme, prev_grapheme, siblings_at, Core, DropPlace, Pos, Selection, TITLE,
};
use crate::qdoc::model::{
    Align, Block, BlockId, BlockKind, ColorName, Document, Marks, RichText, Table, TableCell,
};
use crate::qdoc::{docxml, model};
use crate::*;

// --- Quiet typography (extracted parameters, MIT) --------------------
// Source: quiet-md src/theme.rs heading_metrics/BODY_SIZE/BLOCK_GAP/
// TITLE and src/themes.rs page.width/pre.size/quote/list/callout
// defaults (feishu base). Values adopted as design tokens; rendering
// code is ObNote's own.
const QDOC_PAGE_W: f32 = 820.;
const QDOC_BODY_SIZE: f32 = 15.;
const QDOC_BODY_LH: f32 = 22.;
const QDOC_BLOCK_GAP: f32 = 13.;
const QDOC_LIST_INDENT: f32 = 25.;
const QDOC_TITLE_SIZE: f32 = 34.;
const QDOC_TITLE_LH: f32 = 48.;
/// (size, line_height, margin_top, margin_bottom) per heading level.
fn qdoc_heading_metrics(level: u8) -> (f32, f32, f32, f32) {
    match level {
        1 => (21., 27., 48., 16.),
        2 => (19., 25., 36., 16.),
        3 => (18., 24., 28., 12.),
        4 => (16., 25., 16., 16.),
        _ => (15., 22., 13., 13.),
    }
}
fn qdoc_block_margins(kind: &BlockKind) -> (f32, f32) {
    match kind {
        BlockKind::Heading { level, .. } => {
            let (_, _, mt, mb) = qdoc_heading_metrics(*level);
            (mt, mb)
        }
        BlockKind::Bullet | BlockKind::Ordered { .. } | BlockKind::Todo { .. } => (0., 6.),
        BlockKind::Divider => (8., 8.),
        _ => (0., QDOC_BLOCK_GAP),
    }
}

/// Per-file UI state for one open 富文档.
pub struct QDocState {
    pub core: Option<Core>,
    /// (mtime secs, len) at load/last save; a different stamp means an
    /// external edit — reload unless we hold unsaved changes.
    pub stamp: Option<(i64, u64)>,
    pub error: Option<String>,
    /// IME composition text at the caret. Kept out of the document
    /// until commit, spliced into the display text for rendering.
    pub marked: Option<String>,
    /// Shaped block layouts from the last render, for click→offset.
    layouts: HashMap<BlockId, BlockLayout>,
    /// Caret rect (x, y, line height) in window coords, IME anchor.
    caret_rect: Option<(f32, f32, f32)>,
    /// Open slash menu (the `/` itself is in the document; the query
    /// is not — it is restored into the text if the menu is dismissed).
    slash: Option<SlashState>,
    /// Open block menu from a handle click (window coords anchor).
    block_menu: Option<BlockMenuState>,
    /// Open 多维表 picker (slash menu chose 多维表): the slash block
    /// the DataTable block will replace/insert after.
    datatable_pick: Option<BlockId>,
    /// Block being dragged by its handle + current drop line target
    /// (block, insert-after).
    dragging: Option<BlockId>,
    drop_target: Option<(BlockId, bool)>,
    /// Screenshot staging: force handles visible for this block.
    demo_handle: Option<BlockId>,
    /// Scroll container handle (outline jump).
    pub scroll: ScrollHandle,
    /// Block to scroll into view on next render (outline click).
    pub pending_jump: Option<BlockId>,
    /// In-progress divider / column-width drag (mouse capture is
    /// emulated on the outer surface's move/up handlers).
    resize_drag: Option<ResizeDrag>,
    /// Cell where a mouse-down started; dragging into another cell
    /// turns it into a cell-range selection.
    cell_anchor: Option<(BlockId, usize, usize)>,
    /// Selection floating toolbar dismissed with Esc (until the
    /// selection changes / collapses).
    sel_toolbar_dismissed: bool,
    /// Link URL being typed in the selection toolbar.
    link_input: Option<String>,
    /// Image block whose caption is being edited inline.
    caption_edit: Option<(BlockId, String)>,
    /// 评论面板打开（右侧浮层）。
    pub(crate) comment_panel: bool,
    /// 面板里聚焦的评论串 id。
    pub(crate) comment_focus: Option<String>,
    /// 新评论草稿（选区/块锚点在打开时已定，提交走 core.add_comment）。
    pub(crate) comment_draft: Option<String>,
    /// 回复草稿：(thread id, text)。
    pub(crate) reply_draft: Option<(String, String)>,
    /// 公式源码编辑：(块, 公式在块内字节偏移, 草稿)。
    pub(crate) equation_edit: Option<(BlockId, usize, String)>,
    /// 图片裁剪模式（块菜单「裁剪图片」/双击图片进入）。
    crop: Option<CropState>,
}

/// In-progress image crop: the rect is fractions of the full image
/// (DocxXML `image.crop` convention); nothing is written until
/// 确认， which stores a new attachment file and swaps the src
/// (the original file stays in the vault).
#[derive(Clone)]
struct CropState {
    block: BlockId,
    rect: [f32; 4],
    /// Locked aspect (w/h in pixels); None = 自由.
    ratio: Option<f32>,
    /// Natural pixel size, read from the file header at entry.
    nat: (u32, u32),
    /// Holder bounds in window coords, refreshed by a canvas
    /// overlay each paint; drag math converts pointer → fractions.
    bounds: Rc<RefCell<Bounds<Pixels>>>,
}

#[derive(Clone)]
enum ResizeDrag {
    /// Grid column divider between column `index` and `index + 1`.
    Columns {
        grid: BlockId,
        index: usize,
        start_x: f32,
        ratios: Vec<f32>,
        total_w: f32,
    },
    /// Table column right edge.
    TableCol {
        table: BlockId,
        col: usize,
        start_x: f32,
        widths: Vec<f32>,
    },
    /// Image right-edge drag: live width, checkpoint at start.
    Image {
        block: BlockId,
        start_x: f32,
        start_w: f32,
        max_w: f32,
    },
    /// Crop rect drag: a corner (0=TL,1=TR,2=BR,3=BL) or the whole
    /// rect (None), from the pointer/rect at drag start.
    Crop {
        corner: Option<usize>,
        start: (f32, f32),
        start_rect: [f32; 4],
    },
}

impl Default for QDocState {
    fn default() -> Self {
        QDocState {
            core: None,
            stamp: None,
            error: None,
            marked: None,
            layouts: HashMap::new(),
            caret_rect: None,
            slash: None,
            block_menu: None,
            datatable_pick: None,
            dragging: None,
            drop_target: None,
            demo_handle: None,
            scroll: ScrollHandle::new(),
            pending_jump: None,
            resize_drag: None,
            cell_anchor: None,
            sel_toolbar_dismissed: false,
            link_input: None,
            caption_edit: None,
            comment_panel: false,
            comment_focus: None,
            comment_draft: None,
            reply_draft: None,
            equation_edit: None,
            crop: None,
        }
    }
}

#[derive(Clone)]
struct SlashState {
    block: BlockId,
    query: String,
    selected: usize,
}

#[derive(Clone)]
struct BlockMenuState {
    block: BlockId,
    x: f32,
    y: f32,
}

/// GPUI drag payload for handle drags. Never leaves the window (no
/// external payload registered), same discipline as schema_drag.
#[derive(Clone)]
struct QDocDrag {
    rel: String,
    block: BlockId,
    label: String,
}

struct QDocDragGhost {
    label: String,
    bg: u32,
    border: u32,
    text: u32,
    accent: u32,
}

impl Render for QDocDragGhost {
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

// --- slash menu model -------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SlashKind {
    Text,
    Heading(u8),
    Bullet,
    Ordered,
    Todo,
    Quote,
    Callout,
    Code,
    Divider,
    Table,
    Columns,
    DataTable,
    Equation,
}

struct SlashItem {
    kind: SlashKind,
    label: &'static str,
    hint: &'static str,
    icon: &'static str,
    /// Search keys: pinyin initials + english, space separated.
    keys: &'static str,
}

const SLASH_ITEMS: &[SlashItem] = &[
    SlashItem {
        kind: SlashKind::Text,
        label: "文本",
        hint: "普通段落",
        icon: "type",
        keys: "wb wenben text paragraph",
    },
    SlashItem {
        kind: SlashKind::Heading(1),
        label: "一级标题",
        hint: "大标题",
        icon: "hash",
        keys: "yjbt bt1 h1 heading1 biaoti",
    },
    SlashItem {
        kind: SlashKind::Heading(2),
        label: "二级标题",
        hint: "中标题",
        icon: "hash",
        keys: "ejbt bt2 h2 heading2 biaoti",
    },
    SlashItem {
        kind: SlashKind::Heading(3),
        label: "三级标题",
        hint: "小标题",
        icon: "hash",
        keys: "sjbt bt3 h3 heading3 biaoti",
    },
    SlashItem {
        kind: SlashKind::Bullet,
        label: "无序列表",
        hint: "• 项目符号",
        icon: "list",
        keys: "wxlb lb bullet ul list",
    },
    SlashItem {
        kind: SlashKind::Ordered,
        label: "有序列表",
        hint: "1. 编号",
        icon: "list-checks",
        keys: "yxlb lb ordered ol number",
    },
    SlashItem {
        kind: SlashKind::Todo,
        label: "待办事项",
        hint: "可勾选任务",
        icon: "square-check",
        keys: "db dbsx todo task checkbox",
    },
    SlashItem {
        kind: SlashKind::Quote,
        label: "引用",
        hint: "引用块",
        icon: "quote",
        keys: "yy quote blockquote",
    },
    SlashItem {
        kind: SlashKind::Callout,
        label: "高亮块",
        hint: "提示 / callout",
        icon: "lightbulb",
        keys: "glk ts callout highlight",
    },
    SlashItem {
        kind: SlashKind::Code,
        label: "代码块",
        hint: "等宽代码",
        icon: "terminal",
        keys: "dmk dm code pre",
    },
    SlashItem {
        kind: SlashKind::Divider,
        label: "分割线",
        hint: "水平分隔",
        icon: "minus",
        keys: "fgx fenge divider hr",
    },
    SlashItem {
        kind: SlashKind::Table,
        label: "表格",
        hint: "3 × 3 表格",
        icon: "table",
        keys: "bg table",
    },
    SlashItem {
        kind: SlashKind::DataTable,
        label: "多维表",
        hint: "嵌入 .sqlite 多维表",
        icon: "database",
        keys: "dwb duoweibiao datatable sqlite base",
    },
    SlashItem {
        kind: SlashKind::Equation,
        label: "公式块",
        hint: "LaTeX 块公式",
        icon: "sigma",
        keys: "gs gongshi latex equation math formula",
    },
    SlashItem {
        kind: SlashKind::Columns,
        label: "分栏",
        hint: "两栏并排布局",
        icon: "columns",
        keys: "fl fenlan columns grid layout",
    },
];

/// Filter slash items by query: substring over label + keys
/// (case-insensitive). Empty query keeps menu order.
fn filter_slash(query: &str) -> Vec<&'static SlashItem> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return SLASH_ITEMS.iter().collect();
    }
    SLASH_ITEMS
        .iter()
        .filter(|item| item.label.contains(&q) || item.keys.split(' ').any(|k| k.contains(&q)))
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TableAction {
    Merge,
    Unmerge,
    InsertRowAbove,
    InsertRowBelow,
    InsertColLeft,
    InsertColRight,
    DeleteRows,
    DeleteCols,
    ToggleHeaderRow,
    ToggleHeaderCol,
    Distribute,
}

#[derive(Clone, PartialEq)]
enum BlockAction {
    Duplicate,
    Delete,
    MoveUp,
    MoveDown,
    Convert(SlashKind),
    InsertBelow,
    /// DataTable block: open the .sqlite leaf.
    DataTableOpen,
    /// DataTable block: show this table (view resets to its first).
    DataTableSetTable(String),
    /// DataTable block: show this view of the current table.
    DataTableSetView(String),
    /// Set block background color (None clears).
    SetBg(Option<String>),
    /// Comment placeholder (UI not built yet; explains itself).
    Comment,
    /// Image alignment / width share / crop mode.
    ImageAlign(Align),
    ImageShare(Option<f32>),
    ImageCrop,
}

fn slash_block_kind(kind: SlashKind) -> Option<BlockKind> {
    Some(match kind {
        SlashKind::Text => BlockKind::Text,
        SlashKind::Heading(level) => BlockKind::Heading {
            level,
            seq_auto: false,
        },
        SlashKind::Bullet => BlockKind::Bullet,
        SlashKind::Ordered => BlockKind::Ordered { seq: None },
        SlashKind::Todo => BlockKind::Todo { done: false },
        SlashKind::Quote => BlockKind::Quote,
        SlashKind::Callout => BlockKind::Callout {
            emoji: "💡".into(),
            bg: None,
            border: None,
            text_color: None,
            md: None,
        },
        SlashKind::Code => BlockKind::code(""),
        SlashKind::Divider
        | SlashKind::Table
        | SlashKind::Columns
        | SlashKind::DataTable
        | SlashKind::Equation => return None,
    })
}

fn new_table_block() -> Block {
    let rows = (0..3)
        .map(|_| (0..3).map(|_| TableCell::empty()).collect())
        .collect();
    Block::new(
        BlockKind::Table(Table {
            col_widths: vec![Table::DEFAULT_WIDTH; 3],
            header_rows: 1,
            header_col: false,
            caption: None,
            rows,
            nowrap: vec![],
        }),
        RichText::plain(""),
    )
}

/// A two-column grid, each column holding one empty paragraph
/// (an empty column would be dropped by normalize).
fn new_columns_block() -> Block {
    let mut grid = Block::new(BlockKind::Grid, RichText::plain(""));
    grid.children = (0..2)
        .map(|_| {
            let mut col = Block::new(BlockKind::Column { ratio: 0.5 }, RichText::plain(""));
            col.children = vec![Block::text("")];
            col
        })
        .collect();
    grid
}

/// Normalized column ratios (sum 1); degenerate input (all zero /
/// negative) falls back to equal shares.
fn normalized_ratios(ratios: &[f32]) -> Vec<f32> {
    let clean: Vec<f32> = ratios.iter().map(|r| r.max(0.)).collect();
    let total: f32 = clean.iter().sum();
    if total <= 0. || clean.is_empty() {
        let n = clean.len().max(1) as f32;
        return vec![1. / n; clean.len()];
    }
    clean.iter().map(|r| r / total).collect()
}

/// Columns stack vertically when the page is narrow or any column
/// would be too cramped to edit.
fn columns_stacked(width: f32, ratios: &[f32]) -> bool {
    width < 520. || ratios.iter().any(|r| r * width < 150.)
}

/// Resolve a qdoc image `src` to a vault file. Candidates: relative
/// to the document's folder, then vault-root relative; the result
/// must stay inside the vault (lexical `..` normalization, then the
/// shared symlink-rejecting resolver). Remote/absolute/data srcs
/// return None — the caller renders a placeholder, never fetches.
fn resolve_qdoc_image(
    root: &std::path::Path,
    doc_rel: &str,
    src: &str,
) -> Option<std::path::PathBuf> {
    let src = src.trim();
    if src.is_empty()
        || crate::schema_ui::is_remote_src(src)
        || src.starts_with("data:")
        || src.starts_with('/')
        || src.contains("://")
    {
        return None;
    }
    let doc_dir = doc_rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    for base in [doc_dir, ""] {
        let joined = if base.is_empty() {
            src.to_string()
        } else {
            format!("{base}/{src}")
        };
        // Lexical normalization; escaping the vault root rejects.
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
            if let Some(path) = crate::schema_ui::resolve_vault_image(Some(root), &parts.join("/"))
            {
                return Some(path);
            }
        }
    }
    None
}

struct BlockLayout {
    bounds: Rc<RefCell<Bounds<Pixels>>>,
    /// (display byte start, shaped line, wrapped rows) per \n line.
    lines: Vec<(usize, Arc<WrappedLine>, usize)>,
    line_h: f32,
    /// display byte -> doc byte mapping segments (display, doc).
    map: Vec<(Range<usize>, Range<usize>)>,
}

fn file_stamp(path: &std::path::Path) -> Option<(i64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let secs = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    Some((secs, meta.len()))
}

/// Display text for a block: inline objects (U+FFFC) become a readable
/// label; returns text + display→doc byte segments.
fn display_text(rt: &RichText) -> (String, Vec<(Range<usize>, Range<usize>)>) {
    let mut out = String::new();
    let mut map = Vec::new();
    for (range, marks) in rt.spans() {
        let seg = &rt.text[range.clone()];
        if seg.contains('\u{fffc}') {
            let label = match marks.inline.as_ref().map(|i| &i.kind) {
                Some(model::InlineKind::Equation(src)) => crate::latex::inline_label(src),
                Some(model::InlineKind::DocLink(l)) => {
                    if l.title.is_empty() {
                        "文档链接".to_string()
                    } else {
                        l.title.clone()
                    }
                }
                Some(model::InlineKind::Footnote(id)) => format!("[^{id}]"),
                _ => "◦".to_string(),
            };
            let start = out.len();
            out.push_str(&label);
            map.push((start..out.len(), range));
        } else {
            let start = out.len();
            out.push_str(seg);
            map.push((start..out.len(), range));
        }
    }
    if out.is_empty() {
        map.push((0..0, 0..0));
    }
    (out, map)
}

/// 块文本是否只含一个公式对象（公式块形态），返回其源码。
fn sole_equation(rt: &RichText) -> Option<String> {
    if rt.text != "\u{fffc}" {
        return None;
    }
    rt.runs
        .first()
        .and_then(|r| r.marks.inline.as_ref())
        .and_then(|i| i.equation())
        .map(str::to_string)
}

fn display_to_doc(map: &[(Range<usize>, Range<usize>)], at: usize) -> usize {
    for (disp, doc) in map {
        if at <= disp.end {
            if disp.len() == doc.len() {
                return doc.start + (at - disp.start).min(doc.len());
            }
            // Inline-object label: snap to the object's edges.
            return if at - disp.start <= disp.len() / 2 {
                doc.start
            } else {
                doc.end
            };
        }
    }
    map.last().map(|(_, d)| d.end).unwrap_or(0)
}

fn doc_to_display(map: &[(Range<usize>, Range<usize>)], at: usize) -> usize {
    for (disp, doc) in map {
        if at <= doc.end {
            if disp.len() == doc.len() {
                return disp.start + (at - doc.start).min(disp.len());
            }
            return if at <= doc.start {
                disp.start
            } else {
                disp.end
            };
        }
    }
    map.last().map(|(d, _)| d.end).unwrap_or(0)
}

fn named_color(name: &str, t: &Theme) -> Option<u32> {
    Some(match name {
        "red" => 0xe5534b,
        "orange" => 0xdb6d28,
        "yellow" => 0xd29922,
        "green" => 0x3fb950,
        "blue" => 0x2f81f7,
        "purple" => 0xa882ff,
        "pink" => 0xf778ba,
        "gray" | "grey" => t.text_muted,
        _ => return crate::theme::parse_color(name),
    })
}

struct Row<'a> {
    block: &'a Block,
    depth: usize,
    quote: bool,
    callout: bool,
    /// Hover +/grip handles (off inside table cells).
    handles: bool,
}

fn collect_rows<'a>(
    blocks: &'a [Block],
    depth: usize,
    quote: bool,
    callout: bool,
    out: &mut Vec<Row<'a>>,
) {
    for b in blocks {
        match &b.kind {
            BlockKind::Quote => {
                collect_rows(&b.children, depth, true, callout, out);
            }
            BlockKind::Callout { .. } => {
                if !b.folded {
                    collect_rows(&b.children, depth, quote, true, out);
                }
            }
            BlockKind::Column { .. } => {
                // Orphan column (outside a grid): children stacked.
                collect_rows(&b.children, depth, quote, callout, out);
            }
            _ => {
                // Grid is its own row; qdoc_grid renders the columns
                // (children are not flattened into rows here).
                out.push(Row {
                    block: b,
                    depth,
                    quote,
                    callout,
                    handles: true,
                });
                if !b.folded && !matches!(b.kind, BlockKind::Grid) {
                    collect_rows(&b.children, depth + 1, quote, callout, out);
                }
            }
        }
    }
}

impl AppView {
    fn active_qdoc_rel(&self) -> Option<String> {
        self.active_rel().filter(|r| r.ends_with(".xml"))
    }

    fn qdoc_ensure(&mut self, rel: &str) {
        let path = self.core.index.root.join(rel);
        let stamp = file_stamp(&path);
        let state = self.data.qdoc_states.entry(rel.to_string()).or_default();
        if state.core.is_some() && state.stamp == stamp {
            return;
        }
        if state.core.as_ref().map(|c| c.dirty).unwrap_or(false) {
            return; // unsaved edits win; external change noted on save
        }
        match std::fs::read_to_string(&path) {
            Ok(xml) => match docxml::parse(&xml) {
                Ok(doc) => {
                    state.core = Some(Core::new(doc));
                    state.error = None;
                    state.stamp = stamp;
                    state.marked = None;
                }
                Err(e) => {
                    state.core = None;
                    state.stamp = stamp;
                    state.error = Some(format!("打开富文档失败：{e:#}"));
                }
            },
            Err(e) => {
                // 外部删除：保留已打开的块树（保存即恢复文件），
                // 不把投影塞进文本编辑器。
                if state.core.is_none() {
                    state.error = Some(format!("打开富文档失败：{e}"));
                }
                state.stamp = stamp;
            }
        }
    }

    /// Serialize + atomic write when the core is dirty; the
    /// resident index re-projects from the saved XML so search /
    /// backlinks / .base rows track every edit.
    pub(crate) fn qdoc_save(&mut self, rel: &str) {
        let xml = {
            let Some(state) = self.data.qdoc_states.get_mut(rel) else {
                return;
            };
            let Some(core) = &mut state.core else { return };
            if !core.dirty {
                return;
            }
            docxml::serialize(&core.doc)
        };
        match vaultfs::atomic_write(&self.core.index.root, rel, xml.as_bytes()) {
            Ok(()) => {
                if let Some(state) = self.data.qdoc_states.get_mut(rel) {
                    if let Some(core) = &mut state.core {
                        core.dirty = false;
                    }
                    state.stamp = file_stamp(&self.core.index.root.join(rel));
                }
                self.record_self_write(rel, &xml);
                self.core.index.upsert_content(rel, &xml);
            }
            Err(e) => {
                self.core.status_msg = format!("保存富文档失败：{e}");
            }
        }
    }

    /// Insert blocks at the caret as one undo step (paste image /
    /// dropped files) and save.
    pub(crate) fn qdoc_insert_blocks(&mut self, rel: &str, blocks: Vec<Block>) {
        self.qdoc_ensure(rel);
        if let Some(core) = self
            .data
            .qdoc_states
            .get_mut(rel)
            .and_then(|s| s.core.as_mut())
        {
            core.paste_blocks(blocks);
        }
        self.qdoc_save(rel);
    }

    /// Enter crop mode for an image block (block menu / double
    /// click). Only vault-local raster images crop; remote/SVG
    /// explain themselves in the status bar.
    fn qdoc_crop_start(&mut self, rel: &str, block: BlockId) {
        let src_crop = self
            .data
            .qdoc_states
            .get(rel)
            .and_then(|s| s.core.as_ref())
            .and_then(|core| core.kind_of(block).cloned())
            .and_then(|kind| match kind {
                BlockKind::Image { src, crop, .. } => Some((src, crop)),
                _ => None,
            });
        let Some((src, crop)) = src_crop else { return };
        let Some(path) = resolve_qdoc_image(&self.core.index.root, rel, &src) else {
            self.core.status_msg = "远程或缺失图片不支持裁剪".into();
            return;
        };
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                self.core.status_msg = format!("读取图片失败：{e}");
                return;
            }
        };
        match crate::image_ops::sniff(&bytes) {
            Some(kind) if kind.is_raster() => {}
            _ => {
                self.core.status_msg = "SVG 图片不支持裁剪".into();
                return;
            }
        }
        let Some(nat) = crate::image_ops::dimensions(&bytes) else {
            self.core.status_msg = "图片损坏，无法裁剪".into();
            return;
        };
        if let Some(state) = self.data.qdoc_states.get_mut(rel) {
            state.block_menu = None;
            state.crop = Some(CropState {
                block,
                rect: crate::image_ops::clamp_crop(crop.unwrap_or([0.08, 0.08, 0.92, 0.92])),
                ratio: None,
                nat,
                bounds: Rc::new(RefCell::new(Bounds::default())),
            });
        }
    }

    /// Confirm crop: write the cropped pixels as a NEW attachment
    /// (original file kept), swap the block src, clear any crop
    /// attribute. One undo step; undo restores the old src (the
    /// new file remains in the attachment folder).
    fn qdoc_crop_confirm(&mut self, rel: &str) {
        let Some(crop) = self
            .data
            .qdoc_states
            .get_mut(rel)
            .and_then(|s| s.crop.take())
        else {
            return;
        };
        let src = self
            .data
            .qdoc_states
            .get(rel)
            .and_then(|s| s.core.as_ref())
            .and_then(|core| core.kind_of(crop.block).cloned())
            .and_then(|kind| match kind {
                BlockKind::Image { src, .. } => Some(src),
                _ => None,
            });
        let Some(src) = src else { return };
        let Some(path) = resolve_qdoc_image(&self.core.index.root, rel, &src) else {
            self.core.status_msg = "原图已不存在，未裁剪".into();
            return;
        };
        let result = std::fs::read(&path)
            .map_err(|e| format!("读取图片失败：{e}"))
            .and_then(|bytes| crate::image_ops::crop_image(&bytes, crop.rect));
        let (bytes, ext, cw, ch) = match result {
            Ok(v) => v,
            Err(e) => {
                self.core.status_msg = e;
                return;
            }
        };
        let file_name = src.rsplit('/').next().unwrap_or(&src).to_string();
        let new_name = format!("{}.{ext}", crate::image_ops::cropped_stem(&file_name));
        match self.save_attachment(&new_name, &bytes) {
            Ok(new_rel) => {
                if let Some(core) = self
                    .data
                    .qdoc_states
                    .get_mut(rel)
                    .and_then(|s| s.core.as_mut())
                {
                    core.checkpoint(crate::qdoc::editor::core::EditKind::Other);
                    if let Some(b) = core.block_mut(crop.block) {
                        if let BlockKind::Image {
                            src: s,
                            crop: c,
                            width,
                            height,
                            ..
                        } = &mut b.kind
                        {
                            *s = new_rel.clone();
                            *c = None;
                            // Display width keeps its share/px; the
                            // height follows the new aspect.
                            if let Some(w) = *width {
                                *height = Some(w * ch as f32 / cw.max(1) as f32);
                            }
                        }
                    }
                }
                self.qdoc_save(rel);
                self.core.status_msg = format!("已裁剪为 {new_rel}（原图保留）");
            }
            Err(e) => self.core.status_msg = e,
        }
    }

    fn qdoc_crop_cancel(&mut self, rel: &str) {
        if let Some(state) = self.data.qdoc_states.get_mut(rel) {
            state.crop = None;
            state.resize_drag = None;
        }
    }

    /// Force-reload an open 富文档 from disk (property write-back
    /// from .base/panel changed the file under the editor).
    pub(crate) fn qdoc_reload(&mut self, rel: &str) {
        if let Some(state) = self.data.qdoc_states.get_mut(rel) {
            state.stamp = None;
            if let Some(core) = &mut state.core {
                core.dirty = false;
            }
        }
        self.qdoc_ensure(rel);
    }

    /// Outline click: caret to the nth heading block + scroll.
    pub(crate) fn qdoc_jump_heading(&mut self, rel: &str, ordinal: usize) {
        self.qdoc_ensure(rel);
        let Some(state) = self.data.qdoc_states.get_mut(rel) else {
            return;
        };
        let Some(core) = &mut state.core else { return };
        let mut seen = 0usize;
        let mut target = None;
        crate::qdoc::model::each_block(&core.doc.blocks, &mut |b| {
            if matches!(b.kind, BlockKind::Heading { .. }) {
                if seen == ordinal {
                    target = Some(b.id);
                }
                seen += 1;
            }
        });
        if let Some(id) = target {
            core.sel = Selection::caret(Pos {
                block: id,
                offset: 0,
            });
            state.pending_jump = Some(id);
        }
    }

    /// Create a blank 富文档 in `dir` ("" = vault root) and open it.
    pub fn new_qdoc_in(&mut self, dir: &str) {
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let mut n = 1;
        let mut rel = format!("{prefix}未命名富文档.xml");
        while self.core.index.root.join(&rel).exists() {
            n += 1;
            rel = format!("{prefix}未命名富文档 {n}.xml");
        }
        let mut doc = Document::default();
        doc.title = RichText::plain("未命名富文档");
        let xml = docxml::serialize(&doc);
        match vaultfs::atomic_write(&self.core.index.root, &rel, xml.as_bytes()) {
            Ok(()) => {
                self.record_self_write(&rel, &xml);
                self.core.index.upsert_from_disk(&rel);
                self.open_note(&rel);
                self.core.status_msg = format!("已新建富文档 {rel}");
            }
            Err(e) => self.core.status_msg = format!("新建富文档失败：{e}"),
        }
    }

    // --- slash menu -------------------------------------------------

    /// Whether typing `/` here opens the slash menu: caret collapsed
    /// at the very start of a text-bearing block (not title/code/
    /// table cell).
    fn qdoc_slash_trigger(core: &Core) -> bool {
        let head = core.sel.head;
        head.block != TITLE
            && head.offset == 0
            && core.sel.is_collapsed()
            && !core.is_code(head.block)
            && !core.is_in_table(head.block)
            && core
                .kind_of(head.block)
                .map(|k| k.has_text())
                .unwrap_or(false)
    }

    /// Dismiss the slash menu, restoring the typed query into the
    /// document after the `/` (nothing the user typed is lost).
    fn qdoc_slash_dismiss(&mut self, rel: &str) {
        let slash = self
            .data
            .qdoc_states
            .get_mut(rel)
            .and_then(|s| s.slash.take());
        if let Some(slash) = slash {
            if !slash.query.is_empty() {
                if let Some(core) = self
                    .data
                    .qdoc_states
                    .get_mut(rel)
                    .and_then(|s| s.core.as_mut())
                {
                    core.replace_in_block(slash.block, 1..1, &slash.query);
                }
                self.qdoc_save(rel);
            }
        }
    }

    /// Apply a slash item: drop the `/`, convert the block (or insert
    /// divider/table), caret into the result.
    fn qdoc_slash_apply(&mut self, rel: &str, kind: SlashKind) {
        let Some(slash) = self
            .data
            .qdoc_states
            .get_mut(rel)
            .and_then(|s| s.slash.take())
        else {
            return;
        };
        let Some(core) = self
            .data
            .qdoc_states
            .get_mut(rel)
            .and_then(|s| s.core.as_mut())
        else {
            return;
        };
        // Remove the trigger slash (query was never inserted).
        if core
            .text_of(slash.block)
            .map(|t| t.text.starts_with('/'))
            .unwrap_or(false)
        {
            core.replace_in_block(slash.block, 0..1, "");
        }
        core.sel = Selection::caret(Pos::new(slash.block, 0));
        if kind == SlashKind::DataTable {
            // Pick an existing .sqlite or create one first; the
            // block lands when the picker resolves.
            if let Some(s) = self.data.qdoc_states.get_mut(rel) {
                s.datatable_pick = Some(slash.block);
            }
            self.qdoc_save(rel);
            return;
        }
        let mut equation_open = None;
        match kind {
            SlashKind::Divider => {
                let id = core.insert_block(Block::new(BlockKind::Divider, RichText::plain("")));
                let para = core.ensure_paragraph_after(id);
                core.sel = Selection::caret(Pos::new(para, 0));
            }
            SlashKind::Table => {
                let table = new_table_block();
                let first_cell = match &table.kind {
                    BlockKind::Table(t) => t.rows[0][0].blocks[0].id,
                    _ => unreachable!(),
                };
                let id = core.insert_block(table);
                core.ensure_paragraph_after(id);
                core.sel = Selection::caret(Pos::new(first_cell, 0));
            }
            SlashKind::Equation => {
                // 公式块 = 只含一个公式对象的段落，居中大排版渲染；
                // 插入后直接开源码编辑浮层。
                if let Some(pos) = core.insert_equation("E = mc^2") {
                    core.ensure_paragraph_after(pos.block);
                    core.sel = Selection::caret(Pos::new(pos.block, 0));
                    equation_open = Some((pos.block, pos.offset, "E = mc^2".to_string()));
                }
            }
            SlashKind::Columns => {
                let grid = new_columns_block();
                let first_para = grid.children[0].children[0].id;
                let id = core.insert_block(grid);
                core.ensure_paragraph_after(id);
                core.sel = Selection::caret(Pos::new(first_para, 0));
            }
            other => {
                if let Some(block_kind) = slash_block_kind(other) {
                    core.turn_into(&[slash.block], block_kind);
                    // Quote/callout wrap: caret stays in the wrapped
                    // block; plain conversions keep the block id.
                    core.sel = Selection::caret(Pos::new(slash.block, 0));
                }
            }
        }
        if let Some(edit) = equation_open {
            if let Some(s) = self.data.qdoc_states.get_mut(rel) {
                s.equation_edit = Some(edit);
            }
        }
        self.qdoc_save(rel);
    }

    /// Picker resolved: insert the DataTable block at the slash
    /// block (replacing it when empty, like table/columns).
    /// `src` is stored vault-root relative — stable when the
    /// document itself moves.
    fn qdoc_insert_datatable(&mut self, rel: &str, src: String) {
        let Some(anchor) = self
            .data
            .qdoc_states
            .get_mut(rel)
            .and_then(|s| s.datatable_pick.take())
        else {
            return;
        };
        let Some(core) = self
            .data
            .qdoc_states
            .get_mut(rel)
            .and_then(|s| s.core.as_mut())
        else {
            return;
        };
        core.sel = Selection::caret(Pos::new(anchor, 0));
        let id = core.insert_block(Block::new(
            BlockKind::DataTable(crate::qbase::table_model::TableRef::new(src)),
            RichText::plain(""),
        ));
        let para = core.ensure_paragraph_after(id);
        core.sel = Selection::caret(Pos::new(para, 0));
        self.qdoc_save(rel);
    }

    /// Picker "新建多维表": create beside the document, then insert.
    fn qdoc_datatable_pick_new(&mut self, rel: &str) {
        let dir = rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        if let Some(src) = self.create_qbase_file(dir) {
            self.qdoc_insert_datatable(rel, src);
        } else if let Some(s) = self.data.qdoc_states.get_mut(rel) {
            s.datatable_pick = None;
        }
    }

    /// Block-menu actions (handle click menu).
    fn qdoc_block_action(&mut self, rel: &str, block: BlockId, action: BlockAction) {
        if let Some(s) = self.data.qdoc_states.get_mut(rel) {
            s.block_menu = None;
        }
        let Some(core) = self
            .data
            .qdoc_states
            .get_mut(rel)
            .and_then(|s| s.core.as_mut())
        else {
            return;
        };
        match action {
            BlockAction::Duplicate => {
                if let Some(orig) = core.block(block).cloned() {
                    let copy = orig.fresh_ids();
                    let new_id = copy.id;
                    core.insert_after(block, copy);
                    core.sel = Selection::caret(Pos::new(new_id, 0));
                }
            }
            BlockAction::Delete => core.delete_block(block),
            BlockAction::MoveUp | BlockAction::MoveDown => {
                let up = action == BlockAction::MoveUp;
                let sibling = core.path(block).and_then(|p| {
                    let (siblings, i) = siblings_at(&core.doc.blocks, &p)?;
                    if up {
                        i.checked_sub(1).map(|j| siblings[j].id)
                    } else {
                        siblings.get(i + 1).map(|b| b.id)
                    }
                });
                if let Some(target) = sibling {
                    core.move_blocks(
                        &[block],
                        target,
                        if up {
                            DropPlace::Before
                        } else {
                            DropPlace::After
                        },
                    );
                }
            }
            BlockAction::Convert(kind) => {
                if let Some(block_kind) = slash_block_kind(kind) {
                    core.turn_into(&[block], block_kind);
                }
            }
            BlockAction::InsertBelow => {
                let para = core.insert_paragraph_after(block);
                core.sel = Selection::caret(Pos::new(para, 0));
            }
            BlockAction::DataTableOpen => {
                if let Some(BlockKind::DataTable(t)) = core.kind_of(block).cloned() {
                    if let Some(src) =
                        crate::qbase_ui::resolve_qbase_src(&self.core.index.root, rel, &t.src)
                    {
                        self.open_note(&src);
                    } else {
                        self.core.status_msg = format!("多维表文件不存在：{}", t.src);
                    }
                }
                return;
            }
            BlockAction::DataTableSetTable(name) => {
                if let Some(BlockKind::DataTable(mut t)) = core.kind_of(block).cloned() {
                    t.table = Some(name);
                    t.view = None;
                    core.set_table_ref(block, t);
                }
            }
            BlockAction::DataTableSetView(name) => {
                if let Some(BlockKind::DataTable(mut t)) = core.kind_of(block).cloned() {
                    t.view = Some(name);
                    core.set_table_ref(block, t);
                }
            }
            BlockAction::SetBg(name) => {
                core.set_block_bg(&[block], name.map(ColorName));
            }
            BlockAction::Comment => {
                self.qdoc_comment_start_block(rel, block);
                return;
            }
            BlockAction::ImageCrop => {
                self.qdoc_crop_start(rel, block);
                return;
            }
            BlockAction::ImageAlign(align) => core.set_align(&[block], align),
            BlockAction::ImageShare(share) => {
                core.checkpoint(crate::qdoc::editor::core::EditKind::Other);
                if let Some(b) = core.block_mut(block) {
                    if let BlockKind::Image {
                        share: sh, width, ..
                    } = &mut b.kind
                    {
                        *sh = share;
                        if share.is_some() {
                            *width = None;
                        }
                    }
                }
            }
        }
        self.qdoc_save(rel);
    }

    pub(crate) fn qdoc_drag_active(&self) -> bool {
        self.data.qdoc_states.values().any(|s| s.dragging.is_some())
    }

    pub(crate) fn qdoc_cancel_drag(&mut self) {
        for s in self.data.qdoc_states.values_mut() {
            s.dragging = None;
            s.drop_target = None;
        }
    }

    /// Screenshot staging for slash/drag states (OBNOTE_DEMO).
    pub fn qdoc_demo_stage(&mut self, rel: &str, stage: &str) {
        self.qdoc_ensure(rel);
        if stage == "crop" {
            // 摆态：运行时生成一张渐变 PNG 进附件（二进制不进快照
            // 推送，同示例多维表），插图片块并进入裁剪模式。
            let png = crate::image_ops::demo_png(960, 540);
            let _ = vaultfs::atomic_write(&self.core.index.root, "附件/裁剪演示.png", &png);
            self.core.index.upsert_other_file("附件/裁剪演示.png");
            let mut img_id = None;
            if let Some(core) = self
                .data
                .qdoc_states
                .get_mut(rel)
                .and_then(|s| s.core.as_mut())
            {
                let anchor = core.doc.blocks.get(1).map(|b| b.id).unwrap_or(TITLE);
                let block = image_block("附件/裁剪演示.png");
                img_id = Some(block.id);
                core.insert_after(anchor, block);
            }
            if let Some(id) = img_id {
                self.qdoc_crop_start(rel, id);
                if let Some(state) = self.data.qdoc_states.get_mut(rel) {
                    if let Some(crop) = &mut state.crop {
                        crop.ratio = Some(4. / 3.);
                        crop.rect = crate::image_ops::crop_with_ratio(crop.rect, 4. / 3., crop.nat);
                    }
                    state.scroll.set_offset(point(px(0.), px(-300.)));
                }
            }
            return;
        }
        let Some(state) = self.data.qdoc_states.get_mut(rel) else {
            return;
        };
        let Some(core) = &mut state.core else { return };
        let top: Vec<BlockId> = core.doc.blocks.iter().map(|b| b.id).collect();
        match stage {
            "slash" => {
                // Empty paragraph after the intro, slash menu open.
                let anchor = top.get(1).copied().unwrap_or(TITLE);
                let para = core.insert_paragraph_after(anchor);
                if let Some(t) = core.text_mut(para) {
                    *t = RichText::plain("/");
                }
                core.sel = Selection::caret(Pos::new(para, 1));
                state.slash = Some(SlashState {
                    block: para,
                    query: String::new(),
                    selected: 1,
                });
                state.demo_handle = Some(para);
                state.caret_rect = Some((560., 300., 24.));
            }
            "drag" => {
                if top.len() > 4 {
                    state.dragging = Some(top[3]);
                    state.drop_target = Some((top[4], true));
                    state.demo_handle = Some(top[3]);
                }
            }
            "grid" => {
                // Caret in the merged table (toolbar + cell range
                // selected), grid controls shown, scrolled to grid.
                use crate::qdoc::editor::table_ops::{CellSel, CellSelKind};
                let mut grid_id = None;
                let mut table_id = None;
                crate::qdoc::model::each_block(&core.doc.blocks, &mut |b| match &b.kind {
                    BlockKind::Grid => grid_id = Some(b.id),
                    BlockKind::Table(_) => table_id = Some(b.id),
                    _ => {}
                });
                if let Some(tid) = table_id {
                    core.select_cells(CellSel {
                        table: tid,
                        anchor: (1, 1),
                        head: (2, 2),
                        kind: CellSelKind::Range,
                    });
                }
                state.demo_handle = grid_id;
                state.scroll.set_offset(point(px(0.), px(-1050.)));
            }
            "selection" => {
                // Select text in the first long paragraph so the
                // floating toolbar shows for screenshots.
                if let Some(b) = core
                    .doc
                    .blocks
                    .iter()
                    .find(|b| b.text.text.chars().count() > 12)
                {
                    let id = b.id;
                    let len = b.text.text.len();
                    core.sel = Selection {
                        anchor: Pos::new(id, 0),
                        head: Pos::new(id, len.min(30)),
                    };
                    state.demo_handle = Some(id);
                }
            }
            "datatable" => {
                state.scroll.set_offset(point(px(0.), px(-1500.)));
            }
            "comments" => {
                // 摆态：给一段文字加评论串+回复，开面板聚焦；
                // 再插一个公式块展示排版。
                if let Some(b) = core
                    .doc
                    .blocks
                    .iter()
                    .find(|b| b.text.text.chars().count() > 12)
                    .map(|b| {
                        (
                            b.id,
                            b.text
                                .text
                                .char_indices()
                                .nth(8)
                                .map(|(i, _)| i)
                                .unwrap_or(b.text.text.len()),
                        )
                    })
                {
                    core.sel = Selection {
                        anchor: Pos::new(b.0, 0),
                        head: Pos::new(b.0, b.1),
                    };
                    if let Some(id) = core.add_comment(
                        "zhao",
                        RichText::plain("这一段的表述再确认一下，和 Quiet 的说法对齐。"),
                    ) {
                        core.reply_comment(
                            &id,
                            "Muse",
                            RichText::plain("已对照，锚点与回复都存 DocxXML。"),
                        );
                        state.comment_focus = Some(id);
                    }
                }
                let anchor = top.get(2).copied().unwrap_or(TITLE);
                core.sel = Selection::caret(Pos::new(anchor, 0));
                let _ = core.insert_equation(
                    r"\int_0^1 \frac{x^2}{\sqrt{1+x}} dx = \sum_{i=1}^{n} \alpha_i",
                );
                state.comment_panel = true;
            }
            "equation" => {
                let anchor = top.get(2).copied().unwrap_or(TITLE);
                core.sel = Selection::caret(Pos::new(anchor, 0));
                if let Some(pos) =
                    core.insert_equation(r"e^{i\pi} + 1 = 0,\quad \frac{-b \pm \sqrt{b^2-4ac}}{2a}")
                {
                    state.equation_edit = Some((
                        pos.block,
                        pos.offset,
                        r"e^{i\pi} + 1 = 0,\quad \frac{-b \pm \sqrt{b^2-4ac}}{2a}".into(),
                    ));
                    state.caret_rect = Some((520., 320., 24.));
                }
            }
            "paste" => {
                // 摆态：把一段飞书式 HTML 经真实粘贴路径贴到文首。
                let anchor = top.first().copied().unwrap_or(TITLE);
                core.sel = Selection::caret(Pos::new(anchor, 0));
                let html = "<h2>粘贴进来的标题</h2><p>从<strong>飞书</strong>复制的段落，带<a href=\"https://example.com\">链接</a>与<em>斜体</em>。</p><ul><li>第一项<ul><li>嵌套子项</li></ul></li><li>第二项</li></ul><blockquote><p>引用一句</p></blockquote><table><tr><th>列甲</th><th>列乙</th></tr><tr><td>1</td><td>2</td></tr></table><pre><code class=\"language-rust\">fn main() {}</code></pre>";
                let _ = qdoc_paste_clipboard(core, Some("粘贴进来的标题"), Some(html), None, None);
                state.scroll.set_offset(point(px(0.), px(0.)));
            }
            _ => {}
        }
    }

    /// Type text through the core's typing pipeline (pairing, smart
    /// punctuation, markdown block/inline shortcuts), as the upstream
    /// view does per character.
    fn qdoc_type(&mut self, rel: &str, text: &str) {
        // Link URL / caption / 评论 / 公式草稿 own typing.
        if let Some(st) = self.data.qdoc_states.get_mut(rel) {
            if let Some(input) = &mut st.link_input {
                input.push_str(text);
                return;
            }
            if let Some((_, cap)) = &mut st.caption_edit {
                cap.push_str(text);
                return;
            }
            if let Some(draft) = &mut st.comment_draft {
                draft.push_str(text);
                return;
            }
            if let Some((_, draft)) = &mut st.reply_draft {
                draft.push_str(text);
                return;
            }
            if let Some((_, _, draft)) = &mut st.equation_edit {
                draft.push_str(text);
                return;
            }
        }
        // Slash menu open: typed text filters instead of inserting.
        // (IME composition never reaches here — marked text is held
        // out of the document until commit, so the menu cannot open
        // or filter mid-composition.)
        if self
            .data
            .qdoc_states
            .get(rel)
            .map(|s| s.slash.is_some())
            .unwrap_or(false)
        {
            for ch in text.chars() {
                if ch == ' ' || ch == '\n' {
                    self.qdoc_slash_dismiss(rel);
                    self.qdoc_type(rel, &ch.to_string());
                    return;
                }
                if let Some(slash) = self
                    .data
                    .qdoc_states
                    .get_mut(rel)
                    .and_then(|s| s.slash.as_mut())
                {
                    slash.query.push(ch);
                    slash.selected = 0;
                }
            }
            return;
        }
        // `/` at a block start opens the menu (the slash itself is
        // inserted normally first).
        let opens_slash = text == "/"
            && self
                .data
                .qdoc_states
                .get(rel)
                .and_then(|s| s.core.as_ref())
                .map(Self::qdoc_slash_trigger)
                .unwrap_or(false);
        let slash_block = self
            .data
            .qdoc_states
            .get(rel)
            .and_then(|s| s.core.as_ref())
            .map(|c| c.sel.head.block);
        let Some(state) = self.data.qdoc_states.get_mut(rel) else {
            return;
        };
        let Some(core) = &mut state.core else { return };
        for ch in text.chars() {
            if ch == '\n' {
                core.enter();
                continue;
            }
            let t = ch.to_string();
            if core.pair_before(&t) {
                core.markdown_inline_shortcut();
                continue;
            }
            core.insert_text(&t);
            core.smart_typed(&t);
            core.calc_typed(&t);
            core.pair_typed(&t);
            if t == " " {
                let _ = core.markdown_block_shortcut() || core.markdown_divider();
            } else if t == "-" {
                core.markdown_divider();
            }
            core.markdown_inline_shortcut();
        }
        if opens_slash {
            if let (Some(state), Some(block)) = (self.data.qdoc_states.get_mut(rel), slash_block) {
                state.slash = Some(SlashState {
                    block,
                    query: String::new(),
                    selected: 0,
                });
            }
        }
        self.qdoc_save(rel);
    }

    /// Control keys for the active 富文档. Returns true when handled.
    pub fn qdoc_key(&mut self, ks: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(rel) = self.active_qdoc_rel() else {
            return false;
        };
        if self
            .data
            .qdoc_states
            .get(&rel)
            .map(|s| s.marked.is_some())
            .unwrap_or(false)
        {
            return false; // IME composition owns the keyboard
        }
        self.qdoc_ensure(&rel);
        // Crop mode owns Esc (cancel, nothing written) and Enter
        // (confirm: new attachment file, original kept).
        if self
            .data
            .qdoc_states
            .get(&rel)
            .map(|s| s.crop.is_some())
            .unwrap_or(false)
            && matches!(ks.key.as_str(), "escape" | "enter")
        {
            if ks.key == "escape" {
                self.qdoc_crop_cancel(&rel);
            } else {
                self.qdoc_crop_confirm(&rel);
            }
            cx.notify();
            return true;
        }
        // Link/caption inline inputs own Enter/Backspace.
        let inline_input = self
            .data
            .qdoc_states
            .get(&rel)
            .map(|s| {
                s.link_input.is_some()
                    || s.caption_edit.is_some()
                    || s.comment_draft.is_some()
                    || s.reply_draft.is_some()
                    || s.equation_edit.is_some()
            })
            .unwrap_or(false);
        if inline_input && matches!(ks.key.as_str(), "enter" | "backspace") {
            if ks.key == "backspace" {
                if let Some(st) = self.data.qdoc_states.get_mut(&rel) {
                    if let Some(input) = &mut st.link_input {
                        input.pop();
                    } else if let Some((_, cap)) = &mut st.caption_edit {
                        cap.pop();
                    } else if let Some(draft) = &mut st.comment_draft {
                        draft.pop();
                    } else if let Some((_, draft)) = &mut st.reply_draft {
                        draft.pop();
                    } else if let Some((_, _, draft)) = &mut st.equation_edit {
                        draft.pop();
                    }
                }
            } else if self
                .data
                .qdoc_states
                .get(&rel)
                .map(|s| s.comment_draft.is_some())
                .unwrap_or(false)
            {
                self.qdoc_comment_submit(&rel);
            } else if self
                .data
                .qdoc_states
                .get(&rel)
                .map(|s| s.reply_draft.is_some())
                .unwrap_or(false)
            {
                self.qdoc_reply_submit(&rel);
            } else if self
                .data
                .qdoc_states
                .get(&rel)
                .map(|s| s.equation_edit.is_some())
                .unwrap_or(false)
            {
                self.qdoc_equation_submit(&rel);
            } else if let Some(st) = self.data.qdoc_states.get_mut(&rel) {
                if let Some(url) = st.link_input.take() {
                    if let Some(core) = &mut st.core {
                        let url = url.trim().to_string();
                        core.apply_marks(|m| {
                            m.link = if url.is_empty() {
                                None
                            } else {
                                Some(url.clone())
                            }
                        });
                    }
                } else if let Some((bid, cap)) = st.caption_edit.take() {
                    if let Some(core) = &mut st.core {
                        core.checkpoint(crate::qdoc::editor::core::EditKind::Other);
                        if let Some(b) = core.block_mut(bid) {
                            if let BlockKind::Image { caption, .. } = &mut b.kind {
                                *caption = if cap.trim().is_empty() {
                                    None
                                } else {
                                    Some(cap)
                                };
                            }
                        }
                    }
                }
                self.qdoc_save(&rel);
            }
            cx.notify();
            return true;
        }
        // Slash menu owns navigation keys while open.
        if self
            .data
            .qdoc_states
            .get(&rel)
            .map(|s| s.slash.is_some())
            .unwrap_or(false)
        {
            match ks.key.as_str() {
                "up" | "down" => {
                    if let Some(slash) = self
                        .data
                        .qdoc_states
                        .get_mut(&rel)
                        .and_then(|s| s.slash.as_mut())
                    {
                        let n = filter_slash(&slash.query).len();
                        if n > 0 {
                            slash.selected = if ks.key == "down" {
                                (slash.selected + 1) % n
                            } else {
                                (slash.selected + n - 1) % n
                            };
                        }
                    }
                    cx.notify();
                    return true;
                }
                "enter" | "tab" => {
                    let picked = self
                        .data
                        .qdoc_states
                        .get(&rel)
                        .and_then(|s| s.slash.as_ref())
                        .and_then(|slash| {
                            filter_slash(&slash.query)
                                .get(slash.selected)
                                .map(|item| item.kind)
                        });
                    match picked {
                        Some(kind) => self.qdoc_slash_apply(&rel, kind),
                        None => self.qdoc_slash_dismiss(&rel),
                    }
                    self.reset_blink();
                    cx.notify();
                    return true;
                }
                "escape" => {
                    self.qdoc_slash_dismiss(&rel);
                    cx.notify();
                    return true;
                }
                "backspace" => {
                    let mut delete_slash = false;
                    if let Some(slash) = self
                        .data
                        .qdoc_states
                        .get_mut(&rel)
                        .and_then(|s| s.slash.as_mut())
                    {
                        if slash.query.pop().is_some() {
                            slash.selected = 0;
                        } else {
                            delete_slash = true;
                        }
                    }
                    if delete_slash {
                        if let Some(s) = self.data.qdoc_states.get_mut(&rel) {
                            s.slash = None;
                            if let Some(core) = &mut s.core {
                                core.backspace();
                            }
                        }
                        self.qdoc_save(&rel);
                    }
                    cx.notify();
                    return true;
                }
                _ => {}
            }
        }
        if ks.key == "escape"
            && self
                .data
                .qdoc_states
                .get(&rel)
                .map(|s| {
                    s.link_input.is_some()
                        || s.caption_edit.is_some()
                        || s.comment_draft.is_some()
                        || s.reply_draft.is_some()
                        || s.equation_edit.is_some()
                        || (s
                            .core
                            .as_ref()
                            .map(|c| !c.sel.is_collapsed())
                            .unwrap_or(false)
                            && !s.sel_toolbar_dismissed)
                })
                .unwrap_or(false)
        {
            if let Some(s) = self.data.qdoc_states.get_mut(&rel) {
                s.link_input = None;
                s.caption_edit = None;
                s.comment_draft = None;
                s.reply_draft = None;
                s.equation_edit = None;
                s.sel_toolbar_dismissed = true;
            }
            cx.notify();
            return true;
        }
        if ks.key == "escape"
            && self
                .data
                .qdoc_states
                .get(&rel)
                .map(|s| s.block_menu.is_some() || s.datatable_pick.is_some())
                .unwrap_or(false)
        {
            if let Some(s) = self.data.qdoc_states.get_mut(&rel) {
                s.block_menu = None;
                s.datatable_pick = None;
            }
            cx.notify();
            return true;
        }
        let secondary = ks.modifiers.control || ks.modifiers.platform;
        let shift = ks.modifiers.shift;
        let alt = ks.modifiers.alt;
        // Table cell navigation: Tab/Shift+Tab move between cells
        // (Tab in the last cell adds a row); arrows cross cell
        // edges, moving within multi-paragraph cells first.
        if !secondary && !alt && matches!(ks.key.as_str(), "tab" | "up" | "down" | "left" | "right")
        {
            let nav = self
                .data
                .qdoc_states
                .get_mut(&rel)
                .and_then(|s| s.core.as_mut())
                .and_then(|core| {
                    let (table, r, c) = core.cell_of(core.sel.head.block)?;
                    let t = core.table(table)?.clone();
                    let cells: Vec<(usize, usize)> = t.cells().map(|(r, c, _)| (r, c)).collect();
                    let idx = cells.iter().position(|&x| x == (r, c))?;
                    match ks.key.as_str() {
                        "tab" if shift => {
                            let (nr, nc) = cells[idx.saturating_sub(1)];
                            core.cell_sel = None;
                            core.caret_in_cell(table, nr, nc);
                            Some(())
                        }
                        "tab" => {
                            core.cell_sel = None;
                            if idx + 1 < cells.len() {
                                let (nr, nc) = cells[idx + 1];
                                core.caret_in_cell(table, nr, nc);
                            } else {
                                core.table_insert(table, false, t.rows.len());
                            }
                            Some(())
                        }
                        "up" | "down" => {
                            let down = ks.key == "down";
                            // Within-cell first: only cross when at
                            // the cell's first/last text block.
                            if core.cell_edge_sel(core.sel.head.block, down).is_none() {
                                return None;
                            }
                            let nr = if down {
                                r + t.rows[r][c].rowspan.max(1) as usize
                            } else {
                                r.checked_sub(1)?
                            };
                            if nr >= t.rows.len() {
                                return None;
                            }
                            core.cell_sel = None;
                            core.caret_in_cell(table, nr, c);
                            Some(())
                        }
                        "left" | "right" => {
                            let head = core.sel.head;
                            let len = core.len_of(head.block);
                            let at_edge = if ks.key == "left" {
                                head.offset == 0
                            } else {
                                head.offset >= len
                            };
                            if !at_edge || !core.sel.is_collapsed() {
                                return None;
                            }
                            let next = if ks.key == "left" {
                                idx.checked_sub(1)?
                            } else {
                                idx + 1
                            };
                            let (nr, nc) = *cells.get(next)?;
                            core.cell_sel = None;
                            core.caret_in_cell(table, nr, nc);
                            Some(())
                        }
                        _ => None,
                    }
                });
            if nav.is_some() {
                self.qdoc_save(&rel);
                self.reset_blink();
                cx.notify();
                return true;
            }
        }
        // Clipboard reads/writes for copy/cut/paste happen outside
        // the state borrow below (the stash lives on AppView).
        let clip_paste = if secondary && ks.key == "v" {
            let item = cx.read_from_clipboard();
            let text = item.as_ref().and_then(|i| i.text());
            // GPUI's platform clipboard already surfaces image
            // bytes (macOS PNG/TIFF, Windows CF_DIB→BMP/PNG,
            // Wayland image offers); format is sniffed later.
            let image = item.as_ref().and_then(|i| {
                i.entries().iter().find_map(|e| match e {
                    gpui::ClipboardEntry::Image(img) => Some(img.bytes.clone()),
                    _ => None,
                })
            });
            Some((
                text,
                crate::clipboard_html::read_html(),
                image,
                self.data.qdoc_clip_stash.clone(),
            ))
        } else {
            None
        };
        let mut clip_copy: Option<(String, Vec<Block>)> = None;
        let mut paste_image: Option<Vec<u8>> = None;
        let mut handled = true;
        {
            let Some(state) = self.data.qdoc_states.get_mut(&rel) else {
                return false;
            };
            let Some(core) = &mut state.core else {
                return false;
            };
            match ks.key.as_str() {
                "enter" if !secondary => {
                    let _ = core.markdown_enter_shortcut();
                    core.enter();
                }
                "backspace" if alt => core.delete_word_back(),
                "backspace" if secondary => core.delete_to_start(),
                "backspace" => {
                    if !core.unpair_backspace() {
                        core.backspace();
                    }
                }
                "delete" => core.delete_forward(),
                "left" if secondary => qdoc_move_word(core, false, shift),
                "right" if secondary => qdoc_move_word(core, true, shift),
                "left" => qdoc_move(core, false, shift),
                "right" => qdoc_move(core, true, shift),
                "up" => qdoc_move_unit(core, false, shift),
                "down" => qdoc_move_unit(core, true, shift),
                "home" => qdoc_move_edge(core, false, shift),
                "end" => qdoc_move_edge(core, true, shift),
                "tab" if shift => core.outdent(),
                "tab" => core.indent(),
                "z" if secondary && shift => {
                    core.redo();
                }
                "z" if secondary => {
                    core.undo();
                }
                "y" if secondary => {
                    core.redo();
                }
                "a" if secondary => core.select_all(),
                "b" if secondary => {
                    core.toggle_mark(|m| m.bold, |m, v| m.bold = v);
                }
                "i" if secondary => {
                    core.toggle_mark(|m| m.italic, |m, v| m.italic = v);
                }
                "u" if secondary => {
                    core.toggle_mark(|m| m.underline, |m, v| m.underline = v);
                }
                "c" if secondary => {
                    let text = core.selected_text();
                    if !text.is_empty() {
                        clip_copy = Some((text, core.selected_blocks_content()));
                    }
                }
                "x" if secondary => {
                    let text = core.selected_text();
                    if !text.is_empty() {
                        clip_copy = Some((text, core.selected_blocks_content()));
                        core.delete_selection();
                    }
                }
                "v" if secondary => {
                    if let Some((text, html, image, stash)) = &clip_paste {
                        if let PasteOutcome::Image(bytes) = qdoc_paste_clipboard(
                            core,
                            text.as_deref(),
                            html.as_deref(),
                            image.as_deref(),
                            stash.as_ref(),
                        ) {
                            paste_image = Some(bytes);
                        }
                    }
                }
                "escape" => core.clear_block_sel(),
                _ => handled = false,
            }
        }
        if let Some((text, blocks)) = clip_copy {
            // Text + HTML flavors for other apps; the stash keeps
            // the exact blocks for pasting back into a rich document.
            let page = crate::clip_html::html_page(&crate::clip_html::blocks_to_html(&blocks));
            if !crate::clipboard_html::write_text_html(&text, &page) {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            }
            self.data.qdoc_clip_stash = Some((text, blocks));
        }
        if let Some(bytes) = paste_image {
            // Screenshot / copied picture: store in the attachment
            // folder and insert an image block at the caret (one
            // undo step via paste_blocks).
            match self.save_pasted_image(&bytes) {
                Ok(src) => {
                    self.qdoc_insert_blocks(&rel, vec![image_block(&src)]);
                    self.core.status_msg = format!("已存入附件 {src}");
                }
                Err(e) => self.core.status_msg = e,
            }
        }
        if handled {
            self.qdoc_save(&rel);
            self.reset_blink();
            cx.notify();
        }
        handled
    }

    // --- IME routing (mirrors the canvas branch) -------------------
    // Platform ranges are UTF-16 over the caret block's plain text
    // with the marked text spliced at the caret.

    pub(crate) fn qdoc_input_active(&self) -> bool {
        !self.overlays.palette_open
            && !self.prefs.settings_open
            && self.overlays.context_menu.is_none()
            && self.overlays.confirm.is_none()
            // Embedded 多维表 inline edit owns typing (key_char).
            && !self.qbase_keyboard_active()
            && self
                .active_qdoc_rel()
                .and_then(|rel| self.data.qdoc_states.get(&rel))
                .map(|s| s.core.is_some())
                .unwrap_or(false)
    }

    fn qdoc_ime_text(&self) -> Option<(String, usize, Option<Range<usize>>)> {
        let rel = self.active_qdoc_rel()?;
        let state = self.data.qdoc_states.get(&rel)?;
        let core = state.core.as_ref()?;
        let head = core.sel.head;
        let rt = core.text_of(head.block)?;
        let mut text = rt.text.clone();
        let mut caret = head.offset.min(text.len());
        let mut marked_range = None;
        if let Some(marked) = &state.marked {
            text.insert_str(caret, marked);
            marked_range = Some(caret..caret + marked.len());
            caret += marked.len();
        }
        Some((text, caret, marked_range))
    }

    pub(crate) fn qdoc_input_text_for_range(&self, range: Range<usize>) -> Option<String> {
        let (text, _, _) = self.qdoc_ime_text()?;
        let start = utf16_to_byte(&text, range.start);
        let end = utf16_to_byte(&text, range.end);
        Some(text[start..end].to_string())
    }

    pub(crate) fn qdoc_input_selection(&self) -> Option<(Range<usize>, bool)> {
        let (text, caret, _) = self.qdoc_ime_text()?;
        let u = byte_to_utf16(&text, caret);
        Some((u..u, false))
    }

    pub(crate) fn qdoc_input_marked_range(&self) -> Option<Range<usize>> {
        let (text, _, marked) = self.qdoc_ime_text()?;
        marked.map(|m| byte_to_utf16(&text, m.start)..byte_to_utf16(&text, m.end))
    }

    pub(crate) fn qdoc_input_unmark(&mut self) {
        if let Some(rel) = self.active_qdoc_rel() {
            if let Some(state) = self.data.qdoc_states.get_mut(&rel) {
                if let Some(marked) = state.marked.take() {
                    self.qdoc_type(&rel, &marked);
                }
            }
        }
    }

    pub(crate) fn qdoc_input_commit(&mut self, _range: Option<Range<usize>>, text: &str) {
        if let Some(rel) = self.active_qdoc_rel() {
            if let Some(state) = self.data.qdoc_states.get_mut(&rel) {
                state.marked = None;
            }
            if !text.is_empty() {
                self.qdoc_type(&rel, text);
            }
        }
    }

    pub(crate) fn qdoc_input_mark(
        &mut self,
        _range: Option<Range<usize>>,
        new_text: &str,
        _sel: Option<Range<usize>>,
    ) {
        if let Some(rel) = self.active_qdoc_rel() {
            if let Some(state) = self.data.qdoc_states.get_mut(&rel) {
                state.marked = if new_text.is_empty() {
                    None
                } else {
                    Some(new_text.to_string())
                };
            }
        }
    }

    pub(crate) fn qdoc_input_caret_bounds(&self) -> Option<(f32, f32, f32, f32)> {
        let rel = self.active_qdoc_rel()?;
        let (x, y, h) = self.data.qdoc_states.get(&rel)?.caret_rect?;
        Some((x, y, 2., h.max(18.)))
    }

    pub(crate) fn qdoc_input_set_selection(&mut self, _range: Range<usize>) {}
    pub(crate) fn qdoc_input_text_len_utf16(&self) -> Option<usize> {
        self.qdoc_ime_text()
            .map(|(t, _, _)| t.encode_utf16().count())
    }
    pub(crate) fn qdoc_input_head_utf16(&self) -> Option<usize> {
        self.qdoc_ime_text()
            .map(|(t, caret, _)| byte_to_utf16(&t, caret))
    }

    // --- rendering --------------------------------------------------

    pub fn render_qdoc_view(
        &mut self,
        rel: &str,
        rect: (f32, f32, f32, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.qdoc_ensure(rel);
        let t = self.theme();
        let rel_owned = rel.to_string();
        let Some(state) = self.data.qdoc_states.get(rel) else {
            return div().into_any_element();
        };
        if state.core.is_none() {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .px(px(32.))
                .text_size(px(13.5))
                .text_color(c(t.text_muted))
                .child(
                    state
                        .error
                        .clone()
                        .unwrap_or_else(|| "无法打开富文档".into()),
                )
                .into_any_element();
        }
        let core = state.core.as_ref().unwrap();
        let doc = core.doc.clone();
        let marked = state.marked.clone();
        let slash = state.slash.clone();
        let block_menu = state.block_menu.clone();
        let caret_rect = state.caret_rect;
        let width = (rect.2 - 144.).clamp(320., QDOC_PAGE_W);
        let (sel_lo, sel_hi) = core.ordered();
        let units = core.units();
        let unit_idx: HashMap<BlockId, usize> =
            units.iter().enumerate().map(|(i, u)| (u.id, i)).collect();

        let mut rows = Vec::new();
        collect_rows(&doc.blocks, 0, false, false, &mut rows);

        // Outline jump: scroll the pending block into view using
        // last render's layout bounds (window coords -> content y).
        if let Some(state) = self.data.qdoc_states.get_mut(rel) {
            if let Some(target) = state.pending_jump.take() {
                if let Some(layout) = state.layouts.get(&target) {
                    let y = f32::from(layout.bounds.borrow().origin.y);
                    let cur = -f32::from(state.scroll.offset().y);
                    let content_y = y - rect.1 + cur;
                    state
                        .scroll
                        .set_offset(point(px(0.), px(-(content_y - 48.).max(0.))));
                }
            }
        }
        let scroll_handle = self
            .data
            .qdoc_states
            .get(rel)
            .map(|s| s.scroll.clone())
            .unwrap_or_default();
        let mut col = div()
            .id(SharedString::from(format!("qdoc-scroll-{rel}")))
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .track_scroll(&scroll_handle)
            .flex()
            .flex_col()
            .items_center()
            .py(px(40.));
        // Left gutter (48px) hosts the hover +/grip handles.
        let mut page = div().w(px(width + 48.)).pl(px(48.)).flex().flex_col();

        // Properties panel (same component as .md; writes go to
        // <properties> via write_qdoc_property).
        page = page.child(self.render_properties_panel(rel, cx));
        // Title (editable, TITLE unit).
        page = page.child(self.qdoc_text_row(
            &rel_owned,
            TITLE,
            &doc.title,
            QDOC_TITLE_SIZE,
            QDOC_TITLE_LH,
            true,
            &marked,
            sel_lo,
            sel_hi,
            &unit_idx,
            width,
            window,
            cx,
        ));
        page = page.child(div().h(px(24.)));

        // Drop line placement: "after" a block with visible children
        // means after its whole subtree, so the line goes under the
        // subtree's last row, not under the parent row.
        let drop_line: Option<(BlockId, bool)> = self
            .data
            .qdoc_states
            .get(rel)
            .and_then(|s| s.drop_target.map(|t| (s.dragging, t)))
            .and_then(|(dragging, (target, after))| {
                if dragging == Some(target) {
                    return None;
                }
                if !after {
                    return Some((target, false));
                }
                let idx = rows.iter().position(|r| r.block.id == target)?;
                let depth = rows[idx].depth;
                let mut last = target;
                for r in &rows[idx + 1..] {
                    if r.depth <= depth {
                        break;
                    }
                    last = r.block.id;
                }
                Some((last, true))
            });
        let mut ordered_n = 0usize;
        for row in &rows {
            let b = row.block;
            if matches!(b.kind, BlockKind::Ordered { .. }) {
                ordered_n += 1;
            } else {
                ordered_n = 0;
            }
            page = page.child(self.qdoc_block_row(
                &rel_owned, row, ordered_n, &marked, sel_lo, sel_hi, &unit_idx, width, drop_line,
                window, cx,
            ));
        }
        // Click below the last block: caret to a trailing paragraph.
        let rel_tail = rel_owned.clone();
        page = page.child(
            div()
                .id(SharedString::from(format!("qdoc-tail-{rel}")))
                .h(px(120.))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                        if let Some(s) = this.data.qdoc_states.get_mut(&rel_tail) {
                            if let Some(core) = &mut s.core {
                                core.trailing_line();
                            }
                        }
                        this.qdoc_save(&rel_tail);
                        cx.notify();
                    }),
                ),
        );
        col = col.child(page);
        // Outer relative wrapper: slash/block menus overlay here,
        // anchored in window coords minus the leaf rect origin.
        let rel_close = rel_owned.clone();
        let rel_move_outer = rel_owned.clone();
        let rel_up_outer = rel_owned.clone();
        let mut outer = div()
            .id(SharedString::from(format!("qdoc-outer-{rel}")))
            .relative()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    // Click outside menus closes them (menu panels
                    // occlude + stop propagation). Slash dismissal
                    // restores the typed query.
                    let had_menu = this
                        .data
                        .qdoc_states
                        .get(&rel_close)
                        .map(|s| {
                            s.block_menu.is_some()
                                || s.slash.is_some()
                                || s.datatable_pick.is_some()
                        })
                        .unwrap_or(false);
                    if had_menu {
                        this.qdoc_slash_dismiss(&rel_close);
                        if let Some(s) = this.data.qdoc_states.get_mut(&rel_close) {
                            s.block_menu = None;
                            s.datatable_pick = None;
                        }
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                // Divider / column-width drags: live-update ratios
                // or widths (checkpoint taken at drag start).
                if event.pressed_button != Some(MouseButton::Left) {
                    return;
                }
                let drag = this
                    .data
                    .qdoc_states
                    .get(&rel_move_outer)
                    .and_then(|s| s.resize_drag.clone());
                let Some(drag) = drag else { return };
                let x = f32::from(event.position.x);
                let y = f32::from(event.position.y);
                if let ResizeDrag::Crop {
                    corner,
                    start,
                    start_rect,
                } = &drag
                {
                    if let Some(s) = this.data.qdoc_states.get_mut(&rel_move_outer) {
                        if let Some(crop) = &mut s.crop {
                            let b = *crop.bounds.borrow();
                            let (bw, bh) = (f32::from(b.size.width), f32::from(b.size.height));
                            if bw > 1. && bh > 1. {
                                crop.rect = match corner {
                                    Some(corner) => crate::image_ops::crop_drag_corner(
                                        *start_rect,
                                        *corner,
                                        (
                                            (x - f32::from(b.origin.x)) / bw,
                                            (y - f32::from(b.origin.y)) / bh,
                                        ),
                                        crop.ratio,
                                        crop.nat,
                                    ),
                                    None => crate::image_ops::crop_move(
                                        *start_rect,
                                        (x - start.0) / bw,
                                        (y - start.1) / bh,
                                    ),
                                };
                            }
                        }
                    }
                    cx.notify();
                    return;
                }
                if let Some(s) = this.data.qdoc_states.get_mut(&rel_move_outer) {
                    if let Some(core) = &mut s.core {
                        match &drag {
                            ResizeDrag::Columns {
                                grid,
                                index,
                                start_x,
                                ratios,
                                total_w,
                            } => {
                                let delta = (x - start_x) / total_w.max(1.);
                                let mut next = ratios.clone();
                                let pair = ratios[*index] + ratios[index + 1];
                                let left = (ratios[*index] + delta).clamp(0.08, pair - 0.08);
                                next[*index] = left;
                                next[index + 1] = pair - left;
                                core.grid_set_ratios_live(*grid, &next);
                            }
                            ResizeDrag::TableCol {
                                table,
                                col,
                                start_x,
                                widths,
                            } => {
                                let mut next = widths.clone();
                                next[*col] =
                                    (widths[*col] + (x - start_x)).max(model::Table::MIN_WIDTH);
                                core.table_set_width_live(*table, next);
                            }
                            ResizeDrag::Image {
                                block,
                                start_x,
                                start_w,
                                max_w,
                            } => {
                                let w = (start_w + (x - start_x)).clamp(40., *max_w);
                                if let Some(b) = core.block_mut(*block) {
                                    if let BlockKind::Image { width, share, .. } = &mut b.kind {
                                        *width = Some(w);
                                        *share = None;
                                    }
                                }
                            }
                            ResizeDrag::Crop { .. } => {}
                        }
                    }
                }
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseUpEvent, _, cx| {
                    // Drag ended (dropped or released outside): clear
                    // transient drag state. on_drop commits first.
                    if this.qdoc_drag_active() {
                        this.qdoc_cancel_drag();
                        cx.notify();
                    }
                    let resized = this
                        .data
                        .qdoc_states
                        .get_mut(&rel_up_outer)
                        .map(|s| {
                            s.cell_anchor = None;
                            s.resize_drag.take().is_some()
                        })
                        .unwrap_or(false);
                    if resized {
                        this.qdoc_save(&rel_up_outer);
                        cx.notify();
                    }
                }),
            )
            .child(col);
        if let Some(slash) = &slash {
            let (cx0, cy0) = caret_rect
                .map(|(x, y, h)| (x - rect.0, y - rect.1 + h + 4.))
                .unwrap_or((80., 120.));
            outer = outer.child(self.qdoc_slash_menu(&rel_owned, slash, cx0, cy0, cx));
        }
        if let Some(menu) = &block_menu {
            outer = outer.child(self.qdoc_block_menu(
                &rel_owned,
                menu,
                menu.x - rect.0,
                menu.y - rect.1,
                cx,
            ));
        }
        if self
            .data
            .qdoc_states
            .get(rel)
            .map(|s| s.datatable_pick.is_some())
            .unwrap_or(false)
        {
            let (px0, py0) = caret_rect
                .map(|(x, y, h)| (x - rect.0, y - rect.1 + h + 4.))
                .unwrap_or((80., 120.));
            outer = outer.child(self.qdoc_datatable_picker(&rel_owned, px0, py0, cx));
        }
        if self
            .data
            .qdoc_states
            .get(rel)
            .map(|s| s.comment_panel)
            .unwrap_or(false)
        {
            outer = outer.child(self.qdoc_comment_panel(&rel_owned, cx));
        }
        if self
            .data
            .qdoc_states
            .get(rel)
            .map(|s| s.equation_edit.is_some())
            .unwrap_or(false)
        {
            let (ex, ey) = caret_rect
                .map(|(x, y, h)| (x - rect.0, y - rect.1 + h + 6.))
                .unwrap_or((120., 140.));
            outer = outer.child(self.qdoc_equation_editor(&rel_owned, ex, ey, cx));
        }
        // Register the platform text-input handler while this 富文档
        // is the focused leaf's active tab — exactly like the .md
        // editor and Canvas card editing do. Without this the OS
        // never delivers insertText/marked text to the
        // EntityInputHandler, so plain typing, `/` and IME commit
        // silently do nothing (control keys still arrive via
        // on_key_down → qdoc_key, which masked the bug in staged
        // screenshots). Regression guard:
        // qdoc_view_registers_platform_input_handler below.
        if self.active_qdoc_rel().as_deref() == Some(rel) {
            let focus = self.core.focus.clone();
            let entity = cx.entity();
            outer = outer.child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
                    },
                )
                .absolute()
                .inset_0(),
            );
        }
        outer.into_any_element()
    }

    /// Floating selection toolbar (Quiet-style): marks, link,
    /// text/background colors. Shows while a non-empty selection
    /// exists and wasn't Esc-dismissed.
    fn qdoc_selection_toolbar(
        &mut self,
        rel: &str,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let link_input = self
            .data
            .qdoc_states
            .get(rel)
            .and_then(|s| s.link_input.clone());
        let mut bar = div()
            .id(SharedString::from(format!("qdoc-sel-toolbar-{rel}")))
            .absolute()
            .left(px(x))
            .top(px(y))
            .occlude()
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(6.))
            .py(px(4.))
            .rounded(px(8.))
            .border_1()
            .border_color(c(t.modal_border))
            .bg(c(t.modal_bg))
            .shadow_lg()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
            );
        if let Some(url) = link_input {
            return bar
                .child(icon("link", 14., c(t.text_muted)))
                .child(
                    div()
                        .min_w(px(220.))
                        .text_size(px(13.))
                        .text_color(c(t.text))
                        .child(if url.is_empty() {
                            "粘贴或输入链接，Enter 确认".to_string()
                        } else {
                            format!("{url}▏")
                        }),
                )
                .into_any_element();
        }
        // (label, icon, action id)
        let buttons: [(&str, &str); 8] = [
            ("加粗", "bold"),
            ("斜体", "italic"),
            ("下划线", "underline"),
            ("删除线", "strikethrough"),
            ("行内代码", "code"),
            ("链接", "link"),
            ("清除格式", "eraser"),
            ("评论", "message-square"),
        ];
        for (i, (label, ic)) in buttons.iter().enumerate() {
            let rel_b = rel.to_string();
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("qdoc-sel-btn-{i}")))
                    .w(px(28.))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .hover(|st| st.bg(c(t.bg_hover)))
                    .child(icon(ic, 15., c(t.text)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if i == 5 {
                            if let Some(st) = this.data.qdoc_states.get_mut(&rel_b) {
                                st.link_input = Some(String::new());
                            }
                            cx.notify();
                            return;
                        }
                        if i == 7 {
                            this.qdoc_comment_start(&rel_b);
                            cx.notify();
                            return;
                        }
                        if let Some(core) = this
                            .data
                            .qdoc_states
                            .get_mut(&rel_b)
                            .and_then(|st| st.core.as_mut())
                        {
                            match i {
                                0 => core.toggle_mark(|m| m.bold, |m, v| m.bold = v),
                                1 => core.toggle_mark(|m| m.italic, |m, v| m.italic = v),
                                2 => core.toggle_mark(|m| m.underline, |m, v| m.underline = v),
                                3 => core.toggle_mark(|m| m.strike, |m, v| m.strike = v),
                                4 => core.toggle_mark(|m| m.code, |m, v| m.code = v),
                                _ => core.apply_marks(|m| {
                                    m.bold = false;
                                    m.italic = false;
                                    m.underline = false;
                                    m.strike = false;
                                    m.code = false;
                                    m.link = None;
                                    m.text_color = None;
                                    m.bg_color = None;
                                }),
                            }
                        }
                        this.qdoc_save(&rel_b);
                        cx.notify();
                    })),
            );
            let _ = label;
        }
        bar = bar.child(div().w(px(1.)).h(px(18.)).mx(px(3.)).bg(c(t.border)));
        // Text color + background color swatches.
        for (name, hex) in [
            ("red", 0xe5534bu32),
            ("orange", 0xdb6d28),
            ("green", 0x3fb950),
            ("blue", 0x2f81f7),
            ("purple", 0xa882ff),
        ] {
            let rel_c = rel.to_string();
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("qdoc-sel-color-{name}")))
                    .w(px(18.))
                    .h(px(18.))
                    .rounded_full()
                    .cursor_pointer()
                    .bg(rgb(hex))
                    .border_1()
                    .border_color(c(t.border))
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                        cx.stop_propagation();
                        let background = event.modifiers().shift;
                        if let Some(core) = this
                            .data
                            .qdoc_states
                            .get_mut(&rel_c)
                            .and_then(|st| st.core.as_mut())
                        {
                            let name = name.to_string();
                            core.apply_marks(|m| {
                                if background {
                                    m.bg_color = Some(ColorName(format!("light-{name}")));
                                } else {
                                    m.text_color = Some(ColorName(name.clone()));
                                }
                            });
                        }
                        this.qdoc_save(&rel_c);
                        cx.notify();
                    })),
            );
        }
        bar = bar.child(
            div()
                .text_size(px(10.5))
                .text_color(c(t.text_faint))
                .child("Shift+色=底色"),
        );
        bar.into_any_element()
    }

    fn qdoc_slash_menu(
        &mut self,
        rel: &str,
        slash: &SlashState,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let items = filter_slash(&slash.query);
        let mut menu = div()
            .id(SharedString::from(format!("qdoc-slash-{rel}")))
            .absolute()
            .left(px(x.max(8.)))
            .top(px(y.max(8.)))
            .w(px(300.))
            .max_h(px(472.))
            .overflow_y_scroll()
            .occlude()
            .rounded(px(10.))
            .border_1()
            .border_color(c(t.modal_border))
            .bg(c(t.modal_bg))
            .shadow_lg()
            .p(px(4.))
            .flex()
            .flex_col()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
            );
        if items.is_empty() {
            menu = menu.child(
                div()
                    .px(px(10.))
                    .py(px(8.))
                    .text_size(px(13.))
                    .text_color(c(t.text_muted))
                    .child("无匹配块类型"),
            );
        }
        let mut last_group = "";
        for (i, item) in items.iter().enumerate() {
            // Quiet-style group headers (only unfiltered).
            if slash.query.is_empty() {
                let group = match item.kind {
                    SlashKind::Table | SlashKind::DataTable | SlashKind::Columns => "数据与布局",
                    SlashKind::Code | SlashKind::Divider => "高级",
                    _ => "基本",
                };
                if group != last_group {
                    last_group = group;
                    menu = menu.child(
                        div()
                            .px(px(10.))
                            .pt(px(8.))
                            .pb(px(3.))
                            .text_size(px(11.))
                            .text_color(c(t.text_faint))
                            .child(group),
                    );
                }
            }
            let rel_item = rel.to_string();
            let kind = item.kind;
            let selected = i == slash.selected;
            menu = menu.child(
                div()
                    .id(SharedString::from(format!("qdoc-slash-item-{i}")))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(c(t.bg_hover)))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .child(
                        div()
                            .w(px(36.))
                            .h(px(36.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(c(t.border))
                            .bg(c(t.bg_secondary))
                            .child(icon(item.icon, 15., c(t.text_muted))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .text_color(c(t.text))
                                    .child(item.label),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(c(t.text_faint))
                                    .child(item.hint),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.qdoc_slash_apply(&rel_item, kind);
                        this.reset_blink();
                        cx.notify();
                    })),
            );
        }
        menu.into_any_element()
    }

    /// 多维表 picker: existing .sqlite files in the vault, or a
    /// new one beside the document.
    fn qdoc_datatable_picker(
        &mut self,
        rel: &str,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let mut panel = div()
            .id(SharedString::from(format!("qdoc-datatable-pick-{rel}")))
            .absolute()
            .left(px(x.max(8.)))
            .top(px(y.max(8.)))
            .w(px(300.))
            .max_h(px(360.))
            .overflow_y_scroll()
            .occlude()
            .rounded(px(10.))
            .border_1()
            .border_color(c(t.modal_border))
            .bg(c(t.modal_bg))
            .shadow_lg()
            .p(px(4.))
            .flex()
            .flex_col()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
            )
            .child(
                div()
                    .px(px(8.))
                    .py(px(4.))
                    .text_size(px(11.))
                    .text_color(c(t.text_faint))
                    .child("嵌入多维表"),
            );
        let rel_new = rel.to_string();
        panel = panel.child(
            div()
                .id(SharedString::from("qdoc-datatable-pick-new"))
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(8.))
                .py(px(6.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(c(t.bg_hover)))
                .child(icon("plus", 14., c(t.text_muted)))
                .child(
                    div()
                        .text_size(px(13.5))
                        .text_color(c(t.text))
                        .child("新建多维表（文档同文件夹）"),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.qdoc_datatable_pick_new(&rel_new);
                    this.reset_blink();
                    cx.notify();
                })),
        );
        let existing: Vec<String> = self.core.index.qbases.iter().cloned().collect();
        if existing.is_empty() {
            panel = panel.child(
                div()
                    .px(px(8.))
                    .py(px(6.))
                    .text_size(px(12.5))
                    .text_color(c(t.text_faint))
                    .child("库里还没有多维表文件"),
            );
        }
        for src in existing {
            let rel_item = rel.to_string();
            let src_item = src.clone();
            panel = panel.child(
                div()
                    .id(SharedString::from(format!("qdoc-datatable-pick-{src}")))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .child(icon("database", 14., c(t.text_muted)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .text_size(px(13.5))
                            .text_color(c(t.text))
                            .child(src.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.qdoc_insert_datatable(&rel_item, src_item.clone());
                        this.reset_blink();
                        cx.notify();
                    })),
            );
        }
        panel.into_any_element()
    }

    fn qdoc_block_menu(
        &mut self,
        rel: &str,
        menu: &BlockMenuState,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let block = menu.block;
        let mut panel = div()
            .id(SharedString::from(format!("qdoc-block-menu-{rel}")))
            .absolute()
            .left(px(x.max(8.)))
            .top(px(y.max(8.)))
            .w(px(208.))
            .max_h(px(430.))
            .overflow_y_scroll()
            .occlude()
            .rounded(px(10.))
            .border_1()
            .border_color(c(t.modal_border))
            .bg(c(t.modal_bg))
            .shadow_lg()
            .p(px(4.))
            .flex()
            .flex_col()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
            );
        let add = |panel: gpui::Stateful<gpui::Div>,
                   label: &str,
                   ic: &str,
                   danger: bool,
                   action: BlockAction,
                   cx: &mut Context<Self>| {
            let rel_item = rel.to_string();
            panel.child(
                div()
                    .id(SharedString::from(format!(
                        "qdoc-block-menu-{}-{label}",
                        block.0
                    )))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .text_size(px(13.))
                    .text_color(c(if danger { 0xe5534b } else { t.text }))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .child(icon(
                        ic,
                        14.,
                        c(if danger { 0xe5534b } else { t.text_muted }),
                    ))
                    .child(label.to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.qdoc_block_action(&rel_item, block, action.clone());
                        this.reset_blink();
                        cx.notify();
                    })),
            )
        };
        panel = add(
            panel,
            "在下方插入",
            "plus",
            false,
            BlockAction::InsertBelow,
            cx,
        );
        panel = add(panel, "复制块", "copy", false, BlockAction::Duplicate, cx);
        panel = add(panel, "上移", "arrow-up", false, BlockAction::MoveUp, cx);
        panel = add(
            panel,
            "下移",
            "arrow-down",
            false,
            BlockAction::MoveDown,
            cx,
        );
        // DataTable blocks: open the full leaf, switch table/view.
        let datatable = self
            .data
            .qdoc_states
            .get(rel)
            .and_then(|s| s.core.as_ref())
            .and_then(|core| core.kind_of(block).cloned())
            .and_then(|k| match k {
                BlockKind::DataTable(tref) => Some(tref),
                _ => None,
            });
        if let Some(tref) = datatable {
            panel = panel.child(div().h(px(1.)).my(px(4.)).bg(c(t.border)));
            panel = add(
                panel,
                "打开完整多维表",
                "database",
                false,
                BlockAction::DataTableOpen,
                cx,
            );
            if let Some(src) =
                crate::qbase_ui::resolve_qbase_src(&self.core.index.root, rel, &tref.src)
            {
                let tables = self.qbase_table_views(&src);
                let current_table = tref
                    .table
                    .clone()
                    .or_else(|| tables.first().map(|(n, _)| n.clone()));
                if tables.len() > 1 {
                    panel = panel.child(
                        div()
                            .px(px(8.))
                            .py(px(2.))
                            .text_size(px(11.))
                            .text_color(c(t.text_faint))
                            .child("切换表"),
                    );
                    for (name, _) in &tables {
                        let mark = if Some(name) == current_table.as_ref() {
                            "✓ "
                        } else {
                            ""
                        };
                        panel = add(
                            panel,
                            &format!("{mark}{name}"),
                            "table",
                            false,
                            BlockAction::DataTableSetTable(name.clone()),
                            cx,
                        );
                    }
                }
                let views: Vec<String> = tables
                    .iter()
                    .find(|(n, _)| Some(n) == current_table.as_ref())
                    .map(|(_, v)| v.clone())
                    .unwrap_or_default();
                if views.len() > 1 {
                    panel = panel.child(
                        div()
                            .px(px(8.))
                            .py(px(2.))
                            .text_size(px(11.))
                            .text_color(c(t.text_faint))
                            .child("切换视图"),
                    );
                    let current_view = tref.view.clone().or_else(|| views.first().cloned());
                    for name in &views {
                        let mark = if Some(name) == current_view.as_ref() {
                            "✓ "
                        } else {
                            ""
                        };
                        panel = add(
                            panel,
                            &format!("{mark}{name}"),
                            "layout-grid",
                            false,
                            BlockAction::DataTableSetView(name.clone()),
                            cx,
                        );
                    }
                }
            }
        }
        panel = panel.child(div().h(px(1.)).my(px(4.)).bg(c(t.border)));
        panel = panel.child(
            div()
                .px(px(8.))
                .py(px(2.))
                .text_size(px(11.))
                .text_color(c(t.text_faint))
                .child("转换为"),
        );
        for item in SLASH_ITEMS
            .iter()
            .filter(|i| slash_block_kind(i.kind).is_some())
        {
            panel = add(
                panel,
                item.label,
                item.icon,
                false,
                BlockAction::Convert(item.kind),
                cx,
            );
        }
        // Block background color swatches.
        panel = panel.child(div().h(px(1.)).my(px(4.)).bg(c(t.border)));
        panel = panel.child(
            div()
                .px(px(8.))
                .py(px(2.))
                .text_size(px(11.))
                .text_color(c(t.text_faint))
                .child("块背景色"),
        );
        let mut swatches = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .py(px(4.));
        for (name, hex) in [
            (None, 0x000000u32),
            (Some("light-red"), 0xe5534b),
            (Some("light-yellow"), 0xd29922),
            (Some("light-green"), 0x3fb950),
            (Some("light-blue"), 0x2f81f7),
            (Some("light-purple"), 0xa882ff),
            (Some("light-gray"), 0x8b949e),
        ] {
            let rel_c = rel.to_string();
            swatches = swatches.child(
                div()
                    .id(SharedString::from(format!(
                        "qdoc-block-bg-{}-{}",
                        block.0,
                        name.unwrap_or("none")
                    )))
                    .w(px(20.))
                    .h(px(20.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .border_1()
                    .border_color(c(t.border))
                    .when(name.is_some(), |d| d.bg(rgb(hex).opacity(0.35)))
                    .when(name.is_none(), |d| {
                        d.flex().items_center().justify_center().child(icon(
                            "x",
                            11.,
                            c(t.text_faint),
                        ))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.qdoc_block_action(
                            &rel_c,
                            block,
                            BlockAction::SetBg(name.map(|n| n.to_string())),
                        );
                        cx.notify();
                    })),
            );
        }
        panel = panel.child(swatches);
        // Image alignment / width share.
        let is_image = matches!(
            self.data
                .qdoc_states
                .get(rel)
                .and_then(|s| s.core.as_ref())
                .and_then(|core| core.kind_of(block)),
            Some(BlockKind::Image { .. })
        );
        if is_image {
            panel = panel.child(div().h(px(1.)).my(px(4.)).bg(c(t.border)));
            panel = panel.child(
                div()
                    .px(px(8.))
                    .py(px(2.))
                    .text_size(px(11.))
                    .text_color(c(t.text_faint))
                    .child("图片对齐 / 宽度"),
            );
            panel = add(
                panel,
                "左对齐",
                "align-left",
                false,
                BlockAction::ImageAlign(Align::Left),
                cx,
            );
            panel = add(
                panel,
                "居中",
                "align-center",
                false,
                BlockAction::ImageAlign(Align::Center),
                cx,
            );
            panel = add(
                panel,
                "右对齐",
                "align-right",
                false,
                BlockAction::ImageAlign(Align::Right),
                cx,
            );
            for (label, share) in [
                ("宽度 25%", 0.25f32),
                ("宽度 50%", 0.5),
                ("宽度 75%", 0.75),
                ("满宽", 1.0),
            ] {
                panel = add(
                    panel,
                    label,
                    "image",
                    false,
                    BlockAction::ImageShare(Some(share)),
                    cx,
                );
            }
            panel = add(
                panel,
                "裁剪图片",
                "scissors",
                false,
                BlockAction::ImageCrop,
                cx,
            );
        }
        panel = panel.child(div().h(px(1.)).my(px(4.)).bg(c(t.border)));
        panel = add(
            panel,
            "评论",
            "message-square",
            false,
            BlockAction::Comment,
            cx,
        );
        panel = add(panel, "删除块", "trash", true, BlockAction::Delete, cx);
        panel.into_any_element()
    }

    /// Image block: vault-local render (remote stays a placeholder,
    /// never fetched), alignment/width share, right-edge resize,
    /// caption edit, DocxXML `crop` attribute display, and crop
    /// mode (drag rect/corners, ratio presets, confirm writes a
    /// new attachment — see qdoc_crop_confirm).
    #[allow(clippy::too_many_arguments)]
    fn qdoc_image_block(
        &mut self,
        rel: &str,
        b: &Block,
        inner_w: f32,
        group: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let bid = b.id;
        let BlockKind::Image {
            src,
            caption,
            width: img_w,
            share,
            crop: crop_attr,
            ..
        } = &b.kind
        else {
            return div().into_any_element();
        };
        let (src, caption, img_w, share, crop_attr) =
            (src.clone(), caption.clone(), *img_w, *share, *crop_attr);
        let Some(path) = resolve_qdoc_image(&self.core.index.root, rel, &src) else {
            let label = caption.clone().unwrap_or_else(|| src.clone());
            let detail = if crate::schema_ui::is_remote_src(&src) {
                format!("图片（远程，未加载）· {label}")
            } else {
                format!("图片 · {label}")
            };
            return qdoc_placeholder(&t, "image", &detail);
        };
        let crop_state = self
            .data
            .qdoc_states
            .get(rel)
            .and_then(|s| s.crop.clone())
            .filter(|cs| cs.block == bid);
        let display_w = share
            .map(|sh| (inner_w * sh.clamp(0.05, 1.)).max(40.))
            .or_else(|| img_w.map(|w| w.clamp(40., inner_w.max(40.))));
        let align = b.align;
        let mut col = div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .when(align == Align::Center, |d| d.items_center())
            .when(align == Align::Right, |d| d.items_end());
        let rel_img = rel.to_string();
        let mut holder = div()
            .id(SharedString::from(format!("qdoc-img-{}-{}", rel, bid.0)))
            .relative()
            .group(group.clone());

        if let Some(cs) = &crop_state {
            // Crop mode: explicit geometry so the overlay math is
            // exact; full image shown, rect = visible part.
            let (nw, nh) = (cs.nat.0.max(1) as f32, cs.nat.1.max(1) as f32);
            let w = display_w.unwrap_or_else(|| nw.min(inner_w.max(40.)));
            let h = w * nh / nw;
            let rect = cs.rect;
            let (rx, ry) = (rect[0] * w, rect[1] * h);
            let (rw, rh) = ((rect[2] - rect[0]) * w, (rect[3] - rect[1]) * h);
            holder = holder.w(px(w)).h(px(h)).flex_none();
            holder = holder.child(img(path).w(px(w)).h(px(h)).rounded(px(8.)));
            // Bounds recorder for drag fraction math.
            let bounds_rc = cs.bounds.clone();
            holder = holder.child(
                canvas(
                    move |bounds, _, _cx: &mut gpui::App| {
                        *bounds_rc.borrow_mut() = bounds;
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
            // Dim outside the rect (four panes).
            let dim = gpui::rgba(0x00000088);
            for (x, y, pw, ph) in [
                (0., 0., w, ry),
                (0., ry + rh, w, h - ry - rh),
                (0., ry, rx, rh),
                (rx + rw, ry, w - rx - rw, rh),
            ] {
                if pw > 0. && ph > 0. {
                    holder = holder.child(
                        div()
                            .absolute()
                            .left(px(x))
                            .top(px(y))
                            .w(px(pw))
                            .h(px(ph))
                            .bg(dim),
                    );
                }
            }
            // Rect frame: drag inside moves the whole rect.
            let rel_move = rel.to_string();
            holder = holder.child(
                div()
                    .id(SharedString::from(format!(
                        "qdoc-crop-rect-{}-{}",
                        rel, bid.0
                    )))
                    .absolute()
                    .left(px(rx))
                    .top(px(ry))
                    .w(px(rw))
                    .h(px(rh))
                    .border_2()
                    .border_color(c(t.accent))
                    .cursor_move()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if let Some(st) = this.data.qdoc_states.get_mut(&rel_move) {
                                if let Some(crop) = &st.crop {
                                    st.resize_drag = Some(ResizeDrag::Crop {
                                        corner: None,
                                        start: (
                                            f32::from(event.position.x),
                                            f32::from(event.position.y),
                                        ),
                                        start_rect: crop.rect,
                                    });
                                }
                            }
                            cx.notify();
                        }),
                    ),
            );
            // Corner handles.
            for (corner, hx, hy) in [
                (0usize, rx, ry),
                (1, rx + rw, ry),
                (2, rx + rw, ry + rh),
                (3, rx, ry + rh),
            ] {
                let rel_corner = rel.to_string();
                holder = holder.child(
                    div()
                        .id(SharedString::from(format!(
                            "qdoc-crop-handle-{}-{}-{}",
                            rel, bid.0, corner
                        )))
                        .absolute()
                        .left(px(hx - 7.))
                        .top(px(hy - 7.))
                        .w(px(14.))
                        .h(px(14.))
                        .rounded(px(3.))
                        .bg(c(t.accent))
                        .border_2()
                        .border_color(gpui::white())
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                if let Some(st) = this.data.qdoc_states.get_mut(&rel_corner) {
                                    if let Some(crop) = &st.crop {
                                        st.resize_drag = Some(ResizeDrag::Crop {
                                            corner: Some(corner),
                                            start: (
                                                f32::from(event.position.x),
                                                f32::from(event.position.y),
                                            ),
                                            start_rect: crop.rect,
                                        });
                                    }
                                }
                                cx.notify();
                            }),
                        ),
                );
            }
            col = col.child(holder);
            // Toolbar: ratio presets + confirm/cancel.
            let mut bar = div()
                .flex()
                .items_center()
                .gap(px(4.))
                .px(px(6.))
                .py(px(4.))
                .rounded(px(8.))
                .border_1()
                .border_color(c(t.modal_border))
                .bg(c(t.modal_bg))
                .shadow_md();
            for (label, ratio) in [
                ("自由", None),
                ("1:1", Some(1.)),
                ("4:3", Some(4. / 3.)),
                ("16:9", Some(16. / 9.)),
            ] {
                let selected = cs.ratio == ratio;
                let rel_ratio = rel.to_string();
                bar = bar.child(
                    div()
                        .id(SharedString::from(format!(
                            "qdoc-crop-ratio-{}-{}-{}",
                            rel, bid.0, label
                        )))
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(5.))
                        .text_size(px(12.5))
                        .cursor_pointer()
                        .when(selected, |d| {
                            d.bg(c(t.accent_deep)).text_color(gpui::white())
                        })
                        .when(!selected, |d| {
                            d.text_color(c(t.text_muted))
                                .hover(|st| st.bg(c(t.bg_hover)))
                        })
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(st) = this.data.qdoc_states.get_mut(&rel_ratio) {
                                if let Some(crop) = &mut st.crop {
                                    crop.ratio = ratio;
                                    if let Some(r) = ratio {
                                        crop.rect = crate::image_ops::crop_with_ratio(
                                            crop.rect, r, crop.nat,
                                        );
                                    }
                                }
                            }
                            cx.notify();
                        })),
                );
            }
            let px_w = ((rect[2] - rect[0]) * nw).round() as u32;
            let px_h = ((rect[3] - rect[1]) * nh).round() as u32;
            bar = bar.child(
                div()
                    .px(px(4.))
                    .text_size(px(12.))
                    .text_color(c(t.text_faint))
                    .child(format!("{px_w}×{px_h}")),
            );
            let rel_ok = rel.to_string();
            bar = bar.child(
                div()
                    .id(SharedString::from(format!(
                        "qdoc-crop-confirm-{}-{}",
                        rel, bid.0
                    )))
                    .px(px(10.))
                    .py(px(3.))
                    .rounded(px(5.))
                    .bg(c(t.accent_deep))
                    .text_size(px(12.5))
                    .text_color(gpui::white())
                    .cursor_pointer()
                    .child("确认裁剪")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.qdoc_crop_confirm(&rel_ok);
                        cx.notify();
                    })),
            );
            let rel_cancel = rel.to_string();
            bar = bar.child(
                div()
                    .id(SharedString::from(format!(
                        "qdoc-crop-cancel-{}-{}",
                        rel, bid.0
                    )))
                    .px(px(10.))
                    .py(px(3.))
                    .rounded(px(5.))
                    .text_size(px(12.5))
                    .text_color(c(t.text_muted))
                    .cursor_pointer()
                    .hover(|st| st.bg(c(t.bg_hover)))
                    .child("取消")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.qdoc_crop_cancel(&rel_cancel);
                        cx.notify();
                    })),
            );
            col = col.child(bar);
            return col.into_any_element();
        }

        // Normal display. A DocxXML crop attribute (imported from
        // Feishu/Quiet) shows only the visible part: overflow-hidden
        // holder with the full image offset inside.
        let nat = crop_attr.and_then(|_| crate::image_ops::dimensions_of_path(&path));
        if let (Some(rect), Some((nw, nh))) = (crop_attr, nat) {
            let rect = crate::image_ops::clamp_crop(rect);
            let w = display_w
                .unwrap_or_else(|| ((nw as f32) * (rect[2] - rect[0])).min(inner_w.max(40.)));
            let full_w = w / (rect[2] - rect[0]);
            let full_h = full_w * nh as f32 / nw.max(1) as f32;
            let h = full_h * (rect[3] - rect[1]);
            holder = holder
                .w(px(w))
                .h(px(h))
                .flex_none()
                .overflow_hidden()
                .rounded(px(8.))
                .child(
                    img(path)
                        .absolute()
                        .left(px(-rect[0] * full_w))
                        .top(px(-rect[1] * full_h))
                        .w(px(full_w))
                        .h(px(full_h)),
                );
        } else {
            holder = holder
                .when_some(display_w, |d, w| d.w(px(w)))
                .when(display_w.is_none(), |d| d.max_w_full());
            let mut image = img(path).rounded(px(8.)).max_w_full();
            if let Some(w) = display_w {
                image = image.w(px(w));
            }
            holder = holder.child(image);
        }
        // Double-click enters crop mode (block menu has it too).
        let rel_dbl = rel.to_string();
        holder = holder.on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
            if event.click_count() == 2 {
                cx.stop_propagation();
                this.qdoc_crop_start(&rel_dbl, bid);
                cx.notify();
            }
        }));
        // Right-edge resize handle (hover).
        let start_w = display_w.unwrap_or(inner_w);
        holder = holder.child(
            div()
                .id(SharedString::from(format!(
                    "qdoc-img-resize-{}-{}",
                    rel, bid.0
                )))
                .absolute()
                .right(px(-4.))
                .top(px(0.))
                .bottom(px(0.))
                .w(px(8.))
                .cursor_col_resize()
                .opacity(0.)
                .group_hover(group.clone(), |st| st.opacity(1.))
                .child(
                    div()
                        .absolute()
                        .right(px(3.))
                        .top(px(0.))
                        .bottom(px(0.))
                        .w(px(2.))
                        .rounded_full()
                        .bg(c(t.accent)),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        if let Some(st) = this.data.qdoc_states.get_mut(&rel_img) {
                            if let Some(core) = &mut st.core {
                                core.checkpoint(crate::qdoc::editor::core::EditKind::Other);
                            }
                            st.resize_drag = Some(ResizeDrag::Image {
                                block: bid,
                                start_x: f32::from(event.position.x),
                                start_w,
                                max_w: inner_w.max(40.),
                            });
                        }
                        cx.notify();
                    }),
                ),
        );
        col = col.child(holder);
        // Caption: click to edit inline, Enter/blur commits through
        // the core checkpoint.
        let editing = self
            .data
            .qdoc_states
            .get(rel)
            .and_then(|st| st.caption_edit.clone())
            .filter(|(id, _)| *id == bid);
        if let Some((_, text)) = editing {
            col = col.child(
                div()
                    .text_size(px(13.))
                    .text_color(c(t.text_muted))
                    .child(format!("{text}▏（Enter 确认，Esc 取消）")),
            );
        } else {
            let rel_cap = rel.to_string();
            let cap_text = caption.clone().unwrap_or_default();
            col = col.child(
                div()
                    .id(SharedString::from(format!("qdoc-cap-{}-{}", rel, bid.0)))
                    .text_size(px(13.))
                    .text_color(c(t.text_faint))
                    .cursor_text()
                    .child(if cap_text.is_empty() {
                        "添加说明…".to_string()
                    } else {
                        cap_text.clone()
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(st) = this.data.qdoc_states.get_mut(&rel_cap) {
                            st.caption_edit = Some((bid, cap_text.clone()));
                        }
                        cx.notify();
                    })),
            );
        }
        col.into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn qdoc_block_row(
        &mut self,
        rel: &str,
        row: &Row,
        ordered_n: usize,
        marked: &Option<String>,
        sel_lo: Pos,
        sel_hi: Pos,
        unit_idx: &HashMap<BlockId, usize>,
        width: f32,
        drop_line: Option<(BlockId, bool)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let b = row.block;
        let indent = row.depth as f32 * QDOC_LIST_INDENT;
        let inner_w = width - indent - QDOC_LIST_INDENT;
        let (dragging, demo_handle) = self
            .data
            .qdoc_states
            .get(rel)
            .map(|s| (s.dragging, s.demo_handle))
            .unwrap_or((None, None));
        let is_dragging = dragging == Some(b.id);
        let group = format!("qdoc-row-{}-{}", rel, b.id.0);
        let mut wrap = div()
            .id(SharedString::from(format!(
                "qdoc-rowwrap-{}-{}",
                rel, b.id.0
            )))
            .relative()
            .group(group.clone())
            .flex()
            .flex_row()
            .ml(px(indent))
            .mt(px(qdoc_block_margins(&b.kind).0))
            .mb(px(qdoc_block_margins(&b.kind).1))
            .when(is_dragging, |d| d.opacity(0.45))
            .when(row.quote, |d| {
                d.border_l_2().border_color(c(t.border)).pl(px(14.))
            })
            .when(row.callout, |d| {
                d.bg(rgb(t.accent_deep).opacity(0.08))
                    .rounded(px(8.))
                    .px(px(16.))
                    .py(px(16.))
            })
            .when_some(
                b.bg.as_ref().and_then(|bg| named_color(&bg.0, &t)),
                |d, bg| d.bg(rgb(bg).opacity(0.16)).rounded(px(4.)),
            );

        let (fs, lh, bold) = match &b.kind {
            BlockKind::Heading { level, .. } => {
                let (size, lh, _, _) = qdoc_heading_metrics(*level);
                (size, lh, true)
            }
            BlockKind::Code { .. } => (13., 20., false),
            _ => (QDOC_BODY_SIZE, QDOC_BODY_LH, false),
        };

        // Prefix column (bullet / number / checkbox / callout emoji).
        let rel_prefix = rel.to_string();
        let bid = b.id;
        let prefix: AnyElement = match &b.kind {
            BlockKind::Bullet => div()
                .w(px(QDOC_LIST_INDENT))
                .flex_none()
                .text_size(px(15.))
                .line_height(px(lh))
                .text_color(c(t.text_muted))
                .child("•")
                .into_any_element(),
            BlockKind::Ordered { seq } => div()
                .w(px(QDOC_LIST_INDENT))
                .flex_none()
                .text_size(px(15.))
                .line_height(px(lh))
                .text_color(c(t.text_muted))
                .child(format!("{}.", seq.unwrap_or(ordered_n as u32)))
                .into_any_element(),
            BlockKind::Todo { done } => {
                let done = *done;
                div()
                    .id(SharedString::from(format!("qdoc-todo-{}", bid.0)))
                    .w(px(QDOC_LIST_INDENT))
                    .flex_none()
                    .pt(px(3.))
                    .cursor_pointer()
                    .child(icon(
                        if done { "square-check" } else { "square" },
                        16.,
                        c(if done { t.accent } else { t.text_muted }),
                    ))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            if let Some(s) = this.data.qdoc_states.get_mut(&rel_prefix) {
                                if let Some(core) = &mut s.core {
                                    core.toggle_todo(bid);
                                }
                            }
                            this.qdoc_save(&rel_prefix);
                            cx.notify();
                        }),
                    )
                    .into_any_element()
            }
            BlockKind::Callout { emoji, .. } => div()
                .w(px(QDOC_LIST_INDENT))
                .flex_none()
                .text_size(px(15.))
                .line_height(px(lh))
                .child(if emoji.is_empty() {
                    "💡".into()
                } else {
                    emoji.clone()
                })
                .into_any_element(),
            _ => div().w(px(QDOC_LIST_INDENT)).flex_none().into_any_element(),
        };
        wrap = wrap.child(prefix);

        let body: AnyElement = match &b.kind {
            BlockKind::Divider => div()
                .flex_1()
                .py(px(10.))
                .child(div().h(px(1.)).bg(c(t.border)))
                .into_any_element(),
            BlockKind::Code { lang, .. } => div()
                .flex_1()
                .min_w(px(0.))
                .rounded(px(8.))
                .bg(c(t.code_bg))
                .px(px(16.))
                .py(px(12.))
                .flex()
                .flex_col()
                .when(!lang.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(11.))
                            .text_color(c(t.text_faint))
                            .child(lang.clone()),
                    )
                })
                .child(self.qdoc_text_row(
                    rel,
                    bid,
                    &b.text,
                    fs,
                    lh,
                    bold,
                    marked,
                    sel_lo,
                    sel_hi,
                    unit_idx,
                    inner_w - 32.,
                    window,
                    cx,
                ))
                .into_any_element(),
            BlockKind::Table(table) => self.qdoc_table(
                rel, b, table, marked, sel_lo, sel_hi, unit_idx, inner_w, window, cx,
            ),
            BlockKind::Image { .. } => self.qdoc_image_block(rel, b, inner_w, group.clone(), cx),
            BlockKind::Raw { tag, .. } => {
                qdoc_placeholder(&t, "code", &format!("未支持的块 <{tag}>（原样保留）"))
            }
            BlockKind::Board(_) => qdoc_placeholder(&t, "shapes", "画板块（原样保留，暂不可编辑）"),
            BlockKind::DataTable(tref) => {
                match crate::qbase_ui::resolve_qbase_src(&self.core.index.root, rel, &tref.src) {
                    Some(src) => {
                        let embed = self.render_qbase_embed(
                            &src,
                            tref.table.as_deref(),
                            tref.view.as_deref(),
                            tref.height,
                            cx,
                        );
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .when_some(tref.width, |d, w| d.w(px(w.clamp(240., inner_w))))
                            .child(embed)
                            .into_any_element()
                    }
                    None => qdoc_placeholder(
                        &t,
                        "table",
                        &format!("多维表 {}（文件不存在或路径不合法，块保留）", tref.src),
                    ),
                }
            }
            BlockKind::Embed { .. } => qdoc_placeholder(&t, "link", "嵌入块"),
            BlockKind::Html(_) => qdoc_placeholder(&t, "code", "HTML 块（原样保留）"),
            BlockKind::File(f) => qdoc_placeholder(&t, "paperclip", &format!("文件 · {}", f.name)),
            BlockKind::Countdown(_) => qdoc_placeholder(&t, "calendar-clock", "倒计时块"),
            BlockKind::SubPageList => qdoc_placeholder(&t, "list", "子页面列表"),
            BlockKind::Grid => self.qdoc_grid(
                rel, b, marked, sel_lo, sel_hi, unit_idx, inner_w, drop_line, window, cx,
            ),
            BlockKind::Quote | BlockKind::Callout { .. } | BlockKind::Column { .. } => {
                div().flex_1().into_any_element()
            }
            _ if sole_equation(&b.text).is_some() => {
                // 公式块：只含一个公式对象的段落，居中大排版；
                // 点击开源码编辑浮层。
                let src = sole_equation(&b.text).unwrap_or_default();
                let rel_eq = rel.to_string();
                div()
                    .id(SharedString::from(format!(
                        "qdoc-equation-{}-{}",
                        rel, bid.0
                    )))
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .justify_center()
                    .py(px(10.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(|st| st.bg(c(t.bg_hover)))
                    .child(if src.trim().is_empty() {
                        div()
                            .text_size(px(13.5))
                            .text_color(c(t.text_faint))
                            .child("点击编辑公式")
                            .into_any_element()
                    } else {
                        crate::latex::element(&src, 20., t.text)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(st) = this.data.qdoc_states.get_mut(&rel_eq) {
                            let cur = st
                                .core
                                .as_ref()
                                .and_then(|core| core.equation_source(Pos::new(bid, 0)))
                                .unwrap_or_default();
                            st.equation_edit = Some((bid, 0, cur));
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            }
            _ => self.qdoc_text_row(
                rel, bid, &b.text, fs, lh, bold, marked, sel_lo, sel_hi, unit_idx, inner_w, window,
                cx,
            ),
        };
        wrap = wrap.child(body);

        // Hover handles in the left gutter: + inserts below, grip
        // drags to reorder (click opens the block menu). GPUI on_drag
        // has a 2px threshold, so a plain click never starts a drag.
        let force_handle = demo_handle == Some(bid) || is_dragging;
        let label = {
            let text = b.text.text.trim();
            if text.is_empty() {
                "块".to_string()
            } else {
                text.chars().take(24).collect()
            }
        };
        let rel_plus = rel.to_string();
        let plus = div()
            .id(SharedString::from(format!("qdoc-plus-{}-{}", rel, bid.0)))
            .absolute()
            .left(px(-50.))
            .top(px(2.))
            .w(px(20.))
            .h(px(20.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .cursor_pointer()
            .opacity(if force_handle { 1. } else { 0. })
            .group_hover(group.clone(), |s| s.opacity(1.))
            .hover(|s| s.bg(c(t.bg_hover)))
            .child(icon("plus", 14., c(t.text_faint)))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.qdoc_block_action(&rel_plus, bid, BlockAction::InsertBelow);
                this.reset_blink();
                cx.notify();
            }));
        let rel_grip = rel.to_string();
        let rel_menu = rel.to_string();
        let entity = cx.entity();
        let (ghost_bg, ghost_border, ghost_text, ghost_accent) =
            (t.modal_bg, t.modal_border, t.text, t.accent_deep);
        let grip = div()
            .id(SharedString::from(format!("qdoc-grip-{}-{}", rel, bid.0)))
            .absolute()
            .left(px(-26.))
            .top(px(2.))
            .w(px(20.))
            .h(px(20.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .cursor_grab()
            .opacity(if force_handle { 1. } else { 0. })
            .group_hover(group.clone(), |s| s.opacity(1.))
            .hover(|s| s.bg(c(t.bg_hover)))
            .child(icon("grip-vertical", 14., c(t.text_faint)))
            .on_drag(
                QDocDrag {
                    rel: rel_grip.clone(),
                    block: bid,
                    label,
                },
                move |drag, _offset, _window, cx| {
                    let rel_drag = drag.rel.clone();
                    let block = drag.block;
                    entity.update(cx, |this, cx| {
                        if let Some(s) = this.data.qdoc_states.get_mut(&rel_drag) {
                            s.dragging = Some(block);
                            s.block_menu = None;
                        }
                        cx.notify();
                    });
                    cx.new(|_| QDocDragGhost {
                        label: drag.label.clone(),
                        bg: ghost_bg,
                        border: ghost_border,
                        text: ghost_text,
                        accent: ghost_accent,
                    })
                },
            )
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                cx.stop_propagation();
                let pos = event.position();
                if let Some(s) = this.data.qdoc_states.get_mut(&rel_menu) {
                    s.block_menu = Some(BlockMenuState {
                        block: bid,
                        x: f32::from(pos.x),
                        y: f32::from(pos.y) + 6.,
                    });
                }
                cx.notify();
            }));
        if row.handles {
            wrap = wrap.child(plus).child(grip);
        }
        // 块旁评论标记：锚在本块的未解决串数，点击开面板定位。
        let comment_ids = crate::qdoc::comments::ids_on(b);
        if !comment_ids.is_empty() {
            let open_n = self
                .data
                .qdoc_states
                .get(rel)
                .and_then(|s| s.core.as_ref())
                .map(|core| {
                    core.doc
                        .comments
                        .iter()
                        .filter(|th| comment_ids.contains(&th.id) && th.solved.is_none())
                        .count()
                })
                .unwrap_or(0);
            if open_n > 0 {
                let rel_mark = rel.to_string();
                let first_id = comment_ids[0].clone();
                wrap = wrap.child(
                    div()
                        .id(SharedString::from(format!(
                            "qdoc-comment-mark-{}-{}",
                            rel, bid.0
                        )))
                        .absolute()
                        .right(px(-34.))
                        .top(px(0.))
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .px(px(5.))
                        .py(px(2.))
                        .rounded_full()
                        .bg(rgb(0xd29922).opacity(0.22))
                        .cursor_pointer()
                        .child(icon("message-square", 12., c(0xd29922)))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(c(0xd29922))
                                .child(open_n.to_string()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.qdoc_comment_locate(&rel_mark, &first_id);
                            cx.notify();
                        })),
                );
            }
        }
        // Floating selection toolbar anchored to this row (head
        // block), so it follows scroll/layout exactly.
        let show_toolbar = sel_lo != sel_hi
            && sel_hi.block == bid
            && !self
                .data
                .qdoc_states
                .get(rel)
                .map(|st| st.sel_toolbar_dismissed || st.slash.is_some() || st.block_menu.is_some())
                .unwrap_or(false);
        if show_toolbar {
            wrap = wrap.child(self.qdoc_selection_toolbar(rel, QDOC_LIST_INDENT, -44., cx));
        }

        // Drop line + drop target wiring.
        if let Some((target, after)) = drop_line {
            if target == bid && dragging != Some(bid) {
                wrap = wrap.child(
                    div()
                        .absolute()
                        .left(px(0.))
                        .right(px(0.))
                        .h(px(2.))
                        .rounded_full()
                        .bg(c(t.accent))
                        .when(after, |d| d.bottom(px(-2.)))
                        .when(!after, |d| d.top(px(-2.))),
                );
            }
        }
        let rel_move = rel.to_string();
        let rel_drop = rel.to_string();
        wrap = wrap
            .on_drag_move::<QDocDrag>(cx.listener(
                move |this, event: &DragMoveEvent<QDocDrag>, _, cx| {
                    if event.drag(cx).rel != rel_move {
                        return;
                    }
                    let pos = event.event.position;
                    let bounds = event.bounds;
                    let inside = pos.x >= bounds.origin.x
                        && pos.x < bounds.origin.x + bounds.size.width
                        && pos.y >= bounds.origin.y
                        && pos.y < bounds.origin.y + bounds.size.height;
                    if !inside {
                        return;
                    }
                    let after = pos.y > bounds.origin.y + bounds.size.height / 2.;
                    if let Some(s) = this.data.qdoc_states.get_mut(&rel_move) {
                        if s.drop_target != Some((bid, after)) {
                            s.drop_target = Some((bid, after));
                            cx.notify();
                        }
                    }
                },
            ))
            .on_drop::<QDocDrag>(cx.listener(move |this, drag: &QDocDrag, _, cx| {
                if drag.rel != rel_drop || drag.block == bid {
                    return;
                }
                let after = this
                    .data
                    .qdoc_states
                    .get(&rel_drop)
                    .and_then(|s| s.drop_target)
                    .map(|(_, after)| after)
                    .unwrap_or(true);
                if let Some(core) = this
                    .data
                    .qdoc_states
                    .get_mut(&rel_drop)
                    .and_then(|s| s.core.as_mut())
                {
                    // move_blocks refuses dropping into own subtree;
                    // nested targets insert as siblings there, the
                    // dragged subtree (list hierarchy) stays intact.
                    core.move_blocks(
                        &[drag.block],
                        bid,
                        if after {
                            DropPlace::After
                        } else {
                            DropPlace::Before
                        },
                    );
                }
                this.qdoc_cancel_drag();
                this.qdoc_save(&rel_drop);
                cx.notify();
            }));
        wrap.into_any_element()
    }

    /// Render a block list as rows at `width` (column / cell content).
    #[allow(clippy::too_many_arguments)]
    fn qdoc_rows(
        &mut self,
        rel: &str,
        blocks: &[Block],
        handles: bool,
        marked: &Option<String>,
        sel_lo: Pos,
        sel_hi: Pos,
        unit_idx: &HashMap<BlockId, usize>,
        width: f32,
        drop_line: Option<(BlockId, bool)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        collect_rows(blocks, 0, false, false, &mut rows);
        if !handles {
            for r in &mut rows {
                r.handles = false;
            }
        }
        let mut ordered_n = 0usize;
        rows.iter()
            .map(|row| {
                if matches!(row.block.kind, BlockKind::Ordered { .. }) {
                    ordered_n += 1;
                } else {
                    ordered_n = 0;
                }
                self.qdoc_block_row(
                    rel, row, ordered_n, marked, sel_lo, sel_hi, unit_idx, width, drop_line,
                    window, cx,
                )
            })
            .collect()
    }

    /// Grid columns: ratio layout with draggable dividers, per-column
    /// controls (add/remove), stacking on narrow pages. Column
    /// children are ordinary rows, so editing/slash/drag work inside
    /// and blocks drag in/out through the usual drop targets.
    #[allow(clippy::too_many_arguments)]
    fn qdoc_grid(
        &mut self,
        rel: &str,
        block: &Block,
        marked: &Option<String>,
        sel_lo: Pos,
        sel_hi: Pos,
        unit_idx: &HashMap<BlockId, usize>,
        width: f32,
        drop_line: Option<(BlockId, bool)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let columns: Vec<&Block> = block
            .children
            .iter()
            .filter(|c| matches!(c.kind, BlockKind::Column { .. }))
            .collect();
        if columns.is_empty() {
            return qdoc_placeholder(&t, "columns", "分栏（空）");
        }
        let ratios = normalized_ratios(
            &columns
                .iter()
                .map(|c| match c.kind {
                    BlockKind::Column { ratio } => ratio,
                    _ => 0.,
                })
                .collect::<Vec<_>>(),
        );
        let stacked = columns_stacked(width, &ratios);
        let gap = 20.;
        let avail = (width - gap * (columns.len() - 1) as f32).max(120.);
        let caret_inside = {
            let head = sel_hi.block;
            let mut found = sel_lo.block == block.id;
            for c in &columns {
                crate::qdoc::model::each_block(&c.children, &mut |b| {
                    if b.id == head {
                        found = true;
                    }
                });
            }
            found
        };
        let show_controls = caret_inside
            || self
                .data
                .qdoc_states
                .get(rel)
                .map(|s| s.demo_handle == Some(block.id))
                .unwrap_or(false);
        let group = format!("qdoc-grid-{}-{}", rel, block.id.0);
        let mut wrap = div()
            .id(SharedString::from(format!(
                "qdoc-gridwrap-{}-{}",
                rel, block.id.0
            )))
            .flex_1()
            .min_w(px(0.))
            .group(group.clone())
            .flex()
            .when(stacked, |d| d.flex_col().gap(px(12.)))
            .when(!stacked, |d| d.flex_row());
        for (i, col) in columns.iter().enumerate() {
            let col_w = if stacked { width } else { ratios[i] * avail };
            let mut col_div = div()
                .id(SharedString::from(format!("qdoc-col-{}-{}", rel, col.id.0)))
                .flex_none()
                .w(px(col_w))
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(2.));
            // Column controls strip.
            let rel_add = rel.to_string();
            let rel_del = rel.to_string();
            let grid_id = block.id;
            let col_id = col.id;
            let controls = div()
                .flex()
                .items_center()
                .gap(px(2.))
                .h(px(20.))
                .opacity(if show_controls { 1. } else { 0. })
                .group_hover(group.clone(), |s| s.opacity(1.))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(c(t.text_faint))
                        .child(format!("列 {} · {:.0}%", i + 1, ratios[i] * 100.)),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "qdoc-col-add-{}-{}",
                            rel, col.id.0
                        )))
                        .w(px(18.))
                        .h(px(18.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(|s| s.bg(c(t.bg_hover)))
                        .child(icon("plus", 12., c(t.text_faint)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(core) = this
                                .data
                                .qdoc_states
                                .get_mut(&rel_add)
                                .and_then(|s| s.core.as_mut())
                            {
                                if let Some(para) = core.grid_add_column(grid_id, i + 1) {
                                    core.sel = Selection::caret(Pos::new(para, 0));
                                }
                            }
                            this.qdoc_save(&rel_add);
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "qdoc-col-del-{}-{}",
                            rel, col.id.0
                        )))
                        .w(px(18.))
                        .h(px(18.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(|s| s.bg(c(t.bg_hover)))
                        .child(icon("x", 12., c(t.text_faint)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(core) = this
                                .data
                                .qdoc_states
                                .get_mut(&rel_del)
                                .and_then(|s| s.core.as_mut())
                            {
                                core.grid_remove_column(grid_id, col_id);
                            }
                            this.qdoc_save(&rel_del);
                            cx.notify();
                        })),
                );
            col_div = col_div.child(controls);
            if col.children.is_empty() {
                let rel_empty = rel.to_string();
                col_div = col_div.child(
                    div()
                        .id(SharedString::from(format!(
                            "qdoc-col-empty-{}-{}",
                            rel, col.id.0
                        )))
                        .py(px(8.))
                        .text_size(px(13.))
                        .text_color(c(t.text_faint))
                        .cursor_pointer()
                        .child("空列，点击添加段落")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(core) = this
                                .data
                                .qdoc_states
                                .get_mut(&rel_empty)
                                .and_then(|s| s.core.as_mut())
                            {
                                if let Some(c) = core.block_mut(col_id) {
                                    let para = Block::text("");
                                    let pid = para.id;
                                    c.children.push(para);
                                    core.sel = Selection::caret(Pos::new(pid, 0));
                                    core.dirty = true;
                                }
                            }
                            this.qdoc_save(&rel_empty);
                            cx.notify();
                        })),
                );
            } else {
                for el in self.qdoc_rows(
                    rel,
                    &col.children,
                    true,
                    marked,
                    sel_lo,
                    sel_hi,
                    unit_idx,
                    col_w,
                    drop_line,
                    window,
                    cx,
                ) {
                    col_div = col_div.child(el);
                }
            }
            wrap = wrap.child(col_div);
            // Divider with drag-to-resize (not when stacked).
            if !stacked && i + 1 < columns.len() {
                let rel_div = rel.to_string();
                let ratios0 = ratios.clone();
                wrap = wrap.child(
                    div()
                        .id(SharedString::from(format!(
                            "qdoc-col-divider-{}-{}-{}",
                            rel, block.id.0, i
                        )))
                        .flex_none()
                        .w(px(gap))
                        .flex()
                        .justify_center()
                        .cursor_col_resize()
                        .group_hover(group.clone(), |s| s.opacity(1.))
                        .opacity(if show_controls { 1. } else { 0.35 })
                        .child(div().w(px(2.)).rounded_full().bg(c(t.border)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                if let Some(s) = this.data.qdoc_states.get_mut(&rel_div) {
                                    if let Some(core) = &mut s.core {
                                        core.begin_structural_edit();
                                    }
                                    s.resize_drag = Some(ResizeDrag::Columns {
                                        grid: grid_id,
                                        index: i,
                                        start_x: f32::from(event.position.x),
                                        ratios: ratios0.clone(),
                                        total_w: avail,
                                    });
                                }
                                cx.notify();
                            }),
                        ),
                );
            }
        }
        wrap.into_any_element()
    }

    /// Table with merged cells (GPUI grid spans), cell-range
    /// selection (drag across cells / row & column bars), a toolbar
    /// when the caret or a cell selection is inside, and column
    /// width drag on the column bar. Cell content is ordinary rows
    /// (multi-paragraph, lists), handles off.
    #[allow(clippy::too_many_arguments)]
    fn qdoc_table(
        &mut self,
        rel: &str,
        block: &Block,
        table: &model::Table,
        marked: &Option<String>,
        sel_lo: Pos,
        sel_hi: Pos,
        unit_idx: &HashMap<BlockId, usize>,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::qdoc::editor::table_ops::{CellSel, CellSelKind};
        let t = self.theme();
        let table_id = block.id;
        let ncols = table.ncols().max(1);
        let nrows = table.rows.len().max(1);
        let widths = table.widths_in(width);
        let total_w: f32 = widths.iter().sum();
        let (cell_range, caret_cell, merged) = self
            .data
            .qdoc_states
            .get(rel)
            .and_then(|s| s.core.as_ref())
            .map(|core| {
                (
                    core.cell_range().filter(|(id, _)| *id == table_id),
                    core.cell_of(sel_hi.block)
                        .filter(|(id, _, _)| *id == table_id),
                    core.merged_selected().filter(|(id, _, _)| *id == table_id),
                )
            })
            .unwrap_or((None, None, None));
        let active = cell_range.is_some() || caret_cell.is_some();
        let group = format!("qdoc-table-{}-{}", rel, table_id.0);

        let mut wrap = div()
            .id(SharedString::from(format!(
                "qdoc-tablewrap-{}-{}",
                rel, table_id.0
            )))
            .flex_1()
            .min_w(px(0.))
            .group(group.clone())
            .flex()
            .flex_col()
            .gap(px(4.));
        if let Some(caption) = &table.caption {
            wrap = wrap.child(
                div()
                    .text_size(px(12.))
                    .text_color(c(t.text_muted))
                    .child(caption.clone()),
            );
        }
        if active {
            wrap = wrap.child(self.qdoc_table_toolbar(
                rel,
                table_id,
                table,
                cell_range.map(|(_, r)| r),
                caret_cell.map(|(_, r, c)| (r, c)),
                merged.is_some(),
                cx,
            ));
        }

        // Column bar (click selects the column; right edge drags width).
        let mut col_bar = div().flex().flex_row().ml(px(14.)).h(px(14.));
        for ci in 0..ncols {
            let rel_bar = rel.to_string();
            let rel_w = rel.to_string();
            let widths0 = widths.clone();
            let selected = cell_range
                .map(|(_, r)| ci >= r.left && ci <= r.right)
                .unwrap_or(false);
            col_bar = col_bar.child(
                div()
                    .id(SharedString::from(format!(
                        "qdoc-colbar-{}-{}-{}",
                        rel, table_id.0, ci
                    )))
                    .relative()
                    .flex_none()
                    .w(px(widths[ci]))
                    .h(px(14.))
                    .cursor_pointer()
                    .opacity(if active { 1. } else { 0. })
                    .group_hover(group.clone(), |s| s.opacity(1.))
                    .when(selected, |d| d.bg(rgb(t.accent_deep).opacity(0.25)))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .child(
                        div()
                            .absolute()
                            .left(px(4.))
                            .right(px(4.))
                            .top(px(6.))
                            .h(px(2.))
                            .rounded_full()
                            .bg(c(t.border)),
                    )
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                        cx.stop_propagation();
                        if let Some(core) = this
                            .data
                            .qdoc_states
                            .get_mut(&rel_bar)
                            .and_then(|s| s.core.as_mut())
                        {
                            let anchor = if event.modifiers().shift {
                                core.cell_sel
                                    .filter(|s| s.table == table_id)
                                    .map(|s| s.anchor)
                                    .unwrap_or((0, ci))
                            } else {
                                (0, ci)
                            };
                            core.select_cells(CellSel {
                                table: table_id,
                                anchor,
                                head: (0, ci),
                                kind: CellSelKind::Cols,
                            });
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "qdoc-colwidth-{}-{}-{}",
                                rel, table_id.0, ci
                            )))
                            .absolute()
                            .right(px(-4.))
                            .top(px(0.))
                            .w(px(8.))
                            .h(px(14.))
                            .cursor_col_resize()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(s) = this.data.qdoc_states.get_mut(&rel_w) {
                                        if let Some(core) = &mut s.core {
                                            core.begin_structural_edit();
                                        }
                                        s.resize_drag = Some(ResizeDrag::TableCol {
                                            table: table_id,
                                            col: ci,
                                            start_x: f32::from(event.position.x),
                                            widths: widths0.clone(),
                                        });
                                    }
                                    cx.notify();
                                }),
                            ),
                    ),
            );
        }

        // Row bars + grid.
        let mut body = div().flex().flex_row();
        let mut row_bar = div().flex_none().w(px(14.)).flex().flex_col();
        for ri in 0..nrows {
            let rel_bar = rel.to_string();
            let selected = cell_range
                .map(|(_, r)| ri >= r.top && ri <= r.bottom)
                .unwrap_or(false);
            row_bar = row_bar.child(
                div()
                    .id(SharedString::from(format!(
                        "qdoc-rowbar-{}-{}-{}",
                        rel, table_id.0, ri
                    )))
                    .flex_1()
                    .min_h(px(28.))
                    .cursor_pointer()
                    .opacity(if active { 1. } else { 0. })
                    .group_hover(group.clone(), |s| s.opacity(1.))
                    .when(selected, |d| d.bg(rgb(t.accent_deep).opacity(0.25)))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .flex()
                    .justify_center()
                    .child(div().w(px(2.)).rounded_full().bg(c(t.border)))
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                        cx.stop_propagation();
                        if let Some(core) = this
                            .data
                            .qdoc_states
                            .get_mut(&rel_bar)
                            .and_then(|s| s.core.as_mut())
                        {
                            let anchor = if event.modifiers().shift {
                                core.cell_sel
                                    .filter(|s| s.table == table_id)
                                    .map(|s| s.anchor)
                                    .unwrap_or((ri, 0))
                            } else {
                                (ri, 0)
                            };
                            core.select_cells(CellSel {
                                table: table_id,
                                anchor,
                                head: (ri, 0),
                                kind: CellSelKind::Rows,
                            });
                        }
                        cx.notify();
                    })),
            );
        }
        body = body.child(row_bar);

        let mut grid = div()
            .id(SharedString::from(format!(
                "qdoc-tablegrid-{}-{}",
                rel, table_id.0
            )))
            .flex_none()
            .w(px(total_w.max(80.)))
            .grid()
            .grid_cols(ncols as u16)
            .border_1()
            .border_color(c(t.border))
            .rounded(px(6.))
            .overflow_hidden();
        for (ri, ci, cell) in table.cells() {
            let header = ri < table.header_rows || (table.header_col && ci == 0);
            let span_w: f32 = widths[ci..(ci + cell.colspan.max(1) as usize).min(ncols)]
                .iter()
                .sum();
            let in_range = cell_range.map(|(_, r)| r.contains(ri, ci)).unwrap_or(false);
            let is_caret = caret_cell
                .map(|(_, r, c)| (r, c) == (ri, ci))
                .unwrap_or(false);
            let rel_down = rel.to_string();
            let rel_move = rel.to_string();
            let mut cell_div = div()
                .id(SharedString::from(format!(
                    "qdoc-cell-{}-{}-{}-{}",
                    rel, table_id.0, ri, ci
                )))
                .col_start(ci as i16 + 1)
                .row_start(ri as i16 + 1)
                .col_span(cell.colspan.max(1) as u16)
                .row_span(cell.rowspan.max(1) as u16)
                .w(px(span_w))
                .min_h(px(30.))
                .px(px(8.))
                .py(px(4.))
                .border_r_1()
                .border_b_1()
                .border_color(c(t.border))
                .flex()
                .flex_col()
                .gap(px(1.))
                .when(header, |d| d.bg(c(t.bg_secondary)))
                .when(in_range, |d| d.bg(rgb(t.accent_deep).opacity(0.16)))
                .when(is_caret && cell_range.is_none(), |d| {
                    d.border_color(c(t.accent))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                        if let Some(s) = this.data.qdoc_states.get_mut(&rel_down) {
                            s.cell_anchor = Some((table_id, ri, ci));
                            if let Some(core) = &mut s.core {
                                core.cell_sel = None;
                            }
                        }
                        cx.notify();
                    }),
                )
                .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                    if event.pressed_button != Some(MouseButton::Left) {
                        return;
                    }
                    let anchor = this
                        .data
                        .qdoc_states
                        .get(&rel_move)
                        .and_then(|s| s.cell_anchor);
                    if let Some((tid, ar, ac)) = anchor {
                        if tid == table_id && (ar, ac) != (ri, ci) {
                            if let Some(core) = this
                                .data
                                .qdoc_states
                                .get_mut(&rel_move)
                                .and_then(|s| s.core.as_mut())
                            {
                                core.select_cells(CellSel {
                                    table: table_id,
                                    anchor: (ar, ac),
                                    head: (ri, ci),
                                    kind: CellSelKind::Range,
                                });
                            }
                            cx.notify();
                        }
                    }
                }));
            if let Some(bg) = &cell.bg {
                let name = bg.0.strip_prefix("light-").unwrap_or(&bg.0);
                if let Some(color) = named_color(name, &t) {
                    cell_div = cell_div.bg(rgb(color).opacity(0.18));
                }
            }
            for el in self.qdoc_rows(
                rel,
                &cell.blocks,
                false,
                marked,
                sel_lo,
                sel_hi,
                unit_idx,
                span_w - 16.,
                None,
                window,
                cx,
            ) {
                cell_div = cell_div.child(el);
            }
            grid = grid.child(cell_div);
        }
        body = body.child(
            div()
                .id(SharedString::from(format!(
                    "qdoc-tablescroll-{}-{}",
                    rel, table_id.0
                )))
                .flex_1()
                .min_w(px(0.))
                .overflow_x_scroll()
                .child(grid),
        );
        wrap = wrap.child(col_bar).child(body);
        wrap.into_any_element()
    }

    /// Table toolbar: merge/split, insert/delete row/column, header
    /// toggles, distribute widths. Acts on the cell selection, or
    /// the caret's cell when nothing is selected.
    #[allow(clippy::too_many_arguments)]
    fn qdoc_table_toolbar(
        &mut self,
        rel: &str,
        table_id: BlockId,
        table: &model::Table,
        range: Option<model::CellRange>,
        caret: Option<(usize, usize)>,
        merged: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::qdoc::editor::table_ops::{CellSel, CellSelKind};
        let t = self.theme();
        let (row0, col0) = range.map(|r| (r.top, r.left)).or(caret).unwrap_or((0, 0));
        let can_merge = range
            .map(|r| (r.bottom - r.top + 1) * (r.right - r.left + 1) > 1)
            .unwrap_or(false);
        let mut bar = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(2.))
            .ml(px(14.));
        let btn = |bar: gpui::Div,
                   label: &'static str,
                   enabled: bool,
                   action: TableAction,
                   cx: &mut Context<Self>| {
            let rel_btn = rel.to_string();
            bar.child(
                div()
                    .id(SharedString::from(format!(
                        "qdoc-tbtn-{}-{}-{label}",
                        rel, table_id.0
                    )))
                    .px(px(7.))
                    .py(px(3.))
                    .rounded(px(5.))
                    .text_size(px(12.))
                    .text_color(c(if enabled { t.text } else { t.text_faint }))
                    .when(enabled, |d| {
                        d.cursor_pointer().hover(|s| s.bg(c(t.bg_hover)))
                    })
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !enabled {
                            return;
                        }
                        cx.stop_propagation();
                        this.qdoc_table_action(&rel_btn, table_id, action, row0, col0);
                        cx.notify();
                    })),
            )
        };
        bar = btn(bar, "合并单元格", can_merge, TableAction::Merge, cx);
        bar = btn(bar, "拆分", merged, TableAction::Unmerge, cx);
        bar = btn(bar, "上方加行", true, TableAction::InsertRowAbove, cx);
        bar = btn(bar, "下方加行", true, TableAction::InsertRowBelow, cx);
        bar = btn(bar, "左侧加列", true, TableAction::InsertColLeft, cx);
        bar = btn(bar, "右侧加列", true, TableAction::InsertColRight, cx);
        bar = btn(
            bar,
            "删行",
            table.rows.len() > 1,
            TableAction::DeleteRows,
            cx,
        );
        bar = btn(bar, "删列", table.ncols() > 1, TableAction::DeleteCols, cx);
        bar = btn(
            bar,
            if table.header_rows > 0 {
                "取消表头行"
            } else {
                "表头行"
            },
            true,
            TableAction::ToggleHeaderRow,
            cx,
        );
        bar = btn(
            bar,
            if table.header_col {
                "取消表头列"
            } else {
                "表头列"
            },
            true,
            TableAction::ToggleHeaderCol,
            cx,
        );
        bar = btn(bar, "均分列宽", true, TableAction::Distribute, cx);
        let _ = (CellSelKind::Range, std::marker::PhantomData::<CellSel>);
        bar.into_any_element()
    }

    fn qdoc_table_action(
        &mut self,
        rel: &str,
        table_id: BlockId,
        action: TableAction,
        r: usize,
        c: usize,
    ) {
        use crate::qdoc::editor::table_ops::{CellSel, CellSelKind};
        let Some(core) = self
            .data
            .qdoc_states
            .get_mut(rel)
            .and_then(|s| s.core.as_mut())
        else {
            return;
        };
        match action {
            TableAction::Merge => core.table_merge(),
            TableAction::Unmerge => core.table_unmerge(),
            TableAction::InsertRowAbove => core.table_insert(table_id, false, r),
            TableAction::InsertRowBelow => {
                let at = core
                    .cell_range()
                    .filter(|(id, _)| *id == table_id)
                    .map(|(_, range)| range.bottom + 1)
                    .unwrap_or(r + 1);
                core.table_insert(table_id, false, at)
            }
            TableAction::InsertColLeft => core.table_insert(table_id, true, c),
            TableAction::InsertColRight => {
                let at = core
                    .cell_range()
                    .filter(|(id, _)| *id == table_id)
                    .map(|(_, range)| range.right + 1)
                    .unwrap_or(c + 1);
                core.table_insert(table_id, true, at)
            }
            TableAction::DeleteRows | TableAction::DeleteCols => {
                // Delete the selected rows/cols; a plain range or
                // caret deletes its rows/cols.
                let (kind, anchor, head) = match core.cell_sel.filter(|s| s.table == table_id) {
                    Some(s) if s.kind != CellSelKind::Range => (s.kind, s.anchor, s.head),
                    _ => {
                        let range = core
                            .cell_range()
                            .filter(|(id, _)| *id == table_id)
                            .map(|(_, range)| range);
                        match (action, range) {
                            (TableAction::DeleteRows, Some(range)) => {
                                (CellSelKind::Rows, (range.top, 0), (range.bottom, 0))
                            }
                            (TableAction::DeleteCols, Some(range)) => {
                                (CellSelKind::Cols, (0, range.left), (0, range.right))
                            }
                            (TableAction::DeleteRows, None) => (CellSelKind::Rows, (r, 0), (r, 0)),
                            _ => (CellSelKind::Cols, (0, c), (0, c)),
                        }
                    }
                };
                core.select_cells(CellSel {
                    table: table_id,
                    anchor,
                    head,
                    kind,
                });
                core.table_delete_selected();
            }
            TableAction::ToggleHeaderRow => core.table_toggle_header_row(table_id),
            TableAction::ToggleHeaderCol => core.table_toggle_header_col(table_id),
            TableAction::Distribute => core.table_distribute(table_id),
        }
        self.qdoc_save(rel);
    }

    /// One editable text block: shaped canvas with marks, selection,
    /// caret and IME marked text; click positions the caret.
    #[allow(clippy::too_many_arguments)]
    fn qdoc_text_row(
        &mut self,
        rel: &str,
        bid: BlockId,
        rt: &RichText,
        fs: f32,
        lh: f32,
        bold: bool,
        marked: &Option<String>,
        sel_lo: Pos,
        sel_hi: Pos,
        unit_idx: &HashMap<BlockId, usize>,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let (mut display, map) = display_text(rt);
        let caret_doc = if sel_hi.block == bid && sel_lo == sel_hi {
            Some(sel_hi.offset)
        } else {
            None
        };
        // Splice IME marked text at the caret for display.
        let mut marked_disp: Option<Range<usize>> = None;
        if let (Some(caret), Some(m)) = (caret_doc, marked) {
            let at = doc_to_display(&map, caret);
            display.insert_str(at, m);
            marked_disp = Some(at..at + m.len());
        }
        let shift_after = |d: usize| -> usize {
            match &marked_disp {
                Some(m) if d >= m.start => d + m.len(),
                _ => d,
            }
        };
        // Selection range in display bytes.
        let sel_disp: Option<Range<usize>> = {
            let (li, hi) = (unit_idx.get(&sel_lo.block), unit_idx.get(&sel_hi.block));
            match (li, hi, unit_idx.get(&bid)) {
                (Some(&li), Some(&hi), Some(&bi)) if li <= bi && bi <= hi && sel_lo != sel_hi => {
                    let start = if bi == li {
                        doc_to_display(&map, sel_lo.offset)
                    } else {
                        0
                    };
                    let end = if bi == hi {
                        doc_to_display(&map, sel_hi.offset)
                    } else {
                        display.len()
                    };
                    Some(shift_after(start)..shift_after(end))
                }
                _ => None,
            }
        };
        let caret_disp = caret_doc.map(|o| {
            let d = doc_to_display(&map, o);
            match &marked_disp {
                Some(m) => m.end,
                None => d,
            }
        });

        // Build text runs from marks.
        let mut runs: Vec<TextRun> = Vec::new();
        let push_run = |len: usize, marks: &Marks, runs: &mut Vec<TextRun>| {
            if len == 0 {
                return;
            }
            let mut font = if marks.code { mono_font() } else { ui_font() };
            if bold || marks.bold {
                font = font.bold();
            }
            if marks.italic {
                font = font.italic();
            }
            let color = if marks.link.is_some() {
                c(t.accent)
            } else if marks.code {
                c(t.inline_code_fg)
            } else if let Some(tc) = &marks.text_color {
                named_color(&tc.0, &t).map(c).unwrap_or(c(t.text))
            } else {
                c(t.text)
            };
            runs.push(TextRun {
                len,
                font,
                color,
                background_color: if !marks.comments.is_empty() {
                    Some(c(0xd29922).opacity(0.28))
                } else {
                    marks
                        .bg_color
                        .as_ref()
                        .and_then(|bg| named_color(&bg.0, &t))
                        .map(c)
                        .or(if marks.code {
                            Some(c(t.inline_code_bg))
                        } else {
                            None
                        })
                },
                underline: if marks.underline || marks.link.is_some() {
                    Some(UnderlineStyle {
                        color: Some(color),
                        thickness: px(1.),
                        wavy: false,
                    })
                } else {
                    None
                },
                strikethrough: if marks.strike {
                    Some(gpui::StrikethroughStyle {
                        color: Some(color),
                        thickness: px(1.),
                    })
                } else {
                    None
                },
            });
        };
        for (range, marks) in rt.spans() {
            let disp_len = doc_to_display(&map, range.end) - doc_to_display(&map, range.start);
            let at = doc_to_display(&map, range.start);
            if let Some(m) = &marked_disp {
                if m.start >= at && m.start <= at + disp_len {
                    push_run(m.start - at, marks, &mut runs);
                    // Marked text: underlined accent run.
                    runs.push(TextRun {
                        len: m.len(),
                        font: ui_font(),
                        color: c(t.text),
                        background_color: None,
                        underline: Some(UnderlineStyle {
                            color: Some(c(t.accent)),
                            thickness: px(1.5),
                            wavy: false,
                        }),
                        strikethrough: None,
                    });
                    push_run(at + disp_len - m.start, marks, &mut runs);
                    continue;
                }
            }
            push_run(disp_len, marks, &mut runs);
        }
        if runs.is_empty() {
            // Empty block (or only marked text).
            if let Some(m) = &marked_disp {
                runs.push(TextRun {
                    len: m.len(),
                    font: ui_font(),
                    color: c(t.text),
                    background_color: None,
                    underline: Some(UnderlineStyle {
                        color: Some(c(t.accent)),
                        thickness: px(1.5),
                        wavy: false,
                    }),
                    strikethrough: None,
                });
            } else if caret_doc.is_some() {
                // Empty focused block: Quiet-style placeholder hint.
                display = if bid == TITLE {
                    "无标题".to_string()
                } else {
                    "输入 / 插入块，或直接开始输入".to_string()
                };
                runs.push(TextRun {
                    len: display.len(),
                    font: ui_font(),
                    color: c(t.text_faint),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                });
            } else {
                display = " ".to_string();
                runs.push(TextRun {
                    len: 1,
                    font: ui_font(),
                    color: c(t.text),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                });
            }
        }
        // Shape per \n line (shape_text is single-line; code blocks
        // and soft breaks carry newlines in the display text).
        let mut lines: Vec<(usize, Arc<WrappedLine>, usize)> = Vec::new();
        {
            let run_off = 0usize;
            let mut run_iter = runs.iter().peekable();
            let mut cur: Option<TextRun> = None;
            let mut cur_left = 0usize;
            let take_runs = |want: usize,
                             run_iter: &mut std::iter::Peekable<std::slice::Iter<TextRun>>,
                             cur: &mut Option<TextRun>,
                             cur_left: &mut usize|
             -> Vec<TextRun> {
                let mut out = Vec::new();
                let mut need = want;
                while need > 0 {
                    if *cur_left == 0 {
                        match run_iter.next() {
                            Some(r) => {
                                *cur = Some(r.clone());
                                *cur_left = r.len;
                            }
                            None => break,
                        }
                    }
                    let take = need.min(*cur_left);
                    let mut r = cur.clone().unwrap();
                    r.len = take;
                    out.push(r);
                    *cur_left -= take;
                    need -= take;
                }
                out
            };
            let mut start = 0usize;
            for part in display.split('\n') {
                let part_runs = take_runs(part.len(), &mut run_iter, &mut cur, &mut cur_left);
                // Consume the newline byte from the run stream.
                let _ = take_runs(1, &mut run_iter, &mut cur, &mut cur_left);
                let text = if part.is_empty() {
                    " ".to_string()
                } else {
                    part.to_string()
                };
                let part_runs = if part_runs.is_empty() {
                    vec![TextRun {
                        len: 1,
                        font: ui_font(),
                        color: c(t.text),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }]
                } else {
                    part_runs
                };
                let shaped = window
                    .text_system()
                    .shape_text(
                        text.into(),
                        px(fs),
                        &part_runs,
                        Some(px(width.max(40.))),
                        None,
                    )
                    .unwrap_or_default();
                let line = Arc::new(shaped.into_iter().next().unwrap_or_default());
                let rows = line.wrap_boundaries.len() + 1;
                lines.push((start, line, rows));
                start += part.len() + 1;
                let _ = run_off;
            }
        }
        let height = lines.iter().map(|(_, _, r)| *r).sum::<usize>() as f32 * lh;

        // Store layout for click + caret rect for IME.
        let rel_owned = rel.to_string();
        if let Some(state) = self.data.qdoc_states.get_mut(rel) {
            let entry = state.layouts.entry(bid).or_insert_with(|| BlockLayout {
                bounds: Rc::new(RefCell::new(Bounds::default())),
                lines: lines.clone(),
                line_h: lh,
                map: map.clone(),
            });
            entry.lines = lines.clone();
            entry.line_h = lh;
            entry.map = map.clone();
            let anchor_disp = caret_disp.or_else(|| {
                // Selection head anchors the floating toolbar.
                (sel_hi.block == bid && sel_lo != sel_hi)
                    .then(|| doc_to_display(&map, sel_hi.offset))
            });
            if let Some(caret) = anchor_disp {
                if let Some((x, y)) = pos_in_lines(&lines, caret, lh) {
                    let b = *entry.bounds.borrow();
                    state.caret_rect =
                        Some((f32::from(b.origin.x) + x, f32::from(b.origin.y) + y, lh));
                }
            }
        }

        let bounds_rc = self
            .data
            .qdoc_states
            .get(rel)
            .and_then(|s| s.layouts.get(&bid))
            .map(|l| l.bounds.clone())
            .unwrap_or_else(|| Rc::new(RefCell::new(Bounds::default())));
        let lines_paint = lines.clone();
        let sel_bg = rgb(t.accent_deep).opacity(0.45);
        let caret_color = c(t.accent);
        let rel_click = rel_owned.clone();
        div()
            .id(SharedString::from(format!("qdoc-block-{}-{}", rel, bid.0)))
            .flex_1()
            .min_w(px(0.))
            .h(px(height))
            .cursor_text()
            .child(canvas(
                move |bounds, _, _cx: &mut gpui::App| {
                    *bounds_rc.borrow_mut() = bounds;
                },
                move |bounds, _, window, cx| {
                    if let Some(sel) = &sel_disp {
                        if sel.end > sel.start {
                            if let (Some((ax, ay)), Some((bx, by))) = (
                                pos_in_lines(&lines_paint, sel.start, lh),
                                pos_in_lines(&lines_paint, sel.end, lh),
                            ) {
                                if (by - ay).abs() < 0.5 {
                                    window.paint_quad(gpui::fill(
                                        Bounds::new(
                                            point(
                                                bounds.origin.x + px(ax),
                                                bounds.origin.y + px(ay),
                                            ),
                                            gpui::size(px((bx - ax).max(0.)), px(lh)),
                                        ),
                                        sel_bg,
                                    ));
                                } else {
                                    let mut y = ay;
                                    while y <= by {
                                        window.paint_quad(gpui::fill(
                                            Bounds::new(
                                                point(bounds.origin.x, bounds.origin.y + px(y)),
                                                gpui::size(bounds.size.width, px(lh)),
                                            ),
                                            sel_bg,
                                        ));
                                        y += lh;
                                    }
                                }
                            }
                        }
                    }
                    let mut y = 0f32;
                    for (_, line, rows) in &lines_paint {
                        let _ = line.paint(
                            point(bounds.origin.x, bounds.origin.y + px(y)),
                            px(lh),
                            TextAlign::Left,
                            Some(bounds),
                            window,
                            cx,
                        );
                        y += *rows as f32 * lh;
                    }
                    if let Some(caret) = caret_disp {
                        if let Some((x, y)) = pos_in_lines(&lines_paint, caret, lh) {
                            window.paint_quad(gpui::fill(
                                Bounds::new(
                                    point(bounds.origin.x + px(x), bounds.origin.y + px(y + 2.)),
                                    gpui::size(px(2.), px(lh - 4.)),
                                ),
                                caret_color,
                            ));
                        }
                    }
                },
            ))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.qdoc_click(&rel_click, bid, event, cx);
                }),
            )
            .into_any_element()
    }

    fn qdoc_click(
        &mut self,
        rel: &str,
        bid: BlockId,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        let shift = event.modifiers.shift;
        let Some(state) = self.data.qdoc_states.get_mut(rel) else {
            return;
        };
        let offset = state.layouts.get(&bid).map(|layout| {
            let origin = layout.bounds.borrow().origin;
            let local = point(event.position.x - origin.x, event.position.y - origin.y);
            let disp = index_in_lines(
                &layout.lines,
                f32::from(local.x),
                f32::from(local.y),
                layout.line_h,
            );
            display_to_doc(&layout.map, disp)
        });
        // 点中行内公式对象：开源码编辑浮层（同时落光标）。
        let eq_src = offset.and_then(|off| {
            state
                .core
                .as_ref()
                .and_then(|core| core.equation_source(Pos::new(bid, off)))
                .map(|src| (off, src))
        });
        if let Some((off, src)) = eq_src {
            state.equation_edit = Some((bid, off, src));
        }
        if let Some(core) = &mut state.core {
            let pos = Pos::new(bid, offset.unwrap_or(0));
            if shift {
                core.sel.head = pos;
            } else {
                core.sel = Selection::caret(pos);
                core.clear_block_sel();
                state.sel_toolbar_dismissed = false;
                state.link_input = None;
            }
        }
        self.reset_blink();
        cx.notify();
    }
}

fn pos_in_lines(
    lines: &[(usize, Arc<WrappedLine>, usize)],
    byte: usize,
    lh: f32,
) -> Option<(f32, f32)> {
    let mut y = 0f32;
    for (i, (start, line, rows)) in lines.iter().enumerate() {
        let next_start = lines.get(i + 1).map(|(s, _, _)| *s).unwrap_or(usize::MAX);
        if byte < next_start || i + 1 == lines.len() {
            let local = byte.saturating_sub(*start).min(line.len());
            let pos = line.position_for_index(local, px(lh))?;
            return Some((f32::from(pos.x), y + f32::from(pos.y)));
        }
        y += *rows as f32 * lh;
    }
    None
}

fn index_in_lines(lines: &[(usize, Arc<WrappedLine>, usize)], x: f32, y: f32, lh: f32) -> usize {
    let mut top = 0f32;
    for (i, (start, line, rows)) in lines.iter().enumerate() {
        let h = *rows as f32 * lh;
        if y < top + h || i + 1 == lines.len() {
            let local = line
                .closest_index_for_position(point(px(x), px((y - top).max(0.))), px(lh))
                .unwrap_or_else(|i| i);
            return start + local.min(line.len());
        }
        top += h;
    }
    0
}

/// Image block for a vault-relative attachment path (paste/drop).
pub(crate) fn image_block(src: &str) -> Block {
    Block::new(
        BlockKind::Image {
            src_kind: "path".into(),
            src: src.to_string(),
            width: None,
            height: None,
            caption: None,
            crop: None,
            share: None,
        },
        RichText::default(),
    )
}

/// File block for a dropped non-image attachment.
pub(crate) fn file_block(src: &str, name: &str) -> Block {
    Block::new(
        BlockKind::File(model::FileBlock {
            src_kind: "path".into(),
            src: src.to_string(),
            name: name.to_string(),
            view: model::FileView::Card,
        }),
        RichText::default(),
    )
}

fn qdoc_placeholder(t: &Theme, ic: &str, label: &str) -> AnyElement {
    div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(6.))
        .bg(c(t.bg_secondary))
        .text_size(px(13.))
        .text_color(c(t.text_muted))
        .child(icon(ic, 15., c(t.text_faint)))
        .child(label.to_string())
        .into_any_element()
}

// --- caret movement over units ---------------------------------------

/// What a paste still owes after the core borrow ends: a clipboard
/// image must be written to the attachment folder by the caller
/// (vault access lives on AppView), then inserted as a block.
enum PasteOutcome {
    Done,
    Image(Vec<u8>),
}

/// Paste decision for a rich document, in order: our own copy
/// (stash text still on the clipboard) restores exact blocks; HTML
/// from another app (web/Feishu/Word) parses to blocks — unless it
/// is only pictures and the clipboard also carries the image bytes
/// themselves (copy-image / screenshot), which win over a remote
/// placeholder; spreadsheet TSV becomes a table; a bare clipboard
/// image (screenshot, copied picture) inserts as an image block;
/// otherwise the text reads as Markdown. Every path is one undo
/// step (core checkpoint). HTML over the cap falls back to the
/// text flavor rather than parsing unbounded input.
fn qdoc_paste_clipboard(
    core: &mut Core,
    text: Option<&str>,
    html: Option<&str>,
    image: Option<&[u8]>,
    stash: Option<&(String, Vec<Block>)>,
) -> PasteOutcome {
    const HTML_CAP: usize = 2_000_000;
    if let (Some(text), Some((stash_text, blocks))) = (text, stash) {
        if text == stash_text && !blocks.is_empty() {
            core.paste_blocks(blocks.clone());
            return PasteOutcome::Done;
        }
    }
    if let Some(html) = html.filter(|h| h.len() <= HTML_CAP) {
        let blocks = crate::qdoc::paste::html_to_blocks(html);
        if let Some(blocks) = crate::qdoc::paste::rich_paste(Some(blocks), text, image.is_some()) {
            if !blocks.is_empty() {
                core.paste_blocks(blocks);
                return PasteOutcome::Done;
            }
        }
    }
    if let Some(text) = text {
        if let Some(table) = crate::qdoc::paste::tsv_table(text) {
            core.paste_blocks(vec![table]);
            return PasteOutcome::Done;
        }
    }
    if let Some(bytes) = image {
        return PasteOutcome::Image(bytes.to_vec());
    }
    if let Some(text) = text {
        core.paste_markdown(text);
    }
    PasteOutcome::Done
}

fn qdoc_move(core: &mut Core, forward: bool, extend: bool) {
    if !extend && !core.sel.is_collapsed() {
        let (lo, hi) = core.ordered();
        core.sel = Selection::caret(if forward { hi } else { lo });
        return;
    }
    let head = core.sel.head;
    let units = core.units();
    let Some(idx) = units.iter().position(|u| u.id == head.block) else {
        return;
    };
    let text = core
        .text_of(head.block)
        .map(|t| t.text.clone())
        .unwrap_or_default();
    let next = if forward {
        if head.offset < text.len() {
            Pos::new(head.block, next_grapheme(&text, head.offset))
        } else if let Some(u) = units.get(idx + 1) {
            Pos::new(u.id, 0)
        } else {
            head
        }
    } else if head.offset > 0 {
        Pos::new(head.block, prev_grapheme(&text, head.offset))
    } else if idx > 0 {
        let u = &units[idx - 1];
        Pos::new(u.id, core.len_of(u.id))
    } else {
        head
    };
    if extend {
        core.sel.head = next;
    } else {
        core.sel = Selection::caret(next);
    }
}

fn qdoc_move_word(core: &mut Core, forward: bool, extend: bool) {
    let head = core.sel.head;
    let text = core
        .text_of(head.block)
        .map(|t| t.text.clone())
        .unwrap_or_default();
    let off = if forward {
        crate::qdoc::editor::core::next_word(&text, head.offset)
    } else {
        crate::qdoc::editor::core::prev_word(&text, head.offset)
    };
    if off == head.offset {
        qdoc_move(core, forward, extend);
        return;
    }
    let next = Pos::new(head.block, off);
    if extend {
        core.sel.head = next;
    } else {
        core.sel = Selection::caret(next);
    }
}

fn qdoc_move_unit(core: &mut Core, down: bool, extend: bool) {
    let head = core.sel.head;
    let units = core.units();
    let Some(idx) = units.iter().position(|u| u.id == head.block) else {
        return;
    };
    let target = if down {
        units.get(idx + 1)
    } else if idx > 0 {
        units.get(idx - 1)
    } else {
        None
    };
    if let Some(u) = target {
        let next = Pos::new(u.id, head.offset.min(core.len_of(u.id)));
        if extend {
            core.sel.head = next;
        } else {
            core.sel = Selection::caret(next);
        }
    }
}

fn qdoc_move_edge(core: &mut Core, end: bool, extend: bool) {
    let head = core.sel.head;
    let next = Pos::new(head.block, if end { core.len_of(head.block) } else { 0 });
    if extend {
        core.sel.head = next;
    } else {
        core.sel = Selection::caret(next);
    }
}

fn byte_to_utf16(text: &str, byte: usize) -> usize {
    text[..byte.min(text.len())].encode_utf16().count()
}

fn utf16_to_byte(text: &str, utf16: usize) -> usize {
    let mut units = 0;
    for (i, ch) in text.char_indices() {
        if units >= utf16 {
            return i;
        }
        units += ch.len_utf16();
    }
    text.len()
}

// Keep Align referenced for the alignment slice; pilot renders left.
#[allow(dead_code)]
fn _align(_: Align) {}
#[allow(dead_code)]
fn _hsla(_: Hsla) {}
#[allow(dead_code)]
fn _weight(_: FontWeight) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_qdoc_round_trips() {
        let xml = include_str!("../sample-vault/项目/富文档演示.xml");
        let doc = crate::qdoc::docxml::parse(xml).unwrap();
        let out = crate::qdoc::docxml::serialize(&doc);
        let doc2 = crate::qdoc::docxml::parse(&out).unwrap();
        assert_eq!(doc.blocks.len(), doc2.blocks.len());
        assert!(out.contains("<future-block"));
        assert!(out.contains("富文档演示"));
    }

    fn paste_core() -> Core {
        let mut doc = Document::default();
        doc.title = RichText::plain("文档");
        doc.blocks = vec![Block::text("")];
        Core::new(doc)
    }

    #[test]
    fn html_paste_structures_and_undoes_in_one_step() {
        // Feishu/web-style HTML: heading, nested list, todo, table;
        // script/style/javascript: links never survive.
        let mut core = paste_core();
        let html = "<h2>标题</h2><p>正文 <b>粗</b> <a href=\"javascript:alert(1)\">坏链</a></p>            <script>alert(1)</script><style>p{color:red}</style>            <ul><li>一<ul><li>子</li></ul></li><li><input type=checkbox checked> 已办</li></ul>            <table><tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr></table>";
        let _ = qdoc_paste_clipboard(&mut core, Some("标题\n正文"), Some(html), None, None);
        let xml = crate::qdoc::docxml::serialize(&core.doc);
        assert!(xml.contains("<h2>标题</h2>"), "{xml}");
        assert!(xml.contains("<b>粗</b>"), "{xml}");
        assert!(!xml.contains("javascript:"), "{xml}");
        assert!(!xml.contains("alert"), "{xml}");
        assert!(xml.contains("子"), "{xml}");
        assert!(
            xml.contains("<checkbox done=\"true\">已办</checkbox>"),
            "{xml}"
        );
        assert!(xml.contains("<table"), "{xml}");
        // One undo step removes the whole paste.
        assert!(core.undo());
        let xml = crate::qdoc::docxml::serialize(&core.doc);
        assert!(!xml.contains("标题"), "{xml}");
    }

    #[test]
    fn markdown_text_paste_structures() {
        let mut core = paste_core();
        qdoc_paste_clipboard(
            &mut core,
            Some("# 标题\n\n- 甲\n- 乙\n\n```rust\nfn x() {}\n```"),
            None,
            None,
            None,
        );
        let xml = crate::qdoc::docxml::serialize(&core.doc);
        assert!(xml.contains("<h1>标题</h1>"), "{xml}");
        assert!(xml.contains("甲") && xml.contains("乙"), "{xml}");
        assert!(xml.contains("fn x() {}"), "{xml}");
        assert!(core.undo());
        assert!(!crate::qdoc::docxml::serialize(&core.doc).contains("标题"));
    }

    #[test]
    fn own_copy_pastes_back_verbatim_via_stash() {
        let mut core = paste_core();
        let blocks = vec![Block::text("原样块")];
        let stash = ("原样块".to_string(), blocks);
        qdoc_paste_clipboard(
            &mut core,
            Some("原样块"),
            Some("<p>别的</p>"),
            None,
            Some(&stash),
        );
        let xml = crate::qdoc::docxml::serialize(&core.doc);
        assert!(xml.contains("原样块") && !xml.contains("别的"), "{xml}");
    }

    #[test]
    fn image_paste_decision() {
        let png = crate::image_ops::demo_png(4, 4);
        // Screenshot: image bytes + a filename text flavor. The
        // image wins; the filename must not paste as text.
        let mut core = paste_core();
        let out = qdoc_paste_clipboard(
            &mut core,
            Some("Screenshot 2026-12-26.png"),
            None,
            Some(&png),
            None,
        );
        assert!(matches!(out, PasteOutcome::Image(b) if b == png));
        // Copy-image from a browser: HTML is only an <img> (remote
        // placeholder); the bytes win.
        let mut core = paste_core();
        let out = qdoc_paste_clipboard(
            &mut core,
            Some("https://example.com/a.png"),
            Some("<img src=\"https://example.com/a.png\">"),
            Some(&png),
            None,
        );
        assert!(matches!(out, PasteOutcome::Image(_)));
        // Rich text that merely contains an image keeps its HTML.
        let mut core = paste_core();
        let out = qdoc_paste_clipboard(
            &mut core,
            Some("正文"),
            Some("<p>正文</p><img src=\"https://example.com/a.png\">"),
            Some(&png),
            None,
        );
        assert!(matches!(out, PasteOutcome::Done));
        assert!(crate::qdoc::docxml::serialize(&core.doc).contains("正文"));
        // Spreadsheet copy: TSV table beats the preview image.
        let mut core = paste_core();
        let out = qdoc_paste_clipboard(&mut core, Some("a\tb\n1\t2"), None, Some(&png), None);
        assert!(matches!(out, PasteOutcome::Done));
        assert!(crate::qdoc::docxml::serialize(&core.doc).contains("<table"));
    }

    #[test]
    fn qdoc_view_registers_platform_input_handler() {
        // Structural guard for the Mac "富文档没法编辑" bug: typing,
        // `/` and IME reach the block editor only through the
        // platform input handler registered in render_qdoc_view.
        // Staged demo screenshots bypass real typing, so pin the
        // registration in source.
        let src = include_str!("qdoc_ui.rs");
        let view = src
            .split("pub fn render_qdoc_view")
            .nth(1)
            .expect("render_qdoc_view exists");
        let view = view.split("fn qdoc_selection_toolbar").next().unwrap();
        assert!(
            view.contains("window.handle_input"),
            "render_qdoc_view must register window.handle_input or typing/IME/slash die on macOS"
        );
        assert!(
            view.contains("active_qdoc_rel"),
            "only the focused leaf registers"
        );
    }

    #[test]
    fn comments_round_trip_and_lost_anchor() {
        // 评论串+锚点经 DocxXML 往返保真；删锚点块后串保留、失锚可判。
        let mut doc = Document::default();
        doc.blocks = vec![Block::text("需要确认的段落文字"), Block::text("另一段")];
        let mut core = Core::new(doc);
        let bid = core.doc.blocks[0].id;
        core.sel = Selection {
            anchor: Pos::new(bid, 0),
            head: Pos::new(bid, 6),
        };
        let id = core
            .add_comment("zhao", RichText::plain("确认一下"))
            .expect("comment anchored");
        core.reply_comment(&id, "Muse", RichText::plain("好的"));
        let xml = crate::qdoc::docxml::serialize(&core.doc);
        assert!(xml.contains("<comments>"), "{xml}");
        assert!(xml.contains("comment-ids"), "{xml}");
        let back = crate::qdoc::docxml::parse(&xml).unwrap();
        assert_eq!(back.comments.len(), 1);
        assert_eq!(back.comments[0].replies.len(), 2);
        assert!(crate::qdoc::comments::anchored(&back).contains(&id));
        // 删锚点块：串保留，anchored 不再含它（面板显失锚）。
        let back_bid = back.blocks[0].id;
        let mut core2 = Core::new(back);
        core2.delete_block(back_bid);
        assert_eq!(core2.doc.comments.len(), 1);
        assert!(!crate::qdoc::comments::anchored(&core2.doc).contains(&id));
        // 解决/重开与删除。
        assert!(core2.solve_comment(&id, Some("zhao")));
        assert!(core2.doc.comments[0].solved.is_some());
        assert!(core2.delete_comment(&id));
        assert!(core2.doc.comments.is_empty());
    }

    #[test]
    fn equation_block_and_inline_label() {
        let mut doc = Document::default();
        doc.blocks = vec![Block::text("")];
        let mut core = Core::new(doc);
        let bid = core.doc.blocks[0].id;
        core.sel = Selection::caret(Pos::new(bid, 0));
        let pos = core.insert_equation(r"\frac{a}{b}").expect("equation");
        let block = core.block(pos.block).unwrap();
        assert_eq!(sole_equation(&block.text).as_deref(), Some(r"\frac{a}{b}"));
        core.set_equation_source(pos, "x^2");
        assert_eq!(core.equation_source(pos).as_deref(), Some("x^2"));
        let xml = crate::qdoc::docxml::serialize(&core.doc);
        assert!(xml.contains("<latex>x^2</latex>"), "{xml}");
    }

    #[test]
    fn slash_menu_finds_datatable() {
        for q in ["多维表", "dwb", "datatable", "sqlite"] {
            let items = filter_slash(q);
            assert!(
                items.iter().any(|i| i.kind == SlashKind::DataTable),
                "query {q}"
            );
        }
        // Not a convert target (needs a file pick first).
        assert!(slash_block_kind(SlashKind::DataTable).is_none());
    }

    #[test]
    fn columns_and_merged_table_round_trip() {
        // New columns block: two 0.5 columns, each with a paragraph,
        // serializes to <grid><column width-ratio> and parses back.
        let grid = new_columns_block();
        assert_eq!(grid.children.len(), 2);
        let mut doc = Document::default();
        doc.blocks = vec![grid];
        let xml = crate::qdoc::docxml::serialize(&doc);
        assert!(xml.contains("<grid>"), "{xml}");
        assert!(xml.contains("width-ratio=\"0.5\""), "{xml}");
        let back = crate::qdoc::docxml::parse(&xml).unwrap();
        match &back.blocks[0].kind {
            BlockKind::Grid => {
                assert_eq!(back.blocks[0].children.len(), 2);
            }
            k => panic!("grid expected, got {k:?}"),
        }
        // Ratio normalization + stacking thresholds.
        assert_eq!(normalized_ratios(&[0.6, 0.4]), vec![0.6, 0.4]);
        assert_eq!(normalized_ratios(&[2., 1.]), vec![2. / 3., 1. / 3.]);
        assert_eq!(normalized_ratios(&[0., 0.]), vec![0.5, 0.5]);
        assert!(columns_stacked(480., &[0.5, 0.5]));
        assert!(!columns_stacked(720., &[0.6, 0.4]));
        assert!(columns_stacked(720., &[0.9, 0.1]));
        // Sample doc carries a merged table + grid; spans survive.
        let xml = include_str!("../sample-vault/项目/富文档演示.xml");
        let doc = crate::qdoc::docxml::parse(xml).unwrap();
        let out = crate::qdoc::docxml::serialize(&doc);
        assert!(out.contains("colspan=\"2\""), "merged header kept");
        assert!(out.contains("rowspan=\"2\""), "merged cell kept");
        assert!(out.contains("width-ratio=\"0.6\""), "column ratio kept");
        let doc2 = crate::qdoc::docxml::parse(&out).unwrap();
        assert_eq!(
            crate::qdoc::docxml::serialize(&doc2),
            out,
            "serialize is a fixed point"
        );
    }

    #[test]
    fn grid_column_ops_preserve_content() {
        let xml = "<title>t</title><grid><column width-ratio=\"0.6\"><p>左</p></column>\
                   <column width-ratio=\"0.4\"><p>右</p></column></grid>";
        let doc = crate::qdoc::docxml::parse(xml).unwrap();
        let mut core = Core::new(doc);
        let grid = core.doc.blocks[0].id;
        // Ratio write-back.
        core.begin_structural_edit();
        core.grid_set_ratios_live(grid, &[0.7, 0.3]);
        let out = crate::qdoc::docxml::serialize(&core.doc);
        assert!(out.contains("width-ratio=\"0.7\""), "{out}");
        // Add a column: ratios rebalance, caret paragraph returned.
        let para = core.grid_add_column(grid, 1).unwrap();
        assert_eq!(core.doc.blocks[0].children.len(), 3);
        assert!(core.block(para).is_some());
        // Remove the right column: its content moves, not lost.
        let right = core.doc.blocks[0].children[2].id;
        assert!(core.grid_remove_column(grid, right));
        let out = crate::qdoc::docxml::serialize(&core.doc);
        assert!(out.contains("左") && out.contains("右"), "{out}");
        assert_eq!(core.doc.blocks[0].children.len(), 2);
        // Undo restores the removed column.
        core.undo();
        assert_eq!(core.doc.blocks[0].children.len(), 3);
    }

    #[test]
    fn slash_filter_chinese_pinyin_english() {
        assert_eq!(filter_slash("").len(), SLASH_ITEMS.len());
        let labels = |q: &str| filter_slash(q).iter().map(|i| i.label).collect::<Vec<_>>();
        assert_eq!(labels("标题"), vec!["一级标题", "二级标题", "三级标题"]);
        assert_eq!(labels("bt2"), vec!["二级标题"]);
        assert_eq!(labels("db"), vec!["待办事项"]);
        assert_eq!(labels("table"), vec!["表格", "多维表"]);
        assert_eq!(labels("fgx"), vec!["分割线"]);
        assert_eq!(labels("分栏"), vec!["分栏"]);
        assert_eq!(labels("fl"), vec!["分栏"]);
        assert!(labels("不存在的东西").is_empty());
        // Divider/table insert as blocks; the rest convert in place.
        assert!(slash_block_kind(SlashKind::Divider).is_none());
        assert!(slash_block_kind(SlashKind::Table).is_none());
        assert!(matches!(
            slash_block_kind(SlashKind::Todo),
            Some(BlockKind::Todo { done: false })
        ));
        match &new_table_block().kind {
            BlockKind::Table(t) => {
                assert_eq!(t.rows.len(), 3);
                assert!(t.rows.iter().all(|r| r.len() == 3));
            }
            _ => panic!("table block expected"),
        }
    }

    #[test]
    fn qdoc_image_resolution_fenced_to_vault() {
        let root = std::env::temp_dir().join(format!("obnote-qdoc-img-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("附件")).unwrap();
        std::fs::create_dir_all(root.join("项目")).unwrap();
        std::fs::write(root.join("附件/a.png"), b"x").unwrap();
        // Doc-relative with .. staying inside the vault.
        assert_eq!(
            resolve_qdoc_image(&root, "项目/doc.xml", "../附件/a.png"),
            Some(root.join("附件/a.png"))
        );
        // Vault-root relative fallback.
        assert_eq!(
            resolve_qdoc_image(&root, "项目/doc.xml", "附件/a.png"),
            Some(root.join("附件/a.png"))
        );
        // Escapes / remote / absolute / missing all reject.
        assert_eq!(
            resolve_qdoc_image(&root, "项目/doc.xml", "../../etc/passwd"),
            None
        );
        assert_eq!(resolve_qdoc_image(&root, "doc.xml", "../outside.png"), None);
        assert_eq!(
            resolve_qdoc_image(&root, "doc.xml", "https://example.com/a.png"),
            None
        );
        assert_eq!(resolve_qdoc_image(&root, "doc.xml", "/etc/passwd"), None);
        assert_eq!(
            resolve_qdoc_image(&root, "doc.xml", "附件/missing.png"),
            None
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn drag_reorder_keeps_nested_subtree_and_refuses_own_descendant() {
        // Model-level drag: move a bullet with a nested child after a
        // later sibling; hierarchy inside the subtree is preserved,
        // and dropping onto its own descendant is refused.
        let xml = "<title>t</title><ul><li>父<ul><li>子</li></ul></li><li>乙</li></ul><p>尾</p>";
        let doc = crate::qdoc::docxml::parse(xml).unwrap();
        let mut core = Core::new(doc);
        let parent = core.doc.blocks[0].id;
        let child = core.doc.blocks[0].children[0].id;
        let tail = core.doc.blocks[2].id;
        assert!(!core.move_blocks(&[parent], child, DropPlace::After));
        assert!(core.move_blocks(&[parent], tail, DropPlace::After));
        let texts: Vec<&str> = core
            .doc
            .blocks
            .iter()
            .map(|b| b.text.text.as_str())
            .collect();
        assert_eq!(texts, vec!["乙", "尾", "父"]);
        let moved = core.block(parent).unwrap();
        assert_eq!(moved.children.len(), 1);
        assert_eq!(moved.children[0].text.text, "子");
    }

    #[test]
    fn slash_and_block_menus_occlude_and_drag_uses_gpui_threshold() {
        // Structural guard (menu-click-dead lesson): overlay panels
        // must occlude + stop propagation, and block drag must go
        // through GPUI on_drag (2px threshold), never hand-rolled.
        let src = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/qdoc_ui.rs"),
        )
        .unwrap();
        let src = src.split("#[cfg(test)]").next().unwrap();
        assert!(src.matches(".occlude()").count() >= 2, "menus must occlude");
        assert!(src.contains(".on_drag("), "grip must use GPUI on_drag");
        assert!(
            !src.contains("external_drag_payload("),
            "drag payload must not leave the window"
        );
    }

    #[test]
    fn display_map_snaps_inline_objects() {
        let rt = crate::qdoc::model::RichText::plain("你好世界");
        let (disp, map) = super::display_text(&rt);
        assert_eq!(disp, "你好世界");
        assert_eq!(super::display_to_doc(&map, 6), 6);
        assert_eq!(super::doc_to_display(&map, 3), 3);
    }
}

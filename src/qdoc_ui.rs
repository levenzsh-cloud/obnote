//! 富文档 (.xml) UI: block editor over the ported Quiet core
//! (`crate::qdoc`). Second document form beside `.md` — the block tree
//! is the truth here, DocxXML on disk; the two editors coexist and
//! never convert each other. Pilot slice: core blocks render + edit
//! (typing/enter/backspace/arrows/selection/undo/IME/markdown
//! shortcuts); columns, merged cells, board blocks, slash menu, drag
//! handles and plugin editor block-addressing are later slices
//! (see docs/qdoc.md).

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    canvas, div, point, prelude::*, px, AnyElement, Bounds, ClipboardItem, Context, FontWeight,
    Hsla, MouseButton, MouseDownEvent, Pixels, SharedString, TextAlign, TextRun, UnderlineStyle,
    Window, WrappedLine,
};

use crate::icons::icon;
use crate::qdoc::editor::core::{next_grapheme, prev_grapheme, Core, Pos, Selection, TITLE};
use crate::qdoc::model::{Align, Block, BlockId, BlockKind, Document, Marks, RichText};
use crate::qdoc::{docxml, model};
use crate::*;

/// Per-file UI state for one open 富文档.
#[derive(Default)]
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
                Some(model::InlineKind::Equation(src)) => format!("${src}$"),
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
            BlockKind::Grid | BlockKind::Column { .. } => {
                // Columns are a later slice; children render stacked
                // so nothing is hidden or lost.
                collect_rows(&b.children, depth, quote, callout, out);
            }
            _ => {
                out.push(Row {
                    block: b,
                    depth,
                    quote,
                    callout,
                });
                if !b.folded {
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
        let path = self.index.root.join(rel);
        let stamp = file_stamp(&path);
        let state = self.qdoc_states.entry(rel.to_string()).or_default();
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
                state.core = None;
                state.stamp = stamp;
                state.error = Some(format!("打开富文档失败：{e}"));
            }
        }
    }

    /// Serialize + atomic write when the core is dirty.
    pub(crate) fn qdoc_save(&mut self, rel: &str) {
        let Some(state) = self.qdoc_states.get_mut(rel) else {
            return;
        };
        let Some(core) = &mut state.core else { return };
        if !core.dirty {
            return;
        }
        let xml = docxml::serialize(&core.doc);
        match vaultfs::atomic_write(&self.index.root, rel, xml.as_bytes()) {
            Ok(()) => {
                core.dirty = false;
                state.stamp = file_stamp(&self.index.root.join(rel));
            }
            Err(e) => {
                self.status_msg = format!("保存富文档失败：{e}");
            }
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
        while self.index.root.join(&rel).exists() {
            n += 1;
            rel = format!("{prefix}未命名富文档 {n}.xml");
        }
        let mut doc = Document::default();
        doc.title = RichText::plain("未命名富文档");
        let xml = docxml::serialize(&doc);
        match vaultfs::atomic_write(&self.index.root, &rel, xml.as_bytes()) {
            Ok(()) => {
                self.index.upsert_other_file(&rel);
                self.open_note(&rel);
                self.status_msg = format!("已新建富文档 {rel}");
            }
            Err(e) => self.status_msg = format!("新建富文档失败：{e}"),
        }
    }

    /// Type text through the core's typing pipeline (pairing, smart
    /// punctuation, markdown block/inline shortcuts), as the upstream
    /// view does per character.
    fn qdoc_type(&mut self, rel: &str, text: &str) {
        let Some(state) = self.qdoc_states.get_mut(rel) else {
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
        self.qdoc_save(rel);
    }

    /// Control keys for the active 富文档. Returns true when handled.
    pub fn qdoc_key(&mut self, ks: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(rel) = self.active_qdoc_rel() else {
            return false;
        };
        if self
            .qdoc_states
            .get(&rel)
            .map(|s| s.marked.is_some())
            .unwrap_or(false)
        {
            return false; // IME composition owns the keyboard
        }
        self.qdoc_ensure(&rel);
        let secondary = ks.modifiers.control || ks.modifiers.platform;
        let shift = ks.modifiers.shift;
        let alt = ks.modifiers.alt;
        let mut handled = true;
        {
            let Some(state) = self.qdoc_states.get_mut(&rel) else {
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
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                }
                "x" if secondary => {
                    let text = core.selected_text();
                    if !text.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        core.delete_selection();
                    }
                }
                "v" if secondary => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                        core.paste_text(&text);
                    }
                }
                "escape" => core.clear_block_sel(),
                _ => handled = false,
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
        !self.palette_open
            && !self.settings_open
            && self.context_menu.is_none()
            && self.confirm.is_none()
            && self
                .active_qdoc_rel()
                .and_then(|rel| self.qdoc_states.get(&rel))
                .map(|s| s.core.is_some())
                .unwrap_or(false)
    }

    fn qdoc_ime_text(&self) -> Option<(String, usize, Option<Range<usize>>)> {
        let rel = self.active_qdoc_rel()?;
        let state = self.qdoc_states.get(&rel)?;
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
            if let Some(state) = self.qdoc_states.get_mut(&rel) {
                if let Some(marked) = state.marked.take() {
                    self.qdoc_type(&rel, &marked);
                }
            }
        }
    }

    pub(crate) fn qdoc_input_commit(&mut self, _range: Option<Range<usize>>, text: &str) {
        if let Some(rel) = self.active_qdoc_rel() {
            if let Some(state) = self.qdoc_states.get_mut(&rel) {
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
            if let Some(state) = self.qdoc_states.get_mut(&rel) {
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
        let (x, y, h) = self.qdoc_states.get(&rel)?.caret_rect?;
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
        let Some(state) = self.qdoc_states.get(rel) else {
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
        let width = (rect.2 - 96.).clamp(320., 760.);
        let (sel_lo, sel_hi) = core.ordered();
        let units = core.units();
        let unit_idx: HashMap<BlockId, usize> =
            units.iter().enumerate().map(|(i, u)| (u.id, i)).collect();

        let mut rows = Vec::new();
        collect_rows(&doc.blocks, 0, false, false, &mut rows);

        let mut col = div()
            .id(SharedString::from(format!("qdoc-scroll-{rel}")))
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .py(px(28.));
        let mut page = div().w(px(width)).flex().flex_col().gap(px(2.));

        // Title (editable, TITLE unit).
        page = page.child(self.qdoc_text_row(
            &rel_owned, TITLE, &doc.title, 30., 40., true, &marked, sel_lo, sel_hi, &unit_idx,
            width, window, cx,
        ));
        page = page.child(div().h(px(14.)));

        let mut ordered_n = 0usize;
        for row in &rows {
            let b = row.block;
            if matches!(b.kind, BlockKind::Ordered { .. }) {
                ordered_n += 1;
            } else {
                ordered_n = 0;
            }
            page = page.child(self.qdoc_block_row(
                &rel_owned, row, ordered_n, &marked, sel_lo, sel_hi, &unit_idx, width, window, cx,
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
                        if let Some(s) = this.qdoc_states.get_mut(&rel_tail) {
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let b = row.block;
        let indent = row.depth as f32 * 24.;
        let inner_w = width - indent - 28.;
        let mut wrap = div()
            .flex()
            .flex_row()
            .ml(px(indent))
            .when(row.quote, |d| {
                d.border_l_2().border_color(c(t.border)).pl(px(12.))
            })
            .when(row.callout, |d| {
                d.bg(rgb(t.accent_deep).opacity(0.08)).rounded(px(6.))
            });

        let (fs, lh, bold) = match &b.kind {
            BlockKind::Heading { level, .. } => match level {
                1 => (26., 34., true),
                2 => (21., 28., true),
                3 => (17., 24., true),
                _ => (15., 22., true),
            },
            BlockKind::Code { .. } => (13., 19., false),
            _ => (15., 24., false),
        };

        // Prefix column (bullet / number / checkbox / callout emoji).
        let rel_prefix = rel.to_string();
        let bid = b.id;
        let prefix: AnyElement = match &b.kind {
            BlockKind::Bullet => div()
                .w(px(28.))
                .flex_none()
                .text_size(px(15.))
                .line_height(px(lh))
                .text_color(c(t.text_muted))
                .child("•")
                .into_any_element(),
            BlockKind::Ordered { seq } => div()
                .w(px(28.))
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
                    .w(px(28.))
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
                            if let Some(s) = this.qdoc_states.get_mut(&rel_prefix) {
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
                .w(px(28.))
                .flex_none()
                .text_size(px(15.))
                .line_height(px(lh))
                .child(if emoji.is_empty() {
                    "💡".into()
                } else {
                    emoji.clone()
                })
                .into_any_element(),
            _ => div().w(px(28.)).flex_none().into_any_element(),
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
                .rounded(px(6.))
                .bg(c(t.code_bg))
                .px(px(12.))
                .py(px(8.))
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
                    inner_w - 24.,
                    window,
                    cx,
                ))
                .into_any_element(),
            BlockKind::Table(table) => self.qdoc_table(
                rel, b, table, marked, sel_lo, sel_hi, unit_idx, inner_w, window, cx,
            ),
            BlockKind::Image { src, caption, .. } => {
                let label = caption.clone().unwrap_or_else(|| src.clone());
                qdoc_placeholder(&t, "image", &format!("图片 · {label}"))
            }
            BlockKind::Raw { tag, .. } => {
                qdoc_placeholder(&t, "code", &format!("未支持的块 <{tag}>（原样保留）"))
            }
            BlockKind::Board(_) => qdoc_placeholder(&t, "shapes", "画板块（原样保留，暂不可编辑）"),
            BlockKind::DataTable(_) => {
                qdoc_placeholder(&t, "table", "数据表块（后续刀联动多维表）")
            }
            BlockKind::Embed { .. } => qdoc_placeholder(&t, "link", "嵌入块"),
            BlockKind::Html(_) => qdoc_placeholder(&t, "code", "HTML 块（原样保留）"),
            BlockKind::File(f) => qdoc_placeholder(&t, "paperclip", &format!("文件 · {}", f.name)),
            BlockKind::Countdown(_) => qdoc_placeholder(&t, "calendar-clock", "倒计时块"),
            BlockKind::SubPageList => qdoc_placeholder(&t, "list", "子页面列表"),
            BlockKind::Quote
            | BlockKind::Callout { .. }
            | BlockKind::Grid
            | BlockKind::Column { .. } => div().flex_1().into_any_element(),
            _ => self.qdoc_text_row(
                rel, bid, &b.text, fs, lh, bold, marked, sel_lo, sel_hi, unit_idx, inner_w, window,
                cx,
            ),
        };
        wrap.child(body).into_any_element()
    }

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
        let t = self.theme();
        let ncols = table.col_widths.len().max(1);
        let cell_w = width / ncols as f32;
        let mut grid = div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .border_1()
            .border_color(c(t.border))
            .rounded(px(6.))
            .overflow_hidden();
        if let Some(caption) = &table.caption {
            grid = grid.child(
                div()
                    .px(px(10.))
                    .py(px(4.))
                    .text_size(px(12.))
                    .text_color(c(t.text_muted))
                    .child(caption.clone()),
            );
        }
        for (ri, row) in table.rows.iter().enumerate() {
            let mut line = div().flex().flex_row();
            for (ci, cell) in row.iter().enumerate() {
                let header = ri < table.header_rows || (table.header_col && ci == 0);
                let mut cell_div = div()
                    .w(px(cell_w))
                    .flex_none()
                    .px(px(8.))
                    .py(px(5.))
                    .border_r_1()
                    .border_b_1()
                    .border_color(c(t.border))
                    .when(header, |d| d.bg(c(t.bg_secondary)));
                if cell.is_covered() {
                    cell_div = cell_div.bg(c(t.bg_secondary));
                } else if let Some(first) = cell.blocks.first() {
                    cell_div = cell_div.child(self.qdoc_text_row(
                        rel,
                        first.id,
                        &first.text,
                        13.5,
                        20.,
                        header,
                        marked,
                        sel_lo,
                        sel_hi,
                        unit_idx,
                        cell_w - 16.,
                        window,
                        cx,
                    ));
                    for extra in cell.blocks.iter().skip(1) {
                        cell_div = cell_div.child(self.qdoc_text_row(
                            rel,
                            extra.id,
                            &extra.text,
                            13.5,
                            20.,
                            false,
                            marked,
                            sel_lo,
                            sel_hi,
                            unit_idx,
                            cell_w - 16.,
                            window,
                            cx,
                        ));
                    }
                }
                line = line.child(cell_div);
            }
            let _ = block;
            grid = grid.child(line);
        }
        grid.into_any_element()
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
                background_color: marks
                    .bg_color
                    .as_ref()
                    .and_then(|bg| named_color(&bg.0, &t))
                    .map(c)
                    .or(if marks.code {
                        Some(c(t.inline_code_bg))
                    } else {
                        None
                    }),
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
        if let Some(state) = self.qdoc_states.get_mut(rel) {
            let entry = state.layouts.entry(bid).or_insert_with(|| BlockLayout {
                bounds: Rc::new(RefCell::new(Bounds::default())),
                lines: lines.clone(),
                line_h: lh,
                map: map.clone(),
            });
            entry.lines = lines.clone();
            entry.line_h = lh;
            entry.map = map.clone();
            if let Some(caret) = caret_disp {
                if let Some((x, y)) = pos_in_lines(&lines, caret, lh) {
                    let b = *entry.bounds.borrow();
                    state.caret_rect =
                        Some((f32::from(b.origin.x) + x, f32::from(b.origin.y) + y, lh));
                }
            }
        }

        let bounds_rc = self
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
        let Some(state) = self.qdoc_states.get_mut(rel) else {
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
        if let Some(core) = &mut state.core {
            let pos = Pos::new(bid, offset.unwrap_or(0));
            if shift {
                core.sel.head = pos;
            } else {
                core.sel = Selection::caret(pos);
                core.clear_block_sel();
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

    #[test]
    fn display_map_snaps_inline_objects() {
        let rt = crate::qdoc::model::RichText::plain("你好世界");
        let (disp, map) = super::display_text(&rt);
        assert_eq!(disp, "你好世界");
        assert_eq!(super::display_to_doc(&map, 6), 6);
        assert_eq!(super::doc_to_display(&map, 3), 3);
    }
}

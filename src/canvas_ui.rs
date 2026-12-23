//! Canvas UI: JSON Canvas whiteboard (text/file/link/group cards,
//! edges with sides/arrows/labels), pan/zoom, drag, box select,
//! connect ports, resize handles, colors, copy/paste, undo/redo.
//! Pure model + format live in `canvas`; this is the GPUI surface,
//! Obsidian-shaped (dot grid, card chrome, floating toolbar).

use std::collections::HashSet;
use std::ops::Range;
use std::time::Duration;

use gpui::{
    canvas as gpui_canvas, div, img, point, prelude::*, px, AnyElement,
    Context, CursorStyle, ElementInputHandler, FontWeight, HighlightStyle,
    Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PathBuilder, ScrollDelta, ScrollEvent, SharedString, StyledText,
    UnderlineStyle,
};

use crate::canvas::{
    self, CanvasDoc, CanvasNode, End, History, NodeKind, Point as CPoint,
    Rect as CRect, Side,
};
use crate::editor::EditorState;
use crate::icons::icon;
use crate::menu::MenuItem as M;
use crate::*;

#[derive(Clone)]
enum CanvasDrag {
    Pan { start: (f32, f32), pan: (f32, f32) },
    Move {
        ids: Vec<String>,
        start_world: (f32, f32),
        orig: Vec<(String, i64, i64)>,
        moved: bool,
    },
    Resize {
        id: String,
        start_world: (f32, f32),
        orig: (i64, i64),
    },
    Box {
        start: (f32, f32),
        current: (f32, f32),
        additive: bool,
    },
    Connect {
        from_id: String,
        from_side: Side,
        current_world: (f32, f32),
    },
}

/// Inline text editing of one card. The buffer is a full
/// `EditorState` (the note editor's kernel) so platform IME
/// composition — marked text, candidate window, commit/cancel —
/// works exactly like in notes and the AI input, instead of the old
/// `key_char`-append buffer that could not compose CJK at all.
pub struct CanvasEdit {
    id: String,
    editor: EditorState,
}

/// Render snapshot of the editing card:
/// (node id, text, marked range, anchor, head).
type CanvasEditSnapshot = (String, String, Option<Range<usize>>, usize, usize);

impl CanvasEdit {
    fn new(id: String, text: String) -> CanvasEdit {
        let mut editor = EditorState::new(text);
        editor.anchor = editor.text.len();
        editor.head = editor.text.len();
        CanvasEdit { id, editor }
    }
}

pub struct CanvasState {
    doc: CanvasDoc,
    history: History,
    error: Option<String>,
    pan: (f32, f32),
    zoom: f32,
    selection: HashSet<String>,
    selected_edge: Option<String>,
    drag: Option<CanvasDrag>,
    /// Inline text editing (text card body or group label).
    editing: Option<CanvasEdit>,
    /// Approximate caret position in window coordinates
    /// (x, y, line height), refreshed while rendering the editing
    /// card; feeds the IME candidate-window bounds.
    edit_caret: (f32, f32, f32),
    /// A link-card drag just ended: swallow the click GPUI
    /// synthesizes on mouse-up so dragging a link card does not
    /// also pop the open-link confirmation.
    suppress_link_click: bool,
    clipboard: Vec<CanvasNode>,
    viewport: (f32, f32),
    fitted: bool,
    save_gen: u64,
    demo: bool,
}

impl CanvasState {
    fn load(root: &std::path::Path, rel: &str, demo: bool) -> CanvasState {
        let (doc, error) = match std::fs::read_to_string(root.join(rel)) {
            Ok(text) => match CanvasDoc::parse(&text) {
                Ok(doc) => (doc, None),
                Err(e) => (
                    CanvasDoc::new(),
                    Some(format!("Canvas 解析失败（未覆盖原文件）：{e}")),
                ),
            },
            Err(_) => (CanvasDoc::new(), None),
        };
        CanvasState {
            doc,
            history: History::new(),
            error,
            pan: (0., 0.),
            zoom: 1.0,
            selection: HashSet::new(),
            selected_edge: None,
            drag: None,
            editing: None,
            edit_caret: (0., 0., 18.),
            suppress_link_click: false,
            clipboard: Vec::new(),
            viewport: (900., 700.),
            fitted: false,
            save_gen: 0,
            demo,
        }
    }

    fn to_screen(&self, wx: f32, wy: f32) -> (f32, f32) {
        (
            self.viewport.0 / 2. + self.pan.0 + wx * self.zoom,
            self.viewport.1 / 2. + self.pan.1 + wy * self.zoom,
        )
    }

    fn to_world(&self, sx: f32, sy: f32) -> (f32, f32) {
        (
            (sx - self.viewport.0 / 2. - self.pan.0) / self.zoom,
            (sy - self.viewport.1 / 2. - self.pan.1) / self.zoom,
        )
    }

    fn fit(&mut self) {
        if let Some(bounds) = self.doc.content_bounds(None) {
            let (bw, bh) = (bounds.width as f32, bounds.height as f32);
            if bw > 0. && bh > 0. {
                self.zoom = ((self.viewport.0 - 80.) / bw)
                    .min((self.viewport.1 - 80.) / bh)
                    .clamp(0.08, 1.6);
                let (cx, cy) = (
                    (bounds.x + bounds.width / 2.) as f32,
                    (bounds.y + bounds.height / 2.) as f32,
                );
                self.pan = (-cx * self.zoom, -cy * self.zoom);
            }
        }
        self.fitted = true;
    }
}

impl AppView {
    fn canvas_state(&mut self, rel: &str) -> &mut CanvasState {
        let root = self.index.root.clone();
        let demo = std::env::var("OBNOTE_DEMO").unwrap_or_default() == "canvas";
        self.canvas_states
            .entry(rel.to_string())
            .or_insert_with(|| CanvasState::load(&root, rel, demo))
    }

    fn active_canvas_rel(&self) -> Option<String> {
        self.active_rel().filter(|r| r.ends_with(".canvas"))
    }

    /// Debounced atomic save (600ms after last edit).
    fn canvas_schedule_save(&mut self, rel: &str, cx: &mut Context<Self>) {
        let gen = {
            let st = self.canvas_state(rel);
            st.save_gen += 1;
            st.save_gen
        };
        let rel = rel.to_string();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(600))
                .await;
            let _ = this.update(cx, |this, _cx| {
                let Some(st) = this.canvas_states.get(&rel) else {
                    return;
                };
                if st.save_gen != gen || st.error.is_some() {
                    return;
                }
                let json = st.doc.to_json();
                let root = this.index.root.clone();
                if let Err(e) = vaultfs::atomic_write(&root, &rel, json.as_bytes()) {
                    this.status_msg = format!("Canvas 保存失败：{e}");
                } else {
                    this.self_writes.insert(
                        rel.clone(),
                        (vaultfs::content_hash(json.as_bytes()), Instant::now()),
                    );
                    this.index.upsert_other_file(&rel);
                }
            });
        })
        .detach();
    }

    fn canvas_push_history(&mut self, rel: &str) {
        let st = self.canvas_state(rel);
        let before = st.doc.clone();
        st.history.push(&before);
    }

    pub fn new_canvas(&mut self) {
        let folder = self
            .settings
            .new_note_folder
            .trim()
            .trim_matches('/')
            .to_string();
        let base = if folder.is_empty() {
            "未命名 Canvas".to_string()
        } else {
            format!("{folder}/未命名 Canvas")
        };
        let mut rel = format!("{base}.canvas");
        let mut n = 1;
        while self.index.root.join(&rel).exists() {
            n += 1;
            rel = format!("{base} {n}.canvas");
        }
        let mut doc = CanvasDoc::new();
        doc.add_text(-160, -60, 320, 120, "双击编辑这张卡片");
        let json = doc.to_json();
        match vaultfs::atomic_write(&self.index.root.clone(), &rel, json.as_bytes()) {
            Ok(()) => {
                self.index.upsert_other_file(&rel);
                self.open_note(&rel);
                self.status_msg = format!("已新建 Canvas：{}", index::title_of(&rel));
            }
            Err(e) => self.status_msg = format!("新建 Canvas 失败：{e}"),
        }
    }

    pub fn canvas_add_node(&mut self, kind: &str, cx: &mut Context<Self>) {
        let Some(rel) = self.active_canvas_rel() else {
            return;
        };
        self.canvas_push_history(&rel);
        let center_note = self
            .recent_notes
            .iter()
            .find(|r| r.ends_with(".md"))
            .cloned()
            .or_else(|| self.index.entries.keys().next().cloned());
        let id = {
            let st = self.canvas_state(&rel);
            let (wx, wy) = st.to_world(st.viewport.0 / 2., st.viewport.1 / 2.);
            let (x, y) = (wx as i64, wy as i64);
            match kind {
                "file" => center_note.map(|note| {
                    st.doc.add_file(x - 180, y - 110, 360, 220, note.clone(), None)
                }),
                "link" => Some(st.doc.add_link(
                    x - 200,
                    y - 60,
                    400,
                    120,
                    "https://example.com",
                )),
                "group" => Some(st.doc.add_group(
                    x - 300,
                    y - 200,
                    600,
                    400,
                    Some("分组".to_string()),
                )),
                _ => Some(st.doc.add_text(x - 160, y - 60, 320, 120, "新卡片")),
            }
        };
        if let Some(id) = id {
            let st = self.canvas_state(&rel);
            st.selection = [id].into_iter().collect();
            st.selected_edge = None;
            self.canvas_schedule_save(&rel, cx);
        }
    }

    pub fn canvas_delete_selection(&mut self, cx: &mut Context<Self>) {
        let Some(rel) = self.active_canvas_rel() else {
            return;
        };
        self.canvas_push_history(&rel);
        let st = self.canvas_state(&rel);
        if let Some(edge) = st.selected_edge.take() {
            st.doc.remove_edge(&edge);
        }
        let ids: Vec<String> = st.selection.drain().collect();
        for id in &ids {
            st.doc.remove_node(id);
        }
        self.canvas_schedule_save(&rel, cx);
    }

    pub fn canvas_duplicate_selection(&mut self, cx: &mut Context<Self>) {
        let Some(rel) = self.active_canvas_rel() else {
            return;
        };
        self.canvas_push_history(&rel);
        let st = self.canvas_state(&rel);
        let ids: Vec<String> = st.selection.iter().cloned().collect();
        let new_ids = st.doc.duplicate_nodes(&ids, 32, 32);
        st.selection = new_ids.into_iter().collect();
        self.canvas_schedule_save(&rel, cx);
    }

    pub fn canvas_set_color(&mut self, color: Option<String>, cx: &mut Context<Self>) {
        let Some(rel) = self.active_canvas_rel() else {
            return;
        };
        self.canvas_push_history(&rel);
        let st = self.canvas_state(&rel);
        if let Some(edge) = st.selected_edge.clone() {
            st.doc.set_edge_color(&edge, color.as_deref());
        }
        let ids: Vec<String> = st.selection.iter().cloned().collect();
        for id in &ids {
            st.doc.set_node_color(id, color.as_deref());
        }
        self.canvas_schedule_save(&rel, cx);
    }

    pub fn canvas_reorder(&mut self, front: bool, cx: &mut Context<Self>) {
        let Some(rel) = self.active_canvas_rel() else {
            return;
        };
        self.canvas_push_history(&rel);
        let st = self.canvas_state(&rel);
        let ids: Vec<String> = st.selection.iter().cloned().collect();
        for id in &ids {
            if front {
                st.doc.bring_to_front(id);
            } else {
                st.doc.send_to_back(id);
            }
        }
        self.canvas_schedule_save(&rel, cx);
    }

    pub fn canvas_zoom_fit(&mut self) {
        if let Some(rel) = self.active_canvas_rel() {
            self.canvas_state(&rel).fit();
        }
    }

    pub fn canvas_zoom_reset(&mut self) {
        if let Some(rel) = self.active_canvas_rel() {
            let st = self.canvas_state(&rel);
            st.zoom = 1.0;
            st.pan = (0., 0.);
        }
    }

    fn canvas_undo(&mut self, redo: bool, cx: &mut Context<Self>) {
        let Some(rel) = self.active_canvas_rel() else {
            return;
        };
        let st = self.canvas_state(&rel);
        let current = st.doc.clone();
        let restored = if redo {
            st.history.redo(&current)
        } else {
            st.history.undo(&current)
        };
        if let Some(doc) = restored {
            st.doc = doc;
            st.selection.clear();
            st.selected_edge = None;
            st.editing = None;
            self.canvas_schedule_save(&rel, cx);
        }
    }

    pub fn canvas_key(
        &mut self,
        ks: &Keystroke,
        secondary: bool,
        shift: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(rel) = self.active_canvas_rel() else {
            return false;
        };
        if self.graph_open() {
            return false;
        }
        // Inline text editing owns the keyboard. Text itself arrives
        // via EntityInputHandler (platform IME / key_char), never
        // here, so composition cannot double-insert — same contract
        // as the note editor and the AI input.
        if self
            .canvas_states
            .get(&rel)
            .map(|st| st.editing.is_some())
            .unwrap_or(false)
        {
            let composing = self
                .canvas_states
                .get(&rel)
                .and_then(|st| st.editing.as_ref())
                .map(|edit| edit.editor.is_composing())
                .unwrap_or(false);
            if composing {
                // IME owns the keyboard while composing (candidate
                // selection, Esc-cancel, Enter-commit are its keys).
                return true;
            }
            match ks.key.as_str() {
                "escape" => {
                    self.canvas_state(&rel).editing = None;
                }
                "enter" if secondary => {
                    self.canvas_commit_edit(&rel, cx);
                }
                _ => {
                    let shift = ks.modifiers.shift;
                    // Clipboard ops need `cx` while the editor is
                    // borrowed from canvas state; stage them.
                    let mut copy: Option<String> = None;
                    let mut paste = false;
                    if let Some(edit) = &mut self.canvas_state(&rel).editing {
                        let ed = &mut edit.editor;
                        match ks.key.as_str() {
                            "backspace" => ed.backspace(),
                            "delete" => ed.delete_forward(),
                            "enter" => ed.insert_newline(),
                            "left" => ed.move_left(shift),
                            "right" => ed.move_right(shift),
                            "up" => ed.move_line_start(shift),
                            "down" => ed.move_line_end(shift),
                            "home" => ed.move_line_start(shift),
                            "end" => ed.move_line_end(shift),
                            "a" if secondary => ed.select_all(),
                            "z" if secondary && shift => ed.redo(),
                            "z" if secondary => ed.undo(),
                            "y" if secondary => ed.redo(),
                            "c" if secondary => {
                                copy = Some(ed.copy_text());
                            }
                            "x" if secondary => {
                                copy = Some(ed.copy_text());
                                ed.insert_text("");
                            }
                            "v" if secondary => paste = true,
                            _ => {}
                        }
                    }
                    if let Some(text) = copy {
                        if !text.is_empty() {
                            cx.write_to_clipboard(
                                gpui::ClipboardItem::new_string(text),
                            );
                        }
                    }
                    if paste {
                        if let Some(text) = cx
                            .read_from_clipboard()
                            .and_then(|item| item.text())
                        {
                            if let Some(edit) =
                                &mut self.canvas_state(&rel).editing
                            {
                                edit.editor.insert_text(&text);
                            }
                        }
                    }
                }
            }
            cx.notify();
            return true;
        }
        let handled = match ks.key.as_str() {
            "delete" | "backspace" => {
                self.canvas_delete_selection(cx);
                true
            }
            "z" if secondary => {
                self.canvas_undo(shift, cx);
                true
            }
            "y" if secondary => {
                self.canvas_undo(true, cx);
                true
            }
            "c" if secondary => {
                let st = self.canvas_state(&rel);
                let ids: Vec<String> = st.selection.iter().cloned().collect();
                st.clipboard = st
                    .doc
                    .nodes
                    .iter()
                    .filter(|n| ids.contains(&n.id))
                    .cloned()
                    .collect();
                true
            }
            "x" if secondary => {
                let st = self.canvas_state(&rel);
                let ids: Vec<String> = st.selection.iter().cloned().collect();
                st.clipboard = st
                    .doc
                    .nodes
                    .iter()
                    .filter(|n| ids.contains(&n.id))
                    .cloned()
                    .collect();
                self.canvas_delete_selection(cx);
                true
            }
            "v" if secondary => {
                self.canvas_push_history(&rel);
                let st = self.canvas_state(&rel);
                let pasted = st.clipboard.clone();
                let mut new_ids = Vec::new();
                for node in pasted {
                    // Re-add through duplicate semantics: insert a
                    // clone with fresh id via add + overwrite fields.
                    let id = match node.kind {
                        NodeKind::File => st.doc.add_file(
                            node.x + 32,
                            node.y + 32,
                            node.width,
                            node.height,
                            node.file.as_deref().unwrap_or(""),
                            node.subpath.clone(),
                        ),
                        NodeKind::Link => st.doc.add_link(
                            node.x + 32,
                            node.y + 32,
                            node.width,
                            node.height,
                            node.url.as_deref().unwrap_or(""),
                        ),
                        NodeKind::Group => st.doc.add_group(
                            node.x + 32,
                            node.y + 32,
                            node.width,
                            node.height,
                            node.label.clone(),
                        ),
                        _ => st.doc.add_text(
                            node.x + 32,
                            node.y + 32,
                            node.width,
                            node.height,
                            node.text.as_deref().unwrap_or(""),
                        ),
                    };
                    st.doc.set_node_color(&id, node.color.as_deref());
                    new_ids.push(id);
                }
                st.selection = new_ids.into_iter().collect();
                self.canvas_schedule_save(&rel, cx);
                true
            }
            "d" if secondary => {
                self.canvas_duplicate_selection(cx);
                true
            }
            "a" if secondary => {
                let st = self.canvas_state(&rel);
                st.selection =
                    st.doc.nodes.iter().map(|n| n.id.clone()).collect();
                true
            }
            "escape" => {
                let st = self.canvas_state(&rel);
                st.selection.clear();
                st.selected_edge = None;
                true
            }
            "=" | "+" if secondary => {
                let st = self.canvas_state(&rel);
                st.zoom = (st.zoom * 1.2).clamp(0.08, 4.5);
                true
            }
            "-" if secondary => {
                let st = self.canvas_state(&rel);
                st.zoom = (st.zoom / 1.2).clamp(0.08, 4.5);
                true
            }
            "0" if secondary => {
                self.canvas_zoom_reset();
                true
            }
            _ => false,
        };
        if handled {
            cx.notify();
        }
        handled
    }

    fn canvas_commit_edit(&mut self, rel: &str, cx: &mut Context<Self>) {
        let Some(mut edit) = self.canvas_state(rel).editing.take() else {
            return;
        };
        // Clicking away / Cmd+Enter mid-composition keeps the marked
        // text as committed (the platform usually unmarks first).
        edit.editor.unmark();
        let buf = edit.editor.text;
        let st = self.canvas_state(rel);
        let Some(node) = st.doc.node(&edit.id).cloned() else {
            return;
        };
        let is_group = node.kind == NodeKind::Group;
        let unchanged = if is_group {
            node.label.as_deref().unwrap_or_default() == buf
        } else {
            node.text.as_deref().unwrap_or_default() == buf
        };
        if unchanged {
            return;
        }
        self.canvas_push_history(rel);
        let st = self.canvas_state(rel);
        if is_group {
            st.doc.set_label(&edit.id, Some(buf));
        } else {
            st.doc.set_text(&edit.id, buf);
        }
        self.canvas_schedule_save(rel, cx);
    }

    /// Link-card click: validate the scheme, then ask before handing
    /// the URL to the system browser (a `.canvas` file is untrusted
    /// input; the confirmation shows the full URL). Reuses the
    /// global confirm dialog (Esc cancels, Enter confirms).
    fn canvas_confirm_open_link(&mut self, url: &str) {
        if !canvas::is_openable_link_url(url) {
            self.status_msg =
                format!("链接卡 URL 不可打开（仅支持 http/https）：{url}");
            return;
        }
        self.confirm = Some(ConfirmState {
            title: "在浏览器中打开链接？".into(),
            body: format!("将在系统默认浏览器中打开：\n{url}"),
            confirm_label: "打开".into(),
            action: ConfirmAction::OpenExternalUrl(url.to_string()),
        });
    }

    // --- IME routing for the editing card ---------------------------
    // `EntityInputHandler for AppView` (main.rs) delegates here when
    // a canvas card is being edited, mirroring the AI-input branch.
    // All platform ranges are UTF-16; EditorState speaks UTF-8.

    pub(crate) fn canvas_input_active(&self) -> bool {
        !self.palette_open
            && !self.settings_open
            && self.context_menu.is_none()
            && self.confirm.is_none()
            && self
                .active_canvas_rel()
                .and_then(|rel| self.canvas_states.get(&rel))
                .map(|st| st.editing.is_some())
                .unwrap_or(false)
    }

    fn canvas_edit_editor(&self) -> Option<&EditorState> {
        let rel = self.active_canvas_rel()?;
        self.canvas_states
            .get(&rel)?
            .editing
            .as_ref()
            .map(|edit| &edit.editor)
    }

    fn canvas_edit_editor_mut(&mut self) -> Option<&mut EditorState> {
        let rel = self.active_canvas_rel()?;
        self.canvas_states
            .get_mut(&rel)?
            .editing
            .as_mut()
            .map(|edit| &mut edit.editor)
    }

    pub(crate) fn canvas_input_text_for_range(
        &self,
        range: Range<usize>,
    ) -> Option<String> {
        self.canvas_edit_editor()?.text_for_utf16_range(range)
    }

    /// (UTF-16 selection range, reversed) for the platform.
    pub(crate) fn canvas_input_selection(
        &self,
    ) -> Option<(Range<usize>, bool)> {
        let ed = self.canvas_edit_editor()?;
        let sel = ed.selection();
        Some((
            ed.byte_to_utf16(sel.start)..ed.byte_to_utf16(sel.end),
            ed.anchor > ed.head,
        ))
    }

    pub(crate) fn canvas_input_marked_range(&self) -> Option<Range<usize>> {
        let ed = self.canvas_edit_editor()?;
        ed.marked
            .as_ref()
            .map(|m| ed.byte_to_utf16(m.start)..ed.byte_to_utf16(m.end))
    }

    pub(crate) fn canvas_input_unmark(&mut self) {
        if let Some(ed) = self.canvas_edit_editor_mut() {
            ed.unmark();
        }
    }

    pub(crate) fn canvas_input_commit(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
    ) {
        if let Some(ed) = self.canvas_edit_editor_mut() {
            let byte_range = range
                .map(|r| ed.utf16_to_byte(r.start)..ed.utf16_to_byte(r.end));
            ed.commit_text(byte_range, text);
        }
    }

    pub(crate) fn canvas_input_mark(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
    ) {
        // Selected range inside marked text is UTF-16 relative to it.
        let selected = new_selected_range.map(|r| {
            let conv = |u: usize| {
                let mut units = 0usize;
                for (i, ch) in new_text.char_indices() {
                    if units >= u {
                        return i;
                    }
                    units += ch.len_utf16();
                }
                new_text.len()
            };
            conv(r.start)..conv(r.end)
        });
        if let Some(ed) = self.canvas_edit_editor_mut() {
            let byte_range = range
                .map(|r| ed.utf16_to_byte(r.start)..ed.utf16_to_byte(r.end));
            if new_text.is_empty() {
                ed.cancel_marked();
            } else {
                ed.set_marked(byte_range, new_text, selected);
            }
        }
    }

    /// Candidate-window anchor: approximate caret rect in window
    /// coordinates (x, y, width, line height), refreshed at render.
    pub(crate) fn canvas_input_caret_bounds(
        &self,
    ) -> Option<(f32, f32, f32, f32)> {
        let rel = self.active_canvas_rel()?;
        let st = self.canvas_states.get(&rel)?;
        st.editing.as_ref()?;
        let (x, y, line_h) = st.edit_caret;
        Some((x, y, 2., line_h.max(18.)))
    }

    pub(crate) fn canvas_input_set_selection(
        &mut self,
        range_utf16: Range<usize>,
    ) {
        if let Some(ed) = self.canvas_edit_editor_mut() {
            ed.anchor = ed.utf16_to_byte(range_utf16.start);
            ed.head = ed.utf16_to_byte(range_utf16.end);
        }
    }

    pub(crate) fn canvas_input_text_len_utf16(&self) -> Option<usize> {
        let ed = self.canvas_edit_editor()?;
        Some(ed.byte_to_utf16(ed.text.len()))
    }

    pub(crate) fn canvas_input_head_utf16(&self) -> Option<usize> {
        let ed = self.canvas_edit_editor()?;
        Some(ed.byte_to_utf16(ed.head))
    }
}

impl AppView {
    fn canvas_node_menu(&mut self, x: f32, y: f32) {
        let mut actions: std::collections::HashMap<String, MenuAction> =
            std::collections::HashMap::new();
        let mut items = vec![
            M::new("dup", "复制").icon("copy"),
            M::new("front", "置于顶层").icon("arrow-up"),
            M::new("back", "置于底层").icon("arrow-down"),
        ];
        actions.insert("dup".into(), MenuAction::CanvasDuplicate);
        actions.insert("front".into(), MenuAction::CanvasBringFront);
        actions.insert("back".into(), MenuAction::CanvasSendBack);
        // Color submenu: presets + none.
        let mut color_items = vec![M::new("color-none", "无颜色")];
        actions.insert(
            "color-none".into(),
            MenuAction::CanvasColor { color: None },
        );
        for (id, name, _hex) in canvas::COLOR_PRESETS {
            let key = format!("color-{id}");
            color_items.push(M::new(&key, name).icon("palette"));
            actions.insert(
                key,
                MenuAction::CanvasColor {
                    color: Some(id.to_string()),
                },
            );
        }
        items.push(
            M::new("color", "颜色")
                .icon("palette")
                .sep()
                .submenu(color_items),
        );
        items.push(M::new("del", "删除").icon("trash").danger().sep());
        actions.insert("del".into(), MenuAction::CanvasDelete);
        self.open_menu(x, y, items, actions);
    }

    fn canvas_bg_menu(&mut self, x: f32, y: f32) {
        let mut actions: std::collections::HashMap<String, MenuAction> =
            std::collections::HashMap::new();
        actions.insert("text".into(), MenuAction::CanvasAddText);
        actions.insert("file".into(), MenuAction::CanvasAddFile);
        actions.insert("link".into(), MenuAction::CanvasAddLink);
        actions.insert("group".into(), MenuAction::CanvasAddGroup);
        actions.insert("fit".into(), MenuAction::CanvasZoomFit);
        actions.insert("reset".into(), MenuAction::CanvasZoomReset);
        let items = vec![
            M::new("text", "添加文本卡片").icon("sticky-note"),
            M::new("file", "添加文件卡片").icon("file"),
            M::new("link", "添加链接卡片").icon("link"),
            M::new("group", "添加分组").icon("group"),
            M::new("fit", "缩放以适合").icon("maximize").sep(),
            M::new("reset", "重置缩放").icon("rotate-ccw"),
        ];
        self.open_menu(x, y, items, actions);
    }

    pub fn render_canvas(
        &mut self,
        rel: &str,
        leaf_id: u64,
        rect: (f32, f32, f32, f32),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let origin = (rect.0, rect.1 + 32.);
        {
            let st = self.canvas_state(rel);
            st.viewport = (rect.2.max(200.), (rect.3 - 32.).max(200.));
            if !st.fitted {
                st.fit();
            }
        }
        let rel_owned = rel.to_string();
        let st = self.canvas_state(rel);
        let zoom = st.zoom;
        let error = st.error.clone();
        let selection = st.selection.clone();
        let selected_edge = st.selected_edge.clone();
        let editing: Option<CanvasEditSnapshot> =
            st.editing.as_ref().map(|edit| {
                (
                    edit.id.clone(),
                    edit.editor.text.clone(),
                    edit.editor.marked.clone(),
                    edit.editor.anchor,
                    edit.editor.head,
                )
            });
        let nodes = st.doc.nodes.clone();
        let edges = st.doc.edges.clone();
        let drag = st.drag.clone();
        let demo = st.demo;

        // --- dot grid + edges + box-select layer (painted) ---
        let (pan, viewport) = (st.pan, st.viewport);
        let edge_paths: Vec<(Vec<(f32, f32)>, u32, bool, Option<(f32, f32, String)>)> =
            edges
                .iter()
                .filter_map(|edge| {
                    let (a, b) = st.doc.edge_endpoints(edge)?;
                    let (ax, ay) = st.to_screen(a.x as f32, a.y as f32);
                    let (bx, by) = st.to_screen(b.x as f32, b.y as f32);
                    // Cubic bezier with side-direction control points.
                    let from_node = st.doc.node(&edge.from_node)?;
                    let to_node = st.doc.node(&edge.to_node)?;
                    let from_side = edge
                        .from_side
                        .clone()
                        .filter(|s| s.known().is_some())
                        .unwrap_or_else(|| {
                            canvas::auto_side(&from_node.rect(), &to_node.rect())
                        });
                    let to_side = edge
                        .to_side
                        .clone()
                        .filter(|s| s.known().is_some())
                        .unwrap_or_else(|| {
                            canvas::auto_side(&to_node.rect(), &from_node.rect())
                        });
                    let dir = |side: &Side| match side {
                        Side::Right => (1., 0.),
                        Side::Left => (-1., 0.),
                        Side::Bottom => (0., 1.),
                        _ => (0., -1.),
                    };
                    let dist = ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt();
                    let k = (dist * 0.4).clamp(30., 160.);
                    let (fdx, fdy) = dir(&from_side);
                    let (tdx, tdy) = dir(&to_side);
                    let c1 = (ax + fdx * k, ay + fdy * k);
                    let c2 = (bx + tdx * k, by + tdy * k);
                    let mut pts = Vec::new();
                    for i in 0..=24 {
                        let u = i as f32 / 24.;
                        let v = 1. - u;
                        let x = v * v * v * ax
                            + 3. * v * v * u * c1.0
                            + 3. * v * u * u * c2.0
                            + u * u * u * bx;
                        let y = v * v * v * ay
                            + 3. * v * v * u * c1.1
                            + 3. * v * u * u * c2.1
                            + u * u * u * by;
                        pts.push((x, y));
                    }
                    let color = edge
                        .color
                        .as_deref()
                        .and_then(canvas::parse_color)
                        .map(|c| c.to_u32())
                        .unwrap_or(t.text_faint);
                    let arrow = edge.effective_to_end() == End::Arrow;
                    let label = edge.label.clone().map(|l| {
                        let mid = pts[12];
                        (mid.0, mid.1, l)
                    });
                    let _ = arrow;
                    Some((pts, color, selected_edge.as_deref() == Some(edge.id.as_str()), label))
                })
                .collect();
        let edge_labels: Vec<(f32, f32, String)> = edge_paths
            .iter()
            .filter_map(|(_, _, _, l)| l.clone())
            .collect();
        let connect_line: Option<((f32, f32), (f32, f32))> = match &drag {
            Some(CanvasDrag::Connect {
                from_id,
                from_side,
                current_world,
            }) => st.doc.node(from_id).map(|n| {
                let a = canvas::side_anchor(&n.rect(), from_side);
                (
                    st.to_screen(a.x as f32, a.y as f32),
                    st.to_screen(current_world.0, current_world.1),
                )
            }),
            _ => None,
        };
        let box_rect: Option<(f32, f32, f32, f32)> = match &drag {
            Some(CanvasDrag::Box { start, current, .. }) => Some((
                start.0.min(current.0),
                start.1.min(current.1),
                (start.0 - current.0).abs(),
                (start.1 - current.1).abs(),
            )),
            _ => None,
        };
        let dot_color = c(t.text_faint).opacity(0.28);
        let accent = c(t.accent);
        let paint_layer = gpui_canvas(
            |_, _, _| {},
            move |bounds, _, window, _cx| {
                let ox = f32::from(bounds.origin.x);
                let oy = f32::from(bounds.origin.y);
                let (vw, vh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                // Dot grid (world step 24, fades when zoomed far out).
                let step = 24. * zoom;
                if step >= 9. {
                    let start_x = (viewport.0 / 2. + pan.0).rem_euclid(step);
                    let start_y = (viewport.1 / 2. + pan.1).rem_euclid(step);
                    let mut x = start_x;
                    while x < vw {
                        let mut y = start_y;
                        while y < vh {
                            window.paint_quad(gpui::fill(
                                gpui::Bounds::new(
                                    point(px(ox + x - 1.), px(oy + y - 1.)),
                                    gpui::size(px(2.), px(2.)),
                                ),
                                dot_color,
                            ));
                            y += step;
                        }
                        x += step;
                    }
                }
                for (pts, color, selected, _label) in &edge_paths {
                    let mut builder =
                        PathBuilder::stroke(px(if *selected { 2.4 } else { 1.6 }));
                    for (i, (x, y)) in pts.iter().enumerate() {
                        if i == 0 {
                            builder.move_to(point(px(ox + x), px(oy + y)));
                        } else {
                            builder.line_to(point(px(ox + x), px(oy + y)));
                        }
                    }
                    if let Ok(path) = builder.build() {
                        window.paint_path(
                            path,
                            c(*color).opacity(if *selected { 1. } else { 0.75 }),
                        );
                    }
                    // Arrow head at the end point.
                    if pts.len() >= 2 {
                        let (ex, ey) = pts[pts.len() - 1];
                        let (pxx, pyy) = pts[pts.len() - 3];
                        let ang = (ey - pyy).atan2(ex - pxx);
                        for spread in [2.75f32, -2.75] {
                            let mut b = PathBuilder::stroke(px(1.6));
                            b.move_to(point(px(ox + ex), px(oy + ey)));
                            b.line_to(point(
                                px(ox + ex + 10. * (ang + spread).cos()),
                                px(oy + ey + 10. * (ang + spread).sin()),
                            ));
                            if let Ok(path) = b.build() {
                                window.paint_path(path, c(*color).opacity(0.9));
                            }
                        }
                    }
                }
                if let Some(((ax, ay), (bx, by))) = connect_line {
                    let mut builder = PathBuilder::stroke(px(1.8));
                    builder.move_to(point(px(ox + ax), px(oy + ay)));
                    builder.line_to(point(px(ox + bx), px(oy + by)));
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, accent.opacity(0.9));
                    }
                }
                if let Some((x, y, w, h)) = box_rect {
                    window.paint_quad(gpui::fill(
                        gpui::Bounds::new(
                            point(px(ox + x), px(oy + y)),
                            gpui::size(px(w), px(h)),
                        ),
                        accent.opacity(0.10),
                    ));
                    let mut builder = PathBuilder::stroke(px(1.));
                    builder.move_to(point(px(ox + x), px(oy + y)));
                    builder.line_to(point(px(ox + x + w), px(oy + y)));
                    builder.line_to(point(px(ox + x + w), px(oy + y + h)));
                    builder.line_to(point(px(ox + x), px(oy + y + h)));
                    builder.line_to(point(px(ox + x), px(oy + y)));
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, accent.opacity(0.8));
                    }
                }
            },
        )
        .absolute()
        .inset_0();

        // Edge labels as divs.
        let mut label_els: Vec<AnyElement> = Vec::new();
        for (lx, ly, text) in &edge_labels {
            {
                label_els.push(
                    div()
                        .absolute()
                        .left(px(lx - 60.))
                        .top(px(ly - 10.))
                        .w(px(120.))
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px(px(6.))
                                .py(px(1.))
                                .rounded(px(5.))
                                .bg(c(t.bg_primary).opacity(0.9))
                                .text_size(px(11.))
                                .text_color(c(t.text_muted))
                                .child(text.clone()),
                        )
                        .into_any_element(),
                );
            }
        }

        // --- node cards ---
        let mut node_els: Vec<AnyElement> = Vec::new();
        for node in &nodes {
            node_els.push(self.render_canvas_node(
                rel,
                leaf_id,
                node,
                &selection,
                &editing,
                zoom,
                origin,
                demo,
                cx,
            ));
        }

        let toolbar = self.render_canvas_toolbar(rel, cx);
        let mut root = div()
            .id(SharedString::from(format!("canvas-{leaf_id}")))
            .relative()
            .flex_1()
            .min_h(px(0.))
            .overflow_hidden()
            .bg(c(t.bg_primary))
            .child(paint_layer)
            .children(label_els)
            .children(node_els)
            .child(toolbar)
            .when_some(error, |d, err| {
                d.child(
                    div()
                        .absolute()
                        .left(px(14.))
                        .bottom(px(14.))
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(7.))
                        .bg(c(0xe5534b).opacity(0.16))
                        .text_size(px(12.))
                        .text_color(c(0xe5534b))
                        .child(err),
                )
            })
            .child(
                div()
                    .absolute()
                    .right(px(14.))
                    .bottom(px(12.))
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .bg(c(t.bg_secondary).opacity(0.85))
                    .text_size(px(11.))
                    .text_color(c(t.text_faint))
                    .child(format!("{}%", (zoom * 100.).round() as i32)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener({
                    let rel = rel_owned.clone();
                    move |this, event: &MouseDownEvent, _, cx| {
                        this.set_focus(leaf_id);
                        let sx = f32::from(event.position.x) - origin.0;
                        let sy = f32::from(event.position.y) - origin.1;
                        let (dragging, editing) = {
                            let st = this.canvas_state(&rel);
                            (st.drag.is_some(), st.editing.is_some())
                        };
                        if dragging {
                            return;
                        }
                        // Commit inline edit on outside click.
                        if editing {
                            this.canvas_commit_edit(&rel, cx);
                        }
                        let st = this.canvas_state(&rel);
                        let additive = event.modifiers.shift;
                        if event.click_count >= 2 {
                            // Double-click empty space: new text card.
                            this.canvas_push_history(&rel);
                            let st = this.canvas_state(&rel);
                            let (wx, wy) = st.to_world(sx, sy);
                            let id = st.doc.add_text(
                                wx as i64 - 160,
                                wy as i64 - 60,
                                320,
                                120,
                                "",
                            );
                            st.selection = [id.clone()].into_iter().collect();
                            st.editing =
                                Some(CanvasEdit::new(id, String::new()));
                            this.canvas_schedule_save(&rel, cx);
                        } else if additive {
                            st.drag = Some(CanvasDrag::Box {
                                start: (sx, sy),
                                current: (sx, sy),
                                additive: true,
                            });
                        } else {
                            // Edge click select (near midpoint) else pan.
                            let (wx, wy) = st.to_world(sx, sy);
                            let mut picked_edge = None;
                            for edge in &st.doc.edges {
                                if let Some((a, b)) = st.doc.edge_endpoints(edge) {
                                    let (mx, my) = (
                                        (a.x + b.x) / 2. as f64,
                                        (a.y + b.y) / 2. as f64,
                                    );
                                    let d = ((mx - wx as f64).powi(2)
                                        + (my - wy as f64).powi(2))
                                    .sqrt();
                                    if d < 18. / zoom as f64 {
                                        picked_edge = Some(edge.id.clone());
                                        break;
                                    }
                                }
                            }
                            if let Some(edge_id) = picked_edge {
                                st.selected_edge = Some(edge_id);
                                st.selection.clear();
                            } else {
                                st.selection.clear();
                                st.selected_edge = None;
                                st.drag = Some(CanvasDrag::Pan {
                                    start: (
                                        f32::from(event.position.x),
                                        f32::from(event.position.y),
                                    ),
                                    pan: st.pan,
                                });
                            }
                        }
                        cx.notify();
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    let rel = this.active_canvas_rel().unwrap_or_default();
                    let has_selection = this
                        .canvas_states
                        .get(&rel)
                        .map(|st| !st.selection.is_empty() || st.selected_edge.is_some())
                        .unwrap_or(false);
                    if has_selection {
                        this.canvas_node_menu(
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                        );
                    } else {
                        this.canvas_bg_menu(
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                        );
                    }
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener({
                let rel = rel_owned.clone();
                move |this, event: &MouseMoveEvent, _, cx| {
                    let sx = f32::from(event.position.x) - origin.0;
                    let sy = f32::from(event.position.y) - origin.1;
                    let st = this.canvas_state(&rel);
                    match st.drag.clone() {
                        Some(CanvasDrag::Pan { start, pan }) => {
                            st.pan = (
                                pan.0 + f32::from(event.position.x) - start.0,
                                pan.1 + f32::from(event.position.y) - start.1,
                            );
                            cx.notify();
                        }
                        Some(CanvasDrag::Move {
                            ids,
                            start_world,
                            orig,
                            ..
                        }) => {
                            // start_world is screen/zoom (delta space).
                            let (wx, wy) = (
                                f32::from(event.position.x) / st.zoom,
                                f32::from(event.position.y) / st.zoom,
                            );
                            let dx = (wx - start_world.0).round() as i64;
                            let dy = (wy - start_world.1).round() as i64;
                            for (id, ox, oy) in &orig {
                                // Group drag carries contained members
                                // via move_group semantics: members are
                                // in `ids` already (expanded on down).
                                st.doc.move_node(id, ox + dx, oy + dy);
                            }
                            st.drag = Some(CanvasDrag::Move {
                                ids,
                                start_world,
                                orig,
                                moved: dx != 0 || dy != 0,
                            });
                            cx.notify();
                        }
                        Some(CanvasDrag::Resize {
                            id,
                            start_world,
                            orig,
                        }) => {
                            let (wx, wy) = (
                                f32::from(event.position.x) / st.zoom,
                                f32::from(event.position.y) / st.zoom,
                            );
                            let w = orig.0 + (wx - start_world.0).round() as i64;
                            let h = orig.1 + (wy - start_world.1).round() as i64;
                            st.doc.resize_node(&id, w, h);
                            cx.notify();
                        }
                        Some(CanvasDrag::Box {
                            start, additive, ..
                        }) => {
                            st.drag = Some(CanvasDrag::Box {
                                start,
                                current: (sx, sy),
                                additive,
                            });
                            cx.notify();
                        }
                        Some(CanvasDrag::Connect {
                            from_id, from_side, ..
                        }) => {
                            let (wx, wy) = st.to_world(sx, sy);
                            st.drag = Some(CanvasDrag::Connect {
                                from_id,
                                from_side,
                                current_world: (wx, wy),
                            });
                            cx.notify();
                        }
                        None => {}
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener({
                    let rel = rel_owned.clone();
                    move |this, event: &MouseUpEvent, _, cx| {
                        let sx = f32::from(event.position.x) - origin.0;
                        let sy = f32::from(event.position.y) - origin.1;
                        let st = this.canvas_state(&rel);
                        match st.drag.take() {
                            Some(CanvasDrag::Move { moved, .. }) => {
                                if moved {
                                    // Drag, not a click: swallow the
                                    // synthesized click (link cards).
                                    this.canvas_state(&rel)
                                        .suppress_link_click = true;
                                    this.canvas_schedule_save(&rel, cx);
                                } else {
                                    // Click without move: drop the
                                    // history snapshot pushed on down.
                                    let st = this.canvas_state(&rel);
                                    let cur = st.doc.clone();
                                    let _ = st.history.undo(&cur);
                                }
                            }
                            Some(CanvasDrag::Resize { .. }) => {
                                this.canvas_schedule_save(&rel, cx);
                            }
                            Some(CanvasDrag::Box {
                                start,
                                current,
                                additive,
                            }) => {
                                let (x1, y1) = st.to_world(start.0, start.1);
                                let (x2, y2) = st.to_world(current.0, current.1);
                                let rect = CRect::from_corners(
                                    CPoint::new(x1 as f64, y1 as f64),
                                    CPoint::new(x2 as f64, y2 as f64),
                                );
                                let picked = st.doc.rect_select(rect);
                                if additive {
                                    st.selection.extend(picked);
                                } else {
                                    st.selection = picked.into_iter().collect();
                                }
                                st.selected_edge = None;
                            }
                            Some(CanvasDrag::Connect {
                                from_id, from_side, ..
                            }) => {
                                let (wx, wy) = st.to_world(sx, sy);
                                let target = st
                                    .doc
                                    .hit_test_id(CPoint::new(wx as f64, wy as f64))
                                    .filter(|id| id != &from_id);
                                if let Some(to_id) = target {
                                    this.canvas_push_history(&rel);
                                    let st = this.canvas_state(&rel);
                                    let to_rect = st.doc.node(&to_id).map(|n| n.rect());
                                    let from_rect =
                                        st.doc.node(&from_id).map(|n| n.rect());
                                    let to_side = match (from_rect, to_rect) {
                                        (Some(fr), Some(tr)) => {
                                            Some(canvas::auto_side(&tr, &fr))
                                        }
                                        _ => None,
                                    };
                                    st.doc.add_edge(
                                        &from_id,
                                        Some(from_side),
                                        &to_id,
                                        to_side,
                                    );
                                    this.canvas_schedule_save(&rel, cx);
                                }
                            }
                            _ => {}
                        }
                        cx.notify();
                    }
                }),
            )
            .on_scroll(cx.listener({
                let rel = rel_owned.clone();
                move |this, event: &ScrollEvent, _, cx| {
                    let delta = match event.delta {
                        ScrollDelta::Pixels(p) => f32::from(p.y),
                        ScrollDelta::Lines(p) => p.y * 24.,
                    };
                    if delta == 0. {
                        return;
                    }
                    let sx = f32::from(event.position.x) - origin.0;
                    let sy = f32::from(event.position.y) - origin.1;
                    let st = this.canvas_state(&rel);
                    let (wx, wy) = st.to_world(sx, sy);
                    let factor = (-delta * 0.0016).exp();
                    st.zoom = (st.zoom * factor).clamp(0.08, 4.5);
                    st.pan = (
                        sx - st.viewport.0 / 2. - wx * st.zoom,
                        sy - st.viewport.1 / 2. - wy * st.zoom,
                    );
                    cx.notify();
                }
            }));
        root = root.when(demo, |d| d);
        root.into_any_element()
    }
}

impl AppView {
    fn render_canvas_toolbar(
        &mut self,
        rel: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let btn = |id: &'static str,
                   name: &'static str,
                   tip: &'static str,
                   cx: &mut Context<Self>,
                   f: fn(&mut Self, &mut Context<Self>)| {
            icon_button(&t, id, name, false, tip).on_click(cx.listener(
                move |this, _, _, cx| {
                    f(this, cx);
                    cx.notify();
                },
            ))
        };
        let _ = rel;
        div()
            .absolute()
            .left(px(14.))
            .top(px(12.))
            .flex()
            .gap(px(2.))
            .px(px(6.))
            .py(px(4.))
            .rounded(px(9.))
            .bg(c(t.bg_secondary).opacity(0.92))
            .border_1()
            .border_color(c(t.border))
            .shadow_lg()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .child(btn("canvas-add-text", "sticky-note", "添加文本卡片", cx, |this, cx| {
                this.canvas_add_node("text", cx)
            }))
            .child(btn("canvas-add-file", "file", "添加文件卡片", cx, |this, cx| {
                this.canvas_add_node("file", cx)
            }))
            .child(btn("canvas-add-link", "link", "添加链接卡片", cx, |this, cx| {
                this.canvas_add_node("link", cx)
            }))
            .child(btn("canvas-add-group", "group", "添加分组", cx, |this, cx| {
                this.canvas_add_node("group", cx)
            }))
            .child(div().w(px(1.)).my(px(4.)).bg(c(t.border)))
            .child(btn("canvas-undo", "undo-2", "撤销", cx, |this, cx| {
                this.canvas_undo(false, cx)
            }))
            .child(btn("canvas-redo", "redo-2", "重做", cx, |this, cx| {
                this.canvas_undo(true, cx)
            }))
            .child(div().w(px(1.)).my(px(4.)).bg(c(t.border)))
            .child(btn("canvas-fit", "maximize", "缩放以适合", cx, |this, _cx| {
                this.canvas_zoom_fit()
            }))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_canvas_node(
        &mut self,
        rel: &str,
        leaf_id: u64,
        node: &CanvasNode,
        selection: &HashSet<String>,
        editing: &Option<CanvasEditSnapshot>,
        zoom: f32,
        origin: (f32, f32),
        _demo: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let st = self.canvas_state(rel);
        let (sx, sy) = st.to_screen(node.x as f32, node.y as f32);
        let (w, h) = (node.width as f32 * zoom, node.height as f32 * zoom);
        if sx + w < -40. || sy + h < -40. || sx > st.viewport.0 + 40. || sy > st.viewport.1 + 40. {
            return div().into_any_element();
        }
        let selected = selection.contains(&node.id);
        let color = node
            .color
            .as_deref()
            .and_then(canvas::parse_color)
            .map(|c| c.to_u32());
        let is_group = node.kind == NodeKind::Group;
        let is_editing = editing
            .as_ref()
            .map(|(id, ..)| id == &node.id)
            .unwrap_or(false);
        let rel_owned = rel.to_string();
        let node_id = node.id.clone();

        // Card body by kind.
        let body: AnyElement = if is_editing {
            let (_, buf, marked, anchor, head) =
                editing.clone().unwrap_or_default();
            let font_px = 14. * zoom.clamp(0.6, 1.4);
            let line_h = 20. * zoom.clamp(0.6, 1.4);
            // Approximate caret position for the IME candidate
            // window: walk the text before the caret with rough
            // per-char widths (full-width ≈ font size, else ≈ 0.55×)
            // and soft-wrap at the card's inner width. No shaping,
            // so proportional-font drift is possible on long lines.
            {
                let inner_w = (w - 24.).max(24.);
                let (mut x_off, mut line) = (0f32, 0f32);
                for ch in buf[..head.min(buf.len())].chars() {
                    if ch == '\n' {
                        x_off = 0.;
                        line += 1.;
                        continue;
                    }
                    let cw = if (ch as u32) >= 0x1100 {
                        font_px
                    } else {
                        font_px * 0.55
                    };
                    if x_off + cw > inner_w && x_off > 0. {
                        x_off = 0.;
                        line += 1.;
                    }
                    x_off += cw;
                }
                let st = self.canvas_state(rel);
                st.edit_caret = (
                    (origin.0 + sx + 12. + x_off).min(origin.0 + sx + w - 8.),
                    (origin.1 + sy + 10. + line * line_h)
                        .min(origin.1 + sy + h - line_h),
                    line_h,
                );
            }
            // Display text with the caret glyph inserted at `head`;
            // selection gets a background, the IME marked range an
            // accent underline (ranges shifted past the glyph).
            let caret = "\u{2502}";
            let head = head.min(buf.len());
            let display = format!("{}{}{}", &buf[..head], caret, &buf[head..]);
            let shift = |pos: usize| {
                if pos >= head {
                    pos + caret.len()
                } else {
                    pos
                }
            };
            let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
            let (sel_start, sel_end) = (anchor.min(head), anchor.max(head));
            if sel_end > sel_start {
                let mut style = HighlightStyle::default();
                style.background_color =
                    Some(gpui::rgb(t.accent_deep).opacity(0.45).into());
                highlights.push((shift(sel_start)..shift(sel_end), style));
            }
            if let Some(m) = &marked {
                if m.end > m.start {
                    let mut style = HighlightStyle::default();
                    style.underline = Some(UnderlineStyle {
                        color: Some(c(t.accent)),
                        thickness: px(1.5),
                        wavy: false,
                    });
                    highlights.push((shift(m.start)..shift(m.end), style));
                }
            }
            div()
                .flex_1()
                .min_h(px(0.))
                .overflow_hidden()
                .px(px(12.))
                .py(px(10.))
                .text_size(px(font_px))
                .line_height(px(line_h))
                .text_color(c(t.text))
                .cursor_text()
                .child(StyledText::new(display).with_highlights(highlights))
                .into_any_element()
        } else {
            match node.kind {
                NodeKind::Group => div()
                    .px(px(12.))
                    .pt(px(8.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(color.unwrap_or(t.text_muted)))
                    .child(node.label.clone().unwrap_or_else(|| "分组".into()))
                    .into_any_element(),
                NodeKind::Text | NodeKind::Unknown(_) => {
                    let text = node.text.clone().unwrap_or_default();
                    let blocks = markdown::parse(&text);
                    let mut col = div()
                        .flex_1()
                        .min_h(px(0.))
                        .overflow_hidden()
                        .px(px(14.))
                        .py(px(10.))
                        .flex()
                        .flex_col();
                    for (i, block) in blocks.iter().enumerate() {
                        col = col.child(self.render_block(
                            block,
                            leaf_id,
                            rel,
                            9000 + i,
                            None,
                            cx,
                        ));
                    }
                    if text.trim().is_empty() {
                        col = col.child(
                            div()
                                .text_size(px(13.))
                                .text_color(c(t.text_faint))
                                .child("双击编辑"),
                        );
                    }
                    col.into_any_element()
                }
                NodeKind::File => {
                    let file = node.file.clone().unwrap_or_default();
                    let title = index::title_of(&file);
                    let is_image = crate::assets::AssetKind::from_path(&file)
                        == crate::assets::AssetKind::Image;
                    if is_image && self.index.root.join(&file).exists() {
                        div()
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_hidden()
                            .rounded(px(8.))
                            .child(
                                img(self.index.root.join(&file))
                                    .w(px(w))
                                    .h(px(h))
                                    .object_fit(gpui::ObjectFit::Cover),
                            )
                            .into_any_element()
                    } else {
                        let summary = self
                            .index
                            .note(&file)
                            .and_then(|n| n.content.clone())
                            .map(|content| {
                                canvas::file_card_summary(&content, 6)
                            })
                            .unwrap_or_default();
                        let file_open = file.clone();
                        div()
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "canvas-file-{node_id}"
                                    )))
                                    .flex()
                                    .items_center()
                                    .gap(px(7.))
                                    .px(px(12.))
                                    .py(px(9.))
                                    .border_b_1()
                                    .border_color(c(t.border))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(t.bg_hover)))
                                    .child(icon("file", 14., c(t.accent)))
                                    .child(
                                        div()
                                            .flex_1()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(c(t.text))
                                            .child(title),
                                    )
                                    .child(icon(
                                        "arrow-up-right",
                                        13.,
                                        c(t.text_faint),
                                    ))
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.open_note(&file_open);
                                            cx.notify();
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_h(px(0.))
                                    .overflow_hidden()
                                    .px(px(12.))
                                    .py(px(9.))
                                    .text_size(px(12.5))
                                    .line_height(px(18.))
                                    .text_color(c(t.text_muted))
                                    .child(summary),
                            )
                            .into_any_element()
                    }
                }
                NodeKind::Link => {
                    let url = node.url.clone().unwrap_or_default();
                    let url_open = url.clone();
                    let rel_link = rel_owned.clone();
                    div()
                        .id(SharedString::from(format!(
                            "canvas-link-{node_id}"
                        )))
                        .flex_1()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(8.))
                        .px(px(14.))
                        .cursor_pointer()
                        .hover(|s| s.bg(c(t.bg_hover)))
                        .child(icon("link", 22., c(t.accent)))
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(c(t.accent))
                                .child(url),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(c(t.text_faint))
                                .child("点击在浏览器中打开"),
                        )
                        .on_click(cx.listener(
                            move |this, event: &gpui::ClickEvent, _, cx| {
                                let mods = event.modifiers();
                                // Additive-select clicks and the click
                                // synthesized after a drag never open.
                                if event.click_count() != 1
                                    || mods.shift
                                    || mods.platform
                                    || mods.control
                                {
                                    return;
                                }
                                let st = this.canvas_state(&rel_link);
                                if st.suppress_link_click {
                                    st.suppress_link_click = false;
                                    return;
                                }
                                this.canvas_confirm_open_link(&url_open);
                                cx.notify();
                            },
                        ))
                        .into_any_element()
                }
            }
        };

        let border_color = if selected {
            t.accent
        } else if let Some(col) = color {
            col
        } else {
            t.border
        };
        let mut card = div()
            .id(SharedString::from(format!("canvas-node-{node_id}")))
            .absolute()
            .left(px(sx))
            .top(px(sy))
            .w(px(w))
            .h(px(h))
            .flex()
            .flex_col()
            .rounded(px(9.))
            .border_1()
            .border_color(c(border_color).opacity(if selected || color.is_some() {
                0.95
            } else {
                1.
            }))
            .when(selected, |d| d.shadow_lg())
            .bg(if is_group {
                c(color.unwrap_or(t.text_faint)).opacity(0.07)
            } else {
                c(t.bg_secondary).opacity(0.98)
            })
            .when(!is_group, |d| d.shadow_md())
            .child(body)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener({
                    let rel = rel_owned.clone();
                    let node_id = node_id.clone();
                    move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.set_focus(leaf_id);
                        // New gesture: a stale drag-suppress (click
                        // never synthesized) must not eat this click.
                        this.canvas_state(&rel).suppress_link_click = false;
                        let additive =
                            event.modifiers.shift || event.modifiers.platform || event.modifiers.control;
                        if event.click_count >= 2 {
                            // Double-click: edit text/group label.
                            let st = this.canvas_state(&rel);
                            if let Some(n) = st.doc.node(&node_id).cloned() {
                                if n.kind == NodeKind::Text
                                    || n.kind == NodeKind::Group
                                    || matches!(n.kind, NodeKind::Unknown(_))
                                {
                                    let buf = if n.kind == NodeKind::Group {
                                        n.label.clone().unwrap_or_default()
                                    } else {
                                        n.text.clone().unwrap_or_default()
                                    };
                                    st.editing = Some(CanvasEdit::new(
                                        node_id.clone(),
                                        buf,
                                    ));
                                    st.selection =
                                        [node_id.clone()].into_iter().collect();
                                }
                            }
                            cx.notify();
                            return;
                        }
                        this.canvas_push_history(&rel);
                        let st = this.canvas_state(&rel);
                        if additive {
                            if !st.selection.remove(&node_id) {
                                st.selection.insert(node_id.clone());
                            }
                        } else if !st.selection.contains(&node_id) {
                            st.selection = [node_id.clone()].into_iter().collect();
                        }
                        st.selected_edge = None;
                        // Expand drag set: selected nodes + group members.
                        let mut ids: Vec<String> =
                            st.selection.iter().cloned().collect();
                        for id in ids.clone() {
                            if st
                                .doc
                                .node(&id)
                                .map(|n| n.kind == NodeKind::Group)
                                .unwrap_or(false)
                            {
                                for member in st.doc.contained_nodes(&id) {
                                    if !ids.contains(&member) {
                                        ids.push(member);
                                    }
                                }
                            }
                        }
                        let orig: Vec<(String, i64, i64)> = ids
                            .iter()
                            .filter_map(|id| {
                                st.doc.node(id).map(|n| (id.clone(), n.x, n.y))
                            })
                            .collect();
                        let (sx2, sy2) = (
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                        );
                        // World start from screen via viewport math:
                        // origin unknown here; use delta-only by
                        // storing screen/zoom in start_world and
                        // converting move deltas the same way.
                        let start_world = (sx2 / st.zoom, sy2 / st.zoom);
                        st.drag = Some(CanvasDrag::Move {
                            ids,
                            start_world,
                            orig,
                            moved: false,
                        });
                        cx.notify();
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener({
                    let rel = rel_owned.clone();
                    let node_id = node_id.clone();
                    move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let st = this.canvas_state(&rel);
                        if !st.selection.contains(&node_id) {
                            st.selection = [node_id.clone()].into_iter().collect();
                            st.selected_edge = None;
                        }
                        this.canvas_node_menu(
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                        );
                        cx.notify();
                    }
                }),
            );
        // While editing, register the platform text-input handler
        // (IME composition/commit/cancel) on the card, exactly like
        // the note editor does for its leaf. Without this the OS
        // never delivers marked text and only key_char would arrive.
        if is_editing {
            let focus = self.focus.clone();
            let entity = cx.entity();
            card = card.child(
                gpui_canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        window.handle_input(
                            &focus,
                            ElementInputHandler::new(bounds, entity),
                            cx,
                        );
                    },
                )
                .absolute()
                .inset_0(),
            );
        }
        // Connect ports + resize handle on selected card.
        if selected && !is_editing {
            for (side, left, top) in [
                (Side::Top, w / 2. - 6., -6.),
                (Side::Bottom, w / 2. - 6., h - 6.),
                (Side::Left, -6., h / 2. - 6.),
                (Side::Right, w - 6., h / 2. - 6.),
            ] {
                let rel2 = rel_owned.clone();
                let nid = node_id.clone();
                card = card.child(
                    div()
                        .id(SharedString::from(format!(
                            "canvas-port-{nid}-{}",
                            side.as_str()
                        )))
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .size(px(12.))
                        .rounded_full()
                        .bg(c(t.bg_primary))
                        .border_2()
                        .border_color(c(t.accent))
                        .cursor_pointer()
                        .hover(|s| s.bg(c(t.accent)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                let st = this.canvas_state(&rel2);
                                let (wx, wy) = (
                                    f32::from(event.position.x) / st.zoom,
                                    f32::from(event.position.y) / st.zoom,
                                );
                                st.drag = Some(CanvasDrag::Connect {
                                    from_id: nid.clone(),
                                    from_side: side.clone(),
                                    current_world: (wx, wy),
                                });
                                cx.notify();
                            }),
                        ),
                );
            }
            let rel3 = rel_owned.clone();
            let nid3 = node_id.clone();
            let orig_size = (node.width, node.height);
            card = card.child(
                div()
                    .id(SharedString::from(format!("canvas-resize-{nid3}")))
                    .absolute()
                    .right(px(-6.))
                    .bottom(px(-6.))
                    .size(px(14.))
                    .rounded(px(4.))
                    .bg(c(t.bg_primary))
                    .border_2()
                    .border_color(c(t.accent))
                    .cursor(CursorStyle::ResizeUpLeftDownRight)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.canvas_push_history(&rel3);
                            let st = this.canvas_state(&rel3);
                            st.drag = Some(CanvasDrag::Resize {
                                id: nid3.clone(),
                                start_world: (
                                    f32::from(event.position.x) / st.zoom,
                                    f32::from(event.position.y) / st.zoom,
                                ),
                                orig: orig_size,
                            });
                            cx.notify();
                        }),
                    ),
            );
        }
        card.into_any_element()
    }
}

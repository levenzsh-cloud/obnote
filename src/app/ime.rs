//! AppView: ime (split from main.rs, mechanical move).

use crate::*;

/// IME / text-input bridge for the focused leaf's editor. All platform
/// ranges are UTF-16 code units; the editor core speaks UTF-8 bytes.

impl AppView {
    /// Schema input/editable is the text-input target (IME
    /// included): a focused plugin input owns composition even
    /// inside the settings modal (plugin settings pages).
    pub(crate) fn plugin_input_active(&self) -> bool {
        self.plugins.plugin_input.is_focused()
            && !self.overlays.palette_open
            && self.overlays.context_menu.is_none()
            && self.plugins.plugin_popover.is_none()
            && self.overlays.confirm.is_none()
            && self.plugins.approval_pending.is_none()
    }

    /// AI chat input is the text-input target (IME included).
    pub(crate) fn ai_input_active(&self) -> bool {
        self.assist.ai.input_focused
            && self.sidebar.right_visible
            && self.sidebar.right_view == RightView::Ai
            && !self.overlays.palette_open
            && !self.prefs.settings_open
            && self.overlays.context_menu.is_none()
            && self.overlays.confirm.is_none()
    }
}

impl EntityInputHandler for AppView {
    fn accepts_text_input(&self, _window: &mut Window, _cx: &mut Context<Self>) -> bool {
        // qbase inline inputs type via key_char; declining here is
        // what lets key_down deliver the characters at all.
        if self.qbase_keyboard_active() {
            return false;
        }
        if self.plugin_input_active() {
            return true;
        }
        if self.ai_input_active() {
            return true;
        }
        if self.canvas_input_active() {
            return true;
        }
        if self.qdoc_input_active() {
            return true;
        }
        // A canvas leaf that is not inline-editing a card takes no
        // text input; falling through would route typing into an
        // EditorState loaded with the raw .canvas JSON.
        if self
            .active_rel()
            .map(|r| r.ends_with(".canvas"))
            .unwrap_or(false)
        {
            return false;
        }
        !self.overlays.palette_open
            && !self.prefs.settings_open
            && self.edit.find.as_ref().map(|f| !f.focused).unwrap_or(true)
            && self.overlays.context_menu.is_none()
            && self.overlays.confirm.is_none()
            && !self.graph_open()
            && !self.sidebar.search_focused
            && !self
                .active_rel()
                .map(|r| is_empty_tab(&r) || r.starts_with("plugin:"))
                .unwrap_or(true)
            && self.mode_of(self.space.focused_leaf) != EditorMode::Reading
    }

    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        if self.plugin_input_active() {
            let text = self
                .plugins
                .plugin_input
                .editor
                .text_for_utf16_range(range.clone())?;
            *adjusted_range = Some(range);
            return Some(text);
        }
        if self.ai_input_active() {
            let text = self.assist.ai.input.text_for_utf16_range(range.clone())?;
            *adjusted_range = Some(range);
            return Some(text);
        }
        if self.canvas_input_active() {
            let text = self.canvas_input_text_for_range(range.clone())?;
            *adjusted_range = Some(range);
            return Some(text);
        }
        if self.qdoc_input_active() {
            let text = self.qdoc_input_text_for_range(range.clone())?;
            *adjusted_range = Some(range);
            return Some(text);
        }
        let (ed, _) = self.focused_editor()?;
        let text = ed.text_for_utf16_range(range.clone())?;
        *adjusted_range = Some(range);
        Some(text)
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        if self.plugin_input_active() {
            let ed = &self.plugins.plugin_input.editor;
            let sel = ed.selection();
            return Some(UTF16Selection {
                range: ed.byte_to_utf16(sel.start)..ed.byte_to_utf16(sel.end),
                reversed: ed.anchor > ed.head,
            });
        }
        if self.ai_input_active() {
            let ed = &self.assist.ai.input;
            let sel = ed.selection();
            return Some(UTF16Selection {
                range: ed.byte_to_utf16(sel.start)..ed.byte_to_utf16(sel.end),
                reversed: ed.anchor > ed.head,
            });
        }
        if self.canvas_input_active() {
            let (range, reversed) = self.canvas_input_selection()?;
            return Some(UTF16Selection { range, reversed });
        }
        if self.qdoc_input_active() {
            let (range, reversed) = self.qdoc_input_selection()?;
            return Some(UTF16Selection { range, reversed });
        }
        let (ed, _) = self.focused_editor()?;
        let sel = ed.selection();
        Some(UTF16Selection {
            range: ed.byte_to_utf16(sel.start)..ed.byte_to_utf16(sel.end),
            reversed: ed.anchor > ed.head,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        if self.plugin_input_active() {
            let ed = &self.plugins.plugin_input.editor;
            return ed
                .marked
                .as_ref()
                .map(|m| ed.byte_to_utf16(m.start)..ed.byte_to_utf16(m.end));
        }
        if self.ai_input_active() {
            let ed = &self.assist.ai.input;
            return ed
                .marked
                .as_ref()
                .map(|m| ed.byte_to_utf16(m.start)..ed.byte_to_utf16(m.end));
        }
        if self.canvas_input_active() {
            return self.canvas_input_marked_range();
        }
        if self.qdoc_input_active() {
            return self.qdoc_input_marked_range();
        }
        let rel = self.active_rel()?;
        let ed = self.edit.editors.get(&(self.space.focused_leaf, rel))?;
        ed.marked
            .as_ref()
            .map(|m| ed.byte_to_utf16(m.start)..ed.byte_to_utf16(m.end))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.plugin_input_active() {
            self.plugins.plugin_input.editor.unmark();
            cx.notify();
            return;
        }
        if self.ai_input_active() {
            self.assist.ai.input.unmark();
            cx.notify();
            return;
        }
        if self.canvas_input_active() {
            self.canvas_input_unmark();
            cx.notify();
            return;
        }
        if self.qdoc_input_active() {
            self.qdoc_input_unmark();
            cx.notify();
            return;
        }
        if let Some((ed, _)) = self.focused_editor() {
            ed.unmark();
        }
        self.after_edit(cx);
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts_text_input(_window, cx) {
            return;
        }
        if self.plugin_input_active() {
            let byte_range = range.map(|r| {
                self.plugins.plugin_input.editor.utf16_to_byte(r.start)
                    ..self.plugins.plugin_input.editor.utf16_to_byte(r.end)
            });
            // Single-line nodes never take a newline from IME /
            // dictation commits.
            let text = if matches!(
                self.plugins.plugin_input.mode,
                schema_ui::SchemaInputMode::Textarea | schema_ui::SchemaInputMode::Composer
            ) {
                text.to_string()
            } else {
                text.replace(['\n', '\r'], " ")
            };
            self.plugins
                .plugin_input
                .editor
                .commit_text(byte_range, &text);
            cx.notify();
            return;
        }
        if self.ai_input_active() {
            let byte_range = range.map(|r| {
                self.assist.ai.input.utf16_to_byte(r.start)
                    ..self.assist.ai.input.utf16_to_byte(r.end)
            });
            self.assist.ai.input.commit_text(byte_range, text);
            cx.notify();
            return;
        }
        if self.canvas_input_active() {
            self.canvas_input_commit(range, text);
            cx.notify();
            return;
        }
        if self.qdoc_input_active() {
            self.qdoc_input_commit(range, text);
            cx.notify();
            return;
        }
        // Convert UTF-16 range to bytes before borrowing mutably twice.
        let byte_range = match (range, self.active_rel()) {
            (Some(r), Some(rel)) => self
                .edit
                .editors
                .get(&(self.space.focused_leaf, rel))
                .map(|ed| ed.utf16_to_byte(r.start)..ed.utf16_to_byte(r.end)),
            _ => None,
        };
        if let Some((ed, _)) = self.focused_editor() {
            ed.commit_text(byte_range, text);
        }
        self.after_edit(cx);
        self.refresh_snippet_popup();
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts_text_input(_window, cx) {
            return;
        }
        if self.plugin_input_active() {
            let byte_range = range.map(|r| {
                self.plugins.plugin_input.editor.utf16_to_byte(r.start)
                    ..self.plugins.plugin_input.editor.utf16_to_byte(r.end)
            });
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
            if new_text.is_empty() {
                self.plugins.plugin_input.editor.cancel_marked();
            } else {
                self.plugins
                    .plugin_input
                    .editor
                    .set_marked(byte_range, new_text, selected);
            }
            cx.notify();
            return;
        }
        if self.ai_input_active() {
            let byte_range = range.map(|r| {
                self.assist.ai.input.utf16_to_byte(r.start)
                    ..self.assist.ai.input.utf16_to_byte(r.end)
            });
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
            if new_text.is_empty() {
                self.assist.ai.input.cancel_marked();
            } else {
                self.assist
                    .ai
                    .input
                    .set_marked(byte_range, new_text, selected);
            }
            cx.notify();
            return;
        }
        if self.canvas_input_active() {
            // Marked text renders underlined in the card; nothing is
            // written to the document until the edit commits.
            self.canvas_input_mark(range, new_text, new_selected_range);
            cx.notify();
            return;
        }
        if self.qdoc_input_active() {
            self.qdoc_input_mark(range, new_text, new_selected_range);
            cx.notify();
            return;
        }
        let byte_range = match (range, self.active_rel()) {
            (Some(r), Some(rel)) => self
                .edit
                .editors
                .get(&(self.space.focused_leaf, rel))
                .map(|ed| ed.utf16_to_byte(r.start)..ed.utf16_to_byte(r.end)),
            _ => None,
        };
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
        if let Some((ed, _)) = self.focused_editor() {
            if new_text.is_empty() {
                ed.cancel_marked();
            } else {
                ed.set_marked(byte_range, new_text, selected);
            }
        }
        // Marked text renders underlined in place; after_edit skips
        // autosave while composing.
        self.after_edit(cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        if self.plugin_input_active() {
            // Anchor the candidate window at the input's click
            // point (schema nodes have no shaped-text geometry).
            let (x, y) = self.plugins.plugin_input_rect;
            return Some(Bounds {
                origin: point(px(x), px(y + 18.)),
                size: size(px(2.), px(18.)),
            });
        }
        if self.ai_input_active() {
            let (x, y, w, h) = *self.assist.ai.input_rect.borrow();
            return Some(Bounds {
                origin: point(px(x), px(y)),
                size: size(px(w.max(2.)), px(h.max(18.))),
            });
        }
        if self.canvas_input_active() {
            // Approximate caret rect recorded at render time; the
            // candidate window anchors below the editing line.
            let (x, y, w, h) = self.canvas_input_caret_bounds()?;
            return Some(Bounds {
                origin: point(px(x), px(y)),
                size: size(px(w), px(h)),
            });
        }
        if self.qdoc_input_active() {
            let (x, y, w, h) = self.qdoc_input_caret_bounds()?;
            return Some(Bounds {
                origin: point(px(x), px(y)),
                size: size(px(w), px(h)),
            });
        }
        let rel = self.active_rel()?;
        let ed = self.edit.editors.get(&(self.space.focused_leaf, rel))?;
        let start = ed.utf16_to_byte(range_utf16.start);
        let end = ed.utf16_to_byte(range_utf16.end);
        let (x1, y, lh) = self.caret_point(self.space.focused_leaf, start)?;
        let (x2, _, _) = self
            .caret_point(self.space.focused_leaf, end)
            .unwrap_or((x1, y, lh));
        Some(Bounds {
            origin: point(px(x1.min(x2)), px(y)),
            size: size(px((x2 - x1).abs().max(2.)), px(lh)),
        })
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        if self.plugin_input_active() {
            let ed = &self.plugins.plugin_input.editor;
            return Some(ed.byte_to_utf16(ed.head));
        }
        if self.ai_input_active() {
            return Some(
                self.assist
                    .ai
                    .input
                    .byte_to_utf16(self.assist.ai.input.head),
            );
        }
        if self.canvas_input_active() {
            // No shaped-text hit testing in cards yet; report the
            // caret (same approximation as the AI input).
            return self.canvas_input_head_utf16();
        }
        if self.qdoc_input_active() {
            return self.qdoc_input_head_utf16();
        }
        let offset = self.offset_for_point(
            self.space.focused_leaf,
            f32::from(point.x),
            f32::from(point.y),
        )?;
        let rel = self.active_rel()?;
        let ed = self.edit.editors.get(&(self.space.focused_leaf, rel))?;
        Some(ed.byte_to_utf16(offset))
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.plugin_input_active() {
            self.plugins.plugin_input.editor.anchor = self
                .plugins
                .plugin_input
                .editor
                .utf16_to_byte(range_utf16.start);
            self.plugins.plugin_input.editor.head = self
                .plugins
                .plugin_input
                .editor
                .utf16_to_byte(range_utf16.end);
            cx.notify();
            return;
        }
        if self.ai_input_active() {
            self.assist.ai.input.anchor = self.assist.ai.input.utf16_to_byte(range_utf16.start);
            self.assist.ai.input.head = self.assist.ai.input.utf16_to_byte(range_utf16.end);
            cx.notify();
            return;
        }
        if self.canvas_input_active() {
            self.canvas_input_set_selection(range_utf16);
            cx.notify();
            return;
        }
        if self.qdoc_input_active() {
            self.qdoc_input_set_selection(range_utf16);
            cx.notify();
            return;
        }
        let byte_range = match self.active_rel() {
            Some(rel) => self
                .edit
                .editors
                .get(&(self.space.focused_leaf, rel))
                .map(|ed| ed.utf16_to_byte(range_utf16.start)..ed.utf16_to_byte(range_utf16.end)),
            None => None,
        };
        if let Some((range, (ed, _))) = byte_range.zip(self.focused_editor()) {
            ed.anchor = range.start;
            ed.head = range.end;
        }
        cx.notify();
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        if self.plugin_input_active() {
            let ed = &self.plugins.plugin_input.editor;
            return Some(ed.byte_to_utf16(ed.text.len()));
        }
        if self.ai_input_active() {
            return Some(
                self.assist
                    .ai
                    .input
                    .byte_to_utf16(self.assist.ai.input.text.len()),
            );
        }
        if self.canvas_input_active() {
            return self.canvas_input_text_len_utf16();
        }
        if self.qdoc_input_active() {
            return self.qdoc_input_text_len_utf16();
        }
        let (ed, _) = self.focused_editor()?;
        Some(ed.byte_to_utf16(ed.text.len()))
    }
}

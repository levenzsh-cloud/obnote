//! AppView: render_editor (split from main.rs, mechanical move).

use crate::*;

impl AppView {
    /// Reading-mode inline text: wikilinks / external links / tags
    /// are clickable (plain = follow, Ctrl/Cmd or middle = new tab),
    /// hover shows hand + underline, drag selects text for copying.
    pub(crate) fn interactive_spans(
        &self,
        spans: &[Span],
        leaf_id: u64,
        rel: &str,
        block_idx: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.interactive_spans_at(spans, leaf_id, rel, block_idx, 0, cx)
    }

    /// `text_base` is this text's byte offset inside the block's
    /// plain text (callout body lines); selection points are in
    /// block space, hover indices in local space.
    pub(crate) fn interactive_spans_at(
        &self,
        spans: &[Span],
        leaf_id: u64,
        rel: &str,
        block_idx: usize,
        text_base: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let mut text = String::new();
        let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
        let mut click_ranges: Vec<Range<usize>> = Vec::new();
        let mut targets: Vec<(String, bool, bool)> = Vec::new(); // (target, external, is_tag)
        let hover_range = self
            .edit
            .reading_hover_link
            .as_ref()
            .filter(|(leaf, block, _)| *leaf == leaf_id && *block == block_idx)
            .map(|(_, _, r)| r.clone());
        // Selection range in this text's local offset space.
        let plain_len: usize = spans.iter().map(|s| s.text.len()).sum();
        let sel_range = self.edit.reading_sel.as_ref().and_then(|sel| {
            if sel.leaf != leaf_id || sel.rel != rel {
                return None;
            }
            let block_range =
                reading::range_for_block(sel.anchor, sel.head, block_idx, text_base + plain_len)?;
            let from = block_range.start.max(text_base) - text_base;
            let to = block_range.end.min(text_base + plain_len) - text_base;
            if from < to {
                Some(from..to)
            } else {
                None
            }
        });
        for span in spans {
            let start = text.len();
            text.push_str(&span.text);
            let end = text.len();
            if end == start {
                continue;
            }
            let mut style = HighlightStyle::default();
            let mut styled = false;
            if span.bold {
                style.font_weight = Some(FontWeight::BOLD);
                styled = true;
            }
            if span.italic {
                style.font_style = Some(FontStyle::Italic);
                styled = true;
            }
            if span.link.is_some() {
                style.color = Some(c(t.accent));
                styled = true;
                click_ranges.push(start..end);
                targets.push((span.link.clone().unwrap(), span.external, false));
                if hover_range.as_ref() == Some(&(start..end)) {
                    style.underline = Some(UnderlineStyle {
                        color: Some(c(t.accent)),
                        thickness: px(1.),
                        wavy: false,
                    });
                }
            }
            if span.tag {
                style.color = Some(c(t.accent));
                style.background_color = Some(rgb(t.accent_deep).opacity(0.18).into());
                styled = true;
                click_ranges.push(start..end);
                targets.push((span.text.trim_start_matches('#').to_string(), false, true));
                if hover_range.as_ref() == Some(&(start..end)) {
                    style.underline = Some(UnderlineStyle {
                        color: Some(c(t.accent)),
                        thickness: px(1.),
                        wavy: false,
                    });
                }
            }
            if span.code {
                style.color = Some(c(t.inline_code_fg));
                style.background_color = Some(c(t.inline_code_bg));
                styled = true;
            }
            if span.highlight {
                style.background_color = Some(rgb(0x8a6d00).opacity(0.45).into());
                styled = true;
            }
            if styled {
                highlights.push((start..end, style));
            }
        }
        let highlights = match &sel_range {
            Some(sel) => apply_selection_bg(
                highlights,
                sel.clone(),
                text.len(),
                rgb(t.accent_deep).opacity(0.45).into(),
            ),
            None => highlights,
        };
        let plain = text.clone();
        let entity = cx.entity();
        let click_entity = entity.clone();
        let hover_entity = entity.clone();
        let hover_ranges = click_ranges.clone();
        let rel_hover = rel.to_string();
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hasher::write(&mut hasher, text.as_bytes());
        let text_hash = std::hash::Hasher::finish(&hasher);
        let interactive = InteractiveText::new(
            SharedString::from(format!("reading-{leaf_id}-{block_idx}-{text_hash:x}")),
            StyledText::new(text).with_highlights(highlights),
        )
        .on_click(click_ranges, move |ix, _window, app| {
            let Some((target, external, is_tag)) = targets.get(ix).cloned() else {
                return;
            };
            click_entity.update(app, |this, cx| {
                // A drag-selection ending on a link must not follow it.
                let dragged = this
                    .edit
                    .reading_sel
                    .as_ref()
                    .map(|sel| sel.anchor != sel.head)
                    .unwrap_or(false);
                if dragged {
                    return;
                }
                let new_tab = this.tabs.pending_link_new_tab;
                this.tabs.pending_link_new_tab = false;
                if is_tag {
                    this.search_for_tag(&target);
                } else {
                    this.follow_link(&target, external, new_tab);
                }
                cx.notify();
            });
        })
        .on_hover(move |index, event, _window, app| {
            hover_entity.update(app, |this, cx| {
                let mut changed = false;
                // Hover link underline state.
                let new_hover = index.and_then(|ix| {
                    hover_ranges
                        .iter()
                        .find(|r| r.contains(&ix))
                        .map(|r| (leaf_id, block_idx, r.clone()))
                });
                if this.edit.reading_hover_link != new_hover {
                    this.edit.reading_hover_link = new_hover;
                    changed = true;
                }
                // Drag selection: anchor stays where the drag
                // started, head follows across blocks (L3).
                if event.pressed_button == Some(MouseButton::Left) {
                    if let Some(ix) = index {
                        let point =
                            reading::SelPoint::new(block_idx, text_base + ix.min(plain.len()));
                        match &mut this.edit.reading_sel {
                            Some(sel) if sel.leaf == leaf_id && sel.rel == rel_hover => {
                                if sel.head != point {
                                    sel.head = point;
                                    changed = true;
                                }
                            }
                            _ => {
                                this.edit.reading_sel = Some(ReadingSel {
                                    leaf: leaf_id,
                                    rel: rel_hover.clone(),
                                    anchor: point,
                                    head: point,
                                });
                                changed = true;
                            }
                        }
                    }
                }
                if changed {
                    cx.notify();
                }
            });
        });
        div()
            .id(SharedString::from(format!(
                "reading-wrap-{leaf_id}-{block_idx}-{text_hash:x}"
            )))
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.tabs.pending_link_new_tab =
                        event.modifiers.control || event.modifiers.platform;
                    if !event.modifiers.shift {
                        // Fresh click clears any old selection; a drag
                        // re-creates it via on_hover.
                        if this
                            .edit
                            .reading_sel
                            .as_ref()
                            .map(|sel| sel.anchor != sel.head)
                            .unwrap_or(false)
                        {
                            this.edit.reading_sel = None;
                            cx.notify();
                        }
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _: &MouseDownEvent, _, _| {
                    this.tabs.pending_link_new_tab = true;
                }),
            )
            .child(interactive)
            .into_any_element()
    }

    pub(crate) fn render_block(
        &self,
        block: &Block,
        leaf_id: u64,
        rel: &str,
        block_idx: usize,
        // (folded, hidden line count) when this heading/list item
        // is foldable in reading mode.
        fold_info: Option<(bool, usize)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let fs = self.core.settings.editor_font_size;
        match block {
            Block::Properties(props) => {
                if !self.core.settings.show_properties {
                    return div();
                }
                let mut rows = vec![div()
                    .text_size(px(12.))
                    .text_color(c(self.theme().text_faint))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("属性")];
                for (k, v) in props {
                    rows.push(
                        div()
                            .flex()
                            .gap(px(12.))
                            .child(
                                div()
                                    .w(px(90.))
                                    .flex_none()
                                    .text_size(px(self.ui_fs()))
                                    .text_color(c(self.theme().text_muted))
                                    .child(k.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(self.ui_fs()))
                                    .text_color(c(self.theme().text))
                                    .child(v.clone()),
                            ),
                    );
                }
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .mb(px(20.))
                    .pb(px(14.))
                    .border_b_1()
                    .border_color(c(self.theme().border))
                    .children(rows)
            }
            Block::Heading { level, spans, line } => {
                let scale = fs / 16.;
                let (size, mt, mb) = match level {
                    1 => (28. * scale, 6., 14.),
                    2 => (22. * scale, 26., 10.),
                    3 => (18. * scale, 20., 8.),
                    _ => (15. * scale, 16., 6.),
                };
                let group = format!("reading-fold-{leaf_id}-{line}");
                let mut el = div()
                    .relative()
                    .group(group.clone())
                    .mt(px(mt))
                    .mb(px(mb))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(size))
                            .line_height(px(size * 1.35))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(self.theme().text))
                            .child(self.interactive_spans(spans, leaf_id, rel, block_idx, cx)),
                    );
                if let Some((folded, hidden)) = fold_info {
                    el = el.child(self.fold_arrow(
                        rel,
                        *line,
                        folded,
                        -22.,
                        (size * 1.35 - 18.) / 2.,
                        &group,
                        cx,
                    ));
                    if folded {
                        el = el.child(
                            div()
                                .flex_none()
                                .px(px(7.))
                                .py(px(1.))
                                .rounded_full()
                                .bg(c(self.theme().bg_active))
                                .text_size(px(12.))
                                .text_color(c(self.theme().text_muted))
                                .child(format!("\u{2026} {hidden} 行")),
                        );
                    }
                }
                el
            }
            Block::Paragraph(spans) => div()
                .mb(px(14.))
                .text_size(px(fs))
                .line_height(px(fs * 1.625))
                .text_color(c(self.theme().text))
                .child(self.interactive_spans(spans, leaf_id, rel, block_idx, cx)),
            Block::ListItem {
                indent,
                ordered,
                checked,
                spans,
                line,
            } => {
                let task_line = *line;
                let task_rel = rel.to_string();
                let marker = match (checked, ordered) {
                    (Some(true), _) => div()
                        .id(SharedString::from(format!("task-{leaf_id}-{block_idx}")))
                        .size(px(16.))
                        .flex_none()
                        .mt(px(4.))
                        .rounded(px(4.))
                        .bg(c(self.theme().accent_deep))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .child(icon("check", 11., c(0xffffff)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_task_at_line(&task_rel, task_line, cx);
                        }))
                        .into_any_element(),
                    (Some(false), _) => div()
                        .id(SharedString::from(format!("task-{leaf_id}-{block_idx}")))
                        .size(px(16.))
                        .flex_none()
                        .mt(px(4.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(c(self.theme().text_faint))
                        .cursor_pointer()
                        .hover(|s| s.border_color(c(self.theme().accent)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_task_at_line(&task_rel, task_line, cx);
                        }))
                        .into_any_element(),
                    (None, Some(num)) => div()
                        .flex_none()
                        .w(px(20.))
                        .text_size(px(15.))
                        .text_color(c(self.theme().text_muted))
                        .child(num.clone())
                        .into_any_element(),
                    (None, None) => div()
                        .flex_none()
                        .w(px(20.))
                        .flex()
                        .justify_center()
                        .pt(px(10.))
                        .child(
                            div()
                                .size(px(5.))
                                .rounded_full()
                                .bg(c(self.theme().text_muted)),
                        )
                        .into_any_element(),
                };
                let group = format!("reading-fold-{leaf_id}-{line}");
                let mut el = div()
                    .relative()
                    .group(group.clone())
                    .flex()
                    .gap(px(8.))
                    .ml(px(*indent as f32 * 22.))
                    .mb(px(5.))
                    .child(marker)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(fs))
                            .line_height(px(fs * 1.56))
                            .text_color(c(if *checked == Some(true) {
                                self.theme().text_faint
                            } else {
                                self.theme().text
                            }))
                            .child(self.interactive_spans(spans, leaf_id, rel, block_idx, cx)),
                    );
                if let Some((folded, hidden)) = fold_info {
                    el = el.child(self.fold_arrow(rel, *line, folded, -20., 2., &group, cx));
                    if folded {
                        el = el.child(
                            div()
                                .flex_none()
                                .mt(px(2.))
                                .px(px(7.))
                                .py(px(1.))
                                .rounded_full()
                                .bg(c(self.theme().bg_active))
                                .text_size(px(12.))
                                .text_color(c(self.theme().text_muted))
                                .child(format!("\u{2026} {hidden} 行")),
                        );
                    }
                }
                el
            }
            Block::Quote(spans) => div()
                .flex()
                .mb(px(14.))
                .child(
                    div()
                        .w(px(3.))
                        .flex_none()
                        .rounded_full()
                        .bg(c(self.theme().accent_deep)),
                )
                .child(
                    div()
                        .flex_1()
                        .pl(px(14.))
                        .text_size(px(fs - 1.))
                        .line_height(px(fs * 1.56))
                        .text_color(c(self.theme().text_muted))
                        .child(self.interactive_spans(spans, leaf_id, rel, block_idx, cx)),
                ),
            Block::Callout { kind, title, body } => {
                // Obsidian callout kinds each carry their own icon/color.
                let (callout_icon, accent) = match kind.as_str() {
                    "note" => ("pen-line", 0x4aa8e0),
                    "abstract" | "summary" | "tldr" => ("clipboard-list", 0x4ac8e0),
                    "info" => ("info", 0x4aa8e0),
                    "todo" => ("circle-check", 0x4aa8e0),
                    "tip" | "hint" | "important" => ("flame", 0x2fb8a6),
                    "success" | "check" | "done" => ("check", 0x4caf7d),
                    "question" | "help" | "faq" => ("circle-help", 0xe8a13a),
                    "warning" | "caution" | "attention" => ("triangle-alert", 0xe8a13a),
                    "failure" | "fail" | "missing" => ("circle-x", 0xe5534b),
                    "danger" | "error" => ("zap", 0xe5534b),
                    "bug" => ("bug", 0xe5534b),
                    "example" => ("list", self.theme().accent),
                    "quote" | "cite" => ("quote", self.theme().accent),
                    _ => ("info", 0x4aa8e0),
                };
                let mut inner = vec![div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(icon(callout_icon, 15., c(accent)))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(accent))
                            .child(title.clone()),
                    )];
                let mut line_base = title.len() + 1;
                for line in body {
                    let line_len: usize = line.iter().map(|s| s.text.len()).sum();
                    inner.push(
                        div()
                            .text_size(px(15.))
                            .line_height(px(24.))
                            .text_color(c(self.theme().text))
                            .child(self.interactive_spans_at(
                                line, leaf_id, rel, block_idx, line_base, cx,
                            )),
                    );
                    line_base += line_len + 1;
                }
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .mb(px(16.))
                    .px(px(16.))
                    .py(px(12.))
                    .rounded(px(8.))
                    .bg(rgb(accent).opacity(0.09))
                    .border_l_2()
                    .border_color(c(accent))
                    .children(inner)
            }
            Block::Code { lang, text } => {
                if let Some((pid, schema)) = self.code_block_schema(lang, text) {
                    let view_id = format!("__codeblock:{lang}");
                    let handler = self.plugin_event_handler(&pid, &view_id, cx);
                    return div().mb(px(16.)).child(schema_ui::render_schema(
                        &schema,
                        &self.schema_theme(),
                        &self.plugins.plugin_input,
                        &handler,
                        schema_ui::SchemaScope {
                            plugin: &pid,
                            view: &view_id,
                        },
                    ));
                }
                {
                    let highlights: Vec<(Range<usize>, HighlightStyle)> =
                        markdown::highlight_code(lang, text)
                            .into_iter()
                            .map(|(range, kind)| {
                                let mut style = HighlightStyle::default();
                                style.color = Some(c(match kind {
                                    markdown::CodeToken::Keyword => 0xc792ea,
                                    markdown::CodeToken::Str => 0x9ece6a,
                                    markdown::CodeToken::Comment => self.theme().text_faint,
                                    markdown::CodeToken::Number => 0xe8a13a,
                                }));
                                if kind == markdown::CodeToken::Comment {
                                    style.font_style = Some(FontStyle::Italic);
                                }
                                (range, style)
                            })
                            .collect();
                    let code_text = text.clone();
                    div()
                        .group("code-block")
                        .relative()
                        .mb(px(16.))
                        .rounded(px(8.))
                        .bg(c(self.theme().code_bg))
                        .border_1()
                        .border_color(c(self.theme().border))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .px(px(14.))
                                .pt(px(8.))
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(px(11.))
                                        .text_color(c(self.theme().text_faint))
                                        .child(lang.clone()),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "code-copy-{leaf_id}-{block_idx}"
                                        )))
                                        .flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .px(px(6.))
                                        .py(px(2.))
                                        .rounded(px(5.))
                                        .cursor_pointer()
                                        .hover(|st| st.bg(c(self.theme().bg_hover)))
                                        .child(icon("copy", 12., c(self.theme().text_muted)))
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(c(self.theme().text_muted))
                                                .child("复制"),
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                code_text.clone(),
                                            ));
                                            this.core.status_msg = "代码已复制".to_string();
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .px(px(14.))
                                .pb(px(12.))
                                .pt(px(4.))
                                .font(mono_font())
                                .text_size(px(self.ui_fs()))
                                .line_height(px(20.))
                                .text_color(c(self.theme().code_fg))
                                .child(StyledText::new(text.clone()).with_highlights(highlights)),
                        )
                }
            }
            Block::Table { headers, rows } => {
                let header_row =
                    div()
                        .flex()
                        .bg(c(self.theme().bg_secondary))
                        .children(headers.iter().map(|h| {
                            div()
                                .flex_1()
                                .px(px(12.))
                                .py(px(8.))
                                .text_size(px(self.ui_fs()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(self.theme().text))
                                .child(h.clone())
                        }));
                let mut table = div()
                    .mb(px(16.))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(c(self.theme().border))
                    .child(header_row);
                for row in rows {
                    table = table.child(
                        div()
                            .flex()
                            .border_t_1()
                            .border_color(c(self.theme().border))
                            .children(row.iter().map(|cell| {
                                div()
                                    .flex_1()
                                    .px(px(12.))
                                    .py(px(7.))
                                    .text_size(px(self.ui_fs()))
                                    .text_color(c(self.theme().text_muted))
                                    .child(cell.clone())
                            })),
                    );
                }
                table
            }
            Block::Rule => div().my(px(18.)).h(px(1.)).bg(c(self.theme().border)),
            Block::Embed { target, .. } => div()
                .mb(px(14.))
                .text_size(px(self.ui_fs()))
                .text_color(c(self.theme().text_faint))
                .child(format!("嵌入：{target}")),
            Block::Image { src, .. } => div()
                .mb(px(14.))
                .text_size(px(self.ui_fs()))
                .text_color(c(self.theme().text_faint))
                .child(format!("图片：{src}")),
        }
    }

    /// The text editor surface (Live Preview / source). Lines are shaped
    /// with GPUI's text system (soft wrap at readable width); shaped
    /// lines are cached by content hash so typing only reshapes the
    /// edited line. The layout cache feeds mouse hit-testing and IME
    /// candidate-window bounds.
    /// Shape one line exactly (through the per-line cache).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn shape_line_entry(
        &self,
        line: &str,
        hide: bool,
        fold_suffix: &str,
        mode: EditorMode,
        inner_w: f32,
        fs: f32,
        window: &mut Window,
    ) -> LineLayoutCacheEntry {
        let line_key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            line.hash(&mut h);
            (inner_w as u32).hash(&mut h);
            ((fs * 10.) as u32).hash(&mut h);
            (mode as u8).hash(&mut h);
            hide.hash(&mut h);
            fold_suffix.hash(&mut h);
            h.finish()
        };
        if let Some(entry) = self.edit.editor_line_cache.borrow().get(&line_key).cloned() {
            return entry;
        }
        let t = self.theme();
        let editor_font = if mode == EditorMode::Source {
            mono_font()
        } else {
            ui_font()
        };
        let display = display_line(line, hide);
        let heading_level = display.spans.iter().find_map(|(_, k)| match k {
            SpanKind::Heading(l) => Some(*l),
            _ => None,
        });
        let fs_line = if mode == EditorMode::LivePreview {
            match heading_level {
                Some(1) => fs * 1.75,
                Some(2) => fs * 1.45,
                Some(3) => fs * 1.25,
                Some(_) => fs * 1.1,
                None => fs,
            }
        } else {
            fs
        };
        let mut runs: Vec<TextRun> = Vec::new();
        if display.text.is_empty() {
            runs.push(TextRun {
                len: 1,
                font: editor_font.clone(),
                color: c(t.text),
                background_color: None,
                underline: None,
                strikethrough: None,
            });
        }
        for (range, kind) in &display.spans {
            let mut font: Font = editor_font.clone();
            if matches!(kind, SpanKind::Heading(_) | SpanKind::Bold) {
                font = font.bold();
            }
            if matches!(kind, SpanKind::Italic) {
                font = font.italic();
            }
            runs.push(TextRun {
                len: range.len(),
                font,
                color: c(t.text),
                background_color: None,
                underline: None,
                strikethrough: None,
            });
        }
        if !fold_suffix.is_empty() {
            runs.push(TextRun {
                len: fold_suffix.len(),
                font: editor_font.clone(),
                color: c(t.text_faint),
                background_color: None,
                underline: None,
                strikethrough: None,
            });
        }
        let shape_text = if display.text.is_empty() && fold_suffix.is_empty() {
            " ".to_string()
        } else {
            format!("{}{}", display.text, fold_suffix)
        };
        let shaped = window
            .text_system()
            .shape_text(
                shape_text.into(),
                px(fs_line),
                &runs,
                Some(px(inner_w)),
                None,
            )
            .unwrap_or_default();
        let wrapped = Arc::new(shaped.into_iter().next().unwrap_or_default());
        let entry = LineLayoutCacheEntry {
            fs_line,
            rows: wrapped.wrap_boundaries.len() + 1,
            map: display.map.into(),
            wrapped,
        };
        let mut cache = self.edit.editor_line_cache.borrow_mut();
        if cache.len() > 20000 {
            cache.clear();
        }
        cache.insert(line_key, entry.clone());
        entry
    }

    /// Build (or reuse) cached geometry for one editor leaf.
    /// Geometry covers the whole document with *estimated* line
    /// heights (char-width model, no shaping offscreen); visible
    /// and caret lines are shaped exactly and patched in by
    /// `ensure_exact_lines`. Rebuilt only when the key (text hash
    /// + width + font + mode + caret lines + folds) changes.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn editor_geom(
        &self,
        leaf_id: u64,
        rel: &str,
        text: &str,
        mode: EditorMode,
        inner_w: f32,
        fs: f32,
        caret_lines: &HashSet<usize>,
    ) -> (
        Rc<RefCell<Vec<LineLayoutInfo>>>,
        Rc<RefCell<Vec<(f32, f32)>>>,
        f32,
        bool,
    ) {
        let folded_set: HashSet<usize> = if mode == EditorMode::LivePreview {
            self.edit.folds.get(rel).cloned().unwrap_or_default()
        } else {
            HashSet::new()
        };
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            rel.hash(&mut h);
            rendering::fast_hash(text.as_bytes()).hash(&mut h);
            (inner_w as u32).hash(&mut h);
            ((fs * 10.) as u32).hash(&mut h);
            (mode as u8).hash(&mut h);
            let mut caret_sorted: Vec<usize> = caret_lines.iter().copied().collect();
            caret_sorted.sort_unstable();
            caret_sorted.hash(&mut h);
            let mut folded_sorted: Vec<usize> = folded_set.iter().copied().collect();
            folded_sorted.sort_unstable();
            folded_sorted.hash(&mut h);
            h.finish()
        };
        if let Some(geom) = self.edit.editor_geom_cache.borrow().get(&leaf_id) {
            if geom.key == key {
                return (geom.infos.clone(), geom.items.clone(), geom.total_h, true);
            }
        }
        let fold_ranges = if mode == EditorMode::LivePreview {
            fold::foldable_ranges(text)
        } else {
            Vec::new()
        };
        let hidden_lines: HashSet<usize> = fold_ranges
            .iter()
            .filter(|r| folded_set.contains(&r.header))
            .flat_map(|r| (r.header + 1)..r.end)
            .collect();
        let lines: Vec<&str> = text.split('\n').collect();
        let mut widgets: HashMap<usize, markdown::LpWidget> = HashMap::new();
        if mode == EditorMode::LivePreview {
            for widget in markdown::lp_widgets(&lines) {
                if !caret_lines
                    .iter()
                    .any(|l| *l >= widget.start && *l <= widget.end)
                {
                    widgets.insert(widget.start, widget);
                }
            }
        }
        let mut infos: Vec<LineLayoutInfo> = Vec::with_capacity(lines.len());
        let mut y = 0f32;
        let mut src_start = 0usize;
        let mut idx = 0usize;
        while idx < lines.len() {
            let line = lines[idx];
            if hidden_lines.contains(&idx) {
                src_start += line.len() + 1;
                idx += 1;
                continue;
            }
            if let Some(widget) = widgets.get(&idx) {
                let end_idx = widget.end;
                let lh = fs * 1.45;
                // Estimated widget height in editor rows; the
                // element is clipped to it so geometry and pixels
                // agree (estimate, see docs/rendering.md).
                let est_px = match &widget.block {
                    Block::Table { rows, .. } => (rows.len() as f32 + 1.) * 34. + 18.,
                    Block::Callout { body, .. } => 52. + body.len() as f32 * 26.,
                    Block::Code { text, .. } => {
                        44. + (text.matches('\n').count() as f32 + 1.) * 20.
                    }
                    Block::Embed { target, width } => {
                        if target.ends_with(".base") {
                            340.
                        } else if let Some(w) = width {
                            (*w * 0.62).clamp(120., 460.)
                        } else {
                            300.
                        }
                    }
                    Block::Image { .. } => 300.,
                    _ => 8. * lh,
                };
                let widget_rows = ((est_px / lh).ceil() as usize).max(2);
                let mut covered_start = src_start;
                for covered in idx..=end_idx {
                    let covered_len = lines[covered].len();
                    infos.push(LineLayoutInfo {
                        line_idx: covered,
                        src_start: covered_start,
                        src_end: covered_start + covered_len,
                        map: if covered_len < 4096 {
                            (0..=covered_len).collect::<Vec<_>>().into()
                        } else {
                            Arc::from([])
                        },
                        wrapped: Arc::new(WrappedLine::default()),
                        y,
                        rows: if covered == idx { widget_rows } else { 0 },
                        lh,
                        exact: true,
                    });
                    covered_start += covered_len + 1;
                }
                y += widget_rows as f32 * lh;
                src_start = covered_start;
                idx = end_idx + 1;
                continue;
            }
            // Estimated height: heading size by prefix, wrapped
            // rows by a char-width model (CJK = 1em, latin ~0.52em).
            // Exact shaping patches visible lines later.
            let fs_line = if mode == EditorMode::LivePreview {
                let hashes = line.chars().take_while(|ch| *ch == '#').count();
                if (1..=6).contains(&hashes) && line[hashes..].starts_with(' ') {
                    match hashes {
                        1 => fs * 1.75,
                        2 => fs * 1.45,
                        3 => fs * 1.25,
                        _ => fs * 1.1,
                    }
                } else {
                    fs
                }
            } else {
                fs
            };
            let lh_line = fs_line * 1.45;
            let fold_range = fold::range_at(&fold_ranges, idx).copied();
            let is_folded = fold_range
                .map(|r| folded_set.contains(&r.header))
                .unwrap_or(false);
            let mut est_w = 0f32;
            for ch in line.chars() {
                est_w += if (ch as u32) >= 0x2e80 {
                    fs_line
                } else if ch == '\t' {
                    fs_line * 2.
                } else if ch == ' ' {
                    fs_line * 0.28
                } else {
                    fs_line * 0.52
                };
            }
            if is_folded {
                est_w += fs_line * 6.;
            }
            let rows = ((est_w / inner_w).ceil() as usize).max(1);
            infos.push(LineLayoutInfo {
                line_idx: idx,
                src_start,
                src_end: src_start + line.len(),
                map: Arc::from([]),
                wrapped: Arc::new(WrappedLine::default()),
                y,
                rows,
                lh: lh_line,
                exact: false,
            });
            y += rows as f32 * lh_line;
            src_start += line.len() + 1;
            idx += 1;
        }
        // Covered widget lines (rows=0) inherit the widget height
        // in items so bottoms stay non-decreasing for binary search.
        let mut last_h = 0f32;
        let items: Vec<(f32, f32)> = infos
            .iter()
            .map(|info| {
                if info.rows > 0 {
                    last_h = info.rows as f32 * info.lh;
                }
                (info.y, last_h)
            })
            .collect();
        let infos_rc = Rc::new(RefCell::new(infos));
        let items_rc = Rc::new(RefCell::new(items));
        let geom = EditorGeom {
            key,
            infos: infos_rc.clone(),
            items: items_rc.clone(),
            total_h: y,
            widgets,
            fold_ranges,
            folded: folded_set,
        };
        self.edit
            .editor_geom_cache
            .borrow_mut()
            .insert(leaf_id, geom);
        (infos_rc, items_rc, y, false)
    }

    /// Shape the given info entries exactly and patch geometry
    /// (row-count deltas shift subsequent y). Visible + caret
    /// lines only; offscreen lines stay estimated.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn ensure_exact_lines(
        &self,
        leaf_id: u64,
        info_indices: &[usize],
        text: &str,
        mode: EditorMode,
        inner_w: f32,
        fs: f32,
        caret_lines: &HashSet<usize>,
        window: &mut Window,
    ) {
        // Collect work first (geom cache borrow released while shaping).
        struct Work {
            info_idx: usize,
            line: String,
            hide: bool,
            fold_suffix: String,
        }
        let work: Vec<Work> = {
            let cache = self.edit.editor_geom_cache.borrow();
            let Some(geom) = cache.get(&leaf_id) else {
                return;
            };
            let infos = geom.infos.borrow();
            info_indices
                .iter()
                .filter_map(|&info_idx| {
                    let info = infos.get(info_idx)?;
                    if info.exact || info.rows == 0 || geom.widgets.contains_key(&info.line_idx) {
                        return None;
                    }
                    let fold_range = fold::range_at(&geom.fold_ranges, info.line_idx).copied();
                    let is_folded = fold_range
                        .map(|r| geom.folded.contains(&r.header))
                        .unwrap_or(false);
                    Some(Work {
                        info_idx,
                        line: text
                            .get(info.src_start..info.src_end)
                            .unwrap_or("")
                            .to_string(),
                        hide: mode == EditorMode::LivePreview
                            && !caret_lines.contains(&info.line_idx),
                        fold_suffix: if is_folded {
                            format!(
                                "  \u{2026} {} 行",
                                fold_range.map(|r| r.hidden_count()).unwrap_or(0)
                            )
                        } else {
                            String::new()
                        },
                    })
                })
                .collect()
        };
        if work.is_empty() {
            return;
        }
        let entries: Vec<(usize, LineLayoutCacheEntry)> = work
            .iter()
            .map(|w| {
                (
                    w.info_idx,
                    self.shape_line_entry(
                        &w.line,
                        w.hide,
                        &w.fold_suffix,
                        mode,
                        inner_w,
                        fs,
                        window,
                    ),
                )
            })
            .collect();
        let mut cache = self.edit.editor_geom_cache.borrow_mut();
        let Some(geom) = cache.get_mut(&leaf_id) else {
            return;
        };
        let mut infos = geom.infos.borrow_mut();
        let mut items = geom.items.borrow_mut();
        for (info_idx, entry) in entries {
            if info_idx >= infos.len() || infos[info_idx].exact {
                continue;
            }
            let lh = entry.fs_line * 1.45;
            let delta = entry.rows as f32 * lh - infos[info_idx].rows as f32 * infos[info_idx].lh;
            infos[info_idx].rows = entry.rows;
            infos[info_idx].lh = lh;
            infos[info_idx].map = entry.map;
            infos[info_idx].wrapped = entry.wrapped;
            infos[info_idx].exact = true;
            items[info_idx].1 = entry.rows as f32 * lh;
            if delta != 0. {
                geom.total_h += delta;
                for later in infos.iter_mut().skip(info_idx + 1) {
                    later.y += delta;
                }
                for later in items.iter_mut().skip(info_idx + 1) {
                    later.0 += delta;
                }
            }
        }
    }

    pub(crate) fn render_editor(
        &mut self,
        leaf: &Leaf,
        rect: (f32, f32, f32, f32),
        top: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let perf = rendering::perf_start();
        let t = self.theme();
        let leaf_id = leaf.id;
        let focused = leaf_id == self.space.focused_leaf;
        let mode = self.mode_of(leaf_id);
        let rel = leaf.active_tab().unwrap_or_default().to_string();
        self.ensure_editor(leaf_id, &rel);
        let (head, marked, selections, heads) = {
            let ed = &self.edit.editors[&(leaf_id, rel.clone())];
            (
                ed.head,
                ed.marked.clone(),
                ed.selections(),
                ed.cursor_heads(),
            )
        };
        let fs = if mode == EditorMode::Source {
            (self.core.settings.editor_font_size - 1.).max(12.)
        } else {
            self.core.settings.editor_font_size
        };
        let editor_font = if mode == EditorMode::Source {
            mono_font()
        } else {
            ui_font()
        };
        let inner_w = if self.core.settings.readable_line_length {
            self.core.settings.line_width.min((rect.2 - 48.).max(200.))
        } else {
            (rect.2 - 48.).max(200.)
        };
        let content_x = rect.0 + (rect.2 - inner_w) / 2.;
        let content_y = if mode == EditorMode::LivePreview {
            self.edit
                .props_panel_bottom
                .borrow()
                .get(&leaf_id)
                .map(|bottom| bottom + 16.)
                .unwrap_or(rect.1 + if top { 0. } else { 32. } + 40. + 16.)
        } else {
            rect.1 + if top { 0. } else { 32. } + 40. + 16.
        };

        let handle = self
            .edit
            .editor_scrolls
            .entry(leaf_id)
            .or_insert_with(ScrollHandle::new)
            .clone();
        // Screenshot staging: OBNOTE_DEMO_SCROLL=<px> pre-scrolls
        // the focused editor once (long-document shots).
        if focused {
            if let Ok(px_str) = std::env::var("OBNOTE_DEMO_SCROLL") {
                static APPLIED: std::sync::atomic::AtomicBool =
                    std::sync::atomic::AtomicBool::new(false);
                if !APPLIED.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    if let Ok(scroll_px) = px_str.parse::<f32>() {
                        handle.set_offset(point(px(0.), px(-scroll_px)));
                    }
                }
            }
        }
        let scroll_top = -f32::from(handle.offset().y);

        // Phase A (borrowed text, no full clone): geometry +
        // visible window + owned data for visible lines only.
        struct VisibleLine {
            info: LineLayoutInfo,
            line: String,
            widget: Option<markdown::LpWidget>,
            fold_range: Option<fold::FoldRange>,
            is_folded: bool,
        }
        let (
            infos_rc,
            visible,
            top_spacer,
            bottom_spacer,
            find_ranges,
            line_count,
            geom_hit,
            caret_rects,
            caret_line_set,
        ) = {
            let text = &self.edit.editors[&(leaf_id, rel.clone())].text;
            let caret_lines: HashSet<usize> = heads
                .iter()
                .map(|h| text[..(*h).min(text.len())].matches('\n').count())
                .collect();
            let find_ranges: Vec<Range<usize>> = match &self.edit.find {
                Some(find) if find.leaf == leaf_id && !find.query.is_empty() => self
                    .find_matches_cached(leaf_id, &rel, text)
                    .map(|ms| ms.into_iter().map(|m| m.range).collect())
                    .unwrap_or_default(),
                _ => Vec::new(),
            };
            let (infos_rc, items_rc, _total_h, geom_hit) =
                self.editor_geom(leaf_id, &rel, text, mode, inner_w, fs, &caret_lines);
            let line_count = infos_rc.borrow().len();
            // Visible window: viewport + 800px buffer each side.
            // scroll_top includes the 16px top padding.
            let range =
                rendering::visible_range(&items_rc.borrow(), scroll_top - 16., rect.3, 800.);
            // Shape visible + caret lines exactly, patch geometry,
            // then recompute the window once (row deltas shift y).
            let mut exact_indices: Vec<usize> = range.clone().collect();
            {
                let infos = infos_rc.borrow();
                for h in &heads {
                    let idx = infos
                        .partition_point(|info| info.src_start <= *h)
                        .saturating_sub(1);
                    if idx < infos.len() {
                        exact_indices.push(idx);
                    }
                }
            }
            self.ensure_exact_lines(
                leaf_id,
                &exact_indices,
                text,
                mode,
                inner_w,
                fs,
                &caret_lines,
                window,
            );
            let range =
                rendering::visible_range(&items_rc.borrow(), scroll_top - 16., rect.3, 800.);
            let total_h = self
                .edit
                .editor_geom_cache
                .borrow()
                .get(&leaf_id)
                .map(|g| g.total_h)
                .unwrap_or(0.);
            let infos = infos_rc.borrow();
            let geom_cache = self.edit.editor_geom_cache.borrow();
            let geom = geom_cache.get(&leaf_id);
            let mut visible: Vec<VisibleLine> = Vec::new();
            for info_idx in range.clone() {
                let info = &infos[info_idx];
                if info.rows == 0 {
                    continue; // widget-covered source line
                }
                let widget = geom.and_then(|g| g.widgets.get(&info.line_idx)).cloned();
                let fold_range =
                    geom.and_then(|g| fold::range_at(&g.fold_ranges, info.line_idx).copied());
                let is_folded = fold_range
                    .map(|r| geom.map(|g| g.folded.contains(&r.header)).unwrap_or(false))
                    .unwrap_or(false);
                visible.push(VisibleLine {
                    info: info.clone(),
                    line: text
                        .get(info.src_start..info.src_end)
                        .unwrap_or("")
                        .to_string(),
                    widget,
                    fold_range,
                    is_folded,
                });
            }
            let top_spacer = range
                .clone()
                .find(|i| infos[*i].rows > 0)
                .map(|i| infos[i].y)
                .unwrap_or(total_h);
            let bottom_spacer = range
                .rev()
                .find(|i| infos[*i].rows > 0)
                .map(|i| total_h - (infos[i].y + infos[i].rows as f32 * infos[i].lh))
                .unwrap_or(0.)
                .max(0.);
            // Caret rects (exact-shaped caret lines) + caret line set.
            let mut caret_rects: Vec<(f32, f32, f32)> = Vec::new();
            let mut caret_line_set: HashSet<usize> = HashSet::new();
            for h in &heads {
                let idx = infos
                    .partition_point(|info| info.src_start <= *h)
                    .saturating_sub(1);
                if let Some(info) = infos.get(idx) {
                    if *h >= info.src_start && *h <= info.src_end {
                        caret_line_set.insert(info.line_idx);
                        if focused {
                            let rel_off = h - info.src_start;
                            let disp = info
                                .map
                                .iter()
                                .position(|&s| s >= rel_off)
                                .unwrap_or_else(|| info.wrapped.text.len());
                            if let Some(pos) = info.wrapped.position_for_index(disp, px(info.lh)) {
                                caret_rects.push((
                                    f32::from(pos.x),
                                    16. + info.y + f32::from(pos.y) + 2.,
                                    info.lh - 4.,
                                ));
                            }
                        }
                    }
                }
            }
            drop(infos);
            drop(geom_cache);
            (
                infos_rc,
                visible,
                top_spacer,
                bottom_spacer,
                find_ranges,
                line_count,
                geom_hit,
                caret_rects,
                caret_line_set,
            )
        };
        self.edit.editor_layouts.borrow_mut().insert(
            leaf_id,
            EditorLayout {
                content_x,
                content_y,
                lines: infos_rc,
            },
        );
        // Code-block plugin schemas for visible widgets (fill only
        // when the note content changed; registry usually empty).
        if mode == EditorMode::LivePreview && !self.core.registry.code_blocks.is_empty() {
            let needs_fill = visible
                .iter()
                .any(|v| matches!(&v.widget, Some(w) if matches!(w.block, Block::Code { .. })));
            if needs_fill {
                let hash = {
                    let text = &self.edit.editors[&(leaf_id, rel.clone())].text;
                    vaultfs::content_hash(text.as_bytes())
                };
                let filled = self
                    .edit
                    .code_block_fill
                    .borrow()
                    .as_ref()
                    .map(|(r, h)| r == &rel && *h == hash)
                    .unwrap_or(false);
                if !filled {
                    let blocks = {
                        let text = &self.edit.editors[&(leaf_id, rel.clone())].text;
                        self.code_blocks_to_fill(text)
                    };
                    self.fill_code_block_cache(blocks);
                    *self.edit.code_block_fill.borrow_mut() = Some((rel.clone(), hash));
                }
            }
        }

        // Caret rects -> isolated caret layer (focused leaf).
        if focused {
            let mut state = self.edit.caret_state.borrow_mut();
            if state.rects != caret_rects || state.color != t.text {
                state.rects = caret_rects;
                state.color = t.text;
                drop(state);
                self.edit.caret_layer.update(cx, |_, cx| cx.notify());
            }
        }

        let perf_phase_a = perf.map(|t| t.elapsed().as_micros()).unwrap_or(0);
        // Phase B: build elements for visible lines only.
        let find_current = self
            .edit
            .find
            .as_ref()
            .map(|f| f.current)
            .unwrap_or(usize::MAX);
        let mut line_els: Vec<AnyElement> = Vec::with_capacity(visible.len() + 2);
        if top_spacer > 0. {
            line_els.push(
                div()
                    .w(px(inner_w))
                    .h(px(top_spacer))
                    .flex_none()
                    .into_any_element(),
            );
        }
        for v in &visible {
            let info = &v.info;
            if let Some(widget) = &v.widget {
                line_els
                    .push(self.build_lp_widget_element(widget, leaf_id, &rel, info, inner_w, cx));
            } else {
                line_els.push(self.build_editor_line_element(
                    v.line.as_str(),
                    info,
                    mode,
                    &caret_line_set,
                    &selections,
                    &marked,
                    &find_ranges,
                    find_current,
                    v.fold_range,
                    v.is_folded,
                    leaf_id,
                    &rel,
                    inner_w,
                    &editor_font,
                    &t,
                    cx,
                ));
            }
        }
        if bottom_spacer > 0. {
            line_els.push(
                div()
                    .w(px(inner_w))
                    .h(px(bottom_spacer))
                    .flex_none()
                    .into_any_element(),
            );
        }
        let line_els_len = line_els.len();

        // Keep the caret in view only after caret movement / edits.
        if focused && self.edit.caret_follow.remove(&leaf_id) {
            if let Some((_, cy, lh)) = self.caret_point(leaf_id, head) {
                let view_top = content_y;
                let view_bottom = rect.1 + rect.3 - 8.;
                let offset_y = f32::from(handle.offset().y);
                if cy < view_top {
                    handle.set_offset(point(px(0.), px(offset_y + (view_top - cy))));
                    cx.notify();
                } else if cy + lh > view_bottom {
                    handle.set_offset(point(px(0.), px(offset_y - (cy + lh - view_bottom))));
                    cx.notify();
                }
            }
        }

        let entity = cx.entity();
        let focus = self.core.focus.clone();
        let hovering_link = self
            .edit
            .editor_hover_link
            .as_ref()
            .map(|(leaf, _, _)| *leaf == leaf_id)
            .unwrap_or(false);
        let caret_layer = self.edit.caret_layer.clone();
        let scroll_el = div()
            .id(SharedString::from(format!("editor-{leaf_id}")))
            .relative()
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .track_scroll(&handle)
            .cursor(if hovering_link {
                CursorStyle::PointingHand
            } else {
                CursorStyle::IBeam
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.set_focus(leaf_id);
                    this.editor_context_menu(
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                    );
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.set_focus(leaf_id);
                    let x = f32::from(event.position.x);
                    let y = f32::from(event.position.y);
                    if let Some(offset) = this.offset_for_point(leaf_id, x, y) {
                        if let Some(EditorHit::Link {
                            target, external, ..
                        }) = this.editor_hit(leaf_id, offset)
                        {
                            this.follow_link(&target, external, true);
                        }
                    }
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.set_focus(leaf_id);
                    this.clear_active_input();
                    this.edit.caret_follow.insert(leaf_id);
                    let x = f32::from(event.position.x);
                    let y = f32::from(event.position.y);
                    if let Some(offset) = this.offset_for_point(leaf_id, x, y) {
                        if event.click_count == 1 && !event.modifiers.shift {
                            let mode = this.mode_of(leaf_id);
                            let secondary = event.modifiers.control || event.modifiers.platform;
                            let caret_line = this.caret_line(leaf_id);
                            match this.editor_hit(leaf_id, offset) {
                                Some(EditorHit::Task { rel, line })
                                    if mode == EditorMode::LivePreview =>
                                {
                                    this.toggle_task_at_line(&rel, line, cx);
                                    return;
                                }
                                Some(EditorHit::Link {
                                    target,
                                    external,
                                    line,
                                    ..
                                }) if secondary
                                    || (mode == EditorMode::LivePreview
                                        && caret_line != Some(line)) =>
                                {
                                    this.follow_link(&target, external, secondary);
                                    cx.notify();
                                    return;
                                }
                                Some(EditorHit::Tag { tag, line })
                                    if mode == EditorMode::LivePreview
                                        && caret_line != Some(line) =>
                                {
                                    this.search_for_tag(&tag);
                                    cx.notify();
                                    return;
                                }
                                _ if secondary => {
                                    let rel = this.active_rel().unwrap_or_default();
                                    this.ensure_editor(leaf_id, &rel);
                                    if let Some(ed) = this.edit.editors.get_mut(&(leaf_id, rel)) {
                                        ed.add_cursor(offset);
                                    }
                                    this.edit.editor_drag = None;
                                    this.reset_blink();
                                    this.edit.goal_x = None;
                                    cx.notify();
                                    return;
                                }
                                _ => {}
                            }
                        }
                        let rel = this.active_rel().unwrap_or_default();
                        this.ensure_editor(leaf_id, &rel);
                        if let Some(ed) = this.edit.editors.get_mut(&(leaf_id, rel)) {
                            match event.click_count {
                                2 => ed.select_word_at(offset),
                                3 => ed.select_line_at(offset),
                                _ => ed.set_caret(offset, event.modifiers.shift),
                            }
                        }
                        this.edit.editor_drag = Some(leaf_id);
                        this.reset_blink();
                        this.edit.goal_x = None;
                    }
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button.is_none() {
                    let x = f32::from(event.position.x);
                    let y = f32::from(event.position.y);
                    let new_hover = if this.mode_of(leaf_id) == EditorMode::LivePreview {
                        let caret_line = this.caret_line(leaf_id);
                        this.offset_for_point(leaf_id, x, y).and_then(|offset| {
                            match this.editor_hit(leaf_id, offset) {
                                Some(EditorHit::Link { range, line, .. })
                                    if caret_line != Some(line) =>
                                {
                                    Some((leaf_id, line, range))
                                }
                                _ => None,
                            }
                        })
                    } else {
                        None
                    };
                    if this.edit.editor_hover_link != new_hover {
                        this.edit.editor_hover_link = new_hover;
                        cx.notify();
                    }
                }
                if this.edit.editor_drag == Some(leaf_id)
                    && event.pressed_button == Some(MouseButton::Left)
                {
                    let x = f32::from(event.position.x);
                    let y = f32::from(event.position.y);
                    if let Some(offset) = this.offset_for_point(leaf_id, x, y) {
                        let rel = this.active_rel().unwrap_or_default();
                        if let Some(ed) = this.edit.editors.get_mut(&(leaf_id, rel)) {
                            ed.set_caret(offset, true);
                        }
                        cx.notify();
                    }
                }
            }))
            .child(
                div()
                    .relative()
                    .w(px(inner_w))
                    .mx_auto()
                    .py(px(16.))
                    .flex()
                    .flex_col()
                    .children(line_els)
                    .when(focused, |d| d.child(caret_layer)),
            )
            .when(focused, |d| {
                d.child(
                    canvas(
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
                )
            });
        rendering::perf_log(
            "editor",
            &format!(
                "leaf={leaf_id} mode={mode:?} lines={line_count} els={line_els_len} geom_hit={geom_hit} phase_a_us={perf_phase_a}"
            ),
            perf,
        );
        let group = format!("editor-scroll-{leaf_id}");
        div()
            .relative()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .group(group.clone())
            .child(scroll_el)
            .children(self.render_scrollbar(&format!("editor-{leaf_id}"), &group, &handle, cx))
            .into_any_element()
    }

    /// One LP widget element (table/callout/code/embed/image),
    /// clipped to its estimated geometry height.
    pub(crate) fn build_lp_widget_element(
        &mut self,
        widget: &markdown::LpWidget,
        leaf_id: u64,
        rel: &str,
        info: &LineLayoutInfo,
        inner_w: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let idx = info.line_idx;
        let inner: AnyElement = match &widget.block {
            Block::Code { lang, text: code } => {
                if let Some((pid, schema)) = self.code_block_schema(lang, code) {
                    let view_id = format!("__codeblock:{lang}");
                    let handler = self.plugin_event_handler(&pid, &view_id, cx);
                    schema_ui::render_schema(
                        &schema,
                        &self.schema_theme(),
                        &self.plugins.plugin_input,
                        &handler,
                        schema_ui::SchemaScope {
                            plugin: &pid,
                            view: &view_id,
                        },
                    )
                    .into_any_element()
                } else {
                    self.render_block(&widget.block, leaf_id, rel, idx, None, cx)
                        .into_any_element()
                }
            }
            Block::Embed { target, width } => self
                .render_embed(target, *width, Some(rel), cx)
                .into_any_element(),
            Block::Image { src, .. } => self
                .render_embed(src, None, Some(rel), cx)
                .into_any_element(),
            _ => self
                .render_block(&widget.block, leaf_id, rel, idx, None, cx)
                .into_any_element(),
        };
        let caret_at = info.src_start;
        let rel_click = rel.to_string();
        div()
            .id(SharedString::from(format!("lp-widget-{leaf_id}-{idx}")))
            .w(px(inner_w))
            .h(px(info.rows as f32 * info.lh))
            .flex_none()
            .overflow_hidden()
            .child(inner)
            .on_click(cx.listener(move |this, _, _, cx| {
                // Clicking a widget puts the caret into its source.
                this.set_focus(leaf_id);
                if let Some(ed) = this.edit.editors.get_mut(&(leaf_id, rel_click.clone())) {
                    ed.set_caret(caret_at, false);
                }
                cx.notify();
            }))
            .into_any_element()
    }

    /// One editor line element (visible window only). Highlights
    /// merge span styles with selection / marked / find / hover by
    /// segmenting at every boundary (GPUI highlights must not
    /// overlap). Carets render in the isolated CaretLayer.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build_editor_line_element(
        &mut self,
        line: &str,
        info: &LineLayoutInfo,
        mode: EditorMode,
        caret_lines: &HashSet<usize>,
        selections: &[Range<usize>],
        marked: &Option<Range<usize>>,
        find_ranges: &[Range<usize>],
        find_current: usize,
        fold_range: Option<fold::FoldRange>,
        is_folded: bool,
        leaf_id: u64,
        rel: &str,
        inner_w: f32,
        editor_font: &Font,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *t;
        let idx = info.line_idx;
        let src_start = info.src_start;
        let src_end = info.src_end;
        let hide = mode == EditorMode::LivePreview && !caret_lines.contains(&idx);
        let display = display_line(line, hide);
        let to_display = |src: usize| -> usize {
            let rel_off = src.saturating_sub(src_start).min(line.len());
            display.source_to_display(rel_off)
        };
        let sel_disps: Vec<Range<usize>> = selections
            .iter()
            .filter(|sel| sel.start < src_end + 1 && sel.end > src_start)
            .map(|sel| to_display(sel.start.max(src_start))..to_display(sel.end.min(src_end)))
            .collect();
        let marked_disp = marked.as_ref().and_then(|m| {
            if m.start < src_end + 1 && m.end > src_start {
                Some(to_display(m.start.max(src_start))..to_display(m.end.min(src_end)))
            } else {
                None
            }
        });
        let fs_line = info.lh / 1.45;
        let lh_line = info.lh;
        let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
        let span_style = |kind: SpanKind| -> (Hsla, bool, bool) {
            match kind {
                SpanKind::Heading(_) => (c(t.text), true, false),
                SpanKind::Bold => (c(t.text), true, false),
                SpanKind::Italic => (c(t.text), false, true),
                SpanKind::Code => (c(t.inline_code_fg), false, false),
                SpanKind::Link | SpanKind::Tag => (c(t.accent), false, false),
                SpanKind::Quote => (c(t.text_muted), false, false),
                SpanKind::Marker => (c(t.text_faint), false, false),
                SpanKind::Highlight => (c(t.text), false, false),
                SpanKind::Strike => (c(t.text_muted), false, false),
                SpanKind::Text => (c(t.text), false, false),
            }
        };
        for (range, kind) in &display.spans {
            let (color, bold, italic) = span_style(*kind);
            let mut style = HighlightStyle::default();
            style.color = Some(color);
            if bold {
                style.font_weight = Some(FontWeight::BOLD);
            }
            if italic {
                style.font_style = Some(FontStyle::Italic);
            }
            if *kind == SpanKind::Code {
                style.background_color = Some(c(t.inline_code_bg));
            }
            if *kind == SpanKind::Highlight {
                style.background_color = Some(rgb(0x8a6d00).opacity(0.45).into());
            }
            if *kind == SpanKind::Strike {
                style.strikethrough = Some(gpui::StrikethroughStyle {
                    thickness: px(1.),
                    color: Some(color),
                });
            }
            highlights.push((range.clone(), style));
        }
        {
            let mut bounds: Vec<usize> = vec![0, display.text.len()];
            for (range, _) in &display.spans {
                bounds.push(range.start);
                bounds.push(range.end);
            }
            for sd in &sel_disps {
                bounds.push(sd.start);
                bounds.push(sd.end);
            }
            if let Some(md) = &marked_disp {
                bounds.push(md.start);
                bounds.push(md.end);
            }
            let find_disp: Vec<(Range<usize>, bool)> = find_ranges
                .iter()
                .enumerate()
                .filter(|(_, r)| r.start < src_end + 1 && r.end > src_start)
                .map(|(i, r)| {
                    (
                        to_display(r.start.max(src_start))..to_display(r.end.min(src_end)),
                        i == find_current,
                    )
                })
                .collect();
            for (fd, _) in &find_disp {
                bounds.push(fd.start);
                bounds.push(fd.end);
            }
            let hover_disp =
                self.edit
                    .editor_hover_link
                    .as_ref()
                    .and_then(|(leaf, line_no, range)| {
                        if *leaf == leaf_id && *line_no == idx {
                            Some(
                                to_display(range.start.max(src_start))
                                    ..to_display(range.end.min(src_end)),
                            )
                        } else {
                            None
                        }
                    });
            if let Some(hd) = &hover_disp {
                bounds.push(hd.start);
                bounds.push(hd.end);
            }
            bounds.sort_unstable();
            bounds.dedup();
            let base_highlights = std::mem::take(&mut highlights);
            for w in bounds.windows(2) {
                let (a, b) = (w[0], w[1]);
                if a >= b || b > display.text.len() {
                    continue;
                }
                let mut style = base_highlights
                    .iter()
                    .find(|(r, _)| r.start <= a && a < r.end)
                    .map(|(_, st)| *st)
                    .unwrap_or_default();
                let mut styled = style.color.is_some()
                    || style.font_weight.is_some()
                    || style.background_color.is_some();
                if sel_disps
                    .iter()
                    .any(|sd| a >= sd.start && b <= sd.end && sd.start < sd.end)
                {
                    style.background_color = Some(rgb(t.accent_deep).opacity(0.45).into());
                    styled = true;
                }
                for (fd, is_current) in &find_disp {
                    if a >= fd.start && b <= fd.end && fd.start < fd.end {
                        style.background_color = Some(
                            rgb(if *is_current { 0xd97706 } else { 0x8a6d00 })
                                .opacity(if *is_current { 0.65 } else { 0.40 })
                                .into(),
                        );
                        styled = true;
                    }
                }
                if let Some(hd) = &hover_disp {
                    if a >= hd.start && b <= hd.end && hd.start < hd.end {
                        style.underline = Some(UnderlineStyle {
                            color: Some(c(t.accent)),
                            thickness: px(1.),
                            wavy: false,
                        });
                        styled = true;
                    }
                }
                if let Some(md) = &marked_disp {
                    if a >= md.start && b <= md.end && md.start < md.end {
                        style.underline = Some(UnderlineStyle {
                            color: Some(c(t.accent)),
                            thickness: px(1.5),
                            wavy: false,
                        });
                        styled = true;
                    }
                }
                if styled {
                    highlights.push((a..b, style));
                }
            }
        }
        let fold_suffix = if is_folded {
            format!(
                "  \u{2026} {} 行",
                fold_range.map(|r| r.hidden_count()).unwrap_or(0)
            )
        } else {
            String::new()
        };
        if !fold_suffix.is_empty() {
            let mut style = HighlightStyle::default();
            style.color = Some(c(t.text_faint));
            highlights.push((
                display.text.len()..display.text.len() + fold_suffix.len(),
                style,
            ));
        }
        let mut line_el = div()
            .relative()
            .w(px(inner_w))
            .h(px(info.rows as f32 * lh_line))
            .flex_none()
            .text_size(px(fs_line))
            .line_height(px(lh_line))
            .font(editor_font.clone())
            .text_color(c(t.text));
        if !display.text.is_empty() || !fold_suffix.is_empty() {
            line_el = line_el.child(
                StyledText::new(format!("{}{}", display.text, fold_suffix))
                    .with_highlights(highlights),
            );
        }
        // Fold arrow in the left gutter (hover reveals; folded
        // header keeps it visible). Click toggles the fold.
        if let Some(range) = fold_range {
            let group_name = format!("fold-line-{leaf_id}-{idx}");
            line_el = line_el.group(group_name.clone());
            let fs = fs_line;
            let indent_px = match range.kind {
                fold::FoldKind::Heading(_) => 0.,
                fold::FoldKind::List(indent) => indent as f32 * fs * 0.28,
            };
            let rel_fold = rel.to_string();
            let show = is_folded || self.edit.demo_fold_arrows;
            line_el = line_el.child(
                div()
                    .id(SharedString::from(format!("fold-arrow-{leaf_id}-{idx}")))
                    .absolute()
                    .left(px(indent_px - 22.))
                    .top(px(((lh_line - 18.) / 2.).max(0.)))
                    .w(px(18.))
                    .h(px(18.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .opacity(if show { 1. } else { 0. })
                    .group_hover(group_name, |s| s.opacity(1.))
                    .child(icon(
                        if is_folded {
                            "chevron-right"
                        } else {
                            "chevron-down"
                        },
                        14.,
                        c(t.text_faint),
                    ))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.set_focus(leaf_id);
                            this.toggle_fold(&rel_fold, idx);
                            cx.notify();
                        }),
                    ),
            );
        }
        line_el.into_any_element()
    }
}

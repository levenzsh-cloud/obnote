//! AppView: widgets (split from main.rs, mechanical move).

use crate::*;

#[derive(Clone)]
pub(crate) enum PalettePick {
    Action(CommandAction),
    Note(String),
    MergeTarget(String),
    /// Insert this template (rel path) at the caret.
    Template(String),
    /// Insert this plugin snippet at the caret.
    Snippet(plugin::SnippetDef),
    /// Quick switcher: create a note with this title.
    CreateNote(String),
}

pub(crate) fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

pub(crate) fn collect_dirs(nodes: &[TreeNode], out: &mut Vec<String>) {
    for node in nodes {
        if node.is_dir {
            out.push(node.rel_path.clone());
            collect_dirs(&node.children, out);
        }
    }
}

/// File-tree order: folders first; then by name, or by modification time
/// (newest first) when the sort toggle is on.
pub(crate) fn sort_tree(nodes: &[TreeNode], by_mtime: bool, index: &VaultIndex) -> Vec<TreeNode> {
    let mut out: Vec<TreeNode> = nodes
        .iter()
        .map(|n| TreeNode {
            children: sort_tree(&n.children, by_mtime, index),
            ..n.clone()
        })
        .collect();
    out.sort_by(|a, b| {
        b.is_dir.cmp(&a.is_dir).then_with(|| {
            if by_mtime && !a.is_dir && !b.is_dir {
                let ma = index.note(&a.rel_path).and_then(|e| e.mtime);
                let mb = index.note(&b.rel_path).and_then(|e| e.mtime);
                mb.cmp(&ma).then(a.name.cmp(&b.name))
            } else {
                a.name.cmp(&b.name)
            }
        })
    });
    out
}

/// Obsidian-style tooltip bubble (dark pill, 12px, slight shadow),
/// shown by GPUI's tooltip machinery after a ~500ms hover delay.
pub(crate) struct TooltipView {
    text: String,
    bg: u32,
    fg: u32,
    border: u32,
}

impl Render for TooltipView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(6.))
            .bg(c(self.bg))
            .border_1()
            .border_color(c(self.border))
            .shadow_md()
            .text_size(px(12.))
            .text_color(c(self.fg))
            .child(self.text.clone())
    }
}

/// Attach an Obsidian-style tooltip (500ms delay) to any element.
pub(crate) fn with_tooltip(el: Stateful<Div>, t: &Theme, text: impl Into<String>) -> Stateful<Div> {
    let text = text.into();
    if text.is_empty() {
        return el;
    }
    let (bg, fg, border) = (t.modal_bg, t.text, t.modal_border);
    el.tooltip(move |_, cx| {
        cx.new(|_| TooltipView {
            text: text.clone(),
            bg,
            fg,
            border,
        })
        .into()
    })
    .tooltip_show_delay(Duration::from_millis(500))
}

pub(crate) fn icon_button(
    t: &Theme,
    id: impl Into<SharedString>,
    name: &str,
    active: bool,
    tooltip: &str,
) -> Stateful<Div> {
    // Icon buttons use the arrow cursor (Obsidian), not the hand.
    with_tooltip(
        div()
            .id(id.into())
            .size(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .when(active, |d| d.bg(c(t.bg_active)))
            .hover(|s| s.bg(c(t.bg_hover)))
            .child(icon(
                name,
                18.,
                c(if active { t.text } else { t.text_muted }),
            )),
        t,
        tooltip.to_string(),
    )
}

/// Unified overlay layering (menus, palette, settings, confirms,
/// approval, market, CSV): the scrim occludes the underlay so clicks
/// cannot leak through, and clicking it dismisses (confirm = cancel);
/// the panel occludes and stops mouse-down propagation so item
/// clicks dispatch to items, never to the scrim's close handler.
pub(crate) fn overlay_scrim(id: impl Into<SharedString>) -> Stateful<Div> {
    div().id(id.into()).absolute().inset_0().occlude()
}

pub(crate) fn overlay_panel(cx: &mut Context<AppView>) -> Div {
    div()
        .occlude()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|_, _: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
            }),
        )
}

/// Drag move/up surface for modals. The root div's on_mouse_move/
/// on_mouse_up never fire while a modal is open: GPUI hit-testing
/// stops at the first occluding hitbox (scrim / panel / grip all
/// occlude), so the root is not hovered and its drag handlers are
/// unreachable — modal move/resize drags set `this.edit.drag` on
/// mouse-down and then never moved (2026-12-24 Mac report:
/// settings modal could not be resized). Attach move/up to each
/// occluding layer instead; occlusion guarantees exactly one of
/// grip / panel / scrim is hovered at any pointer position, so
/// the drag follows the pointer across the whole window and ends
/// wherever the button is released.
pub(crate) fn modal_drag_surface<E: InteractiveElement>(el: E, cx: &mut Context<AppView>) -> E {
    el.on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
        this.on_drag_move(event, cx);
    }))
    .on_mouse_up(
        MouseButton::Left,
        cx.listener(|this, _: &MouseUpEvent, _, cx| {
            this.on_drag_end(cx);
        }),
    )
}

/// Title/blank zone that drag-moves a modal (Obsidian settings /
/// market dialogs are draggable). Attach only to non-interactive
/// areas so inner controls keep their clicks; double-click
/// recenters. Position persists in workspace.json across reopen.
pub(crate) fn modal_drag_zone(
    el: Stateful<Div>,
    kind: ModalKind,
    pos: (f32, f32),
    modal_w: f32,
    modal_h: f32,
    win_w: f32,
    win_h: f32,
    cx: &mut Context<AppView>,
) -> Stateful<Div> {
    el.cursor(CursorStyle::OpenHand).on_mouse_down(
        MouseButton::Left,
        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            if event.click_count >= 2 {
                match kind {
                    ModalKind::Settings => this.prefs.settings_modal_pos = None,
                    ModalKind::Market => this.prefs.market_modal_pos = None,
                }
                this.edit.drag = None;
                this.persist_workspace();
            } else {
                this.edit.drag = Some(Drag::ModalMove {
                    kind,
                    start_x: f32::from(event.position.x),
                    start_y: f32::from(event.position.y),
                    start_pos: pos,
                    modal_w,
                    modal_h,
                    win_w,
                    win_h,
                });
            }
            cx.notify();
        }),
    )
}

/// Bottom-right drag-resize handle for modals (settings / market):
/// subtle diagonal grip, nwse cursor, double-click resets to the
/// default size and recenters. Mouse-down pins the current
/// position explicit (so resize anchors the top-left instead of
/// re-centering) and starts Drag::ModalResize; the root
/// mouse-move/up handlers drive and persist it.
pub(crate) fn modal_resize_handle(
    kind: ModalKind,
    cur_w: f32,
    cur_h: f32,
    pos: (f32, f32),
    t: &Theme,
    cx: &mut Context<AppView>,
) -> Stateful<Div> {
    let id = match kind {
        ModalKind::Settings => "settings-resize-handle",
        ModalKind::Market => "market-resize-handle",
    };
    modal_drag_surface(
        div()
            .id(id)
            .absolute()
            .right(px(0.))
            .bottom(px(0.))
            // 28px hit area (was 20px at a 2px offset): the corner
            // must be grabbable without pixel hunting.
            .size(px(28.))
            .flex()
            .items_end()
            .justify_end()
            .pr(px(5.))
            .pb(px(5.))
            .rounded_tl(px(10.))
            .cursor(CursorStyle::ResizeUpLeftDownRight)
            .occlude()
            .hover(|s| s.bg(rgb(t.accent_deep).opacity(0.18)))
            .child(
                div()
                    .size(px(11.))
                    .border_r_2()
                    .border_b_2()
                    .border_color(c(t.text_faint))
                    .rounded_br(px(7.))
                    .opacity(0.7),
            ),
        cx,
    )
    .on_mouse_down(
        MouseButton::Left,
        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            if event.click_count >= 2 {
                let (w, h) = match kind {
                    ModalKind::Settings => settings::SETTINGS_MODAL_DEFAULT,
                    ModalKind::Market => settings::MARKET_MODAL_DEFAULT,
                };
                match kind {
                    ModalKind::Settings => {
                        this.prefs.settings_modal_w = w;
                        this.prefs.settings_modal_h = h;
                        this.prefs.settings_modal_pos = None;
                    }
                    ModalKind::Market => {
                        this.prefs.market_modal_w = w;
                        this.prefs.market_modal_h = h;
                        this.prefs.market_modal_pos = None;
                    }
                }
                this.edit.drag = None;
                this.persist_workspace();
            } else {
                match kind {
                    ModalKind::Settings => this.prefs.settings_modal_pos = Some(pos),
                    ModalKind::Market => this.prefs.market_modal_pos = Some(pos),
                }
                this.edit.drag = Some(Drag::ModalResize {
                    kind,
                    start_x: f32::from(event.position.x),
                    start_y: f32::from(event.position.y),
                    start_w: cur_w,
                    start_h: cur_h,
                });
            }
            cx.notify();
        }),
    )
    // Released outside the grip (over panel/scrim): end the
    // drag here too; on_drag_end is idempotent, and the
    // panel/scrim surface firing as well is harmless.
    .on_mouse_up_out(
        MouseButton::Left,
        cx.listener(|this, _: &MouseUpEvent, _, cx| {
            this.on_drag_end(cx);
        }),
    )
}

/// Render inline spans as one flowing StyledText with highlight ranges.
pub(crate) fn styled_spans(spans: &[Span], t: &Theme) -> StyledText {
    let mut text = String::new();
    let mut highlights = Vec::new();
    for span in spans {
        let start = text.len();
        text.push_str(&span.text);
        let end = text.len();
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
        }
        if span.tag {
            style.color = Some(c(t.accent));
            style.background_color = Some(rgb(t.accent_deep).opacity(0.18).into());
            styled = true;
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
        if styled && end > start {
            highlights.push((start..end, style));
        }
    }
    StyledText::new(text).with_highlights(highlights)
}

/// Text with search-keyword highlights (case-insensitive).
pub(crate) fn highlighted_text(text: &str, query: &str, t: &Theme) -> StyledText {
    let q = query.trim().trim_start_matches('#');
    if q.is_empty() {
        return StyledText::new(text.to_string());
    }
    let mut style = HighlightStyle::default();
    style.background_color = Some(rgb(0xd97706).opacity(0.45).into());
    style.color = Some(c(t.text));
    let highlights: Vec<(Range<usize>, HighlightStyle)> =
        find_replace::find_ranges(text, q, find_replace::FindOptions::default())
            .unwrap_or_default()
            .into_iter()
            .map(|r| (r, style))
            .collect();
    StyledText::new(text.to_string()).with_highlights(highlights)
}

pub(crate) fn section_title(t: &Theme, text: &str) -> Div {
    div()
        .pb(px(6.))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c(t.text_faint))
        .child(text.to_string())
}

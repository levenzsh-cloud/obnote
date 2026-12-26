//! AppView: tabs (split from main.rs, mechanical move).

use crate::*;

impl AppView {
    /// Tab bar, Obsidian style (32px header): the active tab is
    /// editor-colored, top-rounded, side-bordered, and its bottom is
    /// flush with the editor — the header bottom border breaks under
    /// it (no line). Inactive tabs are transparent/muted with faint
    /// vertical separators and a hover pill. Tabs compress to a 44px
    /// floor when they overflow; "+" and the chevron stay reachable.
    pub(crate) fn render_tabs(
        &self,
        leaf: &Leaf,
        origin_x: f32,
        origin_y: f32,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let focused = leaf.id == self.space.focused_leaf;
        let t = self.theme();
        let leaf_id = leaf.id;
        let n = leaf.tabs.len() + if leaf.graph { 1 } else { 0 };
        // Reserve: left pad 6 + "+" 24 + gap + chevron 24 + right pad 4.
        let avail = (width - 62.).max(44.);
        let tab_w = if n == 0 {
            120.
        } else {
            // Tabs shrink below the old 44px floor; the wrap below
            // clips any remainder so "+" and chevron never clip.
            ((avail - 2. * n as f32) / n as f32).clamp(28., 200.)
        };
        self.tabs
            .tab_bar_rects
            .borrow_mut()
            .insert(leaf_id, (origin_x, origin_y, width, tab_w));
        let active_idx = if leaf.graph {
            Some(leaf.tabs.len())
        } else if leaf.tabs.is_empty() {
            None
        } else {
            Some(leaf.active)
        };
        // Bottom border segments (break under the active tab).
        let (seg_left_w, seg_right_x) = match active_idx {
            Some(ai) => {
                let ax = 6. + ai as f32 * (tab_w + 2.);
                (ax, ax + tab_w)
            }
            None => (width, width),
        };
        let mut bar = div()
            .relative()
            .flex()
            .items_end()
            .gap(px(2.))
            .pr(px(4.))
            .h(px(32.))
            .flex_none()
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .left(px(0.))
                    .bottom(px(0.))
                    .w(px(seg_left_w))
                    .h(px(1.))
                    .bg(c(t.border)),
            )
            .when(seg_right_x < width, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(seg_right_x))
                        .bottom(px(0.))
                        .w(px(width - seg_right_x))
                        .h(px(1.))
                        .bg(c(t.border)),
                )
            });

        // Tabs live in a clipping flex-1 wrap; "+" and the chevron
        // sit outside it and stay reachable at any tab count.
        let mut tabs_wrap = div()
            .relative()
            .flex()
            .items_end()
            .gap(px(2.))
            .pl(px(6.))
            .flex_1()
            .min_w(px(0.))
            .overflow_hidden();
        for (i, rel) in leaf.tabs.iter().enumerate() {
            let (title, tab_icon) = if is_empty_tab(rel) {
                ("新标签页".to_string(), "file-plus".to_string())
            } else if let Some((pid, vid)) = parse_plugin_tab(rel) {
                self.plugin_view_title(&pid, &vid)
            } else {
                (
                    self.core
                        .index
                        .entries
                        .get(rel)
                        .map(|n| n.title.clone())
                        .unwrap_or_else(|| index::title_of(rel)),
                    if rel.ends_with(".sqlite") {
                        "table".to_string()
                    } else if rel.ends_with(".base") {
                        "database".to_string()
                    } else if rel.ends_with(".canvas") {
                        "layout-dashboard".to_string()
                    } else {
                        "file".to_string()
                    },
                )
            };
            let is_active = i == leaf.active && !leaf.graph;
            let pinned = leaf.is_pinned(rel);
            let dragging_this = self
                .tabs
                .tab_drag
                .as_ref()
                .map(|d| d.active && d.leaf == leaf_id && d.idx == i)
                .unwrap_or(false);
            // Faint separator before inactive tabs not adjacent to active.
            if i > 0 && !is_active && active_idx != Some(i - 1) {
                tabs_wrap = tabs_wrap.child(
                    div()
                        .flex_none()
                        .w(px(1.))
                        .h(px(16.))
                        .mb(px(8.))
                        .ml(px(-2.))
                        .mr(px(-1.))
                        .bg(c(t.border)),
                );
            }
            let group = format!("tab-group-{leaf_id}-{i}");
            let rel_down = rel.clone();
            let title_down = title.clone();
            // Freshly opened tab fades in (L3 micro-animation;
            // close has no exit animation, see anim.rs).
            let fade = self
                .tabs
                .tab_fade
                .as_ref()
                .filter(|(leaf, tab_rel, _)| *leaf == leaf_id && tab_rel == rel)
                .map(|(_, _, at)| anim::fade_at(at.elapsed().as_millis(), anim::TAB_FADE_MS));
            let mut tab = div()
                .id(SharedString::from(format!("tab-{leaf_id}-{i}")))
                .group(group.clone())
                .flex()
                .items_center()
                .gap(px(5.))
                .w(px(tab_w))
                .flex_none()
                .pl(px(9.))
                .pr(px(4.))
                .when(dragging_this, |d| d.opacity(0.35))
                .when_some(fade, |d, opacity| d.opacity(opacity));
            if is_active {
                tab = tab
                    .h(px(28.))
                    .rounded_t(px(7.))
                    .bg(c(t.bg_primary))
                    .border_l_1()
                    .border_r_1()
                    .border_t_1()
                    .border_color(c(t.border));
            } else {
                tab = tab
                    .h(px(26.))
                    .mb(px(3.))
                    .rounded(px(6.))
                    .hover(|s| s.bg(c(t.bg_hover)));
            }
            tab = tab
                .child(icon(
                    &tab_icon,
                    14.,
                    c(if is_active && focused {
                        t.accent
                    } else {
                        t.text_faint
                    }),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(px(self.ui_fs()))
                        .text_color(c(if is_active && focused {
                            t.text
                        } else {
                            t.text_muted
                        }))
                        .child(title),
                )
                .when(pinned, |d| d.child(icon("pin", 11., c(t.text_faint))))
                .child(
                    div()
                        .id(SharedString::from(format!("tab-close-{leaf_id}-{i}")))
                        .size(px(18.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .opacity(if is_active { 1. } else { 0. })
                        .group_hover(group, |s| s.opacity(1.))
                        .hover(|s| s.bg(c(t.bg_active)))
                        .child(icon("x", 12., c(t.text_muted)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _: &MouseDownEvent, _, cx| {
                                // Don't start a tab drag / activate.
                                cx.stop_propagation();
                            }),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.set_focus(leaf_id);
                            this.close_tab(leaf_id, i);
                            cx.notify();
                        })),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.tabs.tab_drag = Some(TabDrag {
                            leaf: leaf_id,
                            idx: i,
                            rel: rel_down.clone(),
                            title: title_down.clone(),
                            start_x: f32::from(event.position.x),
                            start_y: f32::from(event.position.y),
                            x: f32::from(event.position.x),
                            y: f32::from(event.position.y),
                            active: false,
                            target: None,
                        });
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                        this.set_focus(leaf_id);
                        this.close_tab(leaf_id, i);
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.set_focus(leaf_id);
                        if let Some(l) = this.space.layout.leaf_mut(leaf_id) {
                            l.active = i;
                            l.graph = false;
                        }
                        this.tab_context_menu(
                            leaf_id,
                            i,
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                        );
                        cx.notify();
                    }),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.tabs.suppress_tab_click {
                        this.tabs.suppress_tab_click = false;
                        return;
                    }
                    this.set_focus(leaf_id);
                    let prev = this
                        .space
                        .layout
                        .leaf(leaf_id)
                        .and_then(|l| l.active_tab().map(|s| s.to_string()));
                    let target = this
                        .space
                        .layout
                        .leaf(leaf_id)
                        .and_then(|l| l.tabs.get(i).cloned());
                    if let Some(l) = this.space.layout.leaf_mut(leaf_id) {
                        l.active = i;
                        l.graph = false;
                    }
                    if let Some(target) = target {
                        this.record_history(leaf_id, prev, &target);
                        this.touch_recent(&target);
                    }
                    this.overlays.context_menu = None;
                    this.clear_active_input();
                    this.persist_workspace();
                    cx.notify();
                }));
            tabs_wrap = tabs_wrap.child(tab);
        }
        if leaf.graph {
            tabs_wrap = tabs_wrap.child(
                div()
                    .id(SharedString::from(format!("tab-{leaf_id}-graph")))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .w(px(tab_w))
                    .flex_none()
                    .pl(px(9.))
                    .pr(px(4.))
                    .h(px(28.))
                    .rounded_t(px(7.))
                    .bg(c(t.bg_primary))
                    .border_l_1()
                    .border_r_1()
                    .border_t_1()
                    .border_color(c(t.border))
                    .child(icon(
                        "graph",
                        14.,
                        c(if focused { t.accent } else { t.text_faint }),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(12.))
                            .text_color(c(if focused { t.text } else { t.text_muted }))
                            .child("图谱"),
                    ),
            );
        }
        // Drop indicator for reorder drags targeting this bar.
        if let Some(drag) = &self.tabs.tab_drag {
            if drag.active {
                if let Some(TabDrop::Reorder { leaf: dl, insert }) = drag.target {
                    if dl == leaf_id {
                        let ix = 6. + insert as f32 * (tab_w + 2.) - 2.;
                        bar = bar.child(
                            div()
                                .absolute()
                                .left(px(ix))
                                .top(px(4.))
                                .w(px(2.))
                                .h(px(24.))
                                .rounded(px(1.))
                                .bg(c(t.accent)),
                        );
                    }
                }
            }
        }
        bar.child(
            tabs_wrap.child(
                // Blank tab-bar area: double-click creates a note (Obsidian).
                div()
                    .id(SharedString::from(format!("tab-bar-blank-{leaf_id}")))
                    .flex_1()
                    .min_w(px(4.))
                    .h_full()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            if event.click_count >= 2 {
                                this.set_focus(leaf_id);
                                this.run_action(CommandAction::NewNote, cx);
                            }
                        }),
                    ),
            ),
        )
        .child(with_tooltip(
            div()
                .id(SharedString::from(format!("tab-new-{leaf_id}")))
                .size(px(24.))
                .flex_none()
                .mb(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .hover(|s| s.bg(c(t.bg_hover)))
                .child(icon("plus", 16., c(t.text_muted)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_focus(leaf_id);
                    this.new_empty_tab();
                    cx.notify();
                })),
            &t,
            format!("新标签页{}", self.hotkey_suffix("new-tab")),
        ))
        .child(with_tooltip(
            div()
                .id(SharedString::from(format!("tab-list-{leaf_id}")))
                .size(px(24.))
                .flex_none()
                .mb(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .hover(|s| s.bg(c(t.bg_hover)))
                .child(icon("chevron-down", 16., c(t.text_muted)))
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    let pos = event.position();
                    this.tab_list_menu(leaf_id, f32::from(pos.x), f32::from(pos.y));
                    cx.notify();
                })),
            &t,
            "标签页列表".to_string(),
        ))
    }
    /// Second header row inside a leaf (Obsidian view header):
    /// back/forward (per-leaf history), breadcrumb title,
    /// reading/editing toggle and the "…" menu.
    pub(crate) fn render_view_header(&self, leaf: &Leaf, cx: &mut Context<Self>) -> Div {
        let t = self.theme();
        let leaf_id = leaf.id;
        let _focused = leaf_id == self.space.focused_leaf;
        let crumb = if leaf.graph {
            "图谱".to_string()
        } else if let Some((pid, vid)) = leaf.active_tab().and_then(|rel| parse_plugin_tab(rel)) {
            self.core
                .registry
                .view(&pid, &vid)
                .map(|v| v.title.clone())
                .unwrap_or(vid)
        } else if leaf.active_tab().map(|r| is_empty_tab(r)).unwrap_or(false) {
            "新标签页".to_string()
        } else if let Some(rel) = leaf.active_tab() {
            let title = self
                .core
                .index
                .entries
                .get(rel)
                .map(|n| n.title.clone())
                .unwrap_or_else(|| index::title_of(rel));
            match rel.rsplit_once('/') {
                Some((folder, _)) => format!("{folder} / {title}"),
                None => title,
            }
        } else {
            String::new()
        };
        let can_back = self.can_go_back(leaf_id);
        let can_forward = self.can_go_forward(leaf_id);
        let nav_btn = |id: String,
                       name: &'static str,
                       enabled: bool,
                       tip: String,
                       back: bool,
                       cx: &mut Context<Self>| {
            with_tooltip(
                div()
                    .id(SharedString::from(id))
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .when(enabled, |d| d.hover(|s| s.bg(c(t.bg_hover))))
                    .child(icon(
                        name,
                        16.,
                        c(if enabled { t.text_muted } else { t.text_faint }),
                    )),
                &t,
                tip,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if enabled {
                    this.navigate_history(leaf_id, back);
                    cx.notify();
                }
            }))
        };
        div()
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(10.))
            .h(px(40.))
            .flex_none()
            .child(nav_btn(
                format!("nav-back-{leaf_id}"),
                "arrow-left",
                can_back,
                format!("后退{}", self.hotkey_suffix("history-back")),
                true,
                cx,
            ))
            .child(nav_btn(
                format!("nav-forward-{leaf_id}"),
                "arrow-right",
                can_forward,
                format!("前进{}", self.hotkey_suffix("history-forward")),
                false,
                cx,
            ))
            .child(
                div()
                    .ml(px(6.))
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_size(px(self.ui_fs()))
                    .text_color(c(t.text_muted))
                    .child(crumb),
            )
            .child(
                icon_button(
                    &t,
                    format!("view-mode-{leaf_id}"),
                    // Icon shows the mode you switch TO (Obsidian).
                    match self.mode_of(leaf_id) {
                        EditorMode::Reading => "pen",
                        EditorMode::LivePreview | EditorMode::Source => "book-open",
                    },
                    self.mode_of(leaf_id) != EditorMode::Reading,
                    &format!(
                        "{}{}",
                        if self.mode_of(leaf_id) == EditorMode::Reading {
                            "编辑"
                        } else {
                            "阅读"
                        },
                        self.hotkey_suffix("toggle-edit")
                    ),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_focus(leaf_id);
                    this.toggle_edit();
                    cx.notify();
                })),
            )
            .child(
                icon_button(
                    &t,
                    format!("view-more-{leaf_id}"),
                    "ellipsis",
                    false,
                    "更多选项",
                )
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    let pos = event.position();
                    this.set_focus(leaf_id);
                    this.more_context_menu(leaf_id, f32::from(pos.x), f32::from(pos.y));
                    cx.notify();
                })),
            )
    }
}

//! AppView: drag (split from main.rs, mechanical move).

use crate::*;

impl AppView {
    pub(crate) fn menu_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(menu) = &mut self.overlays.context_menu else {
            return;
        };
        match key {
            "escape" => {
                if menu.submenu.take().is_some() {
                    menu.sub_selected = None;
                } else {
                    self.overlays.context_menu = None;
                }
            }
            "down" | "up" => {
                let delta = if key == "down" { 1 } else { -1 };
                if let Some(sub) = menu.submenu {
                    if let Some(parent) = menu.items.get(sub) {
                        menu.sub_selected =
                            menu::move_selection(&parent.submenu, menu.sub_selected, delta);
                    }
                } else {
                    menu.selected = menu::move_selection(&menu.items, menu.selected, delta);
                }
            }
            "right" => {
                if let Some(sel) = menu.selected {
                    if menu
                        .items
                        .get(sel)
                        .map(|i| !i.submenu.is_empty())
                        .unwrap_or(false)
                    {
                        menu.submenu = Some(sel);
                        menu.sub_selected = menu::move_selection(&menu.items[sel].submenu, None, 1);
                    }
                }
            }
            "left" => {
                menu.submenu = None;
                menu.sub_selected = None;
            }
            "enter" => {
                let item_id = if let Some(sub) = menu.submenu {
                    menu.sub_selected
                        .and_then(|i| menu.items.get(sub).and_then(|p| p.submenu.get(i)))
                        .filter(|i| i.is_actionable())
                        .map(|i| i.id.clone())
                } else {
                    menu.selected
                        .and_then(|i| menu.items.get(i))
                        .filter(|i| i.is_actionable())
                        .map(|i| i.id.clone())
                };
                // Enter on a submenu parent opens it.
                if item_id.is_none() {
                    if let Some(sel) = menu.selected {
                        if menu
                            .items
                            .get(sel)
                            .map(|i| !i.submenu.is_empty())
                            .unwrap_or(false)
                        {
                            menu.submenu = Some(sel);
                            cx.notify();
                            return;
                        }
                    }
                }
                let action = item_id.and_then(|id| {
                    self.overlays
                        .context_menu
                        .as_ref()
                        .and_then(|m| m.actions.get(&id).cloned())
                });
                self.overlays.context_menu = None;
                if let Some(action) = action {
                    self.run_menu_action(action, cx);
                    return;
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// Where would a tab dropped at (x, y) land? Tab bars win
    /// (reorder / move across leaves); leaf edges mean split-open.
    pub(crate) fn compute_tab_drop(&self, x: f32, y: f32) -> Option<TabDrop> {
        for (leaf_id, (bx, by, bw, tab_w)) in self.tabs.tab_bar_rects.borrow().iter() {
            if x >= *bx && x <= bx + bw && y >= *by && y <= by + 32. {
                let n = self
                    .space
                    .layout
                    .leaf(*leaf_id)
                    .map(|l| l.tabs.len())
                    .unwrap_or(0);
                let rel_x = x - bx - 6.;
                let insert = ((rel_x / (tab_w + 2.)).round() as i32).clamp(0, n as i32) as usize;
                return Some(TabDrop::Reorder {
                    leaf: *leaf_id,
                    insert,
                });
            }
        }
        for (leaf_id, (lx, ly, lw, lh)) in self.tabs.leaf_rects.borrow().iter() {
            if x >= *lx && x <= lx + lw && y >= *ly && y <= ly + lh {
                let fx = (x - lx) / lw.max(1.);
                let fy = (y - ly) / lh.max(1.);
                // Nearest edge within the outer quarter splits.
                let edges = [
                    (fx, SplitDir::Vertical, true),
                    (1. - fx, SplitDir::Vertical, false),
                    (fy, SplitDir::Horizontal, true),
                    (1. - fy, SplitDir::Horizontal, false),
                ];
                let (dist, dir, before) = edges
                    .into_iter()
                    .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
                    .unwrap();
                if dist < 0.25 {
                    return Some(TabDrop::Split {
                        leaf: *leaf_id,
                        dir,
                        before,
                    });
                }
                // Centre of a leaf: move the tab into it (append).
                let n = self
                    .space
                    .layout
                    .leaf(*leaf_id)
                    .map(|l| l.tabs.len())
                    .unwrap_or(0);
                return Some(TabDrop::Reorder {
                    leaf: *leaf_id,
                    insert: n,
                });
            }
        }
        None
    }

    pub(crate) fn on_tab_drag_move(&mut self, x: f32, y: f32) -> bool {
        let Some(drag) = &mut self.tabs.tab_drag else {
            return false;
        };
        drag.x = x;
        drag.y = y;
        if !drag.active && ((x - drag.start_x).abs() > 5. || (y - drag.start_y).abs() > 5.) {
            drag.active = true;
        }
        if drag.active {
            let target = self.compute_tab_drop(x, y);
            if let Some(drag) = &mut self.tabs.tab_drag {
                drag.target = target;
            }
            return true;
        }
        false
    }

    pub(crate) fn on_tab_drag_end(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.tabs.tab_drag.take() else {
            return;
        };
        if !drag.active {
            return;
        }
        self.tabs.suppress_tab_click = true;
        let Some(target) = drag.target else {
            cx.notify();
            return;
        };
        match target {
            TabDrop::Reorder {
                leaf: target_leaf,
                insert,
            } => {
                if target_leaf == drag.leaf {
                    let to = if insert > drag.idx {
                        insert - 1
                    } else {
                        insert
                    };
                    if let Some(l) = self.space.layout.leaf_mut(drag.leaf) {
                        l.move_tab(drag.idx, to.min(l.tabs.len().saturating_sub(1)));
                    }
                } else {
                    // Move across leaves (mode travels with the tab).
                    let drag_mode = self
                        .space
                        .layout
                        .leaf(drag.leaf)
                        .and_then(|l| l.tab_mode(&drag.rel));
                    if let Some(l) = self.space.layout.leaf_mut(drag.leaf) {
                        l.tabs.retain(|t| t != &drag.rel);
                        l.modes.remove(&drag.rel);
                        if l.active >= l.tabs.len() {
                            l.active = l.tabs.len().saturating_sub(1);
                        }
                    }
                    if let Some(ed) = self.edit.editors.remove(&(drag.leaf, drag.rel.clone())) {
                        self.edit
                            .editors
                            .insert((target_leaf, drag.rel.clone()), ed);
                    }
                    if let Some(l) = self.space.layout.leaf_mut(target_leaf) {
                        let at = insert.min(l.tabs.len());
                        if !l.tabs.contains(&drag.rel) {
                            l.tabs.insert(at, drag.rel.clone());
                        }
                        if let Some(m) = drag_mode {
                            l.modes.insert(drag.rel.clone(), m);
                        }
                        l.active = l.tabs.iter().position(|t| t == &drag.rel).unwrap_or(0);
                        l.graph = false;
                    }
                    self.space.focused_leaf = target_leaf;
                    self.after_tabs_changed(drag.leaf);
                }
            }
            TabDrop::Split {
                leaf: target_leaf,
                dir,
                before,
            } => {
                let same_leaf = target_leaf == drag.leaf;
                let lone = self
                    .space
                    .layout
                    .leaf(drag.leaf)
                    .map(|l| l.tabs.len() <= 1)
                    .unwrap_or(true);
                let mut next = self.space.next_id;
                if let Some(new_leaf) = self.space.layout.split_leaf_side(
                    target_leaf,
                    dir,
                    Some(drag.rel.clone()),
                    before,
                    &mut next,
                ) {
                    self.space.next_id = next;
                    if !(same_leaf && lone) {
                        if let Some(l) = self.space.layout.leaf_mut(drag.leaf) {
                            l.tabs.retain(|t| t != &drag.rel);
                            if l.active >= l.tabs.len() {
                                l.active = l.tabs.len().saturating_sub(1);
                            }
                        }
                        if let Some(ed) = self.edit.editors.remove(&(drag.leaf, drag.rel.clone())) {
                            self.edit.editors.insert((new_leaf, drag.rel.clone()), ed);
                        }
                        self.after_tabs_changed(drag.leaf);
                    }
                    let mode = self
                        .space
                        .layout
                        .leaf(drag.leaf)
                        .and_then(|l| l.tab_mode(&drag.rel))
                        .unwrap_or_else(|| tab_mode_of(self.mode_of(drag.leaf)));
                    if let Some(l) = self.space.layout.leaf_mut(new_leaf) {
                        l.set_active_mode(mode);
                    }
                    self.space.focused_leaf = new_leaf;
                }
            }
        }
        self.persist_workspace();
        cx.notify();
    }

    /// Mouse-down on a tree row: arm a potential drag. Sources are
    /// the whole selection when the row is part of it, else just
    /// the row (selection itself changes on click, not press).
    pub(crate) fn tree_drag_start(&mut self, rel: &str, x: f32, y: f32) {
        self.sidebar.suppress_tree_click = false;
        if self
            .sidebar
            .tree_rename
            .as_ref()
            .map(|r| r.rel == rel)
            .unwrap_or(false)
        {
            self.sidebar.tree_drag = None;
            return;
        }
        let sources = if self.sidebar.tree_sel.is_selected(rel) && self.sidebar.tree_sel.len() > 1 {
            let rows = self.visible_tree_rows();
            self.sidebar.tree_sel.ordered(&rows)
        } else {
            vec![rel.to_string()]
        };
        self.sidebar.tree_drag = Some(TreeDrag {
            sources,
            start_x: x,
            start_y: y,
            x,
            y,
            active: false,
            target: None,
            hover_pos: None,
        });
    }

    /// Pointer over a row (folder itself, or a file's parent):
    /// claim the drop target. Returns true when the target changed.
    pub(crate) fn tree_drag_hover(&mut self, target: String, x: f32, y: f32) -> bool {
        let Some(drag) = &mut self.sidebar.tree_drag else {
            return false;
        };
        if !drag.active {
            return false;
        }
        drag.hover_pos = Some((x, y));
        if drag.target.as_deref() != Some(target.as_str()) {
            drag.target = Some(target);
            return true;
        }
        false
    }

    /// Pointer over blank tree area: drop target is the vault root,
    /// unless a row already claimed this exact move event.
    pub(crate) fn tree_drag_hover_root(&mut self, x: f32, y: f32) -> bool {
        let Some(drag) = &mut self.sidebar.tree_drag else {
            return false;
        };
        if !drag.active || drag.hover_pos == Some((x, y)) {
            return false;
        }
        if drag.target.as_deref() != Some("") {
            drag.target = Some(String::new());
            return true;
        }
        false
    }

    /// Root mouse-move: activate the drag past a threshold, track
    /// the ghost, and clear the target outside the left dock.
    pub(crate) fn tree_drag_move(&mut self, x: f32, y: f32, dock: (f32, f32)) -> bool {
        let Some(drag) = &mut self.sidebar.tree_drag else {
            return false;
        };
        drag.x = x;
        drag.y = y;
        if !drag.active && ((x - drag.start_x).abs() > 5. || (y - drag.start_y).abs() > 5.) {
            drag.active = true;
        }
        if !drag.active {
            return false;
        }
        if x < dock.0 || x > dock.1 || y < 64. {
            // Outside the left dock / above the tree (topbar+tools).
            drag.target = None;
        }
        true
    }

    pub(crate) fn tree_drag_end(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.sidebar.tree_drag.take() else {
            return;
        };
        if !drag.active {
            return;
        }
        // The release click must not also open/toggle the source row.
        self.sidebar.suppress_tree_click = true;
        if let Some(target) = drag.target {
            self.move_tree_items(&drag.sources, &target);
        }
        cx.notify();
    }

    pub(crate) fn render_tree_drag_ghost(&self) -> Option<AnyElement> {
        let drag = self.sidebar.tree_drag.as_ref()?;
        if !drag.active {
            return None;
        }
        let t = self.theme();
        let label = if drag.sources.len() > 1 {
            format!("移动 {} 项", drag.sources.len())
        } else {
            tree_select::base_name(&drag.sources[0]).to_string()
        };
        let (hint, hint_color) = match &drag.target {
            None => ("拖到文件夹上移动".to_string(), t.text_faint),
            Some(target) => {
                if tree_select::plan_move(&drag.sources, target).is_ok() {
                    (
                        if target.is_empty() {
                            "→ Vault 根目录".to_string()
                        } else {
                            format!("→ {target}")
                        },
                        t.accent,
                    )
                } else {
                    ("不能移动到此处".to_string(), 0xe5534b)
                }
            }
        };
        Some(
            div()
                .absolute()
                .left(px(drag.x + 14.))
                .top(px(drag.y + 14.))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(8.))
                .bg(c(t.modal_bg))
                .border_1()
                .border_color(c(t.modal_border))
                .shadow_lg()
                .opacity(0.95)
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(div().text_size(px(13.)).text_color(c(t.text)).child(label))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(c(hint_color))
                        .child(hint),
                )
                .into_any_element(),
        )
    }

    pub(crate) fn render_tab_drag_ghost(&self) -> Option<AnyElement> {
        let drag = self.tabs.tab_drag.as_ref()?;
        if !drag.active {
            return None;
        }
        let t = self.theme();
        let mut root = div().absolute().inset_0();
        // Split drop zone highlight.
        if let Some(TabDrop::Split { leaf, dir, before }) = drag.target {
            if let Some((lx, ly, lw, lh)) = self.tabs.leaf_rects.borrow().get(&leaf).copied() {
                let (zx, zy, zw, zh) = match (dir, before) {
                    (SplitDir::Vertical, true) => (lx, ly, lw / 2., lh),
                    (SplitDir::Vertical, false) => (lx + lw / 2., ly, lw / 2., lh),
                    (SplitDir::Horizontal, true) => (lx, ly, lw, lh / 2.),
                    (SplitDir::Horizontal, false) => (lx, ly + lh / 2., lw, lh / 2.),
                };
                root = root.child(
                    div()
                        .absolute()
                        .left(px(zx))
                        .top(px(zy))
                        .w(px(zw))
                        .h(px(zh))
                        .bg(rgb(t.accent_deep).opacity(0.16))
                        .border_1()
                        .border_color(c(t.accent)),
                );
            }
        }
        Some(
            root.child(
                div()
                    .absolute()
                    .left(px(drag.x - 40.))
                    .top(px(drag.y - 14.))
                    .w(px(120.))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .px(px(9.))
                    .rounded(px(7.))
                    .bg(c(t.bg_primary))
                    .border_1()
                    .border_color(c(t.border))
                    .shadow_lg()
                    .opacity(0.92)
                    .child(icon("file", 14., c(t.accent)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(12.))
                            .text_color(c(t.text))
                            .child(drag.title.clone()),
                    ),
            )
            .into_any_element(),
        )
    }

    pub(crate) fn render_find_bar(
        &self,
        leaf_id: u64,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let find = self.edit.find.as_ref()?;
        if find.leaf != leaf_id {
            return None;
        }
        let t = self.theme();
        let rel = self
            .space
            .layout
            .leaf(leaf_id)
            .and_then(|l| l.active_tab().map(|s| s.to_string()))?;
        let (total, error) = match {
            let text = self
                .edit
                .editors
                .get(&(leaf_id, rel.clone()))
                .map(|e| e.text.as_str())
                .or_else(|| {
                    self.core
                        .index
                        .note(&rel)
                        .and_then(|e| e.content.as_deref())
                })
                .unwrap_or_default();
            self.find_matches_cached(leaf_id, &rel, text)
        } {
            Ok(m) => (m.len(), None),
            Err(e) => (0, Some(e)),
        };
        let label = if let Some(err) = &error {
            err.clone()
        } else if let Some(msg) = &find.message {
            msg.clone()
        } else if find.query.is_empty() {
            String::new()
        } else if total == 0 {
            "无结果".to_string()
        } else {
            format!("{} / {}", find.current.min(total - 1) + 1, total)
        };
        let label_color = if error.is_some() {
            0xe5534b
        } else {
            t.text_muted
        };
        let find_focused = find.focused;
        let focus_replace = find.replace_open && find.focus_replace;
        let (query, replacement) = (find.query.clone(), find.replacement.clone());
        let (case_sensitive, use_regex, replace_open) =
            (find.case_sensitive, find.use_regex, find.replace_open);

        // One text field (find or replace) with its own focus ring;
        // clicking focuses that field, Tab switches between them.
        let field = |id: &'static str,
                     value: &str,
                     placeholder: &'static str,
                     active: bool,
                     to_replace: bool,
                     cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex_1()
                .min_w(px(0.))
                .px(px(8.))
                .py(px(4.))
                .rounded(px(6.))
                .bg(c(t.bg_primary))
                .border_1()
                .border_color(c(if active { t.accent } else { t.border }))
                .cursor(CursorStyle::IBeam)
                .text_size(px(13.))
                .text_color(c(if value.is_empty() {
                    t.text_faint
                } else {
                    t.text
                }))
                .child(if value.is_empty() {
                    placeholder.to_string()
                } else if active {
                    format!("{value}\u{258f}")
                } else {
                    value.to_string()
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.set_active_input(ActiveInput::Find);
                        if let Some(find) = &mut this.edit.find {
                            find.focused = true;
                            if to_replace {
                                find.replace_open = true;
                            }
                            find.focus_replace = to_replace;
                        }
                        cx.notify();
                    }),
                )
        };
        // Small toggle pill (Aa / .*), accent when on.
        let toggle = |id: &'static str,
                      label: &'static str,
                      on: bool,
                      tip: &'static str,
                      cx: &mut Context<Self>,
                      f: fn(&mut FindState)| {
            with_tooltip(
                div()
                    .id(id)
                    .flex_none()
                    .px(px(7.))
                    .py(px(3.))
                    .rounded(px(5.))
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(on, |d| d.bg(rgb(t.accent).opacity(0.22)))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .text_color(c(if on { t.accent } else { t.text_muted }))
                    .child(label),
                &t,
                tip.to_string(),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(find) = &mut this.edit.find {
                    f(find);
                    find.current = 0;
                    find.message = None;
                }
                this.find_jump(0);
                cx.notify();
            }))
        };
        let text_button = |id: &'static str,
                           label: &'static str,
                           tip: &'static str,
                           cx: &mut Context<Self>,
                           f: fn(&mut Self, &mut Context<Self>)| {
            with_tooltip(
                div()
                    .id(id)
                    .flex_none()
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(c(t.border))
                    .bg(c(t.bg_primary))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .text_size(px(12.))
                    .text_color(c(t.text))
                    .child(label),
                &t,
                tip.to_string(),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                f(this, cx);
                cx.notify();
            }))
        };

        let mut bar = div()
            .id(SharedString::from(format!("find-bar-{leaf_id}")))
            .flex()
            .flex_col()
            .gap(px(6.))
            .px(px(12.))
            .py(px(6.))
            .flex_none()
            .bg(c(t.bg_secondary))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.set_active_input(ActiveInput::Find);
                    if let Some(find) = &mut this.edit.find {
                        find.focused = true;
                    }
                    cx.notify();
                }),
            )
            .border_b_1()
            .border_color(c(t.border))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon("search", 14., c(t.text_faint)))
                    .child(field(
                        "find-query",
                        &query,
                        "在笔记中查找…",
                        find_focused && !focus_replace,
                        false,
                        cx,
                    ))
                    .child(toggle(
                        "find-case",
                        "Aa",
                        case_sensitive,
                        "区分大小写",
                        cx,
                        |f| f.case_sensitive = !f.case_sensitive,
                    ))
                    .child(toggle(
                        "find-regex",
                        ".*",
                        use_regex,
                        "正则表达式（替换可用 $1 引用分组）",
                        cx,
                        |f| f.use_regex = !f.use_regex,
                    ))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(c(label_color))
                            .child(label),
                    )
                    .child(
                        icon_button(
                            &t,
                            "find-prev",
                            "chevron-up",
                            false,
                            "上一个匹配 (Shift+Enter)",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.find_jump(-1);
                            cx.notify();
                        })),
                    )
                    .child(
                        icon_button(&t, "find-next", "chevron-down", false, "下一个匹配 (Enter)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.find_jump(1);
                                cx.notify();
                            })),
                    )
                    .child(
                        icon_button(
                            &t,
                            "find-replace-toggle",
                            "replace",
                            replace_open,
                            &format!("替换{}", self.hotkey_suffix("replace")),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(find) = &mut this.edit.find {
                                find.replace_open = !find.replace_open;
                                find.focus_replace = find.replace_open;
                                find.focused = true;
                            }
                            this.set_active_input(ActiveInput::Find);
                            cx.notify();
                        })),
                    )
                    .child(
                        icon_button(&t, "find-close", "x", false, "关闭查找 (Esc)").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.edit.find = None;
                                this.clear_active_input();
                                cx.notify();
                            }),
                        ),
                    ),
            );
        if replace_open {
            bar = bar.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon("replace", 14., c(t.text_faint)))
                    .child(field(
                        "find-replacement",
                        &replacement,
                        "替换为…（Enter 替换当前）",
                        find_focused && focus_replace,
                        true,
                        cx,
                    ))
                    .child(text_button(
                        "replace-one",
                        "替换",
                        "替换当前匹配并跳到下一个 (Enter)",
                        cx,
                        |this, cx| this.replace_current(cx),
                    ))
                    .child(text_button(
                        "replace-all",
                        "全部替换",
                        "替换全部匹配（一次撤销可还原）",
                        cx,
                        |this, cx| this.replace_all(cx),
                    )),
            );
        }
        Some(bar.into_any_element())
    }
}

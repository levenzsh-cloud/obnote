//! AppView: render_right (split from main.rs, mechanical move).

use crate::*;

impl AppView {
    pub(crate) fn render_right(&self, cx: &mut Context<Self>) -> Div {
        if let Some((pid, vid)) = self.plugins.plugin_sidebar.clone() {
            let t = self.theme();
            let (title, view_icon) = self.plugin_view_title(&pid, &vid);
            let schema = self
                .plugins
                .plugin_view_cache
                .get(&(pid.clone(), vid.clone()))
                .cloned();
            let handler = self.plugin_event_handler(&pid, &vid, cx);
            return div()
                .w(px(self.sidebar.right_width))
                .flex_none()
                .flex()
                .flex_col()
                .bg(c(t.bg_secondary))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(14.))
                        .pt(px(12.))
                        .pb(px(8.))
                        .child(icon(&view_icon, 14., c(t.accent)))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(t.text_muted))
                                .child(title),
                        )
                        .child(
                            icon_button(&t, "plugin-sidebar-close", "x", false, "关闭插件面板")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.plugins.plugin_sidebar = None;
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    self.scroll_wrap(
                        "plugin-sidebar",
                        &self.prefs.plugin_scroll.clone(),
                        div()
                            .id("plugin-sidebar-scroll")
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .track_scroll(&self.prefs.plugin_scroll)
                            .px(px(14.))
                            .pb(px(16.))
                            .child(match schema {
                                Some(schema) => schema_ui::render_schema(
                                    &self.localize_schema(&pid, &schema),
                                    &self.schema_theme(),
                                    &self.plugins.plugin_input,
                                    &handler,
                                    schema_ui::SchemaScope {
                                        plugin: &pid,
                                        view: &vid,
                                    },
                                ),
                                None => div()
                                    .text_size(px(self.ui_fs()))
                                    .text_color(c(t.text_faint))
                                    .child("插件视图未加载"),
                            })
                            .into_any_element(),
                        cx,
                    ),
                );
        }
        if self.sidebar.right_view == RightView::Ai {
            return self.render_ai_sidebar(cx);
        }
        if self.sidebar.right_view == RightView::Review {
            return self.render_review_center(cx);
        }
        // View switchers live in the topbar; the panel shows one view.
        let mut scroll = div()
            .id("right-scroll")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .track_scroll(&self.sidebar.right_scroll)
            .px(px(14.))
            .pt(px(12.))
            .pb(px(16.))
            .flex()
            .flex_col()
            .gap(px(18.));

        let mut outline = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .child(section_title(&self.theme(), "大纲"));
        if let Some(note) = self.active_note().cloned() {
            if note.headings.is_empty() {
                outline = outline.child(
                    div()
                        .px(px(6.))
                        .py(px(2.))
                        .text_size(px(self.ui_fs()))
                        .text_color(c(self.theme().text_faint))
                        .child("当前笔记没有标题（用 # 添加标题后这里会出现大纲）"),
                );
            }
            // Current heading: last heading at/before the caret
            // (editing) or the reading scroll position (reading).
            let leaf_id = self.space.focused_leaf;
            let caret = self
                .edit
                .editors
                .get(&(leaf_id, note.rel_path.clone()))
                .map(|e| e.head)
                .unwrap_or(0);
            let reading_frac = if self.mode_of(leaf_id) == EditorMode::Reading {
                self.edit.reading_scrolls.get(&leaf_id).map(|h| {
                    let off = -f32::from(h.offset().y);
                    let max = f32::from(h.max_offset().y);
                    if max > 0. {
                        (off / max).clamp(0., 1.)
                    } else {
                        0.
                    }
                })
            } else {
                None
            };
            let content_len = note.content.as_ref().map(|c| c.len()).unwrap_or(0);
            let probe = match reading_frac {
                Some(frac) => (frac * content_len as f32) as usize,
                None => caret,
            };
            let current_idx = note.headings.iter().rposition(|h| h.offset <= probe);
            for (i, heading) in note.headings.iter().enumerate() {
                let rel = note.rel_path.clone();
                let offset = heading.offset;
                let is_current = current_idx == Some(i);
                outline = outline.child(
                    div()
                        .id(SharedString::from(format!("outline-{i}")))
                        .pl(px((heading.level.saturating_sub(1)) as f32 * 14. + 6.))
                        .pr(px(6.))
                        .py(px(3.))
                        .rounded(px(4.))
                        .when(is_current, |d| d.bg(c(self.theme().bg_active)))
                        .hover(|s| s.bg(c(self.theme().bg_hover)))
                        .text_size(px(self.ui_fs()))
                        .text_color(c(if is_current || heading.level == 1 {
                            self.theme().text
                        } else {
                            self.theme().text_muted
                        }))
                        .when(is_current, |d| d.font_weight(FontWeight::SEMIBOLD))
                        .child(heading.text.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.jump_to_offset(&rel, offset);
                            cx.notify();
                        })),
                );
            }
        } else {
            outline = outline.child(
                div()
                    .px(px(6.))
                    .py(px(2.))
                    .text_size(px(self.ui_fs()))
                    .text_color(c(self.theme().text_faint))
                    .child("打开一篇笔记后显示大纲"),
            );
        }
        if self.sidebar.right_view == RightView::Outline {
            scroll = scroll.child(outline);
        }

        let mut backlinks = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .child(section_title(&self.theme(), "反向链接"));
        if let Some(note) = self.active_note() {
            let links = self.core.index.backlinks(&note.rel_path.clone());
            if links.is_empty() {
                backlinks = backlinks.child(
                    div()
                        .px(px(6.))
                        .py(px(2.))
                        .text_size(px(self.ui_fs()))
                        .text_color(c(self.theme().text_faint))
                        .child("暂无反向链接"),
                );
            }
            for (rel, title) in links {
                backlinks = backlinks.child(
                    div()
                        .id(SharedString::from(format!("backlink-{rel}")))
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .px(px(6.))
                        .py(px(4.))
                        .rounded(px(4.))
                        .hover(|s| s.bg(c(self.theme().bg_hover)))
                        .child(icon("link", 13., c(self.theme().accent)))
                        .child(
                            div()
                                .text_size(px(self.ui_fs()))
                                .text_color(c(self.theme().text_muted))
                                .child(title),
                        )
                        .on_mouse_down(
                            MouseButton::Middle,
                            cx.listener({
                                let rel = rel.clone();
                                move |this, _: &MouseDownEvent, _, cx| {
                                    this.open_note_new_tab(&rel);
                                    cx.notify();
                                }
                            }),
                        )
                        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                            if this
                                .sidebar
                                .tree_rename
                                .as_ref()
                                .map(|r| r.rel == rel)
                                .unwrap_or(false)
                            {
                                return;
                            }
                            let mods = event.modifiers();
                            this.open_note_click(&rel, mods.control || mods.platform);
                            cx.notify();
                        })),
                );
            }
        }
        if self.sidebar.right_view == RightView::Links {
            // Outgoing links of the focused note, resolved to titles.
            let mut outgoing = div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(section_title(&self.theme(), "出链"));
            if let Some(note) = self.active_note() {
                let out_links = self.core.index.outgoing(&note.rel_path.clone());
                if out_links.is_empty() {
                    outgoing = outgoing.child(
                        div()
                            .px(px(6.))
                            .py(px(2.))
                            .text_size(px(self.ui_fs()))
                            .text_color(c(self.theme().text_faint))
                            .child("暂无出链（用 [[笔记名]] 添加链接）"),
                    );
                }
                for (rel, title) in out_links {
                    outgoing = outgoing.child(
                        div()
                            .id(SharedString::from(format!("outlink-{rel}")))
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .px(px(6.))
                            .py(px(4.))
                            .rounded(px(4.))
                            .hover(|s| s.bg(c(self.theme().bg_hover)))
                            .child(icon("link", 13., c(self.theme().accent)))
                            .child(
                                div()
                                    .text_size(px(self.ui_fs()))
                                    .text_color(c(self.theme().text_muted))
                                    .child(title),
                            )
                            .on_mouse_down(
                                MouseButton::Middle,
                                cx.listener({
                                    let rel = rel.clone();
                                    move |this, _: &MouseDownEvent, _, cx| {
                                        this.open_note_new_tab(&rel);
                                        cx.notify();
                                    }
                                }),
                            )
                            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                let mods = event.modifiers();
                                this.open_note_click(&rel, mods.control || mods.platform);
                                cx.notify();
                            })),
                    );
                }
            }
            // 多维表 Note 字段反链：引用当前笔记的记录。
            let mut qbase_links = div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(section_title(&self.theme(), "多维表引用"));
            if let Some(note) = self.active_note() {
                let generation = self.core.index.generation;
                let mut cache = self.data.qbase_backlink_cache.borrow_mut();
                let stale = cache
                    .as_ref()
                    .map(|(n, g, _)| n != &note.rel_path || *g != generation)
                    .unwrap_or(true);
                if stale {
                    let files: Vec<String> = self.core.index.qbases.iter().cloned().collect();
                    let links = crate::qbase_query::qbase_backlinks(
                        &self.core.index.root,
                        &files,
                        &note.rel_path,
                    );
                    *cache = Some((note.rel_path.clone(), generation, links));
                }
                let links = cache
                    .as_ref()
                    .map(|(_, _, l)| l.clone())
                    .unwrap_or_default();
                drop(cache);
                if links.is_empty() {
                    qbase_links = qbase_links.child(
                        div()
                            .px(px(6.))
                            .py(px(2.))
                            .text_size(px(self.ui_fs()))
                            .text_color(c(self.theme().text_faint))
                            .child("暂无多维表记录引用"),
                    );
                }
                for link in links {
                    let file = link.file.clone();
                    let table_idx = link.table_idx;
                    let rec = link.rec;
                    qbase_links = qbase_links.child(
                        div()
                            .id(SharedString::from(format!(
                                "qbase-backlink-{}-{rec}",
                                link.file
                            )))
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .px(px(6.))
                            .py(px(4.))
                            .rounded(px(4.))
                            .hover(|s| s.bg(c(self.theme().bg_hover)))
                            .child(icon("table", 13., c(self.theme().accent)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_size(px(self.ui_fs()))
                                            .text_color(c(self.theme().text_muted))
                                            .child(link.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(c(self.theme().text_faint))
                                            .child(format!(
                                                "{} · {} · {}",
                                                link.file, link.table, link.field
                                            )),
                                    ),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.qbase_open_backlink(&file, table_idx, rec);
                                cx.notify();
                            })),
                    );
                }
            }
            scroll = scroll.child(backlinks).child(outgoing).child(qbase_links);
        }

        let mut chips = div().flex().flex_wrap().gap(px(6.));
        if self.core.index.tag_counts().is_empty() {
            chips = chips.child(
                div()
                    .px(px(6.))
                    .py(px(2.))
                    .text_size(px(self.ui_fs()))
                    .text_color(c(self.theme().text_faint))
                    .child("暂无标签（在笔记中写 #标签 后这里会出现）"),
            );
        }
        for (tag, count) in self.core.index.tag_counts().iter() {
            let tag_owned = tag.clone();
            chips = chips.child(
                div()
                    .id(SharedString::from(format!("tag-chip-{tag}")))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .px(px(8.))
                    .py(px(3.))
                    .rounded_full()
                    .bg(rgb(self.theme().accent_deep).opacity(0.16))
                    .hover(|s| s.bg(rgb(self.theme().accent_deep).opacity(0.30)))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(self.theme().accent))
                            .child(format!("#{tag}")),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(c(self.theme().text_faint))
                            .child(count.to_string()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.search_for_tag(&tag_owned);
                        cx.notify();
                    })),
            );
        }
        if self.sidebar.right_view == RightView::Tags {
            scroll = scroll.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(section_title(&self.theme(), "标签"))
                    .child(chips),
            );
        }

        div()
            .w(px(self.sidebar.right_width))
            .flex_none()
            .flex()
            .flex_col()
            .bg(c(self.theme().bg_secondary))
            .child({
                let handle = self.sidebar.right_scroll.clone();
                self.scroll_wrap("right-panel", &handle, scroll.into_any_element(), cx)
            })
    }

    /// Leaves touching the top edge, with their topbar segment widths.
    /// Vertical splits share the topbar; a horizontal split's lower
    /// leaf keeps its own tab bar inside the content area.
    pub(crate) fn top_leaves(node: &Node, width: f32, out: &mut Vec<(Leaf, f32)>) {
        match node {
            Node::Leaf(leaf) => out.push((leaf.clone(), width)),
            Node::Split {
                dir, ratio, a, b, ..
            } => match dir {
                SplitDir::Vertical => {
                    let aw = ((width - 5.) * ratio).max(120.);
                    let bw = (width - 5. - aw).max(120.);
                    Self::top_leaves(a, aw, out);
                    Self::top_leaves(b, bw, out);
                }
                SplitDir::Horizontal => Self::top_leaves(a, width, out),
            },
        }
    }

    /// Unified 40px header across the whole window (Obsidian titlebar):
    /// left view switchers + left sidebar toggle, the top leaves' tab
    /// bars, right view switchers + right sidebar toggle. The toggles
    /// migrate with sidebar state: open = at the sidebar's inner edge,
    /// closed = at the window edge, so they are always reachable.
    pub(crate) fn render_topbar(
        &self,
        win_w: f32,
        left_disp: f32,
        right_disp: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme();
        // macOS: transparent titlebar, traffic lights sit inside our
        // 32px topbar at x=12 (group ~52px wide) -> reserve 72px.
        // Other platforms keep native decorations, no reserve.
        let traffic_pad = if cfg!(target_os = "macos") { 72. } else { 0. };
        let ribbon_w = if self.core.settings.show_ribbon {
            44.
        } else {
            0.
        };

        // Segments follow the animated widths; the collapsed
        // minimum keeps the toggle (and mac traffic lights) put.
        // A sidebar dragged to max squeezes the center tab bar to
        // nothing, but both toggles stay inside the window: shrink
        // the larger segment when the two would overflow.
        let mut left_seg_w = (ribbon_w + left_disp).max(traffic_pad + 44.);
        let mut right_seg_w = right_disp.max(44.);
        if left_seg_w + right_seg_w > win_w {
            let excess = left_seg_w + right_seg_w - win_w;
            if left_seg_w >= right_seg_w {
                left_seg_w = (left_seg_w - excess).max(44.);
            } else {
                right_seg_w = (right_seg_w - excess).max(44.);
            }
        }
        let center_w = (win_w - left_seg_w - right_seg_w).max(0.);

        // --- left segment ---
        let mut left_seg = div()
            .w(px(left_seg_w))
            .flex_none()
            .overflow_hidden()
            .h_full()
            .border_b_1()
            .border_color(c(t.border))
            .flex()
            .items_center()
            .gap(px(2.))
            .pr(px(6.));
        if self.sidebar.left_visible {
            left_seg = left_seg.pl(px(ribbon_w.max(traffic_pad) + 4.));
            let tabs: [(&str, &str, LeftView, String); 4] = [
                (
                    "top-left-files",
                    "folder",
                    LeftView::Files,
                    "文件列表".into(),
                ),
                (
                    "top-left-search",
                    "search",
                    LeftView::Search,
                    format!("搜索{}", self.hotkey_suffix("global-search")),
                ),
                (
                    "top-left-bookmarks",
                    "bookmark",
                    LeftView::Bookmarks,
                    "书签".into(),
                ),
                (
                    "top-left-assets",
                    "paperclip",
                    LeftView::Assets,
                    "附件".into(),
                ),
            ];
            for (id, name, view, tip) in tabs {
                left_seg = left_seg.child(
                    icon_button(&t, id, name, self.sidebar.left_view == view, &tip).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.sidebar.left_view = view;
                            this.sidebar.left_visible = true;
                            if view == LeftView::Search {
                                this.set_active_input(ActiveInput::Search);
                            }
                            this.persist_workspace();
                            cx.notify();
                        }),
                    ),
                );
            }
            left_seg = left_seg.child(div().flex_1());
        } else {
            left_seg = left_seg.pl(px(traffic_pad + 6.));
        }
        left_seg = left_seg.child(
            icon_button(
                &t,
                "toggle-left",
                "panel-left",
                self.sidebar.left_visible,
                &format!("切换左侧边栏{}", self.hotkey_suffix("toggle-left")),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.sidebar.left_visible = !this.sidebar.left_visible;
                this.persist_workspace();
                cx.notify();
            })),
        );

        // --- center: top leaves' tab bars ---
        let mut leaves = Vec::new();
        Self::top_leaves(&self.space.layout, center_w, &mut leaves);
        let mut center = div()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .flex()
            .overflow_hidden();
        let mut center_x = left_seg_w;
        for (i, (leaf, w)) in leaves.iter().enumerate() {
            if i > 0 {
                center = center.child(
                    div()
                        .w(px(5.))
                        .flex_none()
                        .flex()
                        .justify_center()
                        .child(div().w(px(1.)).h_full().bg(c(t.border))),
                );
            }
            if i > 0 {
                center_x += 5.;
            }
            center = center.child(
                div()
                    .w(px(*w))
                    .flex_none()
                    .h_full()
                    .child(self.render_tabs(leaf, center_x, 0., *w, cx)),
            );
            center_x += *w;
        }

        // --- right segment ---
        let mut right_seg = div()
            .w(px(right_seg_w))
            .flex_none()
            .overflow_hidden()
            .h_full()
            .border_b_1()
            .border_color(c(t.border))
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(6.));
        if self.sidebar.right_visible {
            let tabs: [(&str, &str, RightView, &str); 5] = [
                ("top-right-outline", "list", RightView::Outline, "大纲"),
                ("top-right-links", "link", RightView::Links, "反向链接"),
                ("top-right-tags", "tags", RightView::Tags, "标签"),
                ("top-right-ai", "sparkles", RightView::Ai, "AI 助手"),
                (
                    "top-right-review",
                    "shield-check",
                    RightView::Review,
                    "审核中心",
                ),
            ];
            for (id, name, view, tip) in tabs {
                right_seg = right_seg.child(
                    icon_button(&t, id, name, self.sidebar.right_view == view, tip).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.sidebar.right_view = view;
                            this.plugins.plugin_sidebar = None;
                            this.persist_workspace();
                            cx.notify();
                        }),
                    ),
                );
            }
            right_seg = right_seg.child(div().flex_1());
        }
        right_seg = right_seg.child(
            icon_button(
                &t,
                "toggle-right",
                "panel-right",
                self.sidebar.right_visible,
                &format!("切换右侧边栏{}", self.hotkey_suffix("toggle-right")),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.sidebar.right_visible = !this.sidebar.right_visible;
                this.persist_workspace();
                cx.notify();
            })),
        );

        div()
            .h(px(32.))
            .flex_none()
            .flex()
            .bg(c(t.header_bg))
            // No container bottom border: side segments carry their
            // own, tab bars break theirs under the active tab.
            // Blank topbar area drags the window; buttons/tabs above it
            // keep their clicks. Double-click zooms (macOS behaviour).
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, event: &MouseDownEvent, window, _| {
                    if event.click_count == 2 {
                        window.titlebar_double_click();
                    }
                }),
            )
            .child(left_seg)
            .child(center)
            .child(right_seg)
    }

    pub(crate) fn tab_list_menu(&mut self, leaf_id: u64, x: f32, y: f32) {
        let Some(leaf) = self.space.layout.leaf(leaf_id).cloned() else {
            return;
        };
        let mut actions = HashMap::new();
        let mut items = Vec::new();
        for (i, rel) in leaf.tabs.iter().enumerate() {
            let title = self
                .core
                .index
                .entries
                .get(rel)
                .map(|n| n.title.clone())
                .unwrap_or_else(|| index::title_of(rel));
            let id = format!("pick-{i}");
            actions.insert(
                id.clone(),
                MenuAction::TabListPick {
                    leaf: leaf_id,
                    idx: i,
                },
            );
            items.push(
                menu::MenuItem::new(&id, &title)
                    .icon(if leaf.is_pinned(rel) { "pin" } else { "file" })
                    .checked(i == leaf.active && !leaf.graph),
            );
        }
        self.open_menu(x - 220., y + 8., items, actions);
    }

    pub(crate) fn more_context_menu(&mut self, leaf_id: u64, x: f32, y: f32) {
        use menu::MenuItem as M;
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        for (id, mode) in [
            ("reading", EditorMode::Reading),
            ("live", EditorMode::LivePreview),
            ("source", EditorMode::Source),
        ] {
            a.insert(
                id.into(),
                MenuAction::MoreMode {
                    leaf: leaf_id,
                    mode,
                },
            );
        }
        a.insert(
            "split-right".into(),
            MenuAction::MoreSplit {
                leaf: leaf_id,
                dir: SplitDir::Vertical,
            },
        );
        a.insert(
            "split-down".into(),
            MenuAction::MoreSplit {
                leaf: leaf_id,
                dir: SplitDir::Horizontal,
            },
        );
        a.insert(
            "close-split".into(),
            MenuAction::MoreCloseSplit { leaf: leaf_id },
        );
        a.insert("rename".into(), MenuAction::MoreRename { leaf: leaf_id });
        a.insert(
            "close-tab".into(),
            MenuAction::MoreCloseTab { leaf: leaf_id },
        );
        a.insert("settings".into(), MenuAction::MoreSettings);
        let mode = self.mode_of(leaf_id);
        let items = vec![
            M::new("reading", "阅读模式")
                .icon("book-open")
                .checked(mode == EditorMode::Reading),
            M::new("live", "实时预览")
                .icon("pen")
                .checked(mode == EditorMode::LivePreview),
            M::new("source", "源码模式")
                .icon("terminal")
                .checked(mode == EditorMode::Source),
            M::new("split-right", "左右分屏").icon("columns").sep(),
            M::new("split-down", "上下分屏").icon("rows"),
            M::new("close-split", "关闭当前分屏").icon("x"),
            M::new("rename", "重命名笔记…").icon("pen-line").sep(),
            M::new("close-tab", "关闭标签页").icon("x"),
            M::new("settings", "打开设置").icon("settings").sep(),
        ];
        self.open_menu(x - 220., y + 8., items, a);
    }
}

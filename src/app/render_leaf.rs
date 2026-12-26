//! AppView: render_leaf (split from main.rs, mechanical move).

use crate::*;

impl AppView {
    /// Empty leaf / new-tab page: Obsidian-style actions with hints.
    pub(crate) fn render_empty_state(&self, leaf_id: u64, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme();
        let action = |id: &'static str,
                      icon_name: &'static str,
                      label: String,
                      hint: String,
                      cx: &mut Context<Self>,
                      f: fn(&mut Self, &mut Context<Self>)| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(10.))
                .w(px(300.))
                .px(px(14.))
                .py(px(10.))
                .rounded(px(8.))
                .hover(|s| s.bg(c(t.bg_hover)))
                .child(icon(icon_name, 16., c(t.accent)))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(14.))
                        .text_color(c(t.text))
                        .child(label),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(c(t.text_faint))
                        .child(hint),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_focus(leaf_id);
                    f(this, cx);
                    cx.notify();
                }))
        };
        div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .child(icon("file-plus", 40., c(t.text_faint)))
            .child(
                div()
                    .mt(px(8.))
                    .mb(px(14.))
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(t.text))
                    .child("新标签页"),
            )
            .child(action(
                "empty-new-note",
                "pen-line",
                if self.core.settings.default_editor == DefaultEditor::Block {
                    "新建笔记（富文档 · 块编辑器）".into()
                } else {
                    "新建笔记".into()
                },
                self.hotkey_label("new-note"),
                cx,
                |this, cx| this.run_action(CommandAction::NewNote, cx),
            ))
            .child(action(
                "empty-new-qdoc",
                "layout-grid",
                "新建富文档（块编辑器）".into(),
                ".xml".into(),
                cx,
                |this, cx| this.run_action(CommandAction::NewQDoc, cx),
            ))
            .child(action(
                "empty-new-qbase",
                "table",
                "新建多维表".into(),
                "飞书式表格".into(),
                cx,
                |this, cx| this.run_action(CommandAction::NewQBase, cx),
            ))
            .when(self.core.index.contains_file("项目/富文档演示.xml"), |d| {
                d.child(action(
                    "empty-open-qdoc-demo",
                    "layout-grid",
                    "打开富文档演示（块编辑器）".into(),
                    "示例库".into(),
                    cx,
                    |this, _cx| this.open_note("项目/富文档演示.xml"),
                ))
            })
            .when(
                self.core.index.root.join("欢迎使用 obnote.md").exists()
                    && self.core.index.root.join("项目/项目数据库.base").exists(),
                |d| {
                    d.child(action(
                        "empty-open-qbase-demo",
                        "table",
                        "打开多维表演示".into(),
                        "示例库".into(),
                        cx,
                        |this, _cx| {
                            this.ensure_sample_qbase();
                            this.open_note("项目/项目管理.sqlite");
                        },
                    ))
                },
            )
            .child(action(
                "empty-quick-switch",
                "file-search",
                "快速切换到笔记…".into(),
                self.hotkey_label("quick-switcher"),
                cx,
                |this, _cx| this.open_palette(PaletteMode::Notes),
            ))
            .child(action(
                "empty-commands",
                "terminal",
                "打开命令面板…".into(),
                self.hotkey_label("palette"),
                cx,
                |this, _cx| this.open_palette(PaletteMode::Commands),
            ))
            .child(
                div()
                    .mt(px(14.))
                    .w(px(340.))
                    .text_size(px(12.))
                    .text_color(c(t.text_faint))
                    .child(
                        "块编辑器编辑 .xml 富文档，Markdown 编辑器编辑 .md 笔记（设置→编辑器可切换默认）；多维表是 .sqlite 文件，演示表只在示例库中，本库可直接新建。",
                    ),
            )
            .into_any_element()
    }

    /// Estimated reading-mode block height (char-width model +
    /// render_block margins). Estimates only drive the visible
    /// window and spacer heights; visible blocks lay out for real,
    /// so a wrong estimate shifts scroll position slightly when a
    /// block enters the window (buffer absorbs most of it).
    pub(crate) fn estimate_block_height(&self, block: &Block, inner_w: f32) -> f32 {
        let fs = self.core.settings.editor_font_size;
        let span_rows = |spans: &[Span], font: f32, width: f32| -> f32 {
            let mut w = 0f32;
            for span in spans {
                for ch in span.text.chars() {
                    w += if (ch as u32) >= 0x2e80 {
                        font
                    } else if ch == ' ' {
                        font * 0.28
                    } else {
                        font * 0.52
                    };
                }
            }
            ((w / width.max(80.)).ceil()).max(1.)
        };
        match block {
            Block::Properties(props) => {
                if self.core.settings.show_properties {
                    34. + (props.len() as f32 + 1.) * 26.
                } else {
                    0.
                }
            }
            Block::Heading { level, spans, .. } => {
                let scale = fs / 16.;
                let (size, mt, mb) = match level {
                    1 => (28. * scale, 6., 14.),
                    2 => (22. * scale, 26., 10.),
                    3 => (18. * scale, 20., 8.),
                    _ => (15. * scale, 16., 6.),
                };
                mt + mb + size * 1.35 * span_rows(spans, size, inner_w)
            }
            Block::Paragraph(spans) => 14. + fs * 1.625 * span_rows(spans, fs, inner_w),
            Block::ListItem { indent, spans, .. } => {
                5. + fs * 1.56 * span_rows(spans, fs, inner_w - *indent as f32 * 22. - 28.)
            }
            Block::Quote(spans) => 14. + fs * 1.56 * span_rows(spans, fs - 1., inner_w - 17.),
            Block::Callout { body, .. } => {
                16. + 24.
                    + 25.
                    + body
                        .iter()
                        .map(|line| 24. * span_rows(line, 15., inner_w - 32.) + 5.)
                        .sum::<f32>()
            }
            Block::Code { text, .. } => 16. + 44. + (text.matches('\n').count() as f32 + 1.) * 20.,
            Block::Table { rows, .. } => 16. + (rows.len() as f32 + 1.) * 34. + 18.,
            Block::Rule => 28.,
            Block::Embed { target, width } => {
                16. + if target.ends_with(".base") {
                    340.
                } else if let Some(w) = width {
                    (*w * 0.62).clamp(120., 460.)
                } else {
                    300.
                }
            }
            Block::Image { .. } => 316.,
        }
    }

    /// Reading mode with visible-block virtualization: parsed
    /// blocks + estimated heights are cached per leaf; only blocks
    /// intersecting the viewport (+1200px buffer) build elements,
    /// spacers preserve total scroll height.
    pub(crate) fn render_reading(
        &mut self,
        leaf_id: u64,
        rel: &str,
        rect: (f32, f32, f32, f32),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let perf = rendering::perf_start();
        let inner_w = if self.core.settings.readable_line_length {
            self.core.settings.line_width.min((rect.2 - 48.).max(200.))
        } else {
            (rect.2 - 48.).max(200.)
        };
        let reading_handle = self
            .edit
            .reading_scrolls
            .entry(leaf_id)
            .or_insert_with(ScrollHandle::new)
            .clone();
        if leaf_id == self.space.focused_leaf {
            if let Ok(px_str) = std::env::var("OBNOTE_DEMO_SCROLL") {
                static APPLIED: std::sync::atomic::AtomicBool =
                    std::sync::atomic::AtomicBool::new(false);
                if !APPLIED.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    if let Ok(scroll_px) = px_str.parse::<f32>() {
                        reading_handle.set_offset(point(px(0.), px(-scroll_px)));
                    }
                }
            }
        }
        let scroll_top = -f32::from(reading_handle.offset().y);

        // Phase A: borrowed text -> cached geometry -> visible items.
        enum VisibleItem {
            Panel,
            Block(usize, Block, Option<(bool, usize)>),
        }
        let (visible, top_spacer, bottom_spacer, block_count, is_empty, geom_hit) = {
            let owned: String;
            let text: &str = if let Some(content) =
                self.core.index.note(rel).and_then(|n| n.content.as_deref())
            {
                content
            } else if let Some(ed) = self.edit.editors.get(&(leaf_id, rel.to_string())) {
                &ed.text
            } else {
                owned = std::fs::read_to_string(self.core.index.root.join(rel)).unwrap_or_default();
                &owned
            };
            let folded_set: HashSet<usize> = self.edit.folds.get(rel).cloned().unwrap_or_default();
            let key = {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                rel.hash(&mut h);
                rendering::fast_hash(text.as_bytes()).hash(&mut h);
                (inner_w as u32).hash(&mut h);
                ((self.core.settings.editor_font_size * 10.) as u32).hash(&mut h);
                self.core.settings.show_properties.hash(&mut h);
                let mut folded_sorted: Vec<usize> = folded_set.iter().copied().collect();
                folded_sorted.sort_unstable();
                folded_sorted.hash(&mut h);
                h.finish()
            };
            let hit = self
                .edit
                .reading_cache
                .borrow()
                .get(&leaf_id)
                .map(|g| g.key == key)
                .unwrap_or(false);
            if !hit {
                let blocks = markdown::parse(text);
                let fold_ranges = fold::foldable_ranges(text);
                let mut items: Vec<(ReadingItem, f32)> = Vec::new();
                let mut skip_heading: Option<usize> = None;
                let mut skip_list: Option<usize> = None;
                let mut has_properties = false;
                for (block_idx, block) in blocks.into_iter().enumerate() {
                    let fold_info = match &block {
                        Block::Heading { line, .. } | Block::ListItem { line, .. } => {
                            fold::range_at(&fold_ranges, *line)
                                .map(|r| (folded_set.contains(&r.header), r.hidden_count()))
                        }
                        _ => None,
                    };
                    match &block {
                        Block::Heading { level, line, .. } => {
                            if let Some(skip) = skip_heading {
                                if *level > skip {
                                    continue;
                                }
                                skip_heading = None;
                            }
                            skip_list = None;
                            if folded_set.contains(line) {
                                skip_heading = Some(*level);
                            }
                        }
                        Block::ListItem { indent, line, .. } => {
                            if skip_heading.is_some() {
                                continue;
                            }
                            if let Some(skip) = skip_list {
                                if *indent > skip {
                                    continue;
                                }
                                skip_list = None;
                            }
                            if folded_set.contains(line) {
                                skip_list = Some(*indent);
                            }
                        }
                        _ => {
                            if skip_heading.is_some() {
                                continue;
                            }
                            skip_list = None;
                        }
                    }
                    if matches!(block, Block::Properties(_)) {
                        has_properties = true;
                        // Panel height estimate: header + prop rows.
                        let est = if self.core.settings.show_properties {
                            120.
                        } else {
                            0.
                        };
                        items.push((ReadingItem::Panel, est));
                    } else {
                        let est = self.estimate_block_height(&block, inner_w);
                        items.push((ReadingItem::Block(block_idx, block, fold_info), est));
                    }
                }
                if !has_properties {
                    items.insert(0, (ReadingItem::Panel, 48.));
                }
                let mut y = 0f32;
                let mut geom_items: Vec<(f32, f32)> = Vec::with_capacity(items.len());
                for (_, h) in &items {
                    geom_items.push((y, *h));
                    y += h;
                }
                let geom = ReadingGeom {
                    key,
                    blocks: items,
                    items: geom_items,
                    total_h: y,
                    is_empty: text.trim().is_empty(),
                };
                self.edit.reading_cache.borrow_mut().insert(leaf_id, geom);
            }
            let cache = self.edit.reading_cache.borrow();
            let geom = cache.get(&leaf_id).unwrap();
            let range = rendering::visible_range(&geom.items, scroll_top - 16., rect.3, 1200.);
            let mut visible: Vec<VisibleItem> = Vec::new();
            for i in range.clone() {
                match &geom.blocks[i].0 {
                    ReadingItem::Panel => visible.push(VisibleItem::Panel),
                    ReadingItem::Block(idx, block, fold_info) => {
                        visible.push(VisibleItem::Block(*idx, block.clone(), *fold_info))
                    }
                }
            }
            let top_spacer = range
                .clone()
                .next()
                .map(|i| geom.items[i].0)
                .unwrap_or(geom.total_h);
            let bottom_spacer = range
                .rev()
                .next()
                .map(|i| geom.total_h - (geom.items[i].0 + geom.items[i].1))
                .unwrap_or(0.)
                .max(0.);
            (
                visible,
                top_spacer,
                bottom_spacer,
                geom.blocks.len(),
                geom.is_empty,
                hit,
            )
        };

        // Code-block plugin schemas for visible code blocks.
        if !self.core.registry.code_blocks.is_empty()
            && visible
                .iter()
                .any(|v| matches!(v, VisibleItem::Block(_, Block::Code { .. }, _)))
        {
            let hash = self
                .core
                .index
                .note(rel)
                .and_then(|n| n.content.as_deref())
                .map(|t| vaultfs::content_hash(t.as_bytes()))
                .unwrap_or(0);
            let filled = self
                .edit
                .code_block_fill
                .borrow()
                .as_ref()
                .map(|(r, h)| r == rel && *h == hash)
                .unwrap_or(false);
            if !filled {
                let blocks = self
                    .core
                    .index
                    .note(rel)
                    .and_then(|n| n.content.as_deref())
                    .map(|text| self.code_blocks_to_fill(text))
                    .unwrap_or_default();
                self.fill_code_block_cache(blocks);
                *self.edit.code_block_fill.borrow_mut() = Some((rel.to_string(), hash));
            }
        }

        let mut rendered: Vec<AnyElement> = Vec::with_capacity(visible.len() + 2);
        if top_spacer > 0. {
            rendered.push(div().h(px(top_spacer)).flex_none().into_any_element());
        }
        for item in &visible {
            match item {
                VisibleItem::Panel => {
                    rendered.push(self.render_properties_panel(rel, cx).into_any_element());
                }
                VisibleItem::Block(block_idx, Block::Embed { target, width }, _) => {
                    rendered.push(
                        self.render_embed(target, *width, Some(rel), cx)
                            .into_any_element(),
                    );
                    let _ = block_idx;
                }
                VisibleItem::Block(_, Block::Image { src, .. }, _) => {
                    rendered.push(
                        self.render_embed(src, None, Some(rel), cx)
                            .into_any_element(),
                    );
                }
                VisibleItem::Block(block_idx, block, fold_info) => {
                    rendered.push(
                        self.render_block(block, leaf_id, rel, *block_idx, *fold_info, cx)
                            .into_any_element(),
                    );
                }
            }
        }
        if bottom_spacer > 0. {
            rendered.push(div().h(px(bottom_spacer)).flex_none().into_any_element());
        }
        if is_empty {
            rendered.push(
                div()
                    .py(px(24.))
                    .text_size(px(14.))
                    .text_color(c(self.theme().text_faint))
                    .child(format!(
                        "空笔记。按 {} 切换到编辑，或直接开始输入。",
                        self.hotkey_label("toggle-edit")
                    ))
                    .into_any_element(),
            );
        }
        let els = rendered.len();
        let reading_el = div()
            .id(SharedString::from(format!("editor-reading-{leaf_id}")))
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .track_scroll(&reading_handle)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.set_focus(leaf_id);
                    this.reading_context_menu(
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                    );
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w_full()
                    .when(self.core.settings.readable_line_length, |d| {
                        d.max_w(px(self.core.settings.line_width + 48.)).mx_auto()
                    })
                    .px(px(24.))
                    .py(px(16.))
                    .flex()
                    .flex_col()
                    .children(rendered),
            );
        rendering::perf_log(
            "reading",
            &format!("leaf={leaf_id} blocks={block_count} els={els} geom_hit={geom_hit}"),
            perf,
        );
        self.scroll_wrap(
            &format!("reading-{leaf_id}"),
            &reading_handle,
            reading_el.into_any_element(),
            cx,
        )
    }

    /// Render one leaf (tab group + content). `rect` is its window-space
    /// rectangle, used to position split-divider drags precisely.
    pub(crate) fn render_leaf(
        &mut self,
        leaf: &Leaf,
        rect: (f32, f32, f32, f32),
        top: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let leaf_id = leaf.id;
        let _focused = leaf_id == self.space.focused_leaf;
        let mode = self.mode_of(leaf_id);
        let plugin_tab = leaf.active_tab().and_then(|rel| parse_plugin_tab(rel));
        let content = if leaf.graph {
            self.render_graph(leaf_id, rect, cx).into_any_element()
        } else if leaf
            .active_tab()
            .map(|r| is_empty_tab(r))
            .unwrap_or(leaf.tabs.is_empty())
        {
            self.render_empty_state(leaf_id, cx)
        } else if let Some((pid, vid)) = plugin_tab {
            let schema = self
                .plugins
                .plugin_view_cache
                .get(&(pid.clone(), vid.clone()))
                .cloned();
            let handler = self.plugin_event_handler(&pid, &vid, cx);
            let title = self
                .core
                .registry
                .view(&pid, &vid)
                .map(|v| v.title.clone())
                .unwrap_or_else(|| vid.clone());
            div()
                .id(SharedString::from(format!("plugin-view-{leaf_id}")))
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .child(
                    div()
                        .w_full()
                        .max_w(px(1180.))
                        .mx_auto()
                        .px(px(24.))
                        .py(px(16.))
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
                                .text_color(c(self.theme().text_faint))
                                .child(format!("插件视图「{title}」未加载")),
                        }),
                )
                .into_any_element()
        } else if leaf
            .active_tab()
            .map(|rel| rel.ends_with(".base"))
            .unwrap_or(false)
        {
            let rel = leaf.active_tab().unwrap().to_string();
            self.render_base_view(&rel, cx)
        } else if leaf
            .active_tab()
            .map(|rel| rel.ends_with(".sqlite"))
            .unwrap_or(false)
        {
            let rel = leaf.active_tab().unwrap().to_string();
            self.render_qbase_view(&rel, cx)
        } else if leaf
            .active_tab()
            .map(|rel| rel.ends_with(".xml"))
            .unwrap_or(false)
        {
            let rel = leaf.active_tab().unwrap().to_string();
            self.render_qdoc_view(&rel, rect, window, cx)
        } else if leaf
            .active_tab()
            .map(|rel| rel.ends_with(".canvas"))
            .unwrap_or(false)
        {
            let rel = leaf.active_tab().unwrap().to_string();
            self.render_canvas(&rel, leaf_id, rect, cx)
        } else if leaf
            .active_tab()
            .map(|rel| !rel.ends_with(".md") && !rel.starts_with("plugin:"))
            .unwrap_or(false)
        {
            let rel = leaf.active_tab().unwrap().to_string();
            self.render_asset_tab(&rel, cx)
        } else if mode != EditorMode::Reading && leaf.active_tab().is_some() {
            let editor = self.render_editor(leaf, rect, top, window, cx);
            if mode == EditorMode::LivePreview {
                if let Some(rel) = leaf.active_tab().map(|r| r.to_string()) {
                    let panel = self.render_properties_panel(&rel, cx);
                    let bottoms = self.edit.props_panel_bottom.clone();
                    div()
                        .flex_1()
                        .min_h(px(0.))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .relative()
                                .w_full()
                                .when(self.core.settings.readable_line_length, |d| {
                                    d.max_w(px(self.core.settings.line_width + 48.)).mx_auto()
                                })
                                .px(px(24.))
                                .pt(px(12.))
                                .flex_none()
                                .child(panel)
                                .child(
                                    canvas(
                                        |_, _, _| {},
                                        move |bounds, _, _, _| {
                                            bottoms.borrow_mut().insert(
                                                leaf_id,
                                                f32::from(bounds.origin.y + bounds.size.height),
                                            );
                                        },
                                    )
                                    .absolute()
                                    .inset_0(),
                                ),
                        )
                        .child(editor)
                        .into_any_element()
                } else {
                    editor
                }
            } else {
                editor
            }
        } else if let Some(rel) = leaf.active_tab().map(|r| r.to_string()) {
            self.render_reading(leaf_id, &rel, rect, cx)
        } else {
            self.render_empty_state(leaf_id, cx)
        };

        // 默认编辑器=块编辑器时，.md 叶顶部横幅直达块编辑（转换副本，
        // 原文件不变）——解决「切了块编辑器打开 .md 却没变化」。
        let content = if self.core.settings.default_editor == DefaultEditor::Block
            && leaf
                .active_tab()
                .map(|r| r.ends_with(".md"))
                .unwrap_or(false)
            && !leaf.graph
        {
            let t = self.theme();
            div()
                .flex_1()
                .min_h(px(0.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(16.))
                        .py(px(7.))
                        .bg(c(t.bg_secondary))
                        .border_b_1()
                        .border_color(c(t.border))
                        .child(icon("layout-grid", 14., c(t.accent)))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_size(px(12.5))
                                .text_color(c(t.text_muted))
                                .child(
                                    "默认编辑器为块编辑器；此文件是 Markdown（.md），仍用 Markdown 编辑器打开。",
                                ),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("md-to-block-{leaf_id}")))
                                .flex_none()
                                .px(px(10.))
                                .py(px(4.))
                                .rounded(px(6.))
                                .bg(c(t.accent))
                                .text_size(px(12.5))
                                .text_color(c(t.bg_primary))
                                .hover(|s| s.opacity(0.88))
                                .child("用块编辑器打开（转换副本，原文件不变）")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.run_action(CommandAction::OpenInBlockEditor, cx);
                                    cx.notify();
                                })),
                        ),
                )
                .child(content)
                .into_any_element()
        } else {
            content
        };

        self.tabs.leaf_rects.borrow_mut().insert(leaf_id, rect);
        div()
            .id(SharedString::from(format!("leaf-{leaf_id}")))
            .size_full()
            .min_w(px(0.))
            .min_h(px(0.))
            .flex()
            .flex_col()
            .bg(c(self.theme().bg_primary))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    if this.space.focused_leaf != leaf_id {
                        this.set_focus(leaf_id);
                        this.persist_workspace();
                        cx.notify();
                    }
                }),
            )
            // Top-edge leaves keep their tab bar in the unified topbar;
            // lower split leaves carry their own tab bar here.
            .when(!top, |d| {
                d.child(self.render_tabs(leaf, rect.0, rect.1, rect.2, cx))
            })
            .child(self.render_view_header(leaf, cx))
            .children(self.render_find_bar(leaf_id, cx))
            .child(content)
    }

    /// Recursive workspace tree. `rect` = (x, y, w, h) in window space.
    pub(crate) fn render_node(
        &mut self,
        node: &Node,
        rect: (f32, f32, f32, f32),
        top: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match node {
            Node::Leaf(leaf) => self
                .render_leaf(leaf, rect, top, window, cx)
                .into_any_element(),
            Node::Split {
                id,
                dir,
                ratio,
                a,
                b,
            } => {
                let (x, y, w, h) = rect;
                let t = self.theme();
                let dragging =
                    matches!(self.edit.drag, Some(Drag::Split { id: d, .. }) if d == *id);
                let split_id = *id;
                let dir = *dir;
                let divider = div()
                    .id(SharedString::from(format!("split-divider-{split_id}")))
                    .group(format!("split-divider-group-{split_id}"))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(match dir {
                        SplitDir::Vertical => CursorStyle::ResizeLeftRight,
                        SplitDir::Horizontal => CursorStyle::ResizeUpDown,
                    })
                    .when(dir == SplitDir::Vertical, |d| d.w(px(5.)).h_full())
                    .when(dir == SplitDir::Horizontal, |d| d.h(px(5.)).w_full())
                    .child(
                        div()
                            .when(dir == SplitDir::Vertical, |d| d.w(px(1.)).h_full())
                            .when(dir == SplitDir::Horizontal, |d| d.h(px(1.)).w_full())
                            .bg(c(if dragging { t.accent } else { t.border }))
                            .group_hover(format!("split-divider-group-{split_id}"), |s| {
                                s.bg(c(t.accent))
                            }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            this.edit.drag = Some(Drag::Split {
                                id: split_id,
                                dir,
                                origin: match dir {
                                    SplitDir::Vertical => x,
                                    SplitDir::Horizontal => y,
                                },
                                extent: match dir {
                                    SplitDir::Vertical => w,
                                    SplitDir::Horizontal => h,
                                },
                            });
                            cx.notify();
                        }),
                    );
                match dir {
                    SplitDir::Vertical => {
                        let aw = ((w - 5.) * ratio).max(120.);
                        let bw = (w - 5. - aw).max(120.);
                        div()
                            .size_full()
                            .flex()
                            .child(div().w(px(aw)).h_full().flex_none().child(self.render_node(
                                a,
                                (x, y, aw, h),
                                top,
                                window,
                                cx,
                            )))
                            .child(divider)
                            .child(div().w(px(bw)).h_full().flex_none().child(self.render_node(
                                b,
                                (x + aw + 5., y, bw, h),
                                top,
                                window,
                                cx,
                            )))
                            .into_any_element()
                    }
                    SplitDir::Horizontal => {
                        let ah = ((h - 5.) * ratio).max(100.);
                        let bh = (h - 5. - ah).max(100.);
                        div()
                            .size_full()
                            .flex()
                            .flex_col()
                            .child(div().h(px(ah)).w_full().flex_none().child(self.render_node(
                                a,
                                (x, y, w, ah),
                                top,
                                window,
                                cx,
                            )))
                            .child(divider)
                            .child(div().h(px(bh)).w_full().flex_none().child(self.render_node(
                                b,
                                (x, y + ah + 5., w, bh),
                                false,
                                window,
                                cx,
                            )))
                            .into_any_element()
                    }
                }
            }
        }
    }

    /// Sidebar resize handle: 5px grab strip over the 1px border,
    /// hover/drag accent line, double-click resets to default width.
    /// Full window height (Obsidian): the line and its drag hot zone
    /// run through the topbar and the status bar, not just the
    /// middle row — rendered as an absolute overlay at `edge_x`
    /// (the sidebar/center boundary) above all three bands.
    pub(crate) fn render_resize_handle(
        &self,
        left: bool,
        edge_x: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme();
        let dragging = self.edit.demo_divider
            || matches!(self.edit.drag, Some(Drag::LeftSidebar { .. }) if left)
            || matches!(self.edit.drag, Some(Drag::RightSidebar { .. }) if !left);
        div()
            .id(if left { "resize-left" } else { "resize-right" })
            .group(if left {
                "resize-left-group"
            } else {
                "resize-right-group"
            })
            .absolute()
            .left(px(edge_x - 2.))
            .top(px(0.))
            .bottom(px(0.))
            .w(px(5.))
            .flex()
            .justify_center()
            .cursor(CursorStyle::ResizeLeftRight)
            .child(
                div()
                    .w(px(1.))
                    .h_full()
                    .bg(c(if dragging { t.accent } else { t.border }))
                    .group_hover(
                        if left {
                            "resize-left-group"
                        } else {
                            "resize-right-group"
                        },
                        |s| s.bg(c(t.accent)),
                    ),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    let x = f32::from(event.position.x);
                    this.edit.drag = Some(if left {
                        Drag::LeftSidebar {
                            start_x: x,
                            start_w: this.sidebar.left_width,
                        }
                    } else {
                        Drag::RightSidebar {
                            start_x: x,
                            start_w: this.sidebar.right_width,
                        }
                    });
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.click_count() >= 2 {
                    if left {
                        this.sidebar.left_width = settings::LEFT_DEFAULT;
                    } else {
                        this.sidebar.right_width = settings::RIGHT_DEFAULT;
                    }
                    this.edit.drag = None;
                    this.persist_workspace();
                    cx.notify();
                }
            }))
    }
}

//! Graph view UI (global + local): force-directed layout over the
//! resident index, Obsidian-shaped filter/settings panels, pan /
//! zoom / node drag / hover-neighbour highlight. Pure physics and
//! filtering live in `graph`; this module is the GPUI surface.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use gpui::{
    canvas, div, point, prelude::*, px, AnyElement, Context, CursorStyle, Div, FontWeight,
    Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, ScrollDelta,
    ScrollEvent, SharedString, Stateful,
};
use serde::{Deserialize, Serialize};

use crate::graph::{self, ColorMode, ForceParams, GraphEdge, GraphFilter, GraphNode, GraphView};
use crate::icons::icon;
use crate::menu::MenuItem as M;
use crate::*;

#[derive(Clone, Copy, PartialEq)]
enum GraphPanel {
    Filter,
    Settings,
}

#[derive(Clone)]
enum GraphDrag {
    Pan { start: (f32, f32), pan: (f32, f32) },
    Node { idx: usize, moved: bool },
}

/// Persisted graph preferences (`.obnote/graph.json`).
#[derive(Serialize, Deserialize)]
struct GraphPrefs {
    #[serde(default)]
    filter: GraphFilter,
    #[serde(default = "default_depth")]
    depth: usize,
    #[serde(default)]
    color_mode: ColorMode,
    #[serde(default = "default_node_scale")]
    node_scale: f32,
    #[serde(default = "default_link_width")]
    link_width: f32,
    #[serde(default)]
    params: ForceParams,
    #[serde(default = "default_true")]
    animate: bool,
    #[serde(default = "default_true")]
    show_labels: bool,
}

fn default_depth() -> usize {
    2
}
fn default_node_scale() -> f32 {
    1.0
}
fn default_link_width() -> f32 {
    1.0
}
fn default_true() -> bool {
    true
}

impl Default for GraphPrefs {
    fn default() -> Self {
        GraphPrefs {
            filter: GraphFilter::default(),
            depth: 2,
            color_mode: ColorMode::Folder,
            node_scale: 1.3,
            link_width: 1.0,
            params: ForceParams::default(),
            animate: true,
            show_labels: true,
        }
    }
}

pub struct GraphState {
    pub local: bool,
    pub center: Option<String>,
    pub depth: usize,
    filter: GraphFilter,
    color_mode: ColorMode,
    node_scale: f32,
    link_width: f32,
    params: ForceParams,
    animate: bool,
    show_labels: bool,
    panel: Option<GraphPanel>,
    query_focused: bool,
    view: GraphView,
    cache_key: String,
    pan: (f32, f32),
    zoom: f32,
    hover: Option<usize>,
    drag: Option<GraphDrag>,
    ticking: bool,
    settled: bool,
    /// Last rendered viewport size (for zoom-to-cursor / fit).
    viewport: (f32, f32),
    demo: bool,
}

impl GraphState {
    pub fn load(root: &Path, demo: &str) -> GraphState {
        let prefs: GraphPrefs = std::fs::read_to_string(root.join(".obnote").join("graph.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        GraphState {
            local: false,
            center: None,
            depth: prefs.depth.clamp(1, 5),
            filter: prefs.filter,
            color_mode: prefs.color_mode,
            node_scale: prefs.node_scale.clamp(0.4, 2.5),
            link_width: prefs.link_width.clamp(0.3, 4.),
            params: prefs.params,
            animate: prefs.animate,
            show_labels: prefs.show_labels,
            panel: if demo.starts_with("graph") {
                Some(GraphPanel::Filter)
            } else {
                None
            },
            query_focused: false,
            view: GraphView {
                nodes: Vec::new(),
                edges: Vec::new(),
                kept: Vec::new(),
                center: None,
            },
            cache_key: String::new(),
            pan: (0., 0.),
            zoom: 1.0,
            hover: None,
            drag: None,
            ticking: false,
            settled: false,
            viewport: (900., 700.),
            demo: demo.starts_with("graph"),
        }
    }

    pub fn invalidate(&mut self) {
        self.cache_key.clear();
        self.settled = false;
    }

    pub fn reset_view(&mut self) {
        self.pan = (0., 0.);
        self.zoom = 1.0;
        self.settled = false;
    }

    fn persist(&self, root: &Path) {
        let prefs = GraphPrefs {
            filter: self.filter.clone(),
            depth: self.depth,
            color_mode: self.color_mode,
            node_scale: self.node_scale,
            link_width: self.link_width,
            params: self.params,
            animate: self.animate,
            show_labels: self.show_labels,
        };
        let dir = root.join(".obnote");
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(json) = serde_json::to_string_pretty(&prefs) {
            let _ = std::fs::write(dir.join("graph.json"), json);
        }
    }
}

impl AppView {
    pub fn open_local_graph(&mut self) {
        if self.data.graph_state.center.is_none() {
            self.data.graph_state.center = self
                .active_rel()
                .filter(|r| r.ends_with(".md"))
                .or_else(|| self.core.index.entries.keys().next().cloned());
        }
        self.data.graph_state.local = true;
        self.data.graph_state.invalidate();
        if let Some(leaf) = self.space.layout.leaf_mut(self.space.focused_leaf) {
            leaf.graph = true;
        }
        self.core.status_msg = "局部图谱".into();
        self.persist_workspace();
    }

    /// Build (or reuse) the filtered graph view. Positions survive
    /// rebuilds by rel path so filtering doesn't reshuffle layout.
    fn graph_rebuild_if_needed(&mut self) {
        let st = &self.data.graph_state;
        let key = format!(
            "{}|{}|{}|{}|{:?}|{}",
            self.core.index.generation,
            st.local,
            st.center.as_deref().unwrap_or(""),
            st.depth,
            st.filter,
            self.core.index.ready
        );
        if key == st.cache_key {
            return;
        }
        // Full graph from the resident index.
        let mut nodes: Vec<GraphNode> = Vec::new();
        let mut index_of: HashMap<String, usize> = HashMap::new();
        for entry in self.core.index.entries.values() {
            index_of.insert(entry.rel_path.clone(), nodes.len());
            let mut node = GraphNode::new(entry.rel_path.clone(), entry.title.clone());
            node.tags = entry.tags.clone();
            nodes.push(node);
        }
        for rel in self
            .core
            .index
            .bases
            .iter()
            .chain(self.core.index.canvases.iter())
        {
            index_of.insert(rel.clone(), nodes.len());
            nodes.push(GraphNode::new(rel.clone(), index::title_of(rel)));
        }
        for att in &self.core.index.attachments {
            index_of.insert(att.rel_path.clone(), nodes.len());
            nodes.push(GraphNode::new(att.rel_path.clone(), att.name.clone()));
        }
        let mut edges: Vec<GraphEdge> = Vec::new();
        let mut seen: HashSet<(usize, usize)> = HashSet::new();
        for entry in self.core.index.entries.values() {
            let from = index_of[&entry.rel_path];
            for link in &entry.outlinks {
                let target = self
                    .core
                    .index
                    .resolve_link(&link.target, Some(&entry.rel_path))
                    .or_else(|| {
                        self.core
                            .index
                            .resolve_asset(&link.target, Some(&entry.rel_path))
                    });
                if let Some(target) = target {
                    if let Some(&to) = index_of.get(&target) {
                        if to != from && seen.insert((from.min(to), from.max(to))) {
                            edges.push(GraphEdge { from, to });
                        }
                    }
                }
            }
        }
        graph::recompute_degrees(&mut nodes, &edges);
        // Carry positions over from the previous view.
        let old_pos: HashMap<String, (f32, f32)> = self
            .data
            .graph_state
            .view
            .nodes
            .iter()
            .filter(|n| n.x != 0. || n.y != 0.)
            .map(|n| (n.rel.clone(), (n.x, n.y)))
            .collect();
        for node in nodes.iter_mut() {
            if let Some(&(x, y)) = old_pos.get(&node.rel) {
                node.x = x;
                node.y = y;
            }
        }
        let mut view = if self.data.graph_state.local {
            let center = self
                .data
                .graph_state
                .center
                .clone()
                .filter(|c| index_of.contains_key(c))
                .or_else(|| nodes.first().map(|n| n.rel.clone()))
                .unwrap_or_default();
            match graph::local_subgraph(&nodes, &edges, &center, self.data.graph_state.depth) {
                Some(local) => {
                    graph::apply_filter(&local.nodes, &local.edges, &self.data.graph_state.filter)
                }
                None => graph::apply_filter(&nodes, &edges, &self.data.graph_state.filter),
            }
        } else {
            graph::apply_filter(&nodes, &edges, &self.data.graph_state.filter)
        };
        // Seed unplaced nodes, then pre-settle when animation is off
        // (or for the screenshot demo, which must look composed).
        let radius = graph::auto_radius(view.nodes.len());
        graph::seed_unplaced(&mut view.nodes, radius);
        if !self.data.graph_state.animate || self.data.graph_state.demo {
            for _ in 0..240 {
                let stats = graph::step(
                    &mut view.nodes,
                    &view.edges,
                    &self.data.graph_state.params,
                    1.0,
                );
                if stats.is_settled() {
                    break;
                }
            }
        }
        self.data.graph_state.view = view;
        self.data.graph_state.cache_key = key;
        self.data.graph_state.hover = None;
        self.data.graph_state.settled = false;
    }

    fn ensure_graph_ticker(&mut self, cx: &mut Context<Self>) {
        if self.data.graph_state.ticking
            || !self.data.graph_state.animate
            || self.data.graph_state.settled
        {
            return;
        }
        self.data.graph_state.ticking = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
            let keep = this
                .update(cx, |this, cx| {
                    let st = &mut this.data.graph_state;
                    if !st.animate {
                        st.ticking = false;
                        return false;
                    }
                    let mut stats =
                        graph::step(&mut st.view.nodes, &st.view.edges, &st.params, 1.0);
                    // Large graphs: one step/frame is the budget;
                    // small graphs get a second step to settle fast.
                    if st.view.nodes.len() <= 400 {
                        stats = graph::step(&mut st.view.nodes, &st.view.edges, &st.params, 1.0);
                    }
                    let dragging = st.drag.is_some();
                    if stats.is_settled() && !dragging {
                        st.settled = true;
                        st.ticking = false;
                        cx.notify();
                        return false;
                    }
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !keep {
                break;
            }
        })
        .detach();
    }

    fn graph_to_screen(&self, x: f32, y: f32) -> (f32, f32) {
        let st = &self.data.graph_state;
        (
            st.viewport.0 / 2. + st.pan.0 + x * st.zoom,
            st.viewport.1 / 2. + st.pan.1 + y * st.zoom,
        )
    }

    fn graph_to_world(&self, sx: f32, sy: f32) -> (f32, f32) {
        let st = &self.data.graph_state;
        (
            (sx - st.viewport.0 / 2. - st.pan.0) / st.zoom,
            (sy - st.viewport.1 / 2. - st.pan.1) / st.zoom,
        )
    }
}

impl AppView {
    fn graph_neighbors(&self, idx: usize) -> HashSet<usize> {
        let mut out = HashSet::new();
        for e in &self.data.graph_state.view.edges {
            if e.from == idx {
                out.insert(e.to);
            } else if e.to == idx {
                out.insert(e.from);
            }
        }
        out
    }

    fn graph_node_menu(&mut self, rel: &str, x: f32, y: f32) {
        let mut actions: HashMap<String, MenuAction> = HashMap::new();
        let mut reg = |id: &str, action: MenuAction| {
            actions.insert(id.to_string(), action);
        };
        reg(
            "open",
            MenuAction::FileOpen {
                rel: rel.to_string(),
            },
        );
        reg(
            "open-new",
            MenuAction::FileOpenNewTab {
                rel: rel.to_string(),
            },
        );
        reg(
            "local",
            MenuAction::GraphLocal {
                rel: rel.to_string(),
            },
        );
        reg(
            "copy",
            MenuAction::CopyPath {
                rel: rel.to_string(),
                kind: CopyKind::Relative,
            },
        );
        let items = vec![
            M::new("open", "打开笔记").icon("file"),
            M::new("open-new", "在新标签页打开").icon("plus"),
            M::new("local", "以此为中心的局部图谱")
                .icon("crosshair")
                .sep(),
            M::new("copy", "复制相对路径").icon("copy").sep(),
        ];
        self.open_menu(x, y, items, actions);
    }

    fn graph_bg_menu(&mut self, x: f32, y: f32) {
        let mut actions: HashMap<String, MenuAction> = HashMap::new();
        actions.insert("reset".into(), MenuAction::GraphResetView);
        actions.insert("toggle".into(), MenuAction::GraphToggleLocal);
        let items = vec![
            M::new(
                "toggle",
                if self.data.graph_state.local {
                    "切换到全局图谱"
                } else {
                    "切换到局部图谱"
                },
            )
            .icon("graph"),
            M::new("reset", "重置视图").icon("rotate-ccw"),
        ];
        self.open_menu(x, y, items, actions);
    }

    pub fn graph_key(&mut self, ks: &Keystroke, secondary: bool, cx: &mut Context<Self>) -> bool {
        if !self.data.graph_state.query_focused {
            return false;
        }
        match ks.key.as_str() {
            "escape" => {
                self.data.graph_state.query_focused = false;
            }
            "enter" => {
                self.data.graph_state.query_focused = false;
            }
            "backspace" => {
                self.data.graph_state.filter.query.pop();
                self.data.graph_state.invalidate();
                self.data.graph_state.persist(&self.core.index.root.clone());
            }
            _ => {
                if let Some(ch) = &ks.key_char {
                    if !secondary {
                        self.data.graph_state.filter.query.push_str(ch);
                        self.data.graph_state.invalidate();
                        self.data.graph_state.persist(&self.core.index.root.clone());
                    }
                }
            }
        }
        cx.notify();
        true
    }

    pub fn render_graph(
        &mut self,
        leaf_id: u64,
        rect: (f32, f32, f32, f32),
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        // Local graph follows the active note (Obsidian): when the
        // focused leaf's note changes outside the graph tab, recenter.
        if self.data.graph_state.local && !self.data.graph_state.demo {
            if let Some(rel) = self.active_rel().filter(|r| r.ends_with(".md")) {
                if self.data.graph_state.center.as_deref() != Some(rel.as_str())
                    && self.space.focused_leaf == leaf_id
                {
                    // Only recenter when the graph leaf itself shows a
                    // different note tab being edited elsewhere is
                    // ambiguous; keep explicit center (menu/command).
                    let _ = rel;
                }
            }
        }
        self.graph_rebuild_if_needed();
        self.ensure_graph_ticker(cx);
        let panel = self.render_graph_panel(cx);
        let t = self.theme();
        // Viewport = leaf rect minus tab bar (32) — approximation is
        // fine for pan/zoom math; origin offset handled by rect.
        self.data.graph_state.viewport = (rect.2.max(200.), (rect.3 - 32.).max(200.));
        let origin = (rect.0, rect.1 + 32.);
        let st = &self.data.graph_state;
        let (zoom, pan) = (st.zoom, st.pan);
        let hover = st.hover;
        let neighbors: HashSet<usize> = hover.map(|h| self.graph_neighbors(h)).unwrap_or_default();
        let center_rel = if st.local { st.center.clone() } else { None };
        let node_count = st.view.nodes.len();
        let edge_count = st.view.edges.len();
        let link_width = st.link_width;
        let node_scale = st.node_scale;
        let show_labels = st.show_labels;
        let color_mode = st.color_mode;

        // Edge layer painted with paths (screen coordinates).
        let edge_data: Vec<(f32, f32, f32, f32, bool)> = st
            .view
            .edges
            .iter()
            .filter_map(|e| {
                let a = st.view.nodes.get(e.from)?;
                let b = st.view.nodes.get(e.to)?;
                let (ax, ay) = self.graph_to_screen(a.x, a.y);
                let (bx, by) = self.graph_to_screen(b.x, b.y);
                let lit = hover.map(|h| e.from == h || e.to == h).unwrap_or(false);
                Some((ax, ay, bx, by, lit))
            })
            .collect();
        let edge_color = c(t.text_faint);
        let edge_lit = c(t.accent);
        let dim = hover.is_some();
        let edges_el = canvas(
            |_, _, _| {},
            move |bounds, _, window, _cx| {
                let ox = f32::from(bounds.origin.x);
                let oy = f32::from(bounds.origin.y);
                for (ax, ay, bx, by, lit) in &edge_data {
                    let mut builder =
                        PathBuilder::stroke(px(if *lit { link_width + 0.6 } else { link_width }));
                    builder.move_to(point(px(ox + ax), px(oy + ay)));
                    builder.line_to(point(px(ox + bx), px(oy + by)));
                    if let Ok(path) = builder.build() {
                        let color = if *lit {
                            edge_lit.opacity(0.85)
                        } else if dim {
                            edge_color.opacity(0.10)
                        } else {
                            edge_color.opacity(0.32)
                        };
                        window.paint_path(path, color);
                    }
                }
            },
        )
        .absolute()
        .inset_0();

        // Node layer (divs; capped label rendering for big graphs).
        let mut node_els: Vec<AnyElement> = Vec::new();
        for (i, node) in st.view.nodes.iter().enumerate() {
            let (sx, sy) = self.graph_to_screen(node.x, node.y);
            if sx < -80. || sy < -60. || sx > st.viewport.0 + 80. || sy > st.viewport.1 + 60. {
                continue;
            }
            let r = graph::radius_for_degree(node.degree) * node_scale * zoom.clamp(0.55, 1.6);
            let is_center = center_rel.as_deref() == Some(node.rel.as_str());
            let is_hover = hover == Some(i);
            let is_neighbor = neighbors.contains(&i);
            let faded = dim && !is_hover && !is_neighbor;
            let base_color = if is_center {
                t.accent
            } else {
                graph::node_color(node, color_mode).unwrap_or(graph::DEFAULT_NODE_COLOR)
            };
            let rel = node.rel.clone();
            let label_visible = show_labels
                && (is_hover
                    || is_center
                    || zoom > 0.72
                    || (zoom > 0.45 && node.degree >= 3)
                    || node_count <= 60);
            let mut el = div()
                .id(SharedString::from(format!("graph-node-{i}")))
                .absolute()
                .left(px(sx - r))
                .top(px(sy - r))
                .size(px(r * 2.))
                .rounded_full()
                .bg(c(base_color).opacity(if faded { 0.18 } else { 0.92 }))
                .border_1()
                .border_color(c(if is_hover || is_center {
                    t.text
                } else {
                    t.bg_primary
                }))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.set_focus(leaf_id);
                        this.data.graph_state.drag = Some(GraphDrag::Node {
                            idx: i,
                            moved: false,
                        });
                        if let Some(n) = this.data.graph_state.view.nodes.get_mut(i) {
                            n.pinned = true;
                        }
                        this.data.graph_state.settled = false;
                        this.ensure_graph_ticker(cx);
                        let _ = event;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener({
                        let rel = rel.clone();
                        move |this, event: &MouseDownEvent, _, cx| {
                            this.graph_node_menu(
                                &rel,
                                f32::from(event.position.x),
                                f32::from(event.position.y),
                            );
                            cx.notify();
                        }
                    }),
                )
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                    let was_drag = matches!(
                        this.data.graph_state.drag,
                        Some(GraphDrag::Node { moved: true, .. })
                    );
                    if !was_drag {
                        let mods = event.modifiers();
                        this.open_note_click(&rel, mods.control || mods.platform);
                    }
                    cx.notify();
                }));
            if label_visible {
                el = el.child(
                    div()
                        .absolute()
                        .left(px(r - 60.))
                        .top(px(r * 2. + 3.))
                        .w(px(120.))
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(
                                    c(if is_hover { t.text } else { t.text_muted })
                                        .opacity(if faded { 0.25 } else { 1. }),
                                )
                                .child(node.title.clone()),
                        ),
                );
            }
            node_els.push(el.into_any_element());
        }

        let title = if st.local {
            format!(
                "局部图谱 · {} · 深度 {}",
                st.center
                    .as_deref()
                    .map(index::title_of)
                    .unwrap_or_default(),
                st.depth
            )
        } else {
            "图谱".to_string()
        };
        let mut root = div()
            .id("graph-view")
            .relative()
            .flex_1()
            .min_h(px(0.))
            .overflow_hidden()
            .bg(c(t.bg_primary))
            .cursor(CursorStyle::OpenHand)
            .child(edges_el)
            .children(node_els)
            // Header chip (title + counts).
            .child(
                div()
                    .absolute()
                    .left(px(14.))
                    .top(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(5.))
                    .rounded(px(7.))
                    .bg(c(t.bg_secondary).opacity(0.88))
                    .border_1()
                    .border_color(c(t.border))
                    .child(icon("graph", 14., c(t.accent)))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text))
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(c(t.text_faint))
                            .child(format!("{node_count} 节点 · {edge_count} 连线")),
                    ),
            )
            // Top-right controls.
            .child(
                div()
                    .absolute()
                    .right(px(12.))
                    .top(px(10.))
                    .flex()
                    .gap(px(4.))
                    .child(
                        icon_button(
                            &t,
                            "graph-filter-btn",
                            "filter",
                            st.panel == Some(GraphPanel::Filter),
                            "过滤",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.data.graph_state.panel =
                                if this.data.graph_state.panel == Some(GraphPanel::Filter) {
                                    None
                                } else {
                                    Some(GraphPanel::Filter)
                                };
                            cx.notify();
                        })),
                    )
                    .child(
                        icon_button(
                            &t,
                            "graph-settings-btn",
                            "sliders",
                            st.panel == Some(GraphPanel::Settings),
                            "图谱设置",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.data.graph_state.panel =
                                if this.data.graph_state.panel == Some(GraphPanel::Settings) {
                                    None
                                } else {
                                    Some(GraphPanel::Settings)
                                };
                            cx.notify();
                        })),
                    )
                    .child(
                        icon_button(&t, "graph-local-btn", "crosshair", st.local, "局部图谱")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.run_menu_action(MenuAction::GraphToggleLocal, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        icon_button(&t, "graph-reset-btn", "rotate-ccw", false, "重置视图")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.data.graph_state.reset_view();
                                cx.notify();
                            })),
                    ),
            )
            .when(node_count == 0, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(13.))
                        .text_color(c(t.text_faint))
                        .child("没有符合过滤条件的笔记"),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.set_focus(leaf_id);
                    if this.data.graph_state.drag.is_none() {
                        this.data.graph_state.drag = Some(GraphDrag::Pan {
                            start: (f32::from(event.position.x), f32::from(event.position.y)),
                            pan: this.data.graph_state.pan,
                        });
                    }
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    // Node right-clicks stop here too; node handler
                    // runs first (child), bg menu only when no hover.
                    if this.data.graph_state.hover.is_none() {
                        this.graph_bg_menu(
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                        );
                    }
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let mx = f32::from(event.position.x) - origin.0;
                let my = f32::from(event.position.y) - origin.1;
                match this.data.graph_state.drag.clone() {
                    Some(GraphDrag::Pan { start, pan }) => {
                        this.data.graph_state.pan = (
                            pan.0 + f32::from(event.position.x) - start.0,
                            pan.1 + f32::from(event.position.y) - start.1,
                        );
                        cx.notify();
                    }
                    Some(GraphDrag::Node { idx, .. }) => {
                        let (wx, wy) = this.graph_to_world(mx, my);
                        if let Some(n) = this.data.graph_state.view.nodes.get_mut(idx) {
                            n.x = wx;
                            n.y = wy;
                            n.vx = 0.;
                            n.vy = 0.;
                        }
                        this.data.graph_state.drag = Some(GraphDrag::Node { idx, moved: true });
                        this.data.graph_state.settled = false;
                        this.ensure_graph_ticker(cx);
                        cx.notify();
                    }
                    None => {
                        // Hover hit-test (nearest within radius+6).
                        let mut best: Option<(usize, f32)> = None;
                        for (i, n) in this.data.graph_state.view.nodes.iter().enumerate() {
                            let (sx, sy) = this.graph_to_screen(n.x, n.y);
                            let d = ((sx - mx).powi(2) + (sy - my).powi(2)).sqrt();
                            let r = graph::radius_for_degree(n.degree)
                                * this.data.graph_state.node_scale
                                * this.data.graph_state.zoom.clamp(0.55, 1.6)
                                + 6.;
                            if d <= r && best.map(|(_, bd)| d < bd).unwrap_or(true) {
                                best = Some((i, d));
                            }
                        }
                        let new_hover = best.map(|(i, _)| i);
                        if new_hover != this.data.graph_state.hover {
                            this.data.graph_state.hover = new_hover;
                            cx.notify();
                        }
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseUpEvent, _, cx| {
                    if let Some(GraphDrag::Node { idx, .. }) = this.data.graph_state.drag.take() {
                        if let Some(n) = this.data.graph_state.view.nodes.get_mut(idx) {
                            n.pinned = false;
                        }
                    } else {
                        this.data.graph_state.drag = None;
                    }
                    cx.notify();
                }),
            )
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                let delta = match event.delta {
                    ScrollDelta::Pixels(p) => f32::from(p.y),
                    ScrollDelta::Lines(p) => p.y * 24.,
                };
                if delta == 0. {
                    return;
                }
                let mx = f32::from(event.position.x) - origin.0;
                let my = f32::from(event.position.y) - origin.1;
                let (wx, wy) = this.graph_to_world(mx, my);
                let factor = (-delta * 0.0016).exp();
                let st = &mut this.data.graph_state;
                st.zoom = (st.zoom * factor).clamp(0.12, 4.5);
                // Keep the world point under the cursor fixed.
                st.pan = (
                    mx - st.viewport.0 / 2. - wx * st.zoom,
                    my - st.viewport.1 / 2. - wy * st.zoom,
                );
                cx.notify();
            }));
        if let Some(panel_el) = panel {
            root = root.child(panel_el);
        }
        let _ = (zoom, pan);
        root
    }
}

impl AppView {
    fn graph_toggle_row(
        &self,
        id: &'static str,
        label: &str,
        on: bool,
        cx: &mut Context<Self>,
        f: fn(&mut GraphState),
    ) -> Stateful<Div> {
        let t = self.theme();
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(8.))
            .py(px(4.))
            .cursor_pointer()
            .child(
                div()
                    .w(px(34.))
                    .h(px(19.))
                    .flex_none()
                    .rounded_full()
                    .bg(c(if on { t.accent_deep } else { t.bg_active }))
                    .flex()
                    .items_center()
                    .when(on, |d| d.justify_end())
                    .px(px(2.))
                    .child(div().size(px(15.)).rounded_full().bg(c(0xffffff))),
            )
            .child(
                div()
                    .flex_1()
                    .text_size(px(12.))
                    .text_color(c(t.text))
                    .child(label.to_string()),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                f(&mut this.data.graph_state);
                this.data.graph_state.invalidate();
                let root = this.core.index.root.clone();
                this.data.graph_state.persist(&root);
                cx.notify();
            }))
    }

    fn graph_stepper_row(
        &self,
        id: &'static str,
        label: &str,
        value: String,
        cx: &mut Context<Self>,
        dec: fn(&mut GraphState),
        inc: fn(&mut GraphState),
    ) -> Div {
        let t = self.theme();
        let btn =
            |bid: String, name: &'static str, cx: &mut Context<Self>, f: fn(&mut GraphState)| {
                div()
                    .id(SharedString::from(bid))
                    .size(px(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .child(icon(name, 13., c(t.text_muted)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        f(&mut this.data.graph_state);
                        this.data.graph_state.invalidate();
                        let root = this.core.index.root.clone();
                        this.data.graph_state.persist(&root);
                        this.ensure_graph_ticker(cx);
                        cx.notify();
                    }))
            };
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .py(px(3.))
            .child(
                div()
                    .flex_1()
                    .text_size(px(12.))
                    .text_color(c(t.text))
                    .child(label.to_string()),
            )
            .child(btn(format!("{id}-dec"), "minus", cx, dec))
            .child(
                div()
                    .w(px(44.))
                    .flex()
                    .justify_center()
                    .text_size(px(12.))
                    .text_color(c(t.text_muted))
                    .child(value),
            )
            .child(btn(format!("{id}-inc"), "plus", cx, inc))
    }

    fn render_graph_panel(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = self.data.graph_state.panel?;
        let t = self.theme();
        let st = &self.data.graph_state;
        let mut body = div().flex().flex_col().gap(px(2.)).px(px(14.)).py(px(12.));
        match panel {
            GraphPanel::Filter => {
                let query = st.filter.query.clone();
                let focused = st.query_focused;
                body = body
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text_faint))
                            .child("过滤"),
                    )
                    .child(
                        div()
                            .id("graph-query")
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .mt(px(4.))
                            .mb(px(6.))
                            .px(px(8.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .bg(c(t.bg_primary))
                            .border_1()
                            .border_color(c(if focused { t.accent } else { t.border }))
                            .cursor_text()
                            .child(icon("search", 13., c(t.text_faint)))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(12.))
                                    .text_color(c(if query.is_empty() {
                                        t.text_faint
                                    } else {
                                        t.text
                                    }))
                                    .child(if query.is_empty() {
                                        "搜索笔记…".to_string()
                                    } else {
                                        query
                                    }),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.data.graph_state.query_focused = true;
                                cx.notify();
                            })),
                    );
                // Tag chips (top tags, click toggles).
                let active_tag = st.filter.tag.clone();
                let mut chips = div().flex().flex_wrap().gap(px(5.)).mb(px(6.));
                for (tag, count) in self.core.index.tag_counts().iter().take(10) {
                    let tag = tag.clone();
                    let active = active_tag.as_deref() == Some(tag.as_str());
                    chips = chips.child(
                        div()
                            .id(SharedString::from(format!("graph-tag-{tag}")))
                            .px(px(8.))
                            .py(px(2.))
                            .rounded_full()
                            .cursor_pointer()
                            .bg(c(if active { t.accent_deep } else { t.bg_active }))
                            .text_size(px(11.))
                            .text_color(c(if active { 0xffffff } else { t.text_muted }))
                            .child(format!("#{tag} {count}"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.data.graph_state.filter.tag =
                                    if this.data.graph_state.filter.tag.as_deref()
                                        == Some(tag.as_str())
                                    {
                                        None
                                    } else {
                                        Some(tag.clone())
                                    };
                                this.data.graph_state.invalidate();
                                let root = this.core.index.root.clone();
                                this.data.graph_state.persist(&root);
                                cx.notify();
                            })),
                    );
                }
                body = body
                    .child(chips)
                    .child(self.graph_toggle_row(
                        "graph-t-orphans",
                        "显示孤儿笔记",
                        st.filter.show_orphans,
                        cx,
                        |s| s.filter.show_orphans = !s.filter.show_orphans,
                    ))
                    .child(self.graph_toggle_row(
                        "graph-t-attach",
                        "显示附件",
                        st.filter.show_attachments,
                        cx,
                        |s| s.filter.show_attachments = !s.filter.show_attachments,
                    ))
                    .child(self.graph_toggle_row(
                        "graph-t-linked",
                        "仅已链接",
                        st.filter.only_linked,
                        cx,
                        |s| s.filter.only_linked = !s.filter.only_linked,
                    ));
                if st.local {
                    body = body.child(self.graph_stepper_row(
                        "graph-depth",
                        "局部深度",
                        format!("{}", st.depth),
                        cx,
                        |s| s.depth = s.depth.saturating_sub(1).max(1),
                        |s| s.depth = (s.depth + 1).min(5),
                    ));
                }
                // Color grouping cycle.
                let mode_label = match st.color_mode {
                    ColorMode::Folder => "按文件夹",
                    ColorMode::Tag => "按标签",
                    ColorMode::None => "无分组",
                };
                body = body.child(
                    div()
                        .id("graph-color-mode")
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .py(px(4.))
                        .cursor_pointer()
                        .child(icon("palette", 14., c(t.text_muted)))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.))
                                .text_color(c(t.text))
                                .child("颜色分组"),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(c(t.accent))
                                .child(mode_label),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.data.graph_state.color_mode =
                                match this.data.graph_state.color_mode {
                                    ColorMode::Folder => ColorMode::Tag,
                                    ColorMode::Tag => ColorMode::None,
                                    ColorMode::None => ColorMode::Folder,
                                };
                            let root = this.core.index.root.clone();
                            this.data.graph_state.persist(&root);
                            cx.notify();
                        })),
                );
                // Legend for current grouping.
                if st.color_mode != ColorMode::None {
                    let mut groups: Vec<String> = Vec::new();
                    for n in &st.view.nodes {
                        if let Some(g) = graph::color_group(n, st.color_mode) {
                            if !groups.contains(&g) {
                                groups.push(g);
                            }
                        }
                    }
                    groups.truncate(8);
                    let mut legend = div().flex().flex_col().gap(px(3.)).mt(px(4.));
                    for g in groups {
                        legend = legend.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .child(
                                    div()
                                        .size(px(9.))
                                        .rounded_full()
                                        .bg(c(graph::color_for_key(&g))),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(c(t.text_muted))
                                        .child(g),
                                ),
                        );
                    }
                    body = body.child(legend);
                }
            }
            GraphPanel::Settings => {
                body = body
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text_faint))
                            .child("显示与物理"),
                    )
                    .child(self.graph_stepper_row(
                        "graph-node-scale",
                        "节点大小",
                        format!("{:.1}", st.node_scale),
                        cx,
                        |s| s.node_scale = (s.node_scale - 0.1).max(0.4),
                        |s| s.node_scale = (s.node_scale + 0.1).min(2.5),
                    ))
                    .child(self.graph_stepper_row(
                        "graph-link-width",
                        "连线粗细",
                        format!("{:.1}", st.link_width),
                        cx,
                        |s| s.link_width = (s.link_width - 0.2).max(0.3),
                        |s| s.link_width = (s.link_width + 0.2).min(4.),
                    ))
                    .child(self.graph_stepper_row(
                        "graph-repulsion",
                        "斥力",
                        format!("{:.0}", st.params.repulsion / 100.),
                        cx,
                        |s| {
                            s.params.repulsion = (s.params.repulsion - 400.).max(200.);
                            s.settled = false;
                        },
                        |s| {
                            s.params.repulsion = (s.params.repulsion + 400.).min(12000.);
                            s.settled = false;
                        },
                    ))
                    .child(self.graph_stepper_row(
                        "graph-gravity",
                        "向心力",
                        format!("{:.2}", st.params.center_gravity),
                        cx,
                        |s| {
                            s.params.center_gravity = (s.params.center_gravity - 0.1).max(0.);
                            s.settled = false;
                        },
                        |s| {
                            s.params.center_gravity = (s.params.center_gravity + 0.1).min(2.);
                            s.settled = false;
                        },
                    ))
                    .child(self.graph_toggle_row(
                        "graph-t-animate",
                        "动画",
                        st.animate,
                        cx,
                        |s| {
                            s.animate = !s.animate;
                            s.settled = false;
                        },
                    ))
                    .child(self.graph_toggle_row(
                        "graph-t-labels",
                        "显示标签",
                        st.show_labels,
                        cx,
                        |s| s.show_labels = !s.show_labels,
                    ));
            }
        }
        Some(
            div()
                .absolute()
                .right(px(12.))
                .top(px(46.))
                .w(px(248.))
                .rounded(px(10.))
                .bg(c(t.modal_bg).opacity(0.97))
                .border_1()
                .border_color(c(t.modal_border))
                .shadow_lg()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }),
                )
                .child(body)
                .into_any_element(),
        )
    }
}

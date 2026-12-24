//! 图谱视图纯逻辑层（Graph view logic）：数据模型、过滤、局部图谱、
//! 力导向物理、分组配色。无 GPUI 依赖，全部可单测；UI 集成由
//! main.rs 负责（本文件不碰渲染与事件）。
//!
//! # UI 集成接口
//!
//! 1. 注册模块：main.rs 加 `mod graph;`（父 agent 集成时做）。
//! 2. 建图：从 `VaultIndex` 构造 `Vec<GraphNode>` + `Vec<GraphEdge>`
//!    （边用节点下标，`from`/`to` 方向只表示链接方向，物理与
//!    局部图谱都按无向处理；自环与越界边会被忽略）。节点可用
//!    [`GraphNode::new`] 构造（自动推导 `folder` / `is_attachment`），
//!    再填 `tags`；`degree` 可不填，过滤/子图会按边重算。
//! 3. 过滤/局部：[`apply_filter`] 或 [`local_subgraph`] 得到
//!    [`GraphView`]（节点已克隆、边已重映射去重、`degree` 已按
//!    视图内边重算，`kept` 是原图下标映射，`center` 为局部图谱
//!    中心在视图内的下标）。
//! 4. 布局：首次 [`seed_positions`]；过滤条件变化后对保留节点
//!    沿用旧坐标、只对新出现节点 [`seed_unplaced`]，避免整图跳动。
//!    坐标系：世界坐标，原点为图中心，y 向下（与屏幕一致），
//!    单位约等于 zoom=1 时的像素；UI 做 `screen = center + world * zoom + pan`。
//! 5. 物理：每帧调 [`step`]，`dt` 以「帧」为单位（60fps 一帧 = 1.0，
//!    即 `dt_ms / 16.667`，内部钳制到 `[0, 2.5]` 防卡顿后爆炸）。
//!    返回 [`StepStats`]，`stats.is_settled()` 为真即可停 tick 省电
//!    （大图自然收敛较慢，UI 也可做 alpha 冷却：随帧数把
//!    `damping` 调小或设帧数上限后停 tick，交互时再唤醒）；
//!    拖拽节点时 UI 直接写 `x/y` 并置 `pinned = true`（松手后按
//!    Obsidian 行为可保持 pinned 或解除），pinned 节点不被物理移动
//!    但仍对邻居施力。
//! 6. 绘制：颜色 [`node_color`]（`None` 时用 [`DEFAULT_NODE_COLOR`]
//!    或主题色），半径 [`radius_for_degree`]，悬停高亮邻居用
//!    [`adjacency`]。
//!
//! # 大图降级策略
//!
//! 斥力在 `n <= `[`EXACT_REPULSION_LIMIT`]（600）时精确 O(n²)；
//! 超过后改用空间网格近似：格宽 = [`REPULSION_CUTOFF`]，只计算
//! 相邻 3×3 格内、距离 < cutoff 的节点对，远场斥力截断（该距离
//! 外单对斥力已 < 默认参数的 ~5% 量级，全局结构由弹簧 + 中心
//! 引力维持）。遍历顺序固定（节点下标序 + 格偏移序），结果确定性
//! 不受 HashMap 迭代序影响。2000 节点合成图 step 耗时见测试
//! `perf_step_2000_nodes`（release 目标 < 50ms/帧，实测远低于此）。

// UI 集成前本模块的 pub API 尚未全部被 main.rs 引用。
#![allow(dead_code)]

use std::collections::{HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

/// 精确 O(n²) 斥力的节点数上限，超过走网格近似。
pub const EXACT_REPULSION_LIMIT: usize = 600;
/// 网格近似的斥力截断距离（世界单位），同时是网格格宽。
pub const REPULSION_CUTOFF: f32 = 240.0;
/// 无分组（或根目录/无标签）时的默认节点色，UI 也可换主题色。
pub const DEFAULT_NODE_COLOR: u32 = 0x8e_8e_a3;
/// `StepStats::is_settled` 的默认最大速度阈值（世界单位/帧）。
pub const SETTLED_MAX_SPEED: f32 = 0.05;

/// 单对斥力的加速度上限，防重叠节点被弹飞。
const MAX_PAIR_FORCE: f32 = 8.0;
/// 单条弹簧力的加速度上限：初始布局里长边很多，不封顶会把
/// 节点瞬间加速到速度钳制、整图炸开再慢慢收。
const MAX_SPRING_FORCE: f32 = 3.0;
/// 速度上限（世界单位/帧）。
const MAX_SPEED: f32 = 28.0;
/// 斥力软化项：`F = repulsion / (d² + SOFTENING)`，避免 d→0 发散。
const REPULSION_SOFTENING: f32 = 120.0;
/// 中心引力饱和尺度：`F = center_gravity * r / (r + GRAVITY_SOFTENING)`，
/// 大图半径大时引力不随 r 线性失控（见 ForceParams 文档）。
const GRAVITY_SOFTENING: f32 = 300.0;

// ---------------------------------------------------------------------------
// 数据模型
// ---------------------------------------------------------------------------

/// 图谱节点。`x/y/vx/vy` 是物理状态（世界坐标，见模块头），
/// 其余是元数据；`degree` 由 [`recompute_degrees`] / 视图构建维护。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphNode {
    /// Vault 相对路径，如 `知识库/双链与图谱.md`，全图唯一键。
    pub rel: String,
    /// 显示标题（通常为文件名去扩展名）。
    pub title: String,
    /// 所在文件夹相对路径，根目录为 `""`。
    pub folder: String,
    /// 标签（可带或不带 `#` 前缀，子标签用 `/` 分隔）。
    pub tags: Vec<String>,
    /// 度数（无向邻居数，自环不计）；视图内为视图内度数。
    pub degree: usize,
    /// 是否附件（图片/PDF 等非笔记文件）。
    pub is_attachment: bool,
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    /// 钉住：物理不移动它（拖拽/用户固定），但仍对邻居施力。
    pub pinned: bool,
}

impl GraphNode {
    /// 由 rel/title 构造，`folder` 与 `is_attachment` 自动推导
    /// （`.md` / `.base` / `.canvas` 与无扩展名视为笔记，其余为附件），
    /// 位置在原点（待 [`seed_positions`] / [`seed_unplaced`] 播种）。
    pub fn new(rel: impl Into<String>, title: impl Into<String>) -> Self {
        let rel = rel.into();
        let folder = folder_of(&rel).to_string();
        let is_attachment = match rel.rsplit_once('.') {
            Some((_, ext)) if !ext.contains('/') => {
                !matches!(ext.to_ascii_lowercase().as_str(), "md" | "base" | "canvas")
            }
            _ => false,
        };
        GraphNode {
            rel,
            title: title.into(),
            folder,
            tags: Vec::new(),
            degree: 0,
            is_attachment,
            x: 0.0,
            y: 0.0,
            vx: 0.0,
            vy: 0.0,
            pinned: false,
        }
    }
}

/// 图谱边，端点为节点下标。方向仅记录链接方向；物理、度数、
/// 局部图谱均按无向处理。自环与越界边在各函数中被忽略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GraphEdge {
    pub from: usize,
    pub to: usize,
}

/// 过滤/局部图谱的输出：一份可直接喂给 [`step`] 与绘制的自洽子图。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphView {
    /// 保留节点（克隆，`degree` 已按视图内边重算，坐标沿用原图）。
    pub nodes: Vec<GraphNode>,
    /// 重映射后的边（无向去重，保留首次出现的方向）。
    pub edges: Vec<GraphEdge>,
    /// `kept[i]` = 视图节点 i 在原图中的下标。
    pub kept: Vec<usize>,
    /// 局部图谱中心在视图内的下标（恒为 0）；全局过滤为 `None`。
    pub center: Option<usize>,
}

/// `rel` 的父文件夹（`a/b/c.md` → `a/b`，根目录 → `""`）。
pub fn folder_of(rel: &str) -> &str {
    match rel.trim_end_matches('/').rsplit_once('/') {
        Some((dir, _)) => dir,
        None => "",
    }
}

/// 按边计算每个节点的度数（无向、自环不计、越界边忽略、
/// 重复边只计一次邻居关系——按边计数前先去重无向对）。
pub fn compute_degrees(node_count: usize, edges: &[GraphEdge]) -> Vec<usize> {
    let mut degrees = vec![0usize; node_count];
    let mut seen: HashSet<(usize, usize)> = HashSet::new();
    for e in edges {
        if e.from >= node_count || e.to >= node_count || e.from == e.to {
            continue;
        }
        let key = (e.from.min(e.to), e.from.max(e.to));
        if seen.insert(key) {
            degrees[e.from] += 1;
            degrees[e.to] += 1;
        }
    }
    degrees
}

/// 把 [`compute_degrees`] 的结果写回节点。
pub fn recompute_degrees(nodes: &mut [GraphNode], edges: &[GraphEdge]) {
    let degrees = compute_degrees(nodes.len(), edges);
    for (node, degree) in nodes.iter_mut().zip(degrees) {
        node.degree = degree;
    }
}

/// 无向邻接表（去重、忽略自环/越界边，邻居按边出现顺序）。
/// UI 悬停高亮、局部图谱 BFS 共用。
pub fn adjacency(node_count: usize, edges: &[GraphEdge]) -> Vec<Vec<usize>> {
    let mut adj = vec![Vec::new(); node_count];
    for e in edges {
        if e.from >= node_count || e.to >= node_count || e.from == e.to {
            continue;
        }
        if !adj[e.from].contains(&e.to) {
            adj[e.from].push(e.to);
        }
        if !adj[e.to].contains(&e.from) {
            adj[e.to].push(e.from);
        }
    }
    adj
}

/// 由保留下标集组装 [`GraphView`]：克隆节点、重映射并去重边、
/// 重算视图内度数。`kept` 顺序即视图节点顺序。
fn build_view(
    nodes: &[GraphNode],
    edges: &[GraphEdge],
    kept: Vec<usize>,
    center: Option<usize>,
) -> GraphView {
    let remap: HashMap<usize, usize> = kept
        .iter()
        .enumerate()
        .map(|(new, &old)| (old, new))
        .collect();
    let mut seen: HashSet<(usize, usize)> = HashSet::new();
    let mut view_edges = Vec::new();
    for e in edges {
        if e.from == e.to {
            continue;
        }
        let (Some(&from), Some(&to)) = (remap.get(&e.from), remap.get(&e.to)) else {
            continue;
        };
        if seen.insert((from.min(to), from.max(to))) {
            view_edges.push(GraphEdge { from, to });
        }
    }
    let mut view_nodes: Vec<GraphNode> = kept.iter().map(|&i| nodes[i].clone()).collect();
    recompute_degrees(&mut view_nodes, &view_edges);
    GraphView {
        nodes: view_nodes,
        edges: view_edges,
        kept,
        center,
    }
}

// ---------------------------------------------------------------------------
// 过滤
// ---------------------------------------------------------------------------

/// 图谱过滤条件（对应 Obsidian 图谱的 Filters 面板）。
///
/// 语义细节：
/// - `query`：trim 后为空不过滤；否则大小写不敏感子串匹配
///   `title` 或 `rel`（Unicode 小写化，中文原样匹配）。
/// - `tag`：`None`/空不过滤；忽略前导 `#`，大小写不敏感；
///   节点标签等于它或为其子标签（`项目` 命中 `项目/外贸`，
///   不命中 `项目组`）即通过。
/// - `show_orphans = false`：隐藏全图度数为 0 的孤儿节点
///   （度数按传入的边现算，不信节点上可能过期的 `degree`）。
/// - `show_attachments = false`：隐藏附件节点。
/// - `only_linked = true`：只保留「与另一个通过上述过滤的节点
///   有边相连」的节点——比孤儿过滤更严：query 只命中单个节点时
///   它也会被去掉。适合「只看成簇部分」。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphFilter {
    pub query: String,
    pub tag: Option<String>,
    pub show_orphans: bool,
    pub show_attachments: bool,
    pub only_linked: bool,
}

impl Default for GraphFilter {
    /// Obsidian 默认：显示孤儿、隐藏附件、无搜索/标签过滤。
    fn default() -> Self {
        GraphFilter {
            query: String::new(),
            tag: None,
            show_orphans: true,
            show_attachments: false,
            only_linked: false,
        }
    }
}

/// 归一化标签：去空白、去前导 `#`、小写化。
fn normalize_tag(tag: &str) -> String {
    tag.trim().trim_start_matches('#').trim().to_lowercase()
}

/// 节点标签是否命中过滤标签（相等或子标签前缀，见 [`GraphFilter`]）。
fn tag_matches(node_tags: &[String], wanted: &str) -> bool {
    node_tags.iter().any(|t| {
        let t = normalize_tag(t);
        t == wanted
            || t.strip_prefix(wanted)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// 通过过滤的原图下标（升序，即原图顺序，布局连续性最好）。
pub fn kept_indices(nodes: &[GraphNode], edges: &[GraphEdge], filter: &GraphFilter) -> Vec<usize> {
    let degrees = compute_degrees(nodes.len(), edges);
    let query = filter.query.trim().to_lowercase();
    let wanted_tag = filter
        .tag
        .as_deref()
        .map(normalize_tag)
        .filter(|t| !t.is_empty());

    let mut pass: Vec<bool> = nodes
        .iter()
        .enumerate()
        .map(|(i, node)| {
            if node.is_attachment && !filter.show_attachments {
                return false;
            }
            if !filter.show_orphans && degrees[i] == 0 {
                return false;
            }
            if !query.is_empty()
                && !node.title.to_lowercase().contains(&query)
                && !node.rel.to_lowercase().contains(&query)
            {
                return false;
            }
            if let Some(tag) = &wanted_tag {
                if !tag_matches(&node.tags, tag) {
                    return false;
                }
            }
            true
        })
        .collect();

    if filter.only_linked {
        let mut linked = vec![false; nodes.len()];
        for e in edges {
            if e.from >= nodes.len() || e.to >= nodes.len() || e.from == e.to {
                continue;
            }
            if pass[e.from] && pass[e.to] {
                linked[e.from] = true;
                linked[e.to] = true;
            }
        }
        for (p, l) in pass.iter_mut().zip(linked) {
            *p = *p && l;
        }
    }

    pass.iter()
        .enumerate()
        .filter(|(_, &p)| p)
        .map(|(i, _)| i)
        .collect()
}

/// 应用过滤，返回自洽的 [`GraphView`]（见 [`kept_indices`] 的语义）。
pub fn apply_filter(nodes: &[GraphNode], edges: &[GraphEdge], filter: &GraphFilter) -> GraphView {
    build_view(nodes, edges, kept_indices(nodes, edges, filter), None)
}

// ---------------------------------------------------------------------------
// 局部图谱
// ---------------------------------------------------------------------------

/// 以 `center_rel` 为中心、深度 `depth` 的局部图谱（无向 BFS）。
///
/// `depth` 钳制到 `[0, 5]`（0 = 只有中心，UI 滑杆给 1–5）。
/// 中心不在图中返回 `None`。视图节点按 BFS 发现顺序排列，
/// 中心恒在下标 0（`view.center == Some(0)`）；同一深度的
/// 发现顺序由边顺序决定，结果确定。
pub fn local_subgraph(
    nodes: &[GraphNode],
    edges: &[GraphEdge],
    center_rel: &str,
    depth: usize,
) -> Option<GraphView> {
    let center = nodes.iter().position(|n| n.rel == center_rel)?;
    let depth = depth.min(5);
    let adj = adjacency(nodes.len(), edges);

    let mut dist = vec![usize::MAX; nodes.len()];
    let mut order = vec![center];
    let mut queue = VecDeque::from([center]);
    dist[center] = 0;
    while let Some(u) = queue.pop_front() {
        if dist[u] >= depth {
            continue;
        }
        for &v in &adj[u] {
            if dist[v] == usize::MAX {
                dist[v] = dist[u] + 1;
                order.push(v);
                queue.push_back(v);
            }
        }
    }
    Some(build_view(nodes, edges, order, Some(0)))
}

// ---------------------------------------------------------------------------
// 初始布局
// ---------------------------------------------------------------------------

/// FNV-1a + splitmix64 收尾：低位分布足够均匀，可直接取模/取小数。
fn hash64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3);
    }
    splitmix64(h)
}

fn splitmix64(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// 与节点数匹配的默认播种半径：面积随 n 线性增长、密度恒定，
/// 约每节点 64²π 的圆盘面积。
pub fn auto_radius(node_count: usize) -> f32 {
    (64.0 * (node_count as f32).sqrt()).clamp(140.0, 4200.0)
}

/// 单个节点的确定性播种位置：以 `rel` 哈希为种子在圆盘内均匀分布
/// （`r = radius·√u` 保证面积均匀）。同 rel 永远同位置，跨过滤/
/// 重启稳定；不同 rel 几乎不重叠，个别接近由斥力推开。
fn seeded_pos(rel: &str, radius: f32) -> (f32, f32) {
    let h1 = hash64(rel);
    let h2 = splitmix64(h1);
    // 取高 24 位映射到 [0, 1)，f32 精度内均匀。
    let u1 = (h1 >> 40) as f32 / (1u64 << 24) as f32;
    let u2 = (h2 >> 40) as f32 / (1u64 << 24) as f32;
    let angle = u1 * std::f32::consts::TAU;
    let r = radius * u2.sqrt();
    (r * angle.cos(), r * angle.sin())
}

fn effective_radius(radius: f32, node_count: usize) -> f32 {
    if radius.is_finite() && radius > 0.0 {
        radius
    } else {
        auto_radius(node_count)
    }
}

/// 全量播种：所有未 pinned 节点按 rel 哈希落入圆盘，速度清零。
/// `radius <= 0` 或非有限时用 [`auto_radius`]。pinned 节点不动。
pub fn seed_positions(nodes: &mut [GraphNode], radius: f32) {
    let radius = effective_radius(radius, nodes.len());
    for node in nodes.iter_mut() {
        if node.pinned {
            continue;
        }
        let (x, y) = seeded_pos(&node.rel, radius);
        node.x = x;
        node.y = y;
        node.vx = 0.0;
        node.vy = 0.0;
    }
}

/// 只播种「未放置」节点（坐标恰为原点且未 pinned），其余保留
/// 现有坐标/速度。过滤条件变化、增量加节点时用，避免整图跳动。
pub fn seed_unplaced(nodes: &mut [GraphNode], radius: f32) {
    let radius = effective_radius(radius, nodes.len());
    for node in nodes.iter_mut() {
        if node.pinned || node.x != 0.0 || node.y != 0.0 {
            continue;
        }
        let (x, y) = seeded_pos(&node.rel, radius);
        node.x = x;
        node.y = y;
        node.vx = 0.0;
        node.vy = 0.0;
    }
}

// ---------------------------------------------------------------------------
// 力导向物理
// ---------------------------------------------------------------------------

/// 力导向参数。力的单位是「加速度 = 世界单位/帧²」，`dt` 以帧计
/// （见模块头）。各力公式：
///
/// - 斥力（任意节点对）：`repulsion / (d² + 120)`，方向互斥，
///   单对钳制 ≤ 8。大图网格近似时 d ≥ [`REPULSION_CUTOFF`] 截断。
/// - 弹簧（边）：`spring_k · (d - spring_len)`，拉长则相吸、
///   压缩则相斥，钳制 ≤ 3（防长边初期猛拽）。
/// - 中心引力：`center_gravity · r / (r + 300)` 指向原点，
///   饱和式——小图把孤儿拉回视野，大图不因半径大而塌缩成团。
/// - 阻尼：每帧速度乘 `damping^dt`。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ForceParams {
    pub repulsion: f32,
    pub spring_k: f32,
    pub spring_len: f32,
    pub center_gravity: f32,
    pub damping: f32,
}

impl Default for ForceParams {
    fn default() -> Self {
        ForceParams {
            repulsion: 2600.0,
            spring_k: 0.028,
            spring_len: 92.0,
            center_gravity: 0.55,
            damping: 0.72,
        }
    }
}

/// 一帧物理后的运动统计，供 UI 判断是否收敛停 tick。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StepStats {
    /// 平均动能 `mean(½v²)`。
    pub energy: f32,
    /// 最大节点速度（世界单位/帧）。
    pub max_speed: f32,
    /// 平均节点速度。
    pub mean_speed: f32,
}

impl StepStats {
    /// 最大速度低于 [`SETTLED_MAX_SPEED`] 视为静止。
    pub fn is_settled(&self) -> bool {
        self.max_speed < SETTLED_MAX_SPEED
    }
}

/// 参数消毒：非有限回退默认值，负值钳到 0（spring_len 至少 1，
/// damping 钳到 [0, 1]），保证 UI 滑杆传任何值都不爆炸。
fn sanitized(params: &ForceParams) -> ForceParams {
    let d = ForceParams::default();
    let sane = |v: f32, fallback: f32| if v.is_finite() { v } else { fallback };
    ForceParams {
        repulsion: sane(params.repulsion, d.repulsion).max(0.0),
        spring_k: sane(params.spring_k, d.spring_k).max(0.0),
        spring_len: sane(params.spring_len, d.spring_len).max(1.0),
        center_gravity: sane(params.center_gravity, d.center_gravity).max(0.0),
        damping: sane(params.damping, d.damping).clamp(0.0, 1.0),
    }
}

/// 一对节点的斥力，累加到 `forces[i]` / `forces[j]`（等大反向）。
/// 重合（d≈0）时用下标哈希定方向，保证确定性地分开。
fn apply_repulsion(
    nodes: &[GraphNode],
    forces: &mut [(f32, f32)],
    i: usize,
    j: usize,
    repulsion: f32,
) {
    let dx = nodes[i].x - nodes[j].x;
    let dy = nodes[i].y - nodes[j].y;
    let d2 = dx * dx + dy * dy;
    let (ux, uy, d2) = if d2 < 1e-6 {
        let angle = (splitmix64((i as u64) << 32 | j as u64) >> 40) as f32 / (1u64 << 24) as f32
            * std::f32::consts::TAU;
        (angle.cos(), angle.sin(), 0.0)
    } else {
        let d = d2.sqrt();
        (dx / d, dy / d, d2)
    };
    let mag = (repulsion / (d2 + REPULSION_SOFTENING)).min(MAX_PAIR_FORCE);
    forces[i].0 += ux * mag;
    forces[i].1 += uy * mag;
    forces[j].0 -= ux * mag;
    forces[j].1 -= uy * mag;
}

/// 推进一帧力导向模拟（半隐式欧拉：先更新速度再更新位置）。
///
/// - `dt` 以帧为单位，钳制 `[0, 2.5]`；`dt = 0` 不移动，
///   只返回当前速度统计。
/// - pinned 节点速度清零、不移动，但仍对邻居施加斥力/弹簧力。
/// - 非有限坐标/速度会被修复（坐标按 rel 重新播种、速度清零），
///   输出坐标恒有限。
/// - n > [`EXACT_REPULSION_LIMIT`] 时斥力走网格近似（见模块头）。
pub fn step(
    nodes: &mut [GraphNode],
    edges: &[GraphEdge],
    params: &ForceParams,
    dt: f32,
) -> StepStats {
    let params = sanitized(params);
    let dt = if dt.is_finite() {
        dt.clamp(0.0, 2.5)
    } else {
        0.0
    };
    let n = nodes.len();

    // 消毒：坏坐标重新播种，坏速度清零。
    let radius = auto_radius(n);
    for node in nodes.iter_mut() {
        if !node.x.is_finite() || !node.y.is_finite() {
            let (x, y) = seeded_pos(&node.rel, radius);
            node.x = x;
            node.y = y;
        }
        if !node.vx.is_finite() {
            node.vx = 0.0;
        }
        if !node.vy.is_finite() {
            node.vy = 0.0;
        }
    }

    if dt > 0.0 && n > 0 {
        let mut forces = vec![(0.0f32, 0.0f32); n];

        // 斥力：小图精确 O(n²)，大图网格近似（只算 3×3 邻格内
        // 且距离 < cutoff 的对；按 i 升序、格偏移固定序遍历，
        // 每对只算一次，结果与 HashMap 迭代序无关）。
        if n <= EXACT_REPULSION_LIMIT {
            for i in 0..n {
                for j in (i + 1)..n {
                    apply_repulsion(nodes, &mut forces, i, j, params.repulsion);
                }
            }
        } else {
            let cell = REPULSION_CUTOFF;
            let cutoff2 = cell * cell;
            let mut grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
            for (i, node) in nodes.iter().enumerate() {
                let key = (
                    (node.x / cell).floor() as i32,
                    (node.y / cell).floor() as i32,
                );
                grid.entry(key).or_default().push(i);
            }
            for i in 0..n {
                let cx = (nodes[i].x / cell).floor() as i32;
                let cy = (nodes[i].y / cell).floor() as i32;
                for ox in -1..=1 {
                    for oy in -1..=1 {
                        let Some(bucket) = grid.get(&(cx + ox, cy + oy)) else {
                            continue;
                        };
                        for &j in bucket {
                            if j <= i {
                                continue;
                            }
                            let dx = nodes[i].x - nodes[j].x;
                            let dy = nodes[i].y - nodes[j].y;
                            if dx * dx + dy * dy < cutoff2 {
                                apply_repulsion(nodes, &mut forces, i, j, params.repulsion);
                            }
                        }
                    }
                }
            }
        }

        // 弹簧：沿边，拉长相吸、压缩相斥。
        for e in edges {
            if e.from >= n || e.to >= n || e.from == e.to {
                continue;
            }
            let (a, b) = (e.from, e.to);
            let dx = nodes[b].x - nodes[a].x;
            let dy = nodes[b].y - nodes[a].y;
            let d2 = dx * dx + dy * dy;
            let (ux, uy, d) = if d2 < 1e-6 {
                let angle = (splitmix64((a as u64) << 32 | b as u64) >> 40) as f32
                    / (1u64 << 24) as f32
                    * std::f32::consts::TAU;
                (angle.cos(), angle.sin(), 0.0)
            } else {
                let d = d2.sqrt();
                (dx / d, dy / d, d)
            };
            let mag = (params.spring_k * (d - params.spring_len))
                .clamp(-MAX_SPRING_FORCE, MAX_SPRING_FORCE);
            forces[a].0 += ux * mag;
            forces[a].1 += uy * mag;
            forces[b].0 -= ux * mag;
            forces[b].1 -= uy * mag;
        }

        // 中心引力（饱和式）+ 积分。
        let damping = params.damping.powf(dt);
        for (node, &(fx, fy)) in nodes.iter_mut().zip(forces.iter()) {
            if node.pinned {
                node.vx = 0.0;
                node.vy = 0.0;
                continue;
            }
            let r = (node.x * node.x + node.y * node.y).sqrt();
            let (gx, gy) = if r > 1e-6 {
                let mag = params.center_gravity * r / (r + GRAVITY_SOFTENING);
                (-node.x / r * mag, -node.y / r * mag)
            } else {
                (0.0, 0.0)
            };
            node.vx = (node.vx + (fx + gx) * dt) * damping;
            node.vy = (node.vy + (fy + gy) * dt) * damping;
            let speed = (node.vx * node.vx + node.vy * node.vy).sqrt();
            if speed > MAX_SPEED {
                node.vx *= MAX_SPEED / speed;
                node.vy *= MAX_SPEED / speed;
            }
            node.x += node.vx * dt;
            node.y += node.vy * dt;
        }
    }

    let mut max_speed = 0.0f32;
    let mut speed_sum = 0.0f32;
    let mut energy_sum = 0.0f32;
    for node in nodes.iter() {
        let speed = (node.vx * node.vx + node.vy * node.vy).sqrt();
        max_speed = max_speed.max(speed);
        speed_sum += speed;
        energy_sum += 0.5 * speed * speed;
    }
    let denom = n.max(1) as f32;
    StepStats {
        energy: energy_sum / denom,
        max_speed,
        mean_speed: speed_sum / denom,
    }
}

// ---------------------------------------------------------------------------
// 分组配色
// ---------------------------------------------------------------------------

/// 分组配色模式（对应 Obsidian 图谱的 Groups）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ColorMode {
    #[default]
    None,
    Folder,
    Tag,
}

/// 和谐色板（10 色，色相均匀分布、中高明度，深浅主题下都可读）。
/// 同组键哈希取模选色，跨重启/过滤稳定。
pub const PALETTE: [u32; 10] = [
    0x7c_6c_f0, // 紫
    0x4a_90_d9, // 蓝
    0x35_b5_c4, // 青
    0x3f_b8_8f, // 青绿
    0x6f_c2_5e, // 绿
    0xc9_b4_58, // 黄（压暗保浅色主题可读）
    0xe0_8a_4e, // 橙
    0xdd_6a_5b, // 红
    0xd9_6a_a0, // 粉
    0xa8_6a_d9, // 紫红
];

/// 节点的分组键：`Folder` 用完整文件夹路径（`folder` 为空时从
/// `rel` 推导，根目录返回 `None`）；`Tag` 用第一个标签
/// （去 `#`，保留原大小写供图例显示）；`None` 模式恒 `None`。
pub fn color_group(node: &GraphNode, mode: ColorMode) -> Option<String> {
    match mode {
        ColorMode::None => None,
        ColorMode::Folder => {
            let folder = if node.folder.trim_matches('/').is_empty() {
                folder_of(&node.rel)
            } else {
                node.folder.trim_matches('/')
            };
            if folder.is_empty() {
                None
            } else {
                Some(folder.to_string())
            }
        }
        ColorMode::Tag => node
            .tags
            .iter()
            .map(|t| t.trim().trim_start_matches('#').trim())
            .find(|t| !t.is_empty())
            .map(|t| t.to_string()),
    }
}

/// 分组键 → 色板颜色（哈希取模；大小写不敏感，同键恒同色）。
pub fn color_for_key(key: &str) -> u32 {
    PALETTE[(hash64(&key.to_lowercase()) % PALETTE.len() as u64) as usize]
}

/// 节点分组色；无分组返回 `None`，UI 回退 [`DEFAULT_NODE_COLOR`]。
pub fn node_color(node: &GraphNode, mode: ColorMode) -> Option<u32> {
    color_group(node, mode).map(|key| color_for_key(&key))
}

/// 节点绘制半径（世界单位）：随度数平方根增长并封顶，
/// 枢纽节点明显更大但不遮挡邻居。
pub fn radius_for_degree(degree: usize) -> f32 {
    (3.2 + 1.7 * (degree as f32).sqrt()).min(13.0)
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn node(rel: &str, tags: &[&str]) -> GraphNode {
        let title = rel
            .rsplit('/')
            .next()
            .unwrap_or(rel)
            .trim_end_matches(".md");
        let mut n = GraphNode::new(rel, title);
        n.tags = tags.iter().map(|t| t.to_string()).collect();
        n
    }

    /// a—b—c 链 + 孤儿 d + 附件 img（连在 a 上）。
    fn sample() -> (Vec<GraphNode>, Vec<GraphEdge>) {
        let nodes = vec![
            node("项目/Alpha.md", &["项目/外贸", "重要"]),
            node("项目/beta.md", &["项目"]),
            node("知识库/Gamma.md", &["阅读"]),
            node("孤儿.md", &[]),
            node("附件/pic.png", &[]),
        ];
        let edges = vec![
            GraphEdge { from: 0, to: 1 },
            GraphEdge { from: 1, to: 2 },
            GraphEdge { from: 0, to: 4 },
        ];
        (nodes, edges)
    }

    fn rels(view: &GraphView) -> Vec<&str> {
        view.nodes.iter().map(|n| n.rel.as_str()).collect()
    }

    #[test]
    fn new_derives_folder_and_attachment() {
        let n = GraphNode::new("a/b/c.md", "c");
        assert_eq!(n.folder, "a/b");
        assert!(!n.is_attachment);
        assert!(GraphNode::new("附件/x.PNG", "x").is_attachment);
        assert!(!GraphNode::new("根.md", "根").is_attachment);
        assert_eq!(GraphNode::new("根.md", "根").folder, "");
        assert!(!GraphNode::new("无扩展名", "无扩展名").is_attachment);
    }

    #[test]
    fn filter_default_hides_attachments_keeps_orphans() {
        let (nodes, edges) = sample();
        let view = apply_filter(&nodes, &edges, &GraphFilter::default());
        assert_eq!(
            rels(&view),
            [
                "项目/Alpha.md",
                "项目/beta.md",
                "知识库/Gamma.md",
                "孤儿.md"
            ]
        );
        assert_eq!(view.kept, [0, 1, 2, 3]);
        assert_eq!(view.edges.len(), 2);
        // 视图内度数重算：Alpha 连 beta（附件被过滤，不计）。
        assert_eq!(view.nodes[0].degree, 1);
        assert_eq!(view.nodes[1].degree, 2);
        assert_eq!(view.nodes[3].degree, 0);
    }

    #[test]
    fn filter_query_case_insensitive_title_and_rel() {
        let (nodes, edges) = sample();
        let f = GraphFilter {
            query: "ALPHA".into(),
            ..Default::default()
        };
        assert_eq!(rels(&apply_filter(&nodes, &edges, &f)), ["项目/Alpha.md"]);
        // rel 子串（文件夹名）也命中。
        let f = GraphFilter {
            query: "知识库".into(),
            ..Default::default()
        };
        assert_eq!(rels(&apply_filter(&nodes, &edges, &f)), ["知识库/Gamma.md"]);
        // 空白 query 不过滤。
        let f = GraphFilter {
            query: "  ".into(),
            ..Default::default()
        };
        assert_eq!(apply_filter(&nodes, &edges, &f).nodes.len(), 4);
    }

    #[test]
    fn filter_tag_matches_subtags_not_prefix_words() {
        let (nodes, edges) = sample();
        // "项目" 命中 "项目/外贸" 与 "项目"；带 # 与大小写不敏感。
        let f = GraphFilter {
            tag: Some("#项目".into()),
            ..Default::default()
        };
        assert_eq!(
            rels(&apply_filter(&nodes, &edges, &f)),
            ["项目/Alpha.md", "项目/beta.md"]
        );
        let f = GraphFilter {
            tag: Some("项目/外贸".into()),
            ..Default::default()
        };
        assert_eq!(rels(&apply_filter(&nodes, &edges, &f)), ["项目/Alpha.md"]);
        // "项" 不是标签段前缀，不命中。
        let f = GraphFilter {
            tag: Some("项".into()),
            ..Default::default()
        };
        assert!(apply_filter(&nodes, &edges, &f).nodes.is_empty());
    }

    #[test]
    fn filter_orphans_and_attachments_toggles() {
        let (nodes, edges) = sample();
        let f = GraphFilter {
            show_orphans: false,
            ..Default::default()
        };
        assert_eq!(rels(&apply_filter(&nodes, &edges, &f)).len(), 3);
        let f = GraphFilter {
            show_attachments: true,
            ..Default::default()
        };
        assert_eq!(apply_filter(&nodes, &edges, &f).nodes.len(), 5);
    }

    #[test]
    fn filter_only_linked_requires_visible_neighbor() {
        let (nodes, edges) = sample();
        // 全图 only_linked：孤儿去掉，附件默认隐藏后 Alpha 仍连 beta。
        let f = GraphFilter {
            only_linked: true,
            ..Default::default()
        };
        assert_eq!(rels(&apply_filter(&nodes, &edges, &f)).len(), 3);
        // query 只命中 Alpha：它在全图有度数（show_orphans 不拦），
        // 但可见邻居为空，only_linked 把它也去掉——与孤儿过滤的区别。
        let f = GraphFilter {
            query: "alpha".into(),
            only_linked: true,
            ..Default::default()
        };
        assert!(apply_filter(&nodes, &edges, &f).nodes.is_empty());
        let f = GraphFilter {
            query: "alpha".into(),
            show_orphans: false,
            ..Default::default()
        };
        assert_eq!(apply_filter(&nodes, &edges, &f).nodes.len(), 1);
    }

    #[test]
    fn degrees_ignore_self_loops_duplicates_and_oob() {
        let edges = vec![
            GraphEdge { from: 0, to: 0 },
            GraphEdge { from: 0, to: 1 },
            GraphEdge { from: 1, to: 0 },
            GraphEdge { from: 0, to: 99 },
        ];
        assert_eq!(compute_degrees(2, &edges), [1, 1]);
    }

    #[test]
    fn local_subgraph_depths_and_undirected() {
        // 链 0—1—2—3—4，边方向故意反着写，验证无向 BFS。
        let nodes: Vec<_> = (0..5).map(|i| node(&format!("n{i}.md"), &[])).collect();
        let edges: Vec<_> = (0..4).map(|i| GraphEdge { from: i + 1, to: i }).collect();

        let v = local_subgraph(&nodes, &edges, "n2.md", 1).unwrap();
        assert_eq!(v.center, Some(0));
        assert_eq!(v.nodes[0].rel, "n2.md");
        assert_eq!(v.nodes.len(), 3);
        assert_eq!(v.edges.len(), 2);

        let v = local_subgraph(&nodes, &edges, "n2.md", 2).unwrap();
        assert_eq!(v.nodes.len(), 5);
        assert_eq!(v.edges.len(), 4);
        // kept 与重映射一致：视图边端点 rel 应是原图相邻对。
        for e in &v.edges {
            let a: usize = v.nodes[e.from].rel[1..2].parse().unwrap();
            let b: usize = v.nodes[e.to].rel[1..2].parse().unwrap();
            assert_eq!(a.abs_diff(b), 1);
        }

        // depth 0 只有中心；depth > 5 钳制；中心不存在返回 None。
        assert_eq!(
            local_subgraph(&nodes, &edges, "n2.md", 0)
                .unwrap()
                .nodes
                .len(),
            1
        );
        assert_eq!(
            local_subgraph(&nodes, &edges, "n0.md", 99)
                .unwrap()
                .nodes
                .len(),
            5
        );
        assert!(local_subgraph(&nodes, &edges, "不存在.md", 2).is_none());
    }

    #[test]
    fn seed_layout_deterministic_and_spread() {
        let mut a: Vec<_> = (0..50).map(|i| node(&format!("f/n{i}.md"), &[])).collect();
        let mut b = a.clone();
        seed_positions(&mut a, 0.0);
        seed_positions(&mut b, 0.0);
        for (x, y) in a.iter().zip(&b) {
            assert_eq!((x.x, x.y), (y.x, y.y));
            assert!(x.x.hypot(x.y) <= auto_radius(50) + 0.01);
        }
        // 不全重叠：50 个位置互不相同。
        let unique: HashSet<(u32, u32)> =
            a.iter().map(|n| (n.x.to_bits(), n.y.to_bits())).collect();
        assert_eq!(unique.len(), 50);
        // seed_unplaced 保留已有坐标，只补原点节点；pinned 不动。
        a[0].x = 123.0;
        a[0].y = 45.0;
        a[1].x = 0.0;
        a[1].y = 0.0;
        a[2].pinned = true;
        a[2].x = 0.0;
        a[2].y = 0.0;
        seed_unplaced(&mut a, 0.0);
        assert_eq!((a[0].x, a[0].y), (123.0, 45.0));
        assert!(a[1].x != 0.0 || a[1].y != 0.0);
        assert_eq!((a[2].x, a[2].y), (0.0, 0.0));
    }

    /// 环 + 弦的合成图，节点数可调。
    fn synthetic(n: usize) -> (Vec<GraphNode>, Vec<GraphEdge>) {
        let nodes: Vec<_> = (0..n)
            .map(|i| node(&format!("folder{}/note{i}.md", i % 40), &[]))
            .collect();
        let mut edges = Vec::new();
        for i in 0..n {
            for step in [1usize, 7, 31] {
                let j = (i + step) % n;
                if i < j {
                    edges.push(GraphEdge { from: i, to: j });
                }
            }
        }
        (nodes, edges)
    }

    #[test]
    fn physics_converges_and_stays_finite() {
        let (mut nodes, edges) = synthetic(60);
        seed_positions(&mut nodes, 0.0);
        let params = ForceParams::default();

        let mut early_speed = 0.0;
        let mut peak_speed = 0.0f32;
        let mut stats = step(&mut nodes, &edges, &params, 1.0);
        for frame in 0..400 {
            stats = step(&mut nodes, &edges, &params, 1.0);
            peak_speed = peak_speed.max(stats.mean_speed);
            if (10..30).contains(&frame) {
                early_speed += stats.mean_speed / 20.0;
            }
        }
        // 收敛：末速度远低于早期与峰值，坐标有限且不塌缩成一点。
        assert!(
            stats.mean_speed < early_speed * 0.5,
            "early={early_speed} late={}",
            stats.mean_speed
        );
        assert!(stats.mean_speed < peak_speed * 0.34);
        assert!(stats.max_speed < 2.0, "max_speed={}", stats.max_speed);
        assert!(nodes.iter().all(|n| n.x.is_finite() && n.y.is_finite()));
        let (mut min_x, mut max_x, mut min_y, mut max_y) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        for n in &nodes {
            min_x = min_x.min(n.x);
            max_x = max_x.max(n.x);
            min_y = min_y.min(n.y);
            max_y = max_y.max(n.y);
        }
        assert!(
            max_x - min_x > 150.0 && max_y - min_y > 150.0,
            "bbox {}x{}",
            max_x - min_x,
            max_y - min_y
        );
        // 不重叠爆炸：平均最近邻距离保持可读间距。
        let mut nn_sum = 0.0;
        for (i, a) in nodes.iter().enumerate() {
            let mut best = f32::MAX;
            for (j, b) in nodes.iter().enumerate() {
                if i != j {
                    best = best.min((a.x - b.x).hypot(a.y - b.y));
                }
            }
            nn_sum += best;
        }
        assert!(
            nn_sum / nodes.len() as f32 > 10.0,
            "avg nearest = {}",
            nn_sum / nodes.len() as f32
        );
    }

    #[test]
    fn physics_pinned_immobile_and_coincident_separate() {
        let params = ForceParams::default();
        // pinned 节点纹丝不动，邻居被推开。
        let mut nodes = vec![node("a.md", &[]), node("b.md", &[])];
        nodes[0].pinned = true;
        nodes[0].x = 10.0;
        nodes[1].x = 14.0;
        let edges = vec![GraphEdge { from: 0, to: 1 }];
        for _ in 0..30 {
            step(&mut nodes, &edges, &params, 1.0);
        }
        assert_eq!((nodes[0].x, nodes[0].y), (10.0, 0.0));
        assert!(nodes[1].x > 30.0, "neighbor x = {}", nodes[1].x);

        // 10 个节点完全重合、无边：斥力确定性地把它们分开。
        let mut nodes: Vec<_> = (0..10).map(|i| node(&format!("c{i}.md"), &[])).collect();
        for n in &mut nodes {
            n.x = 5.0;
            n.y = 5.0;
        }
        for _ in 0..80 {
            step(&mut nodes, &[], &params, 1.0);
        }
        assert!(nodes.iter().all(|n| n.x.is_finite() && n.y.is_finite()));
        let spread = nodes
            .iter()
            .map(|n| (n.x - 5.0).hypot(n.y - 5.0))
            .fold(0.0f32, f32::max);
        assert!(spread > 20.0, "spread = {spread}");
    }

    #[test]
    fn physics_dt_zero_and_nan_sanitized() {
        let params = ForceParams::default();
        let mut nodes = vec![node("a.md", &[]), node("b.md", &[])];
        nodes[0].x = f32::NAN;
        nodes[1].x = 50.0;
        nodes[1].vx = f32::INFINITY;
        let stats = step(&mut nodes, &[], &params, 0.0);
        assert!(nodes.iter().all(|n| n.x.is_finite() && n.y.is_finite()));
        assert_eq!(nodes[1].x, 50.0); // dt=0 不移动
        assert!(stats.max_speed.is_finite());
        // 坏参数不爆炸。
        let bad = ForceParams {
            repulsion: f32::NAN,
            damping: 99.0,
            ..params
        };
        for _ in 0..10 {
            step(&mut nodes, &[], &bad, f32::NAN);
        }
        assert!(nodes.iter().all(|n| n.x.is_finite() && n.y.is_finite()));
    }

    #[test]
    fn color_grouping_deterministic() {
        let a = node("项目/子/Alpha.md", &["#外贸", "重要"]);
        let b = node("项目/子/beta.md", &["阅读"]);
        let root = node("根.md", &[]);
        // 同文件夹同色、重复调用恒定、大小写不敏感。
        assert_eq!(
            color_group(&a, ColorMode::Folder).as_deref(),
            Some("项目/子")
        );
        assert_eq!(
            node_color(&a, ColorMode::Folder),
            node_color(&b, ColorMode::Folder)
        );
        assert_eq!(color_for_key("Docs"), color_for_key("docs"));
        assert!(PALETTE.contains(&node_color(&a, ColorMode::Folder).unwrap()));
        // 根目录/无标签/None 模式无分组色。
        assert_eq!(node_color(&root, ColorMode::Folder), None);
        assert_eq!(node_color(&root, ColorMode::Tag), None);
        assert_eq!(node_color(&a, ColorMode::None), None);
        // 标签模式取第一个标签并去 #。
        assert_eq!(color_group(&a, ColorMode::Tag).as_deref(), Some("外贸"));
        // folder 字段为空时从 rel 推导。
        let mut c = node("知识库/x.md", &[]);
        c.folder.clear();
        assert_eq!(
            color_group(&c, ColorMode::Folder).as_deref(),
            Some("知识库")
        );
        // 半径随度数单调、封顶。
        assert!(radius_for_degree(0) < radius_for_degree(9));
        assert_eq!(radius_for_degree(10_000), 13.0);
    }

    /// 2000 节点合成图 step 耗时：release 目标 < 50ms/帧，
    /// debug 放宽到 250ms。网格近似路径（n > 600）。
    #[test]
    fn perf_step_2000_nodes() {
        let (mut nodes, edges) = synthetic(2000);
        seed_positions(&mut nodes, 0.0);
        let params = ForceParams::default();
        for _ in 0..3 {
            step(&mut nodes, &edges, &params, 1.0);
        }
        let frames = 20;
        let start = std::time::Instant::now();
        let mut stats = step(&mut nodes, &edges, &params, 1.0);
        for _ in 1..frames {
            stats = step(&mut nodes, &edges, &params, 1.0);
        }
        let avg_ms = start.elapsed().as_secs_f64() * 1000.0 / frames as f64;
        eprintln!(
            "graph step 2000 nodes / {} edges: {avg_ms:.3} ms/frame (max_speed {:.3})",
            edges.len(),
            stats.max_speed
        );
        assert!(nodes.iter().all(|n| n.x.is_finite() && n.y.is_finite()));
        let limit_ms = if cfg!(debug_assertions) { 250.0 } else { 50.0 };
        assert!(
            avg_ms < limit_ms,
            "avg {avg_ms:.3} ms/frame >= {limit_ms} ms"
        );
    }
}

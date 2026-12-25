//! Performance budgets (Winc 借鉴 P0: bench 预算进 gate).
//!
//! Repeatable, dependency-free micro-benchmarks for the four hot
//! paths the foundation audit flagged: editor frame build on a
//! 10k-line note, resident index build/search on 2000 notes, graph
//! physics step on 2000 nodes, and TSX transpilation of a large
//! plugin file. Each has a budget; `scripts/gate.sh` runs them via
//! the ignored `bench_budgets` test and goes red when a budget is
//! blown, printing which item and by how much.
//!
//! Budgets are deliberately loose (several × the measured value on
//! the dev VM, see docs/benchmarks.md): they exist to catch
//! order-of-magnitude regressions (lost virtualization, O(n²)
//! blowups), not to police 20% wobble on shared CI runners.
//! Debug and release budgets differ; the active profile is chosen
//! by `cfg!(debug_assertions)` so the same test gates both.

#[cfg(test)]
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct BenchResult {
    pub name: &'static str,
    pub detail: String,
    /// Best (min) observed time — min, not mean, so a noisy
    /// neighbour on a shared runner does not flake the gate.
    pub millis: f64,
    pub budget_ms: f64,
}

impl BenchResult {
    pub fn over_by_ms(&self) -> f64 {
        self.millis - self.budget_ms
    }
    pub fn passed(&self) -> bool {
        self.millis <= self.budget_ms
    }
}

/// Pure budget verdict, unit-tested without running the benches.
pub fn budget_failures(results: &[BenchResult]) -> Vec<String> {
    results
        .iter()
        .filter(|r| !r.passed())
        .map(|r| {
            format!(
                "{} 超预算：{:.1}ms > {:.1}ms（超 {:.1}ms，{:.1}×）",
                r.name,
                r.millis,
                r.budget_ms,
                r.over_by_ms(),
                r.millis / r.budget_ms
            )
        })
        .collect()
}

/// (debug, release) budget in ms per benchmark. Measured baselines
/// and rationale: docs/benchmarks.md.
#[cfg(test)]
fn budget(name: &str) -> f64 {
    let (debug, release) = match name {
        // 10k-line Chinese note: geometry estimate + visible window
        // + inline parse of the visible lines (one frame build).
        "frame_build_10k" => (100.0, 40.0),
        // Resident index build over 2000 notes on disk.
        "index_build_2000" => (1500.0, 800.0),
        // One full-text search over the 2000-note index.
        "index_search_2000" => (30.0, 15.0),
        // One force-layout step, 2000 nodes / ~6000 edges.
        "graph_step_2000" => (50.0, 25.0),
        // Transpile a ~150KB TSX plugin source.
        "tsx_transpile_large" => (2500.0, 1000.0),
        // VirtualList sync for 1000 chat rows: key diff + content
        // hash + visible window (one plugin re-render).
        "virtual_list_1000" => (30.0, 10.0),
        // Rollup over 2000 notes (1000 projects x 1 task each):
        // full compute via CellCache + one incremental invalidation.
        "base_rollup_2000" => (80.0, 40.0),
        _ => (f64::INFINITY, f64::INFINITY),
    };
    if cfg!(debug_assertions) {
        debug
    } else {
        release
    }
}

#[cfg(test)]
fn best_of(runs: usize, mut f: impl FnMut()) -> f64 {
    let mut best = Duration::MAX;
    for _ in 0..runs {
        let start = Instant::now();
        f();
        best = best.min(start.elapsed());
    }
    best.as_secs_f64() * 1000.0
}

#[cfg(test)]
fn result(name: &'static str, detail: String, millis: f64) -> BenchResult {
    BenchResult {
        name,
        detail,
        millis,
        budget_ms: budget(name),
    }
}

/// Synthetic 10k-line Chinese note (~1.5MB), same shape as the
/// rendering-trio measurement.
#[cfg(test)]
fn long_note() -> String {
    let mut text = String::with_capacity(1_600_000);
    for i in 0..10_000 {
        if i % 50 == 0 {
            text.push_str(&format!("## 第 {} 节 性能基准\n\n", i / 50));
        } else {
            text.push_str(&format!(
                "第 {i} 行：这是一段中文笔记内容，包含 **加粗** 与 [[双链目标]]，用来模拟真实写作。\n"
            ));
        }
    }
    text
}

/// One editor frame build, headless: line geometry estimate for the
/// whole document (the cached part), visible-window selection, and
/// inline parsing of the visible lines only. This mirrors what
/// render_editor does per frame after virtualization; GPUI
/// layout/paint is not included (see docs/benchmarks.md).
#[cfg(test)]
fn bench_frame_build() -> BenchResult {
    let text = long_note();
    let lines: Vec<&str> = text.lines().collect();
    let millis = best_of(10, || {
        // Geometry estimate: CJK = 1em, latin ≈ 0.52em, 15px font,
        // 720px measure — same model as the offscreen estimate.
        let mut items: Vec<(f32, f32)> = Vec::with_capacity(lines.len());
        let mut y = 0f32;
        for line in &lines {
            let width: f32 = line
                .chars()
                .map(|c| if (c as u32) > 0x2e7f { 15.0 } else { 7.8 })
                .sum();
            let rows = (width / 720.0).ceil().max(1.0);
            let h = rows * 24.0;
            items.push((y, h));
            y += h;
        }
        let range = crate::rendering::visible_range(&items, y / 2.0, 800.0, 800.0);
        let mut spans = 0usize;
        for line in &lines[range] {
            spans += crate::markdown::parse_inline(line).len();
        }
        std::hint::black_box(spans);
    });
    result(
        "frame_build_10k",
        format!("{} 行中文笔记单帧构建", lines.len()),
        millis,
    )
}

#[cfg(test)]
fn bench_index() -> Vec<BenchResult> {
    let dir = std::env::temp_dir().join(format!("obnote-bench-index-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("bench temp dir");
    for i in 0..2000 {
        let body = format!(
            "---\ntags: [基准, 主题{}]\n---\n# 笔记 {i}\n\n这是第 {i} 篇笔记，讨论插件系统与性能优化，链接 [[笔记 {}]]。\n正文重复填充以接近真实笔记长度。{}\n",
            i % 20,
            (i + 1) % 2000,
            "本地优先、文件即真相。".repeat(10)
        );
        std::fs::write(dir.join(format!("笔记{i}.md")), body).expect("bench note");
    }
    let build_ms = best_of(2, || {
        let index = crate::index::VaultIndex::build(&dir);
        std::hint::black_box(index.len());
    });
    let index = crate::index::VaultIndex::build(&dir);
    let search_ms = best_of(20, || {
        let hits = index.search("插件系统 性能", 50);
        std::hint::black_box(hits.len());
    });
    let _ = std::fs::remove_dir_all(&dir);
    vec![
        result("index_build_2000", "2000 篇笔记索引构建".into(), build_ms),
        result("index_search_2000", "2000 篇索引全文搜索".into(), search_ms),
    ]
}

#[cfg(test)]
fn bench_graph() -> BenchResult {
    let mut nodes: Vec<crate::graph::GraphNode> = (0..2000)
        .map(|i| crate::graph::GraphNode::new(format!("笔记{i}.md"), format!("笔记 {i}")))
        .collect();
    let mut edges = Vec::new();
    for i in 0..2000usize {
        for step in [1usize, 7, 31] {
            edges.push(crate::graph::GraphEdge {
                from: i,
                to: (i + step) % 2000,
            });
        }
    }
    let radius = crate::graph::auto_radius(nodes.len());
    crate::graph::seed_positions(&mut nodes, radius);
    let params = crate::graph::ForceParams::default();
    for _ in 0..3 {
        crate::graph::step(&mut nodes, &edges, &params, 1.0);
    }
    let millis = best_of(20, || {
        let stats = crate::graph::step(&mut nodes, &edges, &params, 1.0);
        std::hint::black_box(stats.energy);
    });
    result(
        "graph_step_2000",
        format!("2000 节点 / {} 边单步", edges.len()),
        millis,
    )
}

#[cfg(test)]
fn bench_tsx() -> BenchResult {
    // ~150KB of component-heavy TSX, the shape AI generation emits.
    let mut source =
        String::from("import { useState, View, Text, Button, Card } from \"obnote\";\n");
    for i in 0..600 {
        source.push_str(&format!(
            "function Panel{i}(props: {{ title: string; count: number }}) {{\n  const [open, setOpen] = useState(false);\n  return (<Card><Text>{{props.title}} 共 {{props.count}} 项</Text><Button onClick={{() => setOpen(!open)}}>{{open ? \"收起\" : \"展开\"}}</Button></Card>);\n}}\n"
        ));
    }
    source.push_str("obnote.views.register(\"main\", () => <View><Panel0 title=\"基准\" count={1} /></View>);\n");
    let kb = source.len() / 1024;
    let millis = best_of(3, || {
        let out = crate::tsx_transpile::transpile(&source, "main.tsx").expect("bench tsx");
        std::hint::black_box(out.len());
    });
    result("tsx_transpile_large", format!("{kb}KB TSX 转译"), millis)
}

/// One VirtualList re-render sync over a 1000-message session:
/// key extraction + diff, per-row content hash (streaming tail
/// changed), and the visible-window bound. GPUI element build
/// for the ~25 visible rows is not included; the point is the
/// O(n) bookkeeping stays far below a frame even at 1000 rows.
#[cfg(test)]
fn bench_virtual_list() -> BenchResult {
    let children: Vec<serde_json::Value> = (0..1000)
        .map(|i| {
            serde_json::json!({
                "type": "column", "key": format!("m{i}"),
                "children": [{
                    "type": "markdown",
                    "text": format!("## 回答 {i}\n\n这是第 {i} 条消息，包含 **加粗**、列表与引用，模拟真实聊天内容长度。\n\n- 要点一\n- 要点二"),
                }],
            })
        })
        .collect();
    let old_keys: Vec<String> = (0..1000).map(|i| format!("m{i}")).collect();
    let old_hashes: Vec<u64> = children
        .iter()
        .map(crate::schema_virtual::child_hash)
        .collect();
    let millis = best_of(20, || {
        let keys: Vec<String> = children
            .iter()
            .map(|c| c["key"].as_str().unwrap().to_string())
            .collect();
        let splice = crate::schema_virtual::diff_keys(&old_keys, &keys);
        let hashes: Vec<u64> = children
            .iter()
            .map(crate::schema_virtual::child_hash)
            .collect();
        let changed = crate::schema_virtual::changed_indices(&old_hashes, &hashes);
        let items: Vec<(f32, f32)> = (0..1000).map(|i| (i as f32 * 96., 96.)).collect();
        let window = crate::rendering::visible_range(&items, 48_000., 800., 400.);
        std::hint::black_box((splice, changed.len(), window.len()));
    });
    result(
        "virtual_list_1000",
        "1000 条聊天消息 VirtualList 单帧同步（diff+hash+窗口）".into(),
        millis,
    )
}

/// .base relation+rollup over 2000 notes: 1000 projects each
/// rollup-ing one task's done/hours. Measures full-table compute
/// through CellCache plus incremental invalidation after one task
/// changes (only the affected project row recomputes).
#[cfg(test)]
fn bench_base_rollup() -> BenchResult {
    use crate::base::{self, NoteData};
    use crate::properties::PropValue;
    use std::collections::BTreeMap;
    let def = base::parse_base(
        "formulas:\n  完成率: rollup(\"任务\", \"done\", \"checked\")\n  总工时: rollup(\"任务\", \"hours\", \"sum\")\nproperties:\n  任务:\n    relation: 任务\nviews:\n  - type: table\n",
    )
    .unwrap();
    let mut notes: Vec<NoteData> = Vec::new();
    for i in 0..1000 {
        let mut props = BTreeMap::new();
        props.insert("done".to_string(), PropValue::Bool(i % 2 == 0));
        props.insert("hours".to_string(), PropValue::Number(2.0));
        notes.push(NoteData {
            rel_path: format!("任务/T{i}.md"),
            title: format!("T{i}"),
            folder: "任务".into(),
            tags: Vec::new(),
            props,
            links: Vec::new(),
            mtime: None,
            ctime: None,
            size: 0,
        });
        let mut props = BTreeMap::new();
        props.insert(
            "任务".to_string(),
            PropValue::List(vec![format!("[[任务/T{i}]]")]),
        );
        notes.push(NoteData {
            rel_path: format!("项目/P{i}.md"),
            title: format!("P{i}"),
            folder: "项目".into(),
            tags: Vec::new(),
            props,
            links: Vec::new(),
            mtime: None,
            ctime: None,
            size: 0,
        });
    }
    let millis = best_of(5, || {
        let mut cache = base::CellCache::new();
        let mut total = 0.0;
        for n in &notes {
            if let PropValue::Number(v) = cache.get(&def, n, "formula.总工时", &notes) {
                total += v;
            }
        }
        // One task changes: invalidate + recompute affected only.
        cache.invalidate(&notes, &["任务/T7.md".to_string()]);
        for n in &notes {
            if let PropValue::Number(v) = cache.get(&def, n, "formula.总工时", &notes) {
                total += v;
            }
        }
        std::hint::black_box(total);
    });
    result(
        "base_rollup_2000",
        "2000 笔记 rollup 全表计算 + 单任务增量失效重算".into(),
        millis,
    )
}

#[cfg(test)]
pub fn run_all() -> Vec<BenchResult> {
    let mut results = vec![bench_frame_build()];
    results.extend(bench_index());
    results.push(bench_graph());
    results.push(bench_tsx());
    results.push(bench_virtual_list());
    results.push(bench_base_rollup());
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_verdict_reports_overage() {
        let results = vec![
            BenchResult {
                name: "ok",
                detail: String::new(),
                millis: 10.0,
                budget_ms: 20.0,
            },
            BenchResult {
                name: "slow",
                detail: String::new(),
                millis: 45.0,
                budget_ms: 20.0,
            },
        ];
        let failures = budget_failures(&results);
        assert_eq!(failures.len(), 1);
        assert!(failures[0].contains("slow"), "{}", failures[0]);
        assert!(failures[0].contains("超 25.0ms"), "{}", failures[0]);
        assert!(budget_failures(&results[..1]).is_empty());
    }

    /// The gate bench: `cargo test bench_budgets -- --ignored
    /// --nocapture`. Ignored in the normal suite so `cargo test`
    /// stays fast; scripts/gate.sh runs it explicitly.
    #[test]
    #[ignore = "performance budget gate; run via scripts/gate.sh"]
    fn bench_budgets() {
        let profile = if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        };
        let results = run_all();
        println!("\n== ObNote bench budgets ({profile}) ==");
        for r in &results {
            println!(
                "  {:<20} {:>9.1}ms / 预算 {:>7.1}ms  {}  {}",
                r.name,
                r.millis,
                r.budget_ms,
                if r.passed() { "✓" } else { "✗ 超预算" },
                r.detail
            );
        }
        let failures = budget_failures(&results);
        assert!(
            failures.is_empty(),
            "性能预算超限（{profile}）：\n{}",
            failures.join("\n")
        );
    }
}

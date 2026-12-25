# 性能基准与预算（bench 进 gate）

借鉴 Winc（GPL-3.0，只借思想：性能预算做成门禁）的纪律：
六条热路径有可重复基准 + 预算阈值，超预算 `scripts/gate.sh`
变红并打印哪项超多少。2026-12-24 落地。

## 怎么跑

```bash
scripts/gate.sh                 # fmt + build + test + bench 预算
scripts/gate.sh --skip-bench    # 跳过 bench（赶时间时）
cargo test bench_budgets -- --ignored --nocapture          # 只跑 bench（debug 预算）
cargo test --release bench_budgets -- --ignored --nocapture # release 预算
```

CI（`.github/workflows/ci.yml`，ubuntu job）debug + release
两套预算都跑；mac/windows 只跑测试（runner 性能差异大，
预算只在单一平台钉住，避免误报淹没真回归）。

## 基准与预算

实现在 `src/bench.rs`，无新依赖；每项取多次运行的**最小值**
（共享 runner 噪声只会让单次变慢，取 min 抗抖动）。预算约为
本机实测的 4–7 倍——目的是抓数量级回归（虚拟化丢失、
O(n²) 爆炸），不是管 20% 的波动。

| 基准 | 场景 | 本机实测 debug | debug 预算 | release 预算 |
|---|---|---|---|---|
| `frame_build_10k` | 10200 行中文笔记单帧构建（几何估算+可见窗口+可见行内联解析，不含 GPUI layout/paint） | 13.6ms | 100ms | 40ms |
| `index_build_2000` | 2000 篇笔记常驻索引构建 | 188.6ms | 1500ms | 800ms |
| `index_search_2000` | 2000 篇索引全文搜索 | 2.0ms | 30ms | 15ms |
| `graph_step_2000` | 图谱 2000 节点/6000 边力导向单步 | 8.6ms | 50ms | 25ms |
| `tsx_transpile_large` | 150KB TSX 插件源码转译 | 505ms | 2500ms | 1000ms |
| `virtual_list_1000` | 1000 条聊天消息 VirtualList 单帧同步（key diff+行内容 hash+可见窗口，不含 GPUI 元素构建；实测每帧只建 6–11 行） | 1.6ms | 30ms | 10ms |
| `base_rollup_2000` | 2000 笔记（1000 项目×1 任务）rollup 全表计算 + 单任务增量失效重算（CellCache+Resolver） | 29.0ms | 80ms | 40ms |

实测环境：开发 VM（Linux x86_64，debug 构建），2026-12-24。
release 实测未在本机跑（冷构建约 12 分钟），release 预算按
debug 实测与既有 release 数据（如图谱步进 release 2.3ms）
留足余量设定；CI 首次 release bench 若误报，调预算并在此
记录，不要删基准。

## 维护规矩

- 改了热路径（渲染/索引/图谱/转译）就看一眼 bench 输出，
  数字变化写进提交说明。
- 预算只能因「实测基线变了」调整，并更新上表；不许为了
  让 gate 变绿而无理由放宽。
- 新增热路径时加基准：合成数据、min-of-N、预算 ≥4× 实测。

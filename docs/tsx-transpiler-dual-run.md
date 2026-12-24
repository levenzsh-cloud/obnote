# TSX 转译器 vs oxc 50 样本双跑（2026-12-24）

样本：`tests/fixtures/tsx-samples/` 50 个真实风格 TSX（hooks/JSX
嵌套与兄弟节点/泛型大小写/嵌套三元/可选链/解构/模板字符串/
async/class/条件类型/重载/抽象类/参数属性等，含 enum/namespace/
装饰器 3 个明确不支持样本）。每样本导出 `result`。

工具：自研转译器直接调用；oxc 用独立项目
`scripts/oxc-bench/`（oxc 0.164.0 钉死，不进主依赖/release，
JSX classic `__h`/`__Fragment`、目标 ES2020）；语义对比
`scripts/tsx-dual-run.mjs`（node 执行两边输出，同一宿主桩，
await 后 JSON 深比较）。

## 结果

| 指标 | 自研 | oxc 0.164.0 |
|---|---|---|
| 转译成功 | 47/50 | 50/50 |
| 失败样本 | enum/namespace/装饰器（明确不支持，中文报错带行列） | 无 |
| 语义等价 | 45/45 可比样本一致 | 2 样本输出带 `@oxc-project/runtime` 裸导入无法直接执行（class 字段/私有字段 ES2020 降级 helper） |
| 耗时（50 样本一轮） | 约 1.0ms（最优轮） | 约 0.30ms（逐样本中位和） |
| 体积/依赖 | 0 新增（约 3.2k 行自研代码） | 独立二进制 3.9MiB、107 个依赖 crate、冷构建约 3.5 分钟（本机 VM） |

双跑过程抓到并已修复自研转译器 5 个真 bug（均有回归测试）：
JSX 元素后紧跟第二个 JSX/嵌套三元分支不转译（词法分析穿过
JSX 时 `</Tag>` 斜杠被当正则吞掉后续代码）、三元冒号被误判为
返回类型注解剥除、小写单名 call 泛型不剥、参数属性
（`constructor(private x)`）不赋值、重载/抽象方法签名残留导致
JS 语法错误。另补 `catch (e: any)` 注解剥除。

## 推荐：继续自研，oxc 样本作回归 oracle

- 成功率差距只剩 3 个**明确不支持**的语法（enum/namespace/
  装饰器），且是可读报错而非静默误剥；插件作者绕开成本低
  （SDK 已写明替代写法）。
- 换 oxc 的真实集成成本不止体积（并入增量估计 2–4MB，
  约 +5–9%）：oxc 无通用 ESM→CJS 变换（我们的
  `__require`/`__exports` 模块层仍要自维护）、ES2020 降级
  helper 是裸导入（要么抬目标版本到 QuickJS 原生支持的
  ES2022+，要么自备 runtime）、107 个 crate 进供应链与
  cargo-deny 面、冷构建 +3.5 分钟量级。
- 耗时差距（约 3 倍）对插件加载场景无感：50 个文件一轮
  1ms vs 0.3ms。
- 长尾风险的对冲方式：50 样本固化为回归测试
  （`fixture_samples_transpile`），新长尾语法先加样本再修；
  若将来出现样本外高频误剥或要支持 enum/装饰器，再重估
  换 oxc（届时目标版本与 helper 策略一并定）。

复现：

```bash
cargo run --release --manifest-path scripts/oxc-bench/Cargo.toml -- \
  tests/fixtures/tsx-samples /tmp/oxc-out
# 自研输出由 fixture 测试覆盖；语义对比需自研输出目录：
node scripts/tsx-dual-run.mjs <self-out-dir> /tmp/oxc-out
```

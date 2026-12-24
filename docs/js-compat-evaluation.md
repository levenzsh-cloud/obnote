# JS 社区插件兼容评估

> 状态：**只评估，未实现，未排期**。本文供决策：ObNote 是否、以及以什么
> 形态兼容 Obsidian 社区插件（JS/TS 编写、跑在 Electron 渲染进程里的
> `main.js`）。文中体积/工作量数字均为**量级估算**，标注「估算」处
> 落地前必须实测，不可当作承诺。
>
> **注（2026-12-24）**：本文写于三轨并存期。此后 TSX 成为唯一公开
> 插件轨道，WASM 已移除、声明式退出公开面（内部兼容）；文中
> 「声明式 + WASM 两条原生路线」等表述为历史语境，结论（完整 JS
> 兼容不可行、TSX 为原生替代）不变。

## 结论先行

1. **完整兼容不可行，也不应承诺。** Obsidian 插件 API 的重心不是数据
   接口，而是 DOM：插件直接构建/操作 DOM、挂载 CodeMirror 6 扩展、
   用 Electron/Node 能力。ObNote 是 GPUI 原生渲染、声明式 Schema UI，
   没有 DOM、没有 CM6。这部分不是「补几个 API」能解决的，是渲染模型
   根本不同。
2. **子集兼容可行且有价值**：只依赖数据面 API（Vault/Workspace 事件、
   MetadataCache、命令/状态栏/通知、设置存取）且 UI 需求简单的插件，
   可以用一个 JS 引擎 + shim 层跑起来，UI 降级映射到声明式 Schema。
   这类插件占生态的比例未知（估算：以命令/数据处理为主的插件是
   少数但绝对数量不少），需抽样实测后再定投入。
3. **建议路径**：先把声明式 + WASM 两条原生路线做扎实（已落地），
   JS 兼容作为其后的可选层，定位为「迁移便利」而非生态承诺；
   引擎选型倾向 rquickjs（QuickJS），先做一周量级的 spike 验证
   shim 覆盖率再决策（估算）。

## Obsidian 社区插件 API 面

插件入口是一个继承 `Plugin` 的类，宿主实例化后调 `onload()`，
插件在其中注册一切贡献点。API 大致分五层，兼容难度递增：

### 1. 插件骨架（易）

- `Plugin` 基类：`onload/onunload`、`addCommand`、`addRibbonIcon`、
  `addStatusBarItem`、`addSettingTab`、`registerView`、
  `registerMarkdownCodeBlockProcessor`、`registerEvent`、
  `loadData/saveData`（插件私有 JSON，对应 ObNote `storage.get/set`）。
- `Notice` 通知、`Modal`、`Setting` 设置项构建器。
- 这层与 ObNote 的 manifest `contributes` + Schema UI 大体同构，
  shim 可把注册调用翻译成 ObNote 注册表条目。

### 2. 数据面（中）

- `Vault`：文件增删改查、`read/modify/create`、`getMarkdownFiles`、
  文件事件（create/modify/delete/rename）。
- `Workspace`：活动文件/叶子（leaf）管理、打开文件、布局事件、
  `getActiveViewOfType(MarkdownView)`。
- `MetadataCache`：frontmatter、标签、链接解析（`getFileCache`、
  `resolvedLinks`）、`getFirstLinkpathDest`。
- `Editor`：光标、选区、行级读写、`replaceSelection` 等
  （Obsidian 对 CM6 的一层抽象）。
- ObNote 的 host API（`vault.*`、`data.*`、`editor.*`）覆盖了其中
  相当一部分，但形状不同：Obsidian 是同步对象图 + 事件订阅，
  ObNote 是 JSON 请求/响应。shim 需要维护一份文件对象缓存并把
  宿主事件翻译过去；`MetadataCache` 的链接图等需要宿主补齐数据面
  （索引里已有，可暴露）。

### 3. DOM 构建（难——最大障碍）

- 插件用 `createEl/createDiv/createSpan`（Obsidian 扩展的 DOM API）、
  原生 DOM 操作、CSS 类与内联样式构建视图、弹窗、设置页、状态栏；
  视图是 `ItemView` 子类，拿到 `containerEl` 后自由填充。
- 大量插件还直接依赖宿主的 DOM 结构与类名（改样式、注入按钮、
  MutationObserver 监听渲染结果）。
- **ObNote 没有 DOM。** GPUI 是原生 immediate-mode 渲染，插件 UI
  只能是声明式 Schema 树。DOM 树到 Schema 的自动翻译只对最规整的
  子集成立（标题/文本/按钮/输入框的简单堆叠），布局、样式、事件
  委托、动态增删节点都会丢真或直接失败。这一层决定了「装上就能跑」
  的插件比例上限。

### 4. 编辑器扩展（难）

- `registerEditorExtension` 挂 CodeMirror 6 扩展：ViewPlugin、
  StateField、Decoration、Widget、键位。ObNote 编辑器是自研 Rust
  内核（Live Preview 自行渲染），没有 CM6 运行时，扩展无处挂载。
  凡是做编辑器内渲染/装饰的插件（生态中占比不低，估算）一律不兼容，
  只能靠 ObNote 自己的代码块处理器/装饰贡献点重写。

### 5. Node/Electron 能力（不应兼容）

- 桌面端插件可 `require('fs'/'child_process'/'electron')`、用
  `requestUrl` 发网络请求、访问剪贴板与系统路径。ObNote 的安全模型
  是能力沙箱（WASM 无 WASI、声明式白名单、逐调用权限复检）；
  给 JS 插件 Node 能力等于放弃这套模型。这一层应明确永不提供，
  至多把 `requestUrl` 映射到未来的宿主代理 `network` 权限。

## JS 引擎选型对比

| 引擎 | 形态 | 体积增量（估算） | 沙箱 | 维护状态（印象，需复核） |
|---|---|---|---|---|
| **rquickjs**（QuickJS 绑定） | C 引擎 + Rust 绑定 | 引擎本体数百 KB 量级，含绑定后二进制增量约 1 MB 量级（估算） | 无文件/网络，宿主逐个注入函数；可设内存上限与中断回调（fuel 等价物需自建） | QuickJS 上游活跃度一般，rquickjs 绑定持续维护；语言覆盖接近 ES2020+，无 JIT |
| **boa** | 纯 Rust | 二进制增量数 MB 量级（估算） | 同上，纯 Rust 无 unsafe 引擎面（相对） | 活跃开发中，规范覆盖仍在补齐，性能明显弱于 QuickJS（估算：数倍量级） |
| **deno_core** | V8 + Deno 运行时骨架 | 数十 MB 量级（估算，含 V8 与快照） | 能力模型成熟，但要裁掉 Deno 的 Node 兼容层才符合我们的沙箱 | 上游强维护；构建链重（V8 预编译产物、平台矩阵） |
| **v8**（rusty_v8 直用） | V8 裸绑定 | 数十 MB 量级（估算） | 同上，隔离（Isolate）模型好 | 上游强维护；API 层要全自建，构建与分发成本最高 |

要点：

- **体积**：ObNote 是原生小体积应用，V8 系的数十 MB 增量（估算）
  与定位冲突；QuickJS/boa 的 MB 量级可接受。
- **性能**：插件 JS 多为事件驱动小逻辑，无 JIT 的解释器足够；
  重计算插件本就该走 WASM。
- **语言覆盖**：社区插件打包产物多为 esbuild 转译后的 CommonJS，
  目标语法保守，QuickJS/boa 均大概率够用；个别插件用了较新语法
  或 `Intl` 等宿主对象需逐个补 shim。
- **沙箱一致性**：无论选哪个，JS 层必须复用现有权限模型——
  shim 里的每个宿主函数都走与 WASM/声明式相同的逐调用复检，
  插件拿不到文件系统与网络直通。引擎本身不提供权限概念，
  这层是我们自己的责任。
- **中断/限额**：WASM 有 fuel；JS 需用引擎的中断回调做时间片
  上限、内存上限，超时停用插件，语义与现有 trap 隔离对齐。

倾向 **rquickjs**：体积小、覆盖够、绑定成熟。boa 的纯 Rust 洁癖
不值得用规范覆盖与性能去换；V8 系留给「决定全力兼容」时再议，
而本文结论是不全力兼容。

## 与现有路线的关系

ObNote 已有两条原生路线，JS 兼容是第三层，不应反客为主：

| 路线 | 定位 | 安全/可审查性 |
|---|---|---|
| 声明式（`plugin.json` DSL） | AI 生成、无代码插件；静态校验 + 权限最小化 + 沙箱试运行 | 最高：数据而非代码 |
| WASM | 正式第三方开发；任意语言、真沙箱、Schema UI | 高：能力面即 host API |
| JS shim（评估中） | 存量 Obsidian 插件迁移便利 | 中：代码在引擎沙箱内，但 API 面宽、shim 本身是攻击面 |

原则：新插件应写声明式或 WASM；JS 层只为「用户已有的插件能跑多少
算多少」，不为它扩展宿主能力面（尤其不引入 DOM/CM6/Node）。
manifest 形态可设 `kind: "js-compat"`，权限仍逐项审批——但 JS 插件
的实际调用无法静态分析，权限只能按 shim 暴露面整包申请，这是它
比声明式弱一档的根本原因，UI 上应明示。

## 建议路径（分阶段）

1. **阶段 0（现在）**：声明式 + WASM 路线继续；市场与签名先行
   （见 `docs/market-publishing.md`）。JS 兼容不排期。
2. **阶段 1（spike，估算一周量级）**：rquickjs 嵌入 + 最小 shim
   （Plugin 骨架、命令/通知/状态栏、`loadData/saveData`、
   Vault 读与事件、MetadataCache 基础查询），拿生态中若干个
   以数据/命令为主的知名插件实测：能加载、核心功能可用比例多少。
   用数据决定是否继续，而不是用感觉。
3. **阶段 2（若 spike 通过）**：补 `Editor` 基础操作、设置页
   `Setting` 构建器到 Schema 的映射、代码块处理器映射、
   简单 `ItemView` 的 DOM 子集翻译（规整堆叠布局），
   并在设置页明确标注「兼容模式」与已知降级。
4. **永不兼容项**（明确写进文档，避免用户预期错位）：
   - Node/Electron API（`fs`、`child_process`、`electron` 等）；
   - CodeMirror 6 扩展与编辑器装饰；
   - 依赖宿主 DOM 结构/类名的样式与注入类插件；
   - 需要任意 CSS 的主题类插件（主题走 ObNote 自己的主题系统）。

## 风险与待实测

- shim 覆盖率是未知数：阶段 1 spike 前不要对外承诺任何比例。
- 引擎版本与平台构建（尤其 macOS 签名/公证下嵌入 C 引擎）需验证。
- JS 插件的权限整包申请与现有「最小化」叙事冲突，审批 UI 需单独设计。
- 上游 API 演进：Obsidian API 无版本承诺，shim 是长期维护负担，
  投入前应确认有人愿意长期跟。

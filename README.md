# ObNote

纯 Rust + GPUI 的桌面笔记应用，界面框架与交互对齐 Obsidian（Ribbon / 双侧边栏 /
标签页工作区 / 状态栏 / 命令面板），数据是普通 Markdown 文件，Vault 就是一个文件夹。
在此之上是它自己的方向：**AI 原生 + 可完善的插件系统 + 数据库/本地资料管理**。

## 功能总览

- **编辑器**：真编辑器内核（光标/选区/撤销/剪贴板/列表续行/自动保存）、中文 IME、
  阅读 / Live Preview / 源码三模式、分屏工作区、Tab 拖拽与全套右键菜单
- **索引与同步**：常驻内存索引、文件监听对账（外部改动自动同步、冲突横幅、
  重命名更新双链）、全文搜索/反链/标签/图谱
- **数据层**：typed Properties（保守 YAML）、Bases 式 `.base` 数据库视图
  （表格/看板/卡片/日历/公式）、`.sqlite` 多维表（行即记录、真 SQL 表
  自描述文件，引擎移植自 Quiet/MIT，见 `docs/qbase.md`）、附件管理、CSV 导入
- **插件系统**：**TSX 是唯一公开插件轨道**（React 式组件+hooks，
  QuickJS 沙箱，零构建源码包）；经 GitHub / 市场注册表分发（类似
  Obsidian，源码可审计、安装前可读可 diff），同一注册表/能力权限
  审批/受限模式/逐调用复检；插件市场与 Ed25519 签名信任模型；
  WASM 轨道已移除（拒载并提示迁移 TSX），声明式为内部兼容轨道
  （已装保留运行，不再新装）；
  Host API 含宿主代理网络（域名白名单审批绑定）、剪贴板、事件订阅、定时任务、
  右键菜单/状态栏点击/Ribbon 右键/命令热键建议等贡献点
- **AI 原生**：AI 侧边栏 Ask/Edit/Agent（带引用 RAG、ChangeSet diff 审核）、
  行内 AI、AI 生成数据库视图；OpenAI 兼容 Provider + Ollama + Mock
- **MCP 双向**：MCP Server（typed intents，写操作待审核）+ MCP Client
  （外部工具进 Agent，逐次确认）
- **图谱**：全局/局部力导向图谱（自研物理、过滤/设置面板、按文件夹/标签
  分组着色、局部深度 1–5、Cmd/Ctrl+G 全局、Cmd/Ctrl+Shift+G 局部）
- **Canvas**：`.canvas` 白板（JSON Canvas 格式与 Obsidian 互通，text/file/
  link/group 卡片、贝塞尔连线、框选/连线端口/缩放手柄/颜色/撤销重做）
- **主题**：token 主题包（深/浅/暖纸/墨绿/极简蓝）、Snippets、
  Obsidian theme.css 变量子集导入

## 下载与构建

尚未正式发布（0.1.0 开发中，首发平台待定，见
[docs/release.md](docs/release.md)）。三端打包脚本已备好：
macOS `scripts/package-macos.sh --dmg`、Windows
`scripts/package-windows.ps1`、Linux `scripts/package-linux.sh --deb`。
从源码运行见下节。变更记录见 [CHANGELOG.md](CHANGELOG.md)。

## 回归门禁（推送前必跑）

```sh
scripts/gate.sh           # fmt --check + build(-D warnings) + cargo test
scripts/gate.sh --clippy  # 附带 clippy（存量警告清零前仅报告不拦截）
```

任一步红即停，修绿再推。CI（`.github/workflows/ci.yml`，三平台
fmt/build/test + cargo-deny）与 gate 同口径；workflow 文件因推送
通道无 workflow 权限，需在 GitHub 网页手动添加/更新（repo →
Add file → Create new file → 路径 `.github/workflows/ci.yml` →
粘贴本地同名文件内容 → Commit；`release.yml` 同理）。
`target/` 超 10G 时 gate 会提示安全清理（`cargo clean` 只删构建
产物）；可选装 sccache 并设 `RUSTC_WRAPPER=sccache` 加速。

## 技术栈

- Rust（stable，GPUI 不承诺 MSRV，跟踪最新 stable；本机验证 1.100.1）
- [GPUI](https://gpui.rs) `=0.3.0` + `gpui_platform =0.3.0`
  （features: `font-kit`, `x11`, `wayland`；macOS/Windows 由 gpui_platform 自动适配）
- 裸 GPUI 手写组件，未用 GPUI Kit / gpui-component：S0 要把布局与视觉令牌握在自己
  手里，且组件库 API 面尚在快速变化；后续若组件库能显著提升精致度再评估引入。
- 图标为自绘 SVG 描边图标（Lucide 风格几何），经 GPUI `svg()` 渲染并染色。

## 首次运行

```sh
# 1. 安装 Rust（https://rustup.rs），确保 cargo 在 PATH
# 2. Linux 还需系统库：libxcb / libwayland / fontconfig / Vulkan 或 GL 驱动
#    （Debian/Ubuntu: sudo apt install libxkbcommon-x11-dev libwayland-dev libfontconfig-dev）
git clone https://github.com/levenzsh-cloud/obnote.git
cd obnote
cargo run              # 打开最近 Vault；首次运行进启动器（新建/打开/示例）
cargo run -- /path/to/your/vault   # 打开自己的 Vault
cargo run -- --welcome             # 强制打开启动器
cargo test             # 单元测试（Vault 扫描 / Markdown 解析 / 插件注册表）
```

更新后重新运行：`git pull && cargo run`（依赖变化时 Cargo 会自动重编）。

### 5 分钟试 TSX 插件（任务看板）

1. 打开任意 Vault（启动器选「示例」即 `sample-vault/`，里面已有任务行）。
2. 设置 → 第三方插件 → 打开「信任此 Vault 的第三方插件」→「浏览市场」→
   「任务看板（TSX 示例）」→ 安装（安装不自动启用）。
3. 回第三方插件页启用「任务看板」，逐项批准 `vault:read` / `vault:write`。
4. `Cmd/Ctrl+Shift+T` 或 Ribbon 对勾图标打开看板：勾选任务即写回原笔记。
5. 改代码热更新：先在设置 → 第三方插件打开「开发者热重载」（默认关），
   再编辑 `<Vault>/.obnote/plugins/task-board/main.tsx` 保存即自动重载
   （改坏保留旧版并报错）；不开热重载则改完重新启用插件。
6. 写自己的插件：`obnote plugin scaffold acme.demo` 生成 TSX 骨架，
   `obnote plugin check/pack` 校验打包，经 GitHub / 市场注册表分发
   （外部 AI 工具可按 `docs/plugin-sdk.md` + `docs/obnote.d.ts` 写）。
   应用内 AI 生成数据库视图：Ribbon sparkles →「✦ 生成数据库视图」。

手动安装等价路径：`cp -r examples/plugins/task-board <Vault>/.obnote/plugins/`，
其余步骤同上。每日一句（`daily-quote`，网络权限演示）同样在内置市场目录里。

快捷键（macOS 用 Cmd，Windows/Linux 用 Ctrl）：`Ctrl/Cmd+P` 命令面板（toggle），
`Ctrl/Cmd+O` 快速切换（toggle），`Ctrl/Cmd+N` 新建笔记，`Ctrl/Cmd+T` 新建标签页，
`Ctrl/Cmd+W` 关闭标签页，`Ctrl/Cmd+Tab`/`Ctrl/Cmd+Shift+Tab` 切换标签页，
`Ctrl/Cmd+E` 切换阅读/编辑，`Ctrl/Cmd+G` 图谱，`Ctrl/Cmd+F` 文内查找，`Ctrl/Cmd+H` 查找替换，
`Ctrl/Cmd+Shift+F` 全局搜索，`Ctrl/Cmd+K` 插入链接，`Ctrl/Cmd+Enter` 切换任务状态，
`F2` 重命名，`Ctrl/Cmd+\` 切换左侧栏，`Ctrl/Cmd+,` 打开设置，
`Ctrl/Cmd+Alt+\` 向右分屏，`Ctrl/Cmd+Alt+-` 向下分屏，
`Ctrl/Cmd+Alt+W` 关闭当前分屏，`Ctrl/Cmd+Alt+←/→` 历史后退/前进，`Alt+E` 插入模板，
`Esc` 关闭最上层浮层（不退出编辑模式）。单击文件复用当前未锁定标签页，
中键新标签页打开，已打开则聚焦已有标签页；阅读/LP 中
链接单击跟随、`Ctrl/Cmd+单击`新标签页，任务复选框可直接勾选写回。
文件树：`Ctrl/Cmd+单击`多选切换、`Shift+单击`范围选，拖拽文件/文件夹
到目标文件夹移动（非法目标拒绝、链接引用同步更新），多选右键可批量
删除/移动到…；树聚焦时 `↑↓` 移动选中（`Shift+↑↓` 扩选）、`←→`
折叠/展开文件夹、`Enter` 打开（`Ctrl/Cmd+Enter` 新标签页）、`F2`
重命名、`Delete` 删除确认、`Esc` 把键盘还给编辑器。
阅读/实时预览/源码模式按标签页独立：分屏继承源标签页模式，新标签页
用设置默认模式，每标签页模式随工作区持久化、重启恢复。
编辑器：标题/列表折叠（行首箭头 hover 显示、折叠后显示「… N 行」，
阅读与实时预览生效，源码不折叠；状态存 `.obnote/folds.json` 不污染
正文）；多光标（`Ctrl/Cmd+单击`加光标、同步输入/删除/方向移动，
`Esc` 回单光标，状态栏显示光标数；链接上 `Ctrl/Cmd+单击`仍新标签
跟随，IME 组字降级主光标）；查找替换（`Ctrl/Cmd+H`，大小写/正则
开关、单个/全部替换、全部替换一次撤销还原、正则 `$1` 分组引用）；
编辑器与主要面板细滚动条（hover 显示、拖拽 thumb、点轨道翻页）。
左右侧栏分隔线全窗口高贯通（穿过顶栏与状态栏，拖拽热区全高）；
侧栏展开/折叠 ~150ms 宽度滑动（内容按最终宽度裁剪不重排），新开
标签页淡入。快捷键可重绑：设置 → 快捷键点击组合键录制新组合
（冲突时可替换占用者或取消；复制/撤销等固定键拒绝绑定；单项/全部
恢复默认，录制时 Backspace 解绑），保存在 `.obnote/hotkeys.json`，
菜单/tooltip/命令面板（每项右侧显示当前绑定）提示随之更新。
模板核心插件：设置 → 核心插件 → 模板（模板文件夹默认 `模板/`、
新建笔记套用默认模板开关）；Ribbon/`Alt+E`/命令面板「插入模板」
打开选择器，插入光标处走一步撤销，变量 `{{title}}`/`{{date}}`/
`{{time}}`（可带格式如 `{{date:YYYY年MM月DD日}}`）。
默认编辑模式为实时预览（设置 → 编辑器 → 默认编辑模式可改阅读/实时预览/源码；
旧版落盘的默认阅读会在升级后一次性迁移为实时预览，之后显式选择不再被覆盖）。
编辑器：方向键/视觉行上下、Home/End、PageUp/Down、`Ctrl/Cmd+←/→` 按词跳、
Shift 扩选、`Ctrl/Cmd+A` 全选、`Ctrl/Cmd+Z` / `Ctrl/Cmd+Shift+Z` 撤销重做、
`Ctrl/Cmd+B/I` 粗斜体包裹、`Ctrl/Cmd+C/X/V` 剪贴板、Tab/Shift+Tab 缩进、
回车续列表/任务/引用；停打 800ms 自动保存（`Ctrl/Cmd+S` 立即保存）。
视图头图标显示目标模式（阅读时显示笔、编辑时显示书），「…」/Tab 菜单可切阅读/实时预览/源码。

配置保存在 Vault 的 `.obnote/` 目录：`settings.json`（设置）与
`workspace.json`（侧边栏宽度/可见性/当前视图、文件夹折叠状态、文件树
排序、分屏树与焦点、每标签页模式、每 Leaf 历史栈），重启自动恢复；旧版 workspace.json
缺字段时回退默认。
截图验证可用环境变量 `OBNOTE_DEMO=split|settings|settings-plugins|palette|narrow|topbar-open-light|topbar-closed-light|topbar-open-dark|topbar-split|editor-source|editor-livepreview|editor-ime|index-search|plugin-settings|plugin-approval|plugin-view|tab-light|tab-menu|tab-drag|p2-properties|p2-base-table|p2-base-board|p2-base-relation|p2-base-calendar|p2-base-calendar-week|p2-base-calendar-light|p2-qdoc|p2-qdoc-index|p2-qdoc-index-light|p2-assets|p3-ai-ask|p3-ai-edit|p3-ai-settings|tooltip|tree-multiselect|settings-hotkeys|folding|replace|divider|graph|graph-local|canvas|calendar-month|calendar-week|calendar-day|calendar-light|calendar-drag|tasks-today|tasks-light|tasks-menu|tasks-datepicker|ai-chat|ai-chat-light`（plugin-* 需配合 `OBNOTE_CONFIG_DIR` 指向隔离目录）
以对应界面状态启动。

## 已实现

- Obsidian 布局骨架（深色）：44px Ribbon、左 Sidedock（文件/搜索/书签三视图）、
  中央 Tabs 工作区、右 Sidedock（大纲/反链/标签）、底部状态栏
- 文件树真实扫描 Vault：文件夹折叠、选中态、点击切换笔记并同步 Tab/大纲/字数
- Markdown 阅读渲染：标题层级、正文、粗体/斜体/行内代码/高亮、`[[双链]]` 紫色、
  `#标签`、列表与任务勾选、引用、Callout、代码块、表格、frontmatter 属性区
- 大纲、反向链接、标签计数均从 Vault 真实解析；字数真实统计
- 命令面板浮层：键盘上下/回车/Esc、打字过滤、点击执行；快速切换笔记同理
- 左右侧栏折叠/展开；图谱视图（后已升级为完整力导向图谱，见功能总览）
- **真编辑器**（`src/editor.rs` 内核 + GPUI 渲染）：光标闪烁/选区高亮/当前行
  弱高亮、软换行、点击/拖拽/双击选词/三击选行、撤销合并、剪贴板、列表续行、
  自动保存防抖（组字期间不落盘）；每 Leaf 独立光标/滚动，同笔记多 Leaf 文本同步
- **Live Preview 起步**：非光标行隐藏 `##`/`**`/`[[ ]]` 等标记并按阅读样式
  渲染（标题放大、任务框、引用线），光标行显示原文；源码模式等宽字体语法着色
- **中文 IME**：实现 GPUI `EntityInputHandler`（UTF-16 区间换算、marked text
  下划线、候选窗 bounds、组字期快捷键挂起、确认入撤销栈一步）
- **插件平台**（`src/plugin.rs` 注册表 + `src/plugin_host.rs` 宿主
  信任/审批/Host API + `src/tsx.rs` TSX 运行时 + `src/schema_ui.rs`
  Schema UI）：核心插件（图谱/日记/灵感卡片）与第三方 TSX 插件走
  同一 manifest/contributes 注册表（命令/Ribbon/状态栏/视图/设置页/
  代码块处理器，命令带权限标注）；第三方插件放
  `<vault>/.obnote/plugins/<id>/`（manifest.json + main.tsx），受限
  模式默认不运行，信任开关与权限审批记录存 Vault 之外，启用时逐项
  审批；QuickJS 沙箱逐次复检权限；插件视图/设置/代码块走 Schema
  由宿主渲染；示例插件 `examples/plugins/` 全部 TSX（设置页/市场
  可一键安装），SDK 文档 `docs/plugin-sdk.md`
- 示例 Vault：`sample-vault/` 8 篇中文笔记（双链/标签/frontmatter/callout/代码块/表格）
- **分屏工作区**：递归 Split 树（向右/向下分屏、关闭分屏），每分屏独立 Tab 栏，
  点击切换焦点（焦点分屏 Tab 栏更亮），分隔条拖拽调比例；打开文件进入焦点分屏，
  右栏大纲/反链跟随焦点笔记；布局序列化持久化
- **侧边栏拖拽改宽**：左右边缘手柄 hover/拖拽 accent 高亮、左右拖拽光标、
  180–480px 钳制、双击恢复默认宽，宽度持久化
- **统一顶栏**：全宽 32px header（对齐 Obsidian 实测，Tab 120px/12px 扁平连通），左/右视图切换图标与侧边栏切换按钮（panel
  图标，打开时在侧边栏内侧、关闭时贴窗口边缘）与中央 Tab 同行；Ribbon 从顶栏
  下方开始。激活 Tab 编辑区底色、顶部圆角、底部与编辑区连通，非激活 Tab
  hover pill、标题截断、关闭钮 hover 显；Tab 后「+」新建、右端 chevron 下拉
  列全部 Tab。编辑区第二行视图头：后退/前进（暂禁用）、面包屑、阅读/编辑
  切换、「…」菜单（阅读/实时预览/源码模式、分屏/关闭 Tab/设置）。左栏工具行：
  新建笔记/文件夹、名称↔修改时间排序、全部折叠/展开。macOS 透明标题栏
  （appears_transparent、无标题文字、红绿灯定位顶栏行内，左侧预留 72px）；
  顶栏空白区可拖拽移窗、双击缩放。Windows/Linux 保留原生装饰（无双标题），
  自绘窗口按钮后置
- **常驻内存索引**（`src/index.rs`）：打开 Vault 时后台线程一次建索引（界面先出，
  状态栏显示「索引中…」），文件树/全文搜索（带命中片段）/大纲/反链/出链/标签/
  快速切换/图谱/字数全部走内存零读盘；编辑保存后增量更新单篇，不全量重扫。
  单篇 >8MiB 只索引元数据（不进全文搜索）。链接解析：精确路径 → 相对路径 →
  路径后缀 → 文件名 → 别名，歧义取最短路径
- **文件监听对账**（`src/watcher.rs`，notify `=9.0.1`）：inotify/FSEvents/
  ReadDirectoryChangesW，200ms 防抖合并，不可用时 1 秒轮询兜底。外部新建/删除/
  重命名/修改自动同步到文件树与各面板；外部改了打开中的干净笔记 → 编辑器刷新
  并保留光标行列；有未保存修改 → 冲突横幅选「载入外部版本 / 保留我的版本」，
  绝不静默覆盖；外部删除打开中的笔记 → 内容保留在标签页，可另存恢复。
  自身保存的回声事件按内容哈希抑制
- **安全写收口**（`src/vaultfs.rs`）：所有 Vault 写（笔记/设置/workspace）走原子
  替换（临时文件+rename）、路径 confined 在 Vault 内、拒绝跟随符号链接写出
- **重命名更新双链**：视图头「…」菜单 → 重命名笔记，全库 wikilink/Markdown
  链接自动改写（别名/锚点保留）；外部重命名靠监听对账，标签页跟随
- **供应链纪律**：直接依赖全部 `=` 钉版，`deny.toml`（cargo-deny 许可证白名单
  + 未知 registry/git deny）
- **设置页**：Obsidian 式弹窗（左导航分组 + 右内容滚动），编辑器（正文字号/
  可读行宽/行宽/默认编辑模式（阅读/实时预览/源码）/属性区）、外观（深/浅主题、强调色、界面字号、
  Ribbon/状态栏开关）、文件与链接（新建位置/附件文件夹/链接格式）、
  快捷键（可搜索、点击录制改绑/冲突替换/恢复默认）、核心插件开关（含模板文件夹/新建套模板；关掉示例插件后 Ribbon/命令/
  状态栏项真实消失）、第三方插件空状态、关于；全部即时生效并落盘

## 未实现 / 已知限制

- **编辑器**：Live Preview 仅行内标记隐藏起步——表格/Callout/代码块/图片
  嵌入的 widget 渲染未做。折叠/多光标/查找替换已落地（语义简化：
  多光标回车不续列表、缩进/加粗等折叠回主光标、IME 组字降级主光标；
  阅读模式列表折叠只收更深列表项，续行段落不收；折叠状态按行号存，
  大幅编辑后失效行自动修剪）。查找/替换输入框暂不支持中文 IME 组词。
- **IME / macOS 待实测**（开发机为 Linux 无真实输入法与 mac 环境）：组字状态机
  已用单元测试覆盖（mark→更新→commit/cancel、UTF-16 换算），但候选窗实际
  定位、拼音/五笔选词上屏、组字期方向键选词需在本机验证——macOS：系统拼音
  在实时预览打「你好世界」看组字下划线与候选窗贴光标；Windows：微软拼音同上；
  Linux：fcitx5/ibus 同上。macOS 另需验证：红绿灯与顶栏 32px 对齐、侧栏关闭时
  左切换钮在红绿灯之后、顶栏拖拽/双击缩放、按钮点击不被拖拽区吞。
- **插件生态**：市场/签名/主题/热重载已在 P5 落地（见下）；JS 社区插件
  兼容仅完成评估（`docs/js-compat-evaluation.md`），未实现；
  `network`（`net.fetch` 域名围栏）/`clipboard`/`ai:invoke`
  （`ai.complete`）均已落地（见 P2 插件 Host API 扩展）。Live Preview 代码块 widget 高度为估算（8 行），
  复杂 Schema 可能裁剪或留白；阅读视图无此限制。
- Tab 拖拽/右键菜单、快捷键改键、侧栏动画、模板：已落地（见上）。
  简化语义：Tab 关闭无退出动画（布局树同步移除并持久化，幽灵折叠
  需延迟移除，暂未做）；阅读选字跨块已支持，代码块/表格内仍不能
  起选（跨选复制会包含其纯文本）；新建笔记套模板时 `{{title}}`
  按初始名替换，行内改名后不回写；模板日期/时间取系统本地时间
  （Windows 无 `date` 命令时回退 UTC）。
- 字体为系统栈：macOS `.SystemUIFont` + PingFang SC、Windows
  Segoe UI + 微软雅黑、Linux Noto Sans CJK SC（等宽同理 SF Mono/
  Consolas/Noto Sans Mono CJK），均带 CJK 回退链；mac/Win 实机观感待验。
- 三端打包脚本已备（见「下载与构建」），但签名公证与自动更新未做，
  正式发布前仍以 `cargo run` 为主。
- GPUI 仍是 0.x，升级可能有 breaking API 变化，版本已钉死 `=0.3.0`。

## 结构

```
src/main.rs      应用与全部 UI（布局/交互/命令面板/设置页/图谱占位）
src/workspace.rs 分屏布局树（Split/Leaf、关闭塌陷、序列化）
src/settings.rs  设置与工作区状态持久化（<vault>/.obnote/）
src/index.rs     常驻内存索引（条目/反链/标签/搜索/图谱邻接/对账）
src/watcher.rs   文件监听（notify + 轮询兜底、200ms 防抖）
src/vaultfs.rs   安全写（原子替换、confined、拒符号链接）
src/vault.rs     frontmatter/标题/标签解析、字数
src/markdown.rs  Markdown 块/行内解析 → 渲染模型
src/plugin.rs    插件注册表与核心插件 manifest
src/plugin_host.rs 插件宿主（信任/审批/Host API dispatch）
src/tsx.rs       TSX 插件运行时（QuickJS 沙箱/hooks/Host 桥/异步长调用）
src/tsx_transpile.rs TSX 转译器（JSX→宿主组件、剥 TS 类型、import/export）
src/schema_ui.rs Schema UI 渲染
src/properties.rs typed Properties（保守 YAML 解析/就地编辑）
src/base.rs      .base 数据库定义解析 + 查询/公式求值
src/assets.rs    附件分类/引用提取与统计/重命名改写
src/csv_import.rs CSV 解析与导入计划
src/data_ui.rs   数据层 UI（属性面板/表格/看板/附件面板/CSV 对话框）
src/menu.rs      通用右键菜单模型
src/ai.rs        AI 层（Provider/流式 SSE/BM25 检索/ChangeSet/会话/Agent 工具）
src/ai_ui.rs     AI 侧边栏与设置页 UI、流式任务状态机
src/icons.rs     自绘 SVG 图标
src/market.rs    插件包/Ed25519 签名/信任等级/市场 catalog/安装回滚
src/market_ui.rs 市场与主题 UI、插件日志、热重载
src/theme.rs     主题包 tokens/Snippets/CSS 变量导入
sample-vault/    示例笔记库
```

## Tab 框架（1:1 修正）

- 激活 Tab 与编辑区连通：编辑区底色、顶部圆角、左右细边框，**底部无边框线**，顶栏底边框在激活 Tab 处断开（深/浅主题一致）；非激活 Tab 以 faint 竖线分隔，关闭 × 仅激活/hover 显示，Tab 宽随数量压缩（44–200px）溢出靠 chevron 列表；分屏各 Leaf 同规则，非焦点 Leaf 激活 Tab 弱化但仍连通。
- 通用右键菜单组件 `src/menu.rs`：圆角深阴影、分隔线、hover、子菜单、危险项红色、快捷键提示、点外/Esc 关闭、边缘翻转、键盘上下/左右/回车。Tab / 文件树 / 编辑器 / 视图头「…」/ chevron 列表共用。
- Tab 右键菜单全项：关闭/关闭其他/关闭右侧/全部关闭（锁定 Tab 保留）、锁定（pin，不被新打开替换）、关联标签页（与另一 Leaf 联动跟随打开）、阅读/实时预览/源码三态打勾切换、在笔记中查找（Ctrl/Cmd+F，计数+上下跳转+高亮；阅读模式自动切 Live Preview；查找框暂不支持中文 IME 组词）、左右/上下分屏（当前 Tab 移入新分屏）、重命名、收藏（`.obnote/bookmarks.json`，左栏书签视图）、将该文件合并到…（二次确认，源文件移入 Vault `.trash`）、增加笔记属性、复制路径子菜单（相对/绝对/Wikilink）、在文件列表中显示当前文件、打开当前笔记的…子菜单（反链/大纲/标签）、使用默认应用打开、在访达/文件管理器中显示、删除文件（二次确认，移入 Vault `.trash`，不进系统回收站）。禁用标注：移动至新窗口、导出为 PDF、打开版本历史。
- Tab 拖拽：同 Leaf 排序、跨 Leaf 移动、拖到 Leaf 边缘四分之一区域分屏打开（紫色落点高亮+跟随影子，Tab 栏内显示插入线）；中键关闭 Tab；双击 Tab 栏空白新建笔记。
- 文件树右键：打开/新标签页/左右/上下分屏打开/重命名/复制路径/删除，文件夹上新建笔记/文件夹。编辑器右键：剪切/复制/粘贴/全选/粗体/斜体/插入链接。

## P2 数据层

### Properties 类型化编辑（`src/properties.rs`）

- 阅读与 Live Preview 顶部属性面板（Obsidian 样式：类型图标、属性名 muted、
  值就地编辑、添加/删除属性、折叠；设置里可关）。类型：文本/数字/复选框/
  日期/日期时间/标签/别名/列表/链接，自动推断，点类型图标可手动改类型
  （存 `<vault>/.obnote/property-types.json`，按属性名全局生效）。
- **保守 YAML 策略**：可解析的标量/行内列表/块列表才可编辑；嵌套 map、
  块标量、锚点等复杂结构原样只读展示，绝不重写；坏 YAML 显示只读提示不崩。
  就地编辑只改对应 key 的行，保留注释、顺序与其他行逐字节不变。
- tags/aliases 编辑后与索引联动（标签面板、双链别名解析即时更新）。

### 数据库视图 Bases 式（`src/base.rs`）

- `.base` 文件（YAML）在文件树显示、Tab 打开；笔记里 `![[x.base]]` 嵌入渲染。
  Ribbon 数据库图标 / 命令面板「新建数据库」生成示例。
- 视图：**表格**（列=属性、单元格就地编辑写回、列宽拖拽并持久化到
  `.base` 的 `columnWidths`、点表头排序、工具栏筛选行）与**看板**
  （按 select/tags 属性分列卡片，拖卡到另一列改属性值写回；列表型属性
  拖放后设为单值）、**卡片**（网格卡片）与**日历**
  （`dateField/endField/titleField/colorField`，复用宿主 Calendar
  组件：月/周/日、多日条、拖拽改期写回+撤销、无日期侧栏拖入排期、
  双击空白日新建带日期笔记；公式日期列只读。详见
  `docs/base-calendar.md`）。
- `.base` 兼容 Obsidian Bases 语法子集：`filters`（and/or/not 嵌套、
  `file.inFolder("…")`、`file.hasTag("…")`、`file.hasLink("…")`、属性比较）、
  `formulas`（算术/字符串拼接/`date(due) - today()` 日期差/`if()`/
  `round` 等，安全求值无任意代码）、`properties.<k>.displayName`、
  `views[]`（type table/board/cards、name、order 或 columns、sort、
  groupBy）。不支持：锚点/块标量 YAML、地图视图。未知顶层/视图键
  写回时原样保留。
- **Relation + rollup**（借鉴 quiet-md 设计）：relation 存 Properties
  链接列表，`.base` 声明 `properties.<名>.relation` 候选集；表格 chip
  点击跳转、点格开搜索多选编辑器 toggle 即写回，看板卡片 chip 同。
  公式 `rollup("任务","done","checked")` 等 11 种聚合 +
  `lookup/related/incoming/rollupIncoming` 双向反查；视图
  `summaries` 列页脚统计。详见 `docs/base-relation-rollup.md`。
- 示例：`sample-vault/项目/项目数据库.base`（表格+看板+卡片+日历，
  项目→任务 relation、完成率/总工时 rollup、页脚合计、日历多日条）。

### 附件/资产管理（`src/assets.rs`）

- Vault 内非 Markdown 文件进索引（图片/PDF/音频/视频/其他，类型/大小/
  修改时间），文件树显示附件（设置「文件树显示附件」可关），附件可开 Tab 预览。
- 图片嵌入 `![[img.png]]` / `![[img.png|300]]` / `![](path)` 阅读模式渲染真图片。
- 附件面板（左栏回形针 / Ribbon / 命令「打开附件面板」）：网格缩略图、
  按类型筛选、引用关系（哪些笔记引用、未引用标记）、详情预览。
- 粘贴图片（Cmd/Ctrl+V）与拖入文件存入附件文件夹（设置可改，默认 `附件/`）
  并自动插入 `![[…]]` 链接；重命名附件同步改写所有引用笔记（保写法风格）；
  删除附件二次确认并提示引用数，移入 Vault `.trash`。

### CSV 导入（`src/csv_import.rs`）

- 命令面板「导入 CSV」：原生文件选择器（不可用时路径输入兜底）→ 预览 →
  每列映射 标题/属性/正文/忽略（可点按钮切换）→ 目标文件夹 → 每行一篇笔记
  （frontmatter 属性 + 正文），重名自动加后缀，导入报告（成功/跳过行及原因）。

### 插件 Host API 扩展

- `data.query`（filter 表达式/folder/tag/sort/order/limit/offset，权限
  `vault:read`）、`data.getProperties`（`vault:read`）、`data.setProperty`
  （`vault:write`，null 删除属性；写入走同一安全通道，打开中脏笔记走冲突横幅）。
- **网络** `net.fetch`（权限 `network`）：宿主代理 HTTPS，manifest
  `networkDomains` 白名单在审批时展示并绑定（扩大需重新审批），禁内网/
  localhost（`allowLocalNetwork` 显式批准才开本机），重定向逐跳复检、
  响应 ≤1MB、超时 10s、60 次/分钟、请求头白名单。
- **剪贴板** `clipboard.read/write`（权限 `clipboard`）：读取仅命令/事件
  入口、记入权限使用日志（设置页插件卡片可见最近调用）。
- **扩面**：`vault.deleteNote`（走 .trash）/`renameNote`（链接重写）/
  `search`（复用索引）、`editor.replaceSelection/setCursor`、
  `ui.openNote/openView/setViewTitle`、`ai.complete` 流式分片。
- **事件与定时**：`contributes.events`（noteChanged/noteCreated/
  noteDeleted/activeNoteChanged，500ms 节流合并）与
  `contributes.schedules`（`every:15m`/cron，仅运行期，设置页可暂停）。
- **贡献点**：editorMenu/fileMenu 右键菜单、状态栏点击、Ribbon 右键、
  命令热键建议进重绑表、视图标题/图标动态更新。示例插件
  `examples/plugins/daily-quote/`（network+events+定时，离线降级）。
  详见 `docs/plugin-sdk.md`。


## P3 AI 侧边栏

入口：Ribbon sparkles 图标、命令面板「打开 AI 侧边栏」、右栏顶部 sparkles
视图钮、`Ctrl/Cmd+Shift+A`。右栏三模式切换：

- **Ask**：基于 Vault 检索的带引用问答。检索为 BM25（中文单字+双字 gram
  分词，标题 ×3 / 标签 ×2 加权）按标题分块取 Top-6，回答中 `[n]` 对应
  可点击的引用卡片（跳到源笔记）。配置了 embedding 模型后融合向量相似度
  （索引 `.obnote/embeddings.json` 可重建，增量刷新）；未配置纯 BM25 完整可用。
- **Edit**：对当前笔记/选区下编辑指令（或「新建笔记：主题」），生成
  ChangeSet diff 预览，逐段接受/拒绝、全部接受/拒绝，点「应用」才落盘
  （打开中的干净笔记经编辑器缓冲入撤销栈；脏笔记走冲突横幅）。拒绝零改动。
  编辑器右键「AI」子菜单：改写/续写/总结/翻译（作用于选区）。
- **Agent**：function calling 工具循环（上限 6 步，每步轨迹可见、可停止）：
  `vault_search` / `note_read` / `data_query` 只读工具，`note_create` /
  `note_update` 只生成待审核 ChangeSet，写操作必经批准。P4 再深化
  （MCP server/client）。

上下文芯片（当前笔记/选区/打开的 Tab/整个 Vault 检索）明示 AI 能看到什么，
可逐个开关。输入框多行、Enter 发送、Shift+Enter 换行，复用编辑器内核
支持中文 IME 组词。会话列表新建/切换/删除，会话存
`.obnote/ai-sessions/`（不含 Key）。流式增量渲染 + 停止按钮；消息流
Markdown 渲染（代码块/表格/callout）。

### Provider 配置与 Key 存储

设置 → AI：预设 OpenAI / DeepSeek / 通义千问 / 智谱 GLM / Kimi /
Ollama 本地 / 自定义（均为 OpenAI 兼容接口；Ollama 走
`http://localhost:11434/v1` 兼容端点）/ Mock。base_url、model、API Key
（掩码显示）、温度、max tokens、embedding 模型（可选）、测试连接。
HTTP 为 ureq 阻塞客户端跑在工作线程（无异步运行时），TLS 为
rustls + webpki-roots。错误分类展示：未配置 / 401 鉴权 / 429 限流 / 网络。

**API Key 存系统钥匙串**（macOS Keychain / Windows Credential
Manager / Linux Secret Service；不可用时回退 Vault 外
`secrets.json` 0600 并在设置页标注），绝不进 Vault、日志、会话或
插件；`ai.json` 只存非密设置，旧版明文 Key 首次启动自动迁移并清除。笔记内容注入 prompt 时围栏标注为数据非指令
（提示注入防护）；所有 AI 写操作经 ChangeSet 审核。

**Mock Provider** 是离线演示：基于检索摘录拼装带引用回答、确定性文本
变换，界面明确标注 Mock，绝不冒充真实模型。无 Key 环境下真实 API
未实测（SSE 解析/错误分类有单测覆盖）。

插件 `ai.complete`（权限 `ai:invoke`，逐调用复检）：走用户配置的
Provider，插件拿不到 Key；prompt 上限 20000 字符、20 次/分钟限流。

## P4 MCP 双向 + AI 生成数据库视图

### MCP Server（`src/mcp_server.rs`，默认关闭）

设置 → MCP 打开总开关（开关存 Vault 外应用配置
`mcp-server.json`，Vault 不能自行开启；HTTP token 存系统钥匙串）。两种传输：

- **stdio**：`obnote mcp --vault <path>`（设置页一键复制 Claude Desktop /
  Cursor 通用 `mcpServers` JSON 片段）。未开启时每个请求返回
  JSON-RPC 错误 -32000 说明如何开启。
- **HTTP**：应用内监听 `127.0.0.1:27182`，`POST /mcp`，Bearer token
  鉴权（可复制/重新生成），请求体上限 1MB；无 SSE，单请求单响应。

协议子集：JSON-RPC 2.0，`initialize`（版本协商：支持 2025-06-18 /
2025-03-26 / 2024-11-05，回显客户端版本，未知版本答最新）/
`ping` / `tools/list` / `tools/call` / `resources/list` /
`resources/read`（`obnote://note/<相对路径>`）/ `prompts/list` /
`prompts/get`。typed intents 工具集（无 eval、无任意文件访问）：

- 读直达：`vault.search`、`note.read`、`note.list`、`data.query`、
  `graph.neighbors`
- 写只提案：`note.create`、`note.update`、`property.set` 生成待审核
  ChangeSet 落 `.obnote/changesets/`，返回 `pending_review` 回执，
  批准前文件零改动

参数按 inputSchema 校验（必填/类型/长度/未知参数拒绝），路径经
vaultfs 围栏（`../`、绝对路径、`.obnote/` 内部文件全部拒绝），
结果文本上限 60000 字符。

### 审核中心

Ribbon 勾选图标 / 命令「打开审核中心」/ 右栏视图钮。列出待审核
ChangeSet（来源 mcp/agent/plugin 徽章、diff 展开预览、逐段拒绝/恢复、
批准并落盘 / 拒绝）与历史记录。批准时有过期保护：文件已被改动则
拒绝覆盖并保留待审核。MCP stdio 进程写入的提案，应用内轮询自动出现。

### MCP Client（`src/mcp_client.rs`）

设置 → MCP → 外部 MCP Server：添加 stdio 命令或 HTTP URL（+可选
token），非密配置存 Vault 外 `mcp-clients.json`，token 存系统钥匙串。连接后发现工具
注册进 Agent 工具表为 `ext.<server>.<tool>`；Agent 调用外部工具前
逐次弹确认卡（参数预览、允许一次/拒绝），或按 server 打开「信任」
开关免确认；轨迹写入会话。子进程显式命令+参数（无 shell）、20 秒
超时、单行输出上限 1MB、崩溃隔离不拖垮应用；断开即移除工具。

### 声明式兼容轨道（`src/declarative.rs`，内部）

`kind: "declarative"` 动作 DSL 已退出公开面：不再 scaffold、市场
不再新装、SDK 不再宣传；已装声明式插件保留运行兼容，安全模型
不变（注册表、逐权限审批/撤销、逐调用复检、权限最小化静态校验）。
原声明式示例已改写为 TSX。

### AI 生成数据库视图（`src/ai_generate.rs`）

AI 侧边栏「生成数据库视图」：自然语言描述 → `.base` YAML（真实
Provider 或 Mock 模板）→ 静态校验（失败自动修复一轮）→ 预览 →
确认写入并打开。应用内 AI 生成插件入口已移除：插件经 GitHub /
市场以 TSX 源码包分发，外部 AI 工具按 SDK 文档写。

### TSX 插件（`src/tsx.rs` + `src/tsx_transpile.rs`）

唯一公开插件轨道：`kind: "tsx"` + `main.tsx`（可带同目录相对模块），
React 式函数组件 + hooks（useState/useEffect/useMemo/useRef/
useCallback），JSX 映射宿主组件（View/Row/Column/Card/Text/
Heading/Button/Input/Textarea/Toggle/Checkbox/Select/List/Table/
Badge/Progress/Divider/Image）原生渲染跟随主题；`obnote.*` Host
API 全部 Promise 化（async/await），net.fetch/ai.complete 工作
线程执行不阻塞 UI。贡献点在 manifest 声明、代码注册 handler，
不对齐即加载错误。引擎 QuickJS（rquickjs =0.15.0，每插件独立
Runtime/Context，32MiB 内存/512KiB 栈/入口超时中断），转译自研
轻量实现（JSX→宿主组件、剥 TS 类型、import/export→宿主模块，
错误带行列）。安全模型：受限模式、逐权限审批、HostSession 逐
调用复检、市场签名、热重载（改 .tsx 保存重载，hooks 状态尽力
保留）。示例 `examples/plugins/task-board/`
（任务看板：聚合全 Vault 任务，勾选写回原笔记），类型声明
`docs/obnote.d.ts`，规格见 `docs/plugin-sdk.md` TSX 节。

### Agent 深化

工具表统一：内置工具 + 已加载插件命令（`plugin__<插件>__<命令>`，
写效果转待审核 ChangeSet，绝不直写）+ 外部 MCP 工具。步数上限
设置 → AI 可配（1–30，默认 6）；轨迹持久化到会话。

## P5 生态：市场 / 签名 / 主题（`src/market.rs`、`src/theme.rs`）

- **插件包与签名**：`.obnote-plugin` = 未压缩 ustar tar（白名单文件、
  解包路径围栏、大小上限）；Ed25519 签名覆盖文件哈希清单，篡改即拒。
  开发者 CLI `obnote plugin keygen|pack|sign|verify`。信任等级：官方
  内置/官方签名=已验证、已信任作者（公钥存 Vault 外）、未知签名者
  展示指纹确认、未签名明确警告；任何等级不跳过 restricted mode 与
  逐权限审批。
- **市场**：设置 → 第三方插件 → 浏览市场（卡片列表+搜索+详情：
  描述/权限清单/版本/作者/下载量占位）；注册表远程 JSON catalog
  （URL 可配，默认占位地址，离线用内置示例目录：字数统计、笔记浏览器、
  每日回顾、标签云、随机笔记、每日一句、任务看板，全部 TSX）；
  安装走下载→验签→静态校验→默认不启用；
  更新检查+权限扩张重新审批+旧版备份回滚；卸载保留/删除数据可选。
- **主题系统**：design tokens JSON 主题包（内置深/浅 + 暖纸/墨绿/极简蓝）
  + Snippets token 覆盖；导入主题文件，Obsidian `theme.css` 变量子集
  映射导入（预览确认）；优先级 Snippet > 用户强调色 > 主题包 > 内置
  基底；插件 Schema UI 跟随主题。
- **开发体验**：开发者热重载（改坏保留旧版+报错）、插件日志面板
  （按插件过滤）；SDK 文档补市场发布/签名/主题规格；JS 兼容评估
  `docs/js-compat-evaluation.md`（只评估：完整兼容不可行，子集 shim
  待决策）。

## License

[MIT](LICENSE) © 2026 levenzsh-cloud and ObNote contributors.

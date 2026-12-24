# Changelog

ObNote 的切片式开发记录。版本号以 `Cargo.toml` 为准（当前 0.1.0，
尚未正式发布）；正式发布后按语义化版本在此追加。

## 未发布（0.1.0 开发中）

### 一方任务插件 + Menu/DatePicker/Editable 宿主组件

- 宿主富组件补齐：`Menu`（行菜单，复用宿主 context menu 的
  锚点定位/键盘导航/危险项/分隔线/勾选/点外与 Esc 关闭）、
  `DatePicker`（月历小面板、今天快捷、清除、方向键选日）、
  `Editable`（行内编辑，Enter 提交/Esc 取消/失焦提交）。
  三者进 contract 组件表，d.ts/SDK 同步生成。
- 插件 `Input`/`Textarea`/`Editable` 输入走编辑器内核
  （EditorState + EntityInputHandler）：选区、撤销、IME 组合
  （marked text 下划线）与笔记编辑器同一通道，不再是假输入框。
- 一方 TSX 插件「任务」（`examples/plugins/tasks`，进内置市场
  与 registry，官方信任）：跨 Vault 聚合任务行，今天/即将
  到期/全部/项目/已完成分组，勾选、行内编辑、行菜单设日期与
  优先级、快速新建、拖拽排序/拖到分组改状态、逾期红标、搜索
  过滤；行内 `📅`/`⏫`/`#标签` 与 Properties `due`/`priority`
  双约定。写回行级替换保其余字节，外部改动冲突拒绝覆盖。
  `task-board` 示例保留。
- sample-vault 补任务示例（逾期/今天/未来/已完成/优先级/标签/
  Properties 兜底）；`OBNOTE_DEMO=tasks-today|tasks-light|
  tasks-menu|tasks-datepicker` 截图状态。

### TSX 单轨收敛（插件轨道收敛第一批）

- **TSX 成为唯一公开插件轨道**，经 GitHub / 市场注册表分发源码包
  （可审计、安装前可读可 diff）。WASM 轨道移除：删 wasmtime 依赖与
  执行路径，`kind: "wasm"` 在发现/市场安装/`plugin check` 拒载并
  给出中文迁移提示；word-stats 示例改 TSX 功能等价实现。
- 声明式退出公开面：不再 scaffold、市场不再新装、SDK 不再宣传；
  已装声明式插件保留运行兼容（安全模型不变）。daily-quote /
  daily-review / note-browser / random-note / tag-cloud 示例改 TSX，
  内置市场与 `market/registry.json` 只推 TSX 示例。
- 移除应用内 AI 生成插件入口（侧栏「生成插件/✦ TSX 插件」与生成
  管线）；AI 聊天/Agent/MCP/ChangeSet 与生成数据库视图保留。
- `obnote plugin scaffold` 只生成 TSX（`--kind wasm/declarative`
  报错提示迁移）；README/SDK 定位落字。release 体积实测
  53,720,968 → 45,074,520 字节（-8,646,448，-16.1%）。

### TSX 运行时插件轨

- 插件三轨并存：声明式/WASM/**TSX（主力）**。`kind: "tsx"` +
  `main.tsx`（同目录相对模块），React 式函数组件 + hooks
  （useState/useEffect/useMemo/useRef/useCallback），JSX 映射宿主
  组件原生渲染（新增 Image/Checkbox 节点、受限 style 子集、
  disabled、Text size）；贡献点 manifest 声明、代码注册 handler，
  不对齐加载错误
- 引擎 rquickjs =0.15.0（QuickJS，每插件独立 Runtime/Context，
  32MiB 内存/512KiB 栈/入口超时中断/崩溃隔离）；转译自研轻量
  实现（JSX→`__h()`、剥 TS 类型、import/export→宿主模块系统，
  只允许相对与 "obnote" import，错误带文件:行:列），不引入
  oxc/swc 依赖面
- Host 桥 `obnote.*` 全 Promise 化，与另外两轨同一 HostSession
  能力面/逐调用复检/网络围栏/限速/权限使用日志；net.fetch 与
  ai.complete 工作线程执行、tick resolve 不阻塞 UI（长调用串行，
  限速窗口随任务传递记账）；setTimeout/setInterval 宿主泵送；
  Agent 调用 TSX 命令的异步写效果隔离进审核中心
- 市场包/签名/审批/热更新全复用（包内允许扁平 *.tsx/*.ts，
  热重载保留 JSON 可序列化 hooks 状态）；AI 生成新增 TSX 目标
  （组件清单+API 类型+示例进 prompt，生成→转译/注册对齐校验→
  沙箱试运行预览→审核安装，Mock TSX 模板）；示例插件 task-board
  任务看板进内置市场；SDK 文档 TSX 章节 + `docs/obnote.d.ts`

### 插件 API 补全

- network 权限落地：`net.fetch` 宿主代理（仅 HTTPS、manifest
  `networkDomains` 白名单审批展示并绑定、范围扩大重新审批、禁内网/
  localhost 除非 `allowLocalNetwork` 显式批准、重定向 ≤3 逐跳复检、
  响应 ≤1MB、超时 10s、请求头白名单、60 次/分钟）；声明式 DSL 同步
- clipboard 权限落地：`clipboard.read/write`，读取仅命令/事件入口
  （渲染期间拒绝）、记入权限使用日志；设置页插件卡片显示最近调用
  （方法/时间/结果）与网络范围、定时任务（可暂停）
- Host API 扩面：`vault.deleteNote`（.trash）/`renameNote`（链接重写）/
  `search`（复用索引）、`editor.replaceSelection/setCursor`、
  `ui.openNote/openView/setViewTitle`、`data.query` 排序/分页、
  `ai.complete` 流式分片；events 订阅（四类事件、500ms 节流合并）与
  `contributes.schedules` 定时任务（every/cron、仅运行期）
- 贡献点补全：editorMenu/fileMenu 右键菜单（带 context）、状态栏点击、
  Ribbon 右键、命令热键建议进重绑表（冲突建议丢弃不抢键）、视图
  标题/图标动态更新；SDK 文档全量更新，新增示例插件 daily-quote
  （network+events+定时，离线降级，进内置市场目录）
- Canvas 顺带修：文件卡摘要剥净 frontmatter；文本编辑 IME 接入；
  链接卡点击确认后打开浏览器

### 图谱 + Canvas + LP widget

- 图谱完整版：自研力导向物理（斥力/弹簧/向心，>600 节点网格近似
  降级、收敛自动停帧），节点大小按度数、颜色按文件夹/标签分组、
  标签随缩放显隐；拖拽节点/平移/滚轮缩放至光标、hover 高亮邻居、
  单击打开、Cmd/Ctrl+单击新 Tab、右键菜单；过滤面板（搜索/标签
  chips/孤儿/附件/仅已链接/局部深度 1–5/颜色分组图例）与设置面板
  （节点大小/连线粗细/斥力/向心力/动画/标签）持久化到
  `.obnote/graph.json`；局部图谱跟随当前笔记，命令 + Cmd/Ctrl+G
  全局、Cmd/Ctrl+Shift+G 局部（均可重绑）
- Canvas：`.canvas` 进文件树/Tab/快速切换，JSON Canvas 格式兼容
  Obsidian（text/file/link/group、fromSide/toSide、箭头/颜色/标签，
  未知字段往返保留、解析失败不覆盖原文件）；点阵背景、贝塞尔边 +
  箭头 + 边标签、平移/滚轮与快捷键缩放、拖拽（分组带成员）、
  Shift 框选多选、双击新建文本卡/编辑、连接端口拖拽连线、缩放
  手柄、颜色预设、复制/粘贴/剪切/重复、撤销重做、工具栏与右键
  菜单、文件卡标题+摘要点击打开、图片卡显示图片；新建 Canvas
  命令 + Ribbon + 核心插件开关，示例 Vault 附「ObNote 路线图」画布
- LP widget 补齐：Live Preview 非光标行渲染表格/callout/代码块
  （基础语法高亮 + 复制按钮）/图片与 `.base` embed，与阅读模式
  一致；光标进入或点击 widget 显示源码

### L 批第 3 子批（快捷键重绑 / 侧栏动画 / 模板 / 剩余 P1P2 收尾）

- 快捷键重绑：设置 → 快捷键点击录制组合键（需含平台修饰键或
  Alt），与已有命令冲突时提示并可确认替换（占用者解绑），与固定
  编辑键（复制/撤销/粗体等）冲突直接拒绝；单项/全部恢复默认、
  录制时 Backspace 解绑；覆盖项存 `.obnote/hotkeys.json`
  （缺失/损坏/未知 id 回退默认）；菜单、tooltip、命令面板（每项
  右侧 muted 显示当前绑定）提示全部跟随重绑；新增「切换右侧边栏」
  （默认未绑定）与「插入模板 Alt+E」可绑命令
- 侧栏动画：展开/折叠 ~150ms ease-out 宽度滑动（顶栏段、分隔线、
  中央区同步；内容按最终宽度裁剪不重排抖动；拖拽分隔线吸附跟随
  指针）；新开标签页 ~140ms 淡入（关闭无退出动画，原因见 README）
- 模板核心插件：设置 → 核心插件 → 模板（开关、模板文件夹、新建
  笔记套用默认模板）；Ribbon 入口 +「插入模板」命令 + Alt+E 打开
  选择器（模糊过滤），变量 {{title}}/{{date}}/{{time}}（可带
  YYYY-MM-DD 等格式）替换后插入光标处、一步撤销；新建笔记
  （含快速切换创建）可套默认模板
- 剩余 P1/P2：阅读选字跨块（拖选跨段落/标题/列表/callout，
  高亮按选区边界切分、复制按块拼接，Shift+单击扩选）；LP 光标行
  链接/标签普通点击放光标编辑、Cmd/Ctrl+单击跟随（其他行普通
  点击跟随，hover 手型/下划线同步区分）；历史栈随 workspace
  持久化（per-leaf、上限 100 截断、旧格式回退）；插件侧栏
  schema 控件 tooltip 全量（button/toggle/input/select/list，
  tooltip 字段优先、label/hint 回退）；子菜单 y 几何单源化
  （menu::item_offset_y + 深菜单不漂移单测）；界面字号滑杆真接线
  （chrome/AI/数据/市场/审核/欢迎/schema 文本随之缩放）；字体
  系统栈 + CJK 回退链（mac .SystemUIFont/PingFang、Win Segoe UI/
  微软雅黑、Linux Noto CJK，等宽同理）；索引构建中状态栏 spinner；
  命令面板/设置/插件侧栏滚动条补齐

### L 批第 2 子批（折叠 / 多光标 / 查找替换 / 滚动条 / 分隔线全高）

- 折叠：标题（至下一同级/更高级标题）与列表（更深缩进子项）折叠，
  行首箭头 hover 显示、折叠后常显 +「… N 行」指示，再点展开；
  阅读 + 实时预览生效，源码模式不折叠；状态 per-note 存
  `.obnote/folds.json`（不污染正文，失效行自动修剪）；查找/大纲
  跳转自动展开遮挡的折叠；折叠隐藏光标时光标移至标题行尾
- 多光标：Ctrl/Cmd+单击加光标（链接上仍新标签跟随）、Esc 回单
  光标、同步输入/退格/删除/词删/回车、方向/词/行首尾/上下视觉行
  同步移动、选区与光标共存、复制多选区换行拼接、状态栏光标计数；
  一次编辑一步撤销（连续输入合并）；IME 组字降级主光标，缩进/
  加粗/任务切换等折叠回主光标（简化语义，见 README）
- 查找替换：Ctrl/Cmd+H 替换栏（查找/替换双框、Tab 切换、Enter
  下一个/替换当前、单个替换、全部替换、匹配计数、Aa 大小写与
  .* 正则开关、正则 $1/$name 分组展开、正则错误与无匹配提示）；
  全部替换走编辑器 undo 栈、一次撤销还原；栏聚焦时 Ctrl/Cmd+Z
  可撤销；查找栏打开但失焦不再阻断编辑器打字
- 滚动条：编辑器/阅读/文件树/全局搜索/收藏/右栏细滚动条
  （6px 半透明 thumb、hover 显示、拖拽 thumb、点轨道翻页）
- 侧栏分隔线全高：左右分隔线与拖拽热区贯通顶栏与状态栏
  （绝对定位 overlay），hover/拖拽高亮全高一致；分屏分隔线
  中央区全高、顶栏段线对齐（顶栏段内不拖拽）

### L 批第 1 子批（文件树选中模型 + per-tab 模式 + 持久化）

- 文件树选中模型：Cmd/Ctrl+单击多选切换、Shift+单击范围选（锚点）、
  普通单击单选并打开（打开策略不变；树内 Ctrl/Cmd+单击不再开新
  Tab，中键仍开）；键盘导航（上下移动、Shift 扩选、左右展开/折叠、
  Enter 打开、F2 重命名、Delete 批量删除确认、Esc 还键盘给编辑器）；
  拖拽移动文件/文件夹到目标文件夹（目标高亮、自身/子目录/原位置
  拒绝、链接引用复用重命名重写逻辑同步更新）；多选右键批量删除/
  移动到…子菜单（单选菜单同样有移动到…）
- 模式 per-tab：每 Tab 独立阅读/实时预览/源码，分屏继承源 Tab
  模式，新 Tab 用设置默认模式，workspace.json 持久化每 Tab 模式
  （Leaf.modes 按 rel 键控，旧格式缺字段回退默认）
- 持久化：侧栏折叠/宽度/当前视图（左/右）、文件夹展开状态、文件树
  排序重启恢复（兼容旧 workspace 格式）

### M 批交互修复（审计第 5–9 项）

- 统一 overlay helper（scrim/panel）+ 单一键盘所有者焦点模型
  （active_input）：查找栏/AI/属性/搜索框点外失焦提交、Esc 逐层；
  tooltip 全覆盖（500ms 延迟、快捷键提示、插件 tooltip 真显示）；
  菜单项图标字段 + Tab/文件树/编辑器菜单逐项图标
- 阅读/LP 链接可点（跟随/Ctrl/Cmd+点击新 Tab/中键新 Tab/悬停
  下划线）、任务复选框勾选写回、大纲点击跳转+当前标题高亮、
  标签进全局搜索、per-leaf 历史后退/前进（按钮 +
  Ctrl/Cmd+Alt+←/→）
- 打开策略统一：单击复用未锁定 Tab、锁定新开、已打开聚焦；
  阅读选字复制基础版；文件树新建行内重命名（正文空）、文件夹
  右键重命名/删除、自动展开祖先、树空白右键菜单
- 全局搜索：空查询不列全库、关键词高亮、键盘导航、打开跳匹配；
  面板滚动容器；快速切换模糊+别名+最近排序+无结果创建
- Tab 菜单语义修正（关联选择器、定位不切换、非 md/插件 Tab
  禁用项、错误如实报、禁用不关菜单）；空状态引导；细光标去
  整行高亮；pointer 光标收敛。详见 docs/interaction-fixes.md

### S 批交互修复（审计 P0/P1）

- 浮层系统性穿透修复：全部菜单/子菜单、命令面板、快速切换、设置、
  确认框、插件审批、市场、安装确认、CSV 对话框的 scrim 与面板
  `occlude()`，点外关闭（确认类点外=取消），Esc 关最上层并清
  重命名/合并残留，Cmd/Ctrl+O/P 改 toggle，窗口失焦关菜单/面板
  （模态保留）；菜单项鼠标点击恢复分发
- 默认编辑：出厂默认实时预览，已落盘旧默认一次性迁移（标记位，
  不覆盖迁移后显式选择），设置新增「默认编辑模式」三态，
  Ctrl/Cmd+E 切换阅读/编辑，视图头图标显示目标模式，Tab 菜单补
  「实时预览」三态打勾，Esc 不再切回阅读，分屏新 Leaf 继承模式
- 图标几何：设置真 cog 齿轮且只留 Ribbon 一处入口，真拼图、
  MCP 用 plug 区分，未定义图标名补齐并加全仓扫描测试，文件树
  工具栏 pen-line/排序/折叠方向随状态/定位当前文件，快速切换
  file-search、命令面板 terminal，sparkles 撞车清理（灵感
  lightbulb、状态栏去图标、callout 按 kind 映射、欢迎页 vault），
  锁定 Tab 改 pin
- 编辑器滚动不再被光标闪烁拽回（仅光标移动/编辑时跟随）；
  快捷键补绑 N/W/T/G/K/Shift+F（全局搜索正确路由）/Ctrl+Enter
  切任务/F2/Ctrl+Tab，Shift+P/O/, 不误触发，Mac Cmd 与
  Win/Linux Ctrl 区分、菜单提示按平台
- Tab × 关闭双 stop_propagation，关 active 前 Tab 修正下标，
  唯一 Tab 可关闭到空状态（新建/快速切换/命令面板引导，
  Ctrl/Cmd+T 空标签页），Tab 溢出不再裁剪 +/chevron，
  命令面板/快速切换滚动容器+选中项可见+hover 同步

### P6 三端打包发布

- Release profile（thin LTO / strip / opt-level 3）与体积量化
- 应用图标 `assets/icon.svg` + 三端图标生成脚本（PNG/ico/icns）
- macOS：`ObNote.app` + dmg 打包脚本（ad-hoc 签名、公证流程文档化）
- Windows：Inno Setup 安装包 + 便携 zip，exe 图标/版本资源
- Linux：tar.gz（含 install.sh）/ deb / AppImage 脚本，.desktop 与图标集
- CI / Release workflow 文件（待有 workflow 权限的推送生效，见 docs/release.md）
- 首次运行启动器：新建 Vault（示例笔记）/ 打开已有文件夹 / 示例 Vault / 最近 Vault
- 关于页：检查更新（只查询不自动安装）、复制诊断信息（脱敏）
- 崩溃日志落用户配置目录 `crash.log`
- `docs/release.md` 发布手册（license/首发平台/密钥保管待决策）

### P5 生态：市场 / 签名 / 主题

- `.obnote-plugin` 包（ustar tar）+ Ed25519 签名与四级信任模型，
  CLI `obnote plugin keygen|pack|sign|verify`
- 插件市场：卡片浏览/搜索/详情，远程 JSON 注册表 + 离线内置目录，
  安装默认不启用，更新权限扩张重审批、备份回滚
- 主题 token 包（深/浅/暖纸/墨绿/极简蓝）、Snippets、
  Obsidian theme.css 变量子集导入
- 插件开发热重载与日志面板；JS 社区插件兼容评估文档

### P4 MCP 双向 + AI 生成插件

- MCP Server（stdio + 本地 HTTP token 鉴权，默认关），8 个 typed
  intent 工具，写操作只生成待审核 ChangeSet
- 审核中心：来源徽章、diff、批准落盘、过期保护
- MCP Client：外部 server 工具注册进 Agent（逐次确认/信任开关）
- 声明式插件运行时（动作 DSL、权限最小化强制）
- AI 生成声明式插件与 .base 数据库视图（校验 + dry-run 试运行）

### P3 AI 侧边栏

- OpenAI 兼容 Provider 预设（OpenAI/DeepSeek/通义/智谱/Kimi/
  Ollama/自定义）+ Mock 离线演示，流式输出
- Ask / Edit / Agent 三模式，上下文芯片，中文 BM25 RAG 带引用
- 行内 AI 改写/续写/总结/翻译，ChangeSet diff 逐段审核
- 插件 `ai.complete`（权限复检 + 限流）

### P2 数据层

- typed Properties 面板，保守 YAML（复杂/坏 YAML 只读、行级写回）
- Bases 式 `.base` 数据库视图：表格（就地编辑/排序/筛选/公式列）、
  看板（拖卡写回）、笔记内嵌入
- 附件索引与面板、图片嵌入渲染、粘贴/拖入附件、重命名同步引用
- CSV 导入（列映射 → 每行一篇笔记）
- 插件 Host API `data.query/getProperties/setProperty`

### 框架 1:1 修正（Tab）

- 激活 Tab 与编辑区连通无底边线，非激活分隔竖线
- Tab 右键菜单全项（关闭变体/锁定/分屏/查找/收藏/合并/删除…）
- 通用右键菜单组件（文件树/编辑器共用）
- Tab 拖拽排序/跨分屏/拖到边缘分屏，中键关闭

### P1 插件平台 v1

- 插件包 manifest + main.wasm，权限枚举与 contributes 注册表
- 受限模式 + Vault 外信任/审批记录，逐权限审批
- wasmtime 沙箱（无 WASI、fuel 超时、16MiB 内存、host_call 复检）
- 声明式 Schema UI（视图/设置页/代码块处理器）
- 示例插件 word-stats（wasm 以 base64 文本随仓）

### P0 地基

- 真编辑器内核（光标/选区/撤销/剪贴板/列表续行/自动保存）
- 中文 IME（GPUI EntityInputHandler，组字下划线/候选窗定位）
- 阅读 / Live Preview / 源码三模式
- 常驻内存索引 + 文件监听对账（外部改动同步、冲突横幅、
  重命名更新双链、安全原子写）
- macOS 透明标题栏，红绿灯嵌 32px 顶栏

### S0–S1 骨架

- Obsidian 布局：Ribbon、双侧边栏、标签页工作区、状态栏、
  命令面板、快速切换
- 分屏工作区、侧边栏拖拽改宽、Obsidian 式设置页、深/浅主题
- 统一顶栏与侧边栏切换按钮迁移、连接式激活 Tab

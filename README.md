# obnote

纯 Rust + GPUI 的桌面笔记应用，界面框架与布局对齐 Obsidian（Ribbon / 双侧边栏 /
标签页工作区 / 状态栏 / 命令面板），数据是普通 Markdown 文件，Vault 就是一个文件夹。

当前为 **P1 切片**（插件平台 v1）+ P0 地基：真编辑器（光标/选区/撤销/剪贴板/列表续行）+ 中文 IME
+ 常驻内存索引与文件监听对账（外部改动自动同步、冲突横幅、重命名更新双链）
（EntityInputHandler 组字下划线）+ Live Preview 起步（非光标行隐藏标记），
以及分屏工作区、侧边栏拖拽改宽、Obsidian 式设置页与统一顶栏（32px，
macOS 透明标题栏红绿灯嵌顶栏）。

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
cargo run              # 默认打开 ./sample-vault
cargo run -- /path/to/your/vault   # 打开自己的 Vault
cargo test             # 单元测试（Vault 扫描 / Markdown 解析 / 插件注册表）
```

更新后重新运行：`git pull && cargo run`（依赖变化时 Cargo 会自动重编）。

快捷键：`Ctrl/Cmd+P` 命令面板，`Ctrl/Cmd+O` 快速切换，`Ctrl/Cmd+\` 切换左侧栏，
`Ctrl/Cmd+,` 打开设置，`Ctrl/Cmd+Alt+\` 向右分屏，`Ctrl/Cmd+Alt+-` 向下分屏，
`Ctrl/Cmd+Alt+W` 关闭当前分屏，`Esc` 关闭浮层/回阅读模式。
编辑器：方向键/视觉行上下、Home/End、PageUp/Down、`Ctrl/Cmd+←/→` 按词跳、
Shift 扩选、`Ctrl/Cmd+A` 全选、`Ctrl/Cmd+Z` / `Ctrl/Cmd+Shift+Z` 撤销重做、
`Ctrl/Cmd+B/I` 粗斜体包裹、`Ctrl/Cmd+C/X/V` 剪贴板、Tab/Shift+Tab 缩进、
回车续列表/任务/引用；停打 800ms 自动保存（`Ctrl/Cmd+S` 立即保存）。
视图头图标切换阅读/实时预览，「…」菜单可切源码模式。

配置保存在 Vault 的 `.obnote/` 目录：`settings.json`（设置）与
`workspace.json`（侧边栏宽度/可见性、分屏树与焦点），重启自动恢复。
截图验证可用环境变量 `OBNOTE_DEMO=split|settings|settings-plugins|palette|narrow|topbar-open-light|topbar-closed-light|topbar-open-dark|topbar-split|editor-source|editor-livepreview|editor-ime|index-search|plugin-settings|plugin-approval|plugin-view|tab-light|tab-menu|tab-drag`（plugin-* 需配合 `OBNOTE_CONFIG_DIR` 指向隔离目录）
以对应界面状态启动。

## 已实现

- Obsidian 布局骨架（深色）：44px Ribbon、左 Sidedock（文件/搜索/书签三视图）、
  中央 Tabs 工作区、右 Sidedock（大纲/反链/标签）、底部状态栏
- 文件树真实扫描 Vault：文件夹折叠、选中态、点击切换笔记并同步 Tab/大纲/字数
- Markdown 阅读渲染：标题层级、正文、粗体/斜体/行内代码/高亮、`[[双链]]` 紫色、
  `#标签`、列表与任务勾选、引用、Callout、代码块、表格、frontmatter 属性区
- 大纲、反向链接、标签计数均从 Vault 真实解析；字数真实统计
- 命令面板浮层：键盘上下/回车/Esc、打字过滤、点击执行；快速切换笔记同理
- 左右侧栏折叠/展开；图谱视图占位渲染（节点按链接数定大小，点击打开）
- **真编辑器**（`src/editor.rs` 内核 + GPUI 渲染）：光标闪烁/选区高亮/当前行
  弱高亮、软换行、点击/拖拽/双击选词/三击选行、撤销合并、剪贴板、列表续行、
  自动保存防抖（组字期间不落盘）；每 Leaf 独立光标/滚动，同笔记多 Leaf 文本同步
- **Live Preview 起步**：非光标行隐藏 `##`/`**`/`[[ ]]` 等标记并按阅读样式
  渲染（标题放大、任务框、引用线），光标行显示原文；源码模式等宽字体语法着色
- **中文 IME**：实现 GPUI `EntityInputHandler`（UTF-16 区间换算、marked text
  下划线、候选窗 bounds、组字期快捷键挂起、确认入撤销栈一步）
- **插件平台 v1**（`src/plugin.rs` 注册表 + `src/plugin_host.rs` WASM 宿主 +
  `src/schema_ui.rs` 声明式 UI）：核心插件（图谱/日记/灵感卡片）与第三方
  WASM 插件走同一 manifest/contributes 注册表（命令/Ribbon/状态栏/视图/
  设置页/代码块处理器，命令带权限标注）；第三方插件放
  `<vault>/.obnote/plugins/<id>/`（manifest.json + main.wasm），受限模式
  默认不运行，信任开关与权限审批记录存 Vault 之外，启用时逐项审批；
  wasmtime 沙箱（无 WASI、fuel 超时、16MiB 内存上限、host_call 唯一能力面
  且逐次复检权限）；插件视图/设置/代码块走声明式 Schema 由宿主渲染；
  示例插件 `examples/plugins/word-stats/`（预编译 wasm 以 base64 文本
  `main.wasm.b64` 随仓，`build.sh` 可再生，设置页可一键安装），
  SDK 文档 `docs/plugin-sdk.md`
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
  可读行宽/行宽/默认模式/属性区）、外观（深/浅主题、强调色、界面字号、
  Ribbon/状态栏开关）、文件与链接（新建位置/附件文件夹/链接格式）、
  快捷键（可搜索的只读列表）、核心插件开关（关掉示例插件后 Ribbon/命令/
  状态栏项真实消失）、第三方插件空状态、关于；全部即时生效并落盘

## 未实现 / 已知限制

- **编辑器**：Live Preview 仅行内标记隐藏起步——表格/Callout/代码块/图片
  嵌入的 widget 渲染、属性区编辑、查找替换未做；多光标未做。
- **IME / macOS 待实测**（开发机为 Linux 无真实输入法与 mac 环境）：组字状态机
  已用单元测试覆盖（mark→更新→commit/cancel、UTF-16 换算），但候选窗实际
  定位、拼音/五笔选词上屏、组字期方向键选词需在本机验证——macOS：系统拼音
  在实时预览打「你好世界」看组字下划线与候选窗贴光标；Windows：微软拼音同上；
  Linux：fcitx5/ibus 同上。macOS 另需验证：红绿灯与顶栏 32px 对齐、侧栏关闭时
  左切换钮在红绿灯之后、顶栏拖拽/双击缩放、按钮点击不被拖拽区吞。
- **插件生态后续**：市场目录与签名、JS 社区插件兼容、热重载、AI 生成插件
  在 P5；`network`/`clipboard` 权限已声明但 host 方法 v1 未开放，
  `ai:invoke` 待 P3。Live Preview 代码块 widget 高度为估算（8 行），
  复杂 Schema 可能裁剪或留白；阅读视图无此限制。
- Tab 拖拽排序/跨分屏拖拽、右键菜单、主题包/Snippets、快捷键改键：未做。
- 查找替换、多光标、Tab 拖拽/右键菜单：未做（见编辑器限制）。
- 字体写死 `Noto Sans CJK SC`（Linux 验证环境）；macOS/Windows 需做字体回退表。
- 三端打包（安装包、签名、自动更新）：未做，仅 `cargo run`。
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
src/plugin.rs    插件注册表与示例插件
src/icons.rs     自绘 SVG 图标
sample-vault/    示例笔记库
```

## Tab 框架（1:1 修正）

- 激活 Tab 与编辑区连通：编辑区底色、顶部圆角、左右细边框，**底部无边框线**，顶栏底边框在激活 Tab 处断开（深/浅主题一致）；非激活 Tab 以 faint 竖线分隔，关闭 × 仅激活/hover 显示，Tab 宽随数量压缩（44–200px）溢出靠 chevron 列表；分屏各 Leaf 同规则，非焦点 Leaf 激活 Tab 弱化但仍连通。
- 通用右键菜单组件 `src/menu.rs`：圆角深阴影、分隔线、hover、子菜单、危险项红色、快捷键提示、点外/Esc 关闭、边缘翻转、键盘上下/左右/回车。Tab / 文件树 / 编辑器 / 视图头「…」/ chevron 列表共用。
- Tab 右键菜单全项：关闭/关闭其他/关闭右侧/全部关闭（锁定 Tab 保留）、锁定（pin，不被新打开替换）、关联标签页（与另一 Leaf 联动跟随打开）、阅读/源码打勾切换、在笔记中查找（Ctrl/Cmd+F，计数+上下跳转+高亮；阅读模式自动切 Live Preview；查找框暂不支持中文 IME 组词）、左右/上下分屏（当前 Tab 移入新分屏）、重命名、收藏（`.obnote/bookmarks.json`，左栏书签视图）、将该文件合并到…（二次确认，源文件移入 Vault `.trash`）、增加笔记属性、复制路径子菜单（相对/绝对/Wikilink）、在文件列表中显示当前文件、打开当前笔记的…子菜单（反链/大纲/标签）、使用默认应用打开、在访达/文件管理器中显示、删除文件（二次确认，移入 Vault `.trash`，不进系统回收站）。禁用标注：移动至新窗口、导出为 PDF、打开版本历史。
- Tab 拖拽：同 Leaf 排序、跨 Leaf 移动、拖到 Leaf 边缘四分之一区域分屏打开（紫色落点高亮+跟随影子，Tab 栏内显示插入线）；中键关闭 Tab；双击 Tab 栏空白新建笔记。
- 文件树右键：打开/新标签页/左右/上下分屏打开/重命名/复制路径/删除，文件夹上新建笔记/文件夹。编辑器右键：剪切/复制/粘贴/全选/粗体/斜体/插入链接。

# obnote

纯 Rust + GPUI 的桌面笔记应用，界面框架与布局对齐 Obsidian（Ribbon / 双侧边栏 /
标签页工作区 / 状态栏 / 命令面板），数据是普通 Markdown 文件，Vault 就是一个文件夹。

当前为 **S0 Spike**：验证 GPUI 路线下布局、渲染、交互与插件贡献点是否成立。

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
编辑模式下 `Ctrl/Cmd+S` 保存，`Esc` 关闭浮层/退出编辑。

## 已实现（S0）

- Obsidian 布局骨架（深色）：44px Ribbon、左 Sidedock（文件/搜索/书签三视图）、
  中央 Tabs 工作区、右 Sidedock（大纲/反链/标签）、底部状态栏
- 文件树真实扫描 Vault：文件夹折叠、选中态、点击切换笔记并同步 Tab/大纲/字数
- Markdown 阅读渲染：标题层级、正文、粗体/斜体/行内代码/高亮、`[[双链]]` 紫色、
  `#标签`、列表与任务勾选、引用、Callout、代码块、表格、frontmatter 属性区
- 大纲、反向链接、标签计数均从 Vault 真实解析；字数真实统计
- 命令面板浮层：键盘上下/回车/Esc、打字过滤、点击执行；快速切换笔记同理
- 左右侧栏折叠/展开；图谱视图占位渲染（节点按链接数定大小，点击打开）
- 简易编辑模式：源码编辑（文末追加式输入、退格、回车、Ctrl+S 保存回文件）
- 插件贡献点：Rust trait 注册表，核心命令与示例插件「灵感卡片」通过同一注册表
  贡献 Ribbon 图标 + 命令 + 状态栏项，UI 上真实可见可点
- 示例 Vault：`sample-vault/` 8 篇中文笔记（双链/标签/frontmatter/callout/代码块/表格）

## 未实现 / 已知限制

- **编辑器**：没有 Live Preview（所见即所得）；编辑模式只是源码追加输入，
  无光标定位/选区/撤销。中文 IME 未验证（GPUI 平台层支持 IME，但本应用未接
  EntityInputHandler，S1 专项做）。
- **插件真沙箱**：插件目前是编译期 Rust trait，无 WASM/JS 运行时、无权限审批、
  无市场。注册表形状即未来 WASM 宿主的契约。
- 分屏、拖拽改宽、Tab 拖拽、右键菜单、设置页、主题/Snippets：未做。
- 文件监听、链接重命名自动更新、全文索引：未做（搜索为内存子串匹配）。
- 字体写死 `Noto Sans CJK SC`（Linux 验证环境）；macOS/Windows 需做字体回退表。
- 三端打包（安装包、签名、自动更新）：未做，仅 `cargo run`。
- GPUI 仍是 0.x，升级可能有 breaking API 变化，版本已钉死 `=0.3.0`。

## 结构

```
src/main.rs      应用与全部 UI（布局/交互/命令面板/图谱占位）
src/vault.rs     Vault 扫描、标题/链接/标签解析、反链、字数
src/markdown.rs  Markdown 块/行内解析 → 渲染模型
src/plugin.rs    插件注册表与示例插件
src/icons.rs     自绘 SVG 图标
sample-vault/    示例笔记库
```

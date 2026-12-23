# Changelog

ObNote 的切片式开发记录。版本号以 `Cargo.toml` 为准（当前 0.1.0，
尚未正式发布）；正式发布后按语义化版本在此追加。

## 未发布（0.1.0 开发中）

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

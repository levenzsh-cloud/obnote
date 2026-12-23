# 交互修复对照表（S + M 批）

审计报告：`obnote-interaction-audit.md`（P0/P1/P2 + S/M/L 分批）。
S 批三提交（本地，未推）：`d274430` 图标、`d31c4f2` 交互、
`bd7a529` 文档。M 批见下表第 5–9 项。L 批未做，见文末待办。

验证基线：`cargo build` 零警告；`cargo test` 155 通过
（S 批 148 + M 批新增 7：打开策略、历史栈、链接解析、
任务翻转、模糊匹配、percent 解码、焦点/tooltip 结构守卫；
另扩展标题行号/外链解析断言），1 ignored。

## S 批（已完成）

| 项 | 修复 | 提交 |
| --- | --- | --- |
| 图标几何 | 设置真 cog 且只留 Ribbon 一处、真拼图、MCP 用 plug、refresh-cw、文件树工具栏 pen-line/排序/折叠方向随状态/定位、快速切换 file-search、命令面板 terminal、sparkles 撞车清理（灵感 lightbulb、callout 按 kind、欢迎页 vault）、锁定 Tab 改 pin；图标注册表 + 全仓源码扫描测试，未定义图标名补齐 | d274430 |
| 浮层穿透 | 全部菜单/子菜单、命令面板、快速切换、设置、确认框、插件审批、市场、安装确认、CSV 对话框 scrim 与面板 `occlude()`，点外关闭（确认类点外=取消），Esc 关最上层，窗口失焦关瞬态浮层（模态保留）；菜单项鼠标点击恢复分发 | d31c4f2 |
| 默认编辑 | 出厂默认实时预览，旧默认一次性迁移（标记位，不覆盖迁移后显式选择），设置「默认编辑模式」三态，Ctrl/Cmd+E 切换，视图头图标显示目标模式，Tab 菜单三态打勾，Esc 不退出编辑，分屏新 Leaf 继承模式 | d31c4f2 |
| 快捷键 | 补绑 N/W/T/G/K/Shift+F（全局搜索正确路由）/F2/Ctrl+Tab/Ctrl+Enter 切任务；Shift+P/O/, 不误触发；Mac Cmd 与 Win/Linux Ctrl 区分，菜单提示按平台；Cmd/Ctrl+O/P 改 toggle | d31c4f2 |
| Tab | × 双 stop_propagation，关 active 前 Tab 修正下标，唯一 Tab 可关到空状态（引导 + Ctrl/Cmd+T 空标签页），溢出不再裁剪 +/chevron | d31c4f2 |
| 面板/编辑器 | 命令面板/快速切换滚动容器+选中可见+hover 同步；全局搜索焦点路由；编辑器滚动仅光标移动/编辑时跟随，不被闪烁拽回 | d31c4f2 |
| 文档 | README 快捷键/默认模式、CHANGELOG S 批、欢迎页快捷键守卫、零警告 | bd7a529 |

## M 批（本次）

### 5. overlay helper + 焦点模型 + tooltip + 菜单图标

- 统一 `overlay_scrim(id)` / `overlay_panel(cx)`（`src/main.rs`）：
  scrim `occlude()` 全屏、点外关闭（确认=取消）；面板
  `occlude()` + 左右键 mouse-down stop_propagation。菜单/子菜单、
  确认、命令面板、设置、插件审批、市场、安装确认、CSV 全部改走
  helper；结构测试 `overlay_scrims_and_panels_occlude` 守卫。
- 焦点模型：单一键盘所有者 `ActiveInput`
  （None/Search/Find/Ai/Prop/Plugin/SettingsField/Palette/
  TreeRename/BaseCell/AssetRename）。`set_active_input` 同步旧镜像
  标志（search_focused/ai.input_focused/find.focused）、切走时提交
  属性/树重命名/资产重命名/Base 单元格编辑、清插件输入与设置字段；
  同类内联编辑重复进入先提交旧的。根节点左键 mouse-down 做
  点外失焦（80ms 守卫跳过刚聚焦的那次点击；palette 模态自管）。
  查找栏点击聚焦、失焦边框变灰且不再劫持键盘；AI 输入、搜索框、
  属性、设置字段、Base 过滤/单元格、资产重命名、插件 schema 输入
  全部接入。Esc 逐层：菜单 > 确认 > 市场 > CSV > 审批 > palette >
  设置 > active_input > 阅读选区。
- tooltip 全覆盖：`icon_button` 强制带 tooltip 参数，GPUI 原生
  tooltip 500ms 延迟，Obsidian 式深色 pill（12px、边框、阴影），
  含快捷键提示（如「命令面板 Ctrl+P」「快速切换 Ctrl+O」，
  按平台显示 Cmd/Ctrl）。覆盖 Ribbon、顶栏、文件树工具栏、视图头
  （含后退/前进 Alt+←/→）、Tab +/chevron、查找栏、AI 侧栏、
  审核面板；插件 Ribbon 项真显示贡献的 `tooltip` 字段。
  截图状态 `OBNOTE_DEMO=tooltip`。
- 菜单图标：`menu.rs` `MenuItem.icon` 字段 + builder，渲染加
  18px 图标列（checked 列保留，danger 红、disabled 灰）；
  Tab/文件树/编辑器/更多/Tab 列表/属性类型菜单逐项图标；
  菜单宽度 248→264；禁用项点击吞事件不关菜单。

### 6. 链接/任务点击、大纲、标签、历史

- 阅读模式：`InteractiveText` 交互 span，wikilink/Markdown 链接/
  裸 URL/标签可点——普通点击跟随、Ctrl/Cmd+点击新 Tab、中键新
  Tab、悬停手型+下划线；拖选结束不误跟随。LP 模式单击链接跟随
  （Ctrl/Cmd 新 Tab、中键新 Tab、悬停手型+下划线），源码模式
  Ctrl/Cmd+点击跟随（普通点击放光标）；双击/三击选词/选行、
  Shift 扩选不受影响。外链走系统浏览器，失败如实报状态栏；
  未解析 wikilink 在当前笔记同目录创建空笔记并打开（Obsidian
  行为）；anchor 跳标题。
- 任务复选框：阅读与 LP 均可勾选，按源行号翻转并写回文件，
  同步所有同文件编辑器、保留光标行列、更新索引。
- 大纲：`Heading` 带全文行号/字节偏移，点击跳转（编辑移光标+
  跟随，阅读滚动定位）；当前标题高亮随光标（编辑）/滚动比例
  估算（阅读，见未修清单）。
- 标签点击进全局搜索 `#tag` 筛选（精确或子标签前缀命中）。
- 历史：per-leaf `NavHistory`（上限 100、分支清 forward、重命名/
  删除同步），视图头后退/前进按钮按可用性启用，`Ctrl/Cmd+Alt+←/→`
  路由历史不被词移吞（`global_shortcut` 单测守卫）。

### 7. 打开策略、阅读选字、文件树新建

- 统一 `open_note_with(rel, OpenMode)` + 纯函数 `open_policy`：
  单击复用当前 Tab（未锁定替换、锁定新开）、Ctrl/Cmd+单击新 Tab、
  中键新 Tab、已在任意 Leaf 打开则聚焦已有 Tab。文件树/搜索/
  反链/出链/书签/图谱/快速切换/链接语义一致；关联 Leaf 跟随；
  打开自动展开文件树祖先、记录历史与最近笔记。
- 阅读选字（基础版）：块内拖选高亮、Ctrl/Cmd+C 复制、
  Ctrl/Cmd+A 全选、右键菜单复制/全选、Esc 清选区。
- 文件树新建：新建笔记正文为空并立即行内重命名（文件夹同理）；
  文件夹右键新建笔记/文件夹、重命名、复制路径、文件管理器显示、
  删除（确认框显示内部笔记数，移入 `.trash`）；树空白右键新建
  笔记/文件夹；F2 与右键重命名均行内编辑；空文件夹/空 vault
  显示引导。

### 8. 全局搜索、滚动容器、快速切换、Tab 溢出

- 全局搜索：编辑模式可打字（active_input=Search 独占键盘），
  空查询只显示提示不列全库，结果标题/snippet 关键词高亮，
  键盘上下导航+回车打开选中项，点击/Ctrl/Cmd+点击/中键打开并
  跳首个匹配处（编辑器选中匹配），结果区滚动容器。
- 面板滚动：搜索结果、阅读模式、右栏（大纲/反链/标签同一滚动
  容器）均可滚动；大纲/反链/标签空状态引导。
- 快速切换：模糊匹配（子序列打分，连续/词首加分）覆盖标题/
  别名/路径，空查询最近优先其次 mtime，非空最近小幅加分，
  hint 显示别名，无精确标题时追加「创建新笔记「…」」项
  （回车/点击均可，创建空笔记并打开）。
- Tab 溢出：S 批已修（+/chevron 不裁剪），本批截图复核通过。

### 9. P1/P2 顺手项

- Tab 菜单语义：关联标签页改子菜单选择器（列其他 Leaf 及当前
  笔记、checked 标当前目标、可取消；单分屏显示禁用说明）；
  「在文件列表显示」只展开/定位不切换 Tab；`.base/.canvas` 等
  非 md 禁用阅读/LP/源码/查找/重命名/合并/加属性；插件/空 Tab
  禁用复制路径等笔记专属项；默认应用/文件管理器打开失败如实报
  状态栏；禁用项点击不关菜单。
- callout 图标：S 批已做（按 kind 映射）。
- 空状态：空 vault、空文件夹、大纲、标签、反链、出链、空笔记
  均有引导文案。
- 光标：当前行整行高亮移除，caret 改 1.5px 文本色无圆角。
- pointer 收敛：全仓 `cursor_pointer` 仅保留任务复选框；
  树/Tab/菜单/按钮箭头，链接手型，编辑/输入 IBeam。

## 未修 / 限制清单

- 阅读选字仅单块拖选 + 全选基础版；跨块选择、代码块/表格内
  选择未做；表格单元格内链接尚不可点。
- 阅读模式大纲当前标题高亮按滚动比例估算，非精确块位置。
- LP 模式光标所在行链接普通点击也会跟随，编辑链接文本需用
  方向键进入或切源码模式（Mac 待验手感）。
- embed/图片点击未系统处理；未解析链接自动建空笔记对附件型
  目标的边界待验。
- 历史不持久化（重启清空）；分屏/图谱/插件 Tab 的历史行为
  仅覆盖笔记打开路径。
- 插件侧栏等次级图标按钮 tooltip 未全量覆盖（Ribbon/顶栏/
  工具栏/视图头/AI/审核已覆盖）。
- 新建笔记会替换当前未锁定 Tab 并行内重命名（与打开策略一致，
  待 zhao 确认手感）。

## L 批待办（本批不做）

- 文件树多选 / 拖拽移动 / 键盘模型
- 模式 per-tab 持久化
- 代码折叠 / 多光标
- 快捷键重绑
- 侧栏动画
- 模板功能

## Mac 待验点

- Cmd 修饰键全路径：Cmd+点击链接/文件新 Tab、Cmd+Alt+←/→ 历史、
  tooltip 中 Cmd 提示文案。
- tooltip 500ms 延迟与位置（GPUI 原生定位）在 Retina 下的表现。
- 中键新 Tab（触控板无中键时靠 Cmd+点击替代）。
- LP 链接单击跟随与编辑链接文本的冲突手感。
- 阅读拖选/Cmd+C、任务勾选写回、文件夹删除进 `.trash`。
- 点外失焦：查找栏/AI/属性/搜索框点编辑器后键盘归还编辑器。
- 默认应用打开 / 在访达中显示的失败提示。

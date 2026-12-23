# 交互修复对照表（S + M 批）

审计报告：`obnote-interaction-audit.md`（P0/P1/P2 + S/M/L 分批）。
S 批三提交（本地，未推）：`d274430` 图标、`d31c4f2` 交互、
`bd7a529` 文档。M 批见下表第 5–9 项。L 批第 1 子批（文件树
选中模型 + per-tab 模式 + 持久化）、第 2 子批（折叠/多光标/
查找替换/滚动条/分隔线全高）、第 3 子批（快捷键重绑/侧栏
动画/模板/剩余 P1P2 收尾）见下。L 批待办已清零。

验证基线：`cargo build` 零警告；`cargo test` 212 通过
（196 + L3 新增 16：快捷键冲突/持久化/路由/标签 6、模板变量/
列表 3、动画插值 3、阅读跨块选区 2、菜单 y 几何 1、历史
持久化往返 1），1 ignored。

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

## 未修 / 限制清单（L3 后）

- 阅读选字已跨块（L3）；代码块/表格内仍不能起选/扩选（跨选
  复制包含其纯文本）；表格单元格内链接尚不可点；拖选不自动
  滚动视口。
- 阅读模式大纲当前标题高亮按滚动比例估算，非精确块位置。
- embed/图片点击未系统处理；未解析链接自动建空笔记对附件型
  目标的边界待验。
- 历史已持久化（L3）；分屏/图谱/插件 Tab 的历史行为仅覆盖
  笔记打开路径。
- Tab 关闭无退出动画：布局树同步移除 Tab 并持久化，折叠幽灵
  需延迟移除并处理持久化/焦点时序，暂未做（打开有淡入）。
- 模板：新建套模板时 `{{title}}` 按初始名（未命名/快速切换
  标题）替换，行内改名不回写正文；日期/时间经系统 `date`
  取本地时间，Windows 无该命令时回退 UTC。
- 界面字号滑杆已接线 chrome/AI/数据/市场/审核/欢迎/schema
  的 13px 级文本与根字号；12px 次级文本与编辑器正文不随之缩放。
- 新建笔记会替换当前未锁定 Tab 并行内重命名（与打开策略一致，
  待 zhao 确认手感）。

## L 批第 1 子批（本次）

- 文件树选中模型（`src/tree_select.rs` 纯逻辑 + 单测）：普通单击
  单选并打开（打开策略不变）、Cmd/Ctrl+单击 toggle 多选（树内
  不再开新 Tab，中键仍开，Obsidian 行为）、Shift+单击锚点范围选；
  多选高亮 bg_active、键盘光标行 accent 强高亮。键盘：树聚焦时
  ↑↓ 移动选中、Shift+↑↓ 扩选、←→ 折叠/展开（或跳父/子行）、
  Enter 打开（Ctrl/Cmd+Enter 新 Tab，保持树聚焦）、F2 行内重命名、
  Delete/Cmd+Backspace 批量删除确认、Esc 还键盘给编辑器；普通
  单击打开文件后键盘归编辑器，避免 Delete 误删。
- 拖拽移动：拖选中项（多选整组）到文件夹/文件所在文件夹/树空白
  （根目录），目标行 accent 高亮、非法目标（自身/子目录/原位置/
  同名冲突）红高亮并拒绝，幽灵标签显示目标；移动复用重命名
  逻辑（索引前缀重映射、Tab/编辑器/历史/书签引用、入链
  重写），文件夹移动同步折叠状态与选中。右键：未选先单选，
  多选出批量菜单（已选 N 项/移动到…子菜单/删除 N 项），单选
  菜单也加移动到…（文件夹列表上限 24，其余拖拽）。
- 模式 per-tab：`Leaf.modes: BTreeMap<rel, TabMode>` 随 layout
  存 workspace.json（按 rel 键控，Tab 重排/关闭不串位，关闭即
  丢弃、重开回默认；持久化前修剪 stale 键）。聚焦已有 Tab 保
  模式、原地替换导航保模式、追加新 Tab 记录设置默认、分屏
  （含 Tab 拖拽分屏/跨组移动）继承源 Tab 模式；Tab 菜单模式
  勾选与应用针对被点 Tab 本身。旧 workspace 无 modes 字段回退
  设置默认。
- 持久化：WorkspaceState 新增 left_view/right_view/collapsed_dirs/
  sort_by_mtime（宽度/可见性原已持久化），全部视图切换/折叠/
  排序入口补 persist；旧格式缺字段回退 files/outline/全展开/
  名称排序。截图状态 `OBNOTE_DEMO=tree-multiselect`。

## L 批第 2 子批（本次）

- 折叠（`src/fold.rs` 纯逻辑）：标题折至下一同级/更高级标题
  （尾部空行保留）、列表折更深缩进子项（空行仅在有更深内容时
  收）；frontmatter/代码围栏内不折。箭头在行首 gutter，hover
  显示、折叠后常显，折叠指示「… N 行」（LP 行尾后缀/阅读
  pill）；阅读 + LP 生效，源码不折。状态 per-note 内存 +
  `.obnote/folds.json` 持久化（行号键控，不污染正文；打开笔记
  时修剪失效行，大幅编辑后最坏丢折叠不误藏）。查找跳转/大纲/
  搜索命中自动展开遮挡折叠；折叠藏住光标时光标移标题行尾；
  隐藏行无布局信息，鼠标/上下移动只落可见行。阅读列表折叠
  只收更深列表项（续行段落不收，简化）。截图状态
  `OBNOTE_DEMO=folding`（箭头强制可见）。
- 多光标（`editor.rs`）：Cmd/Ctrl+单击加光标（链接上仍新标签
  跟随、任务框仍勾选）、Esc 回主光标（最早选区为主光标，IME/
  滚动跟随它）、同步输入/退格/删除/词删/回车（回车不续列表）、
  左右/词/行首尾/文档首尾/上下视觉行同步移动、碰撞合并、
  选区与光标共存、复制多选区换行拼接、剪切/粘贴同步、状态栏
  「N 个光标 · Esc 取消」。一次多光标编辑一步撤销（连续输入
  合并、undo 恢复光标集）。边界：IME 组字降级主光标（marked
  只在一处；组字中加光标无效）、平台显式 range 提交折叠回主
  光标、缩进/反缩进/加粗斜体/任务切换/双击选词折叠回主光标、
  Shift+单击扩选折叠回主光标。
- 查找替换（`src/find_replace.rs`，regex crate 已在依赖树）：
  Ctrl/Cmd+H 替换栏（查找+替换双框、Tab 切换、Enter 下一个/
  替换框内 Enter 替换当前、单个替换后跳下一个、全部替换、
  计数 n/N、Aa 大小写、.* 正则、正则 `$1`/`$name`/`$$` 展开、
  正则错误红字提示、无匹配「无结果/无匹配未替换」、替换结果
  消息）；普通模式字面匹配、零宽正则匹配跳过、^$ 多行锚点。
  全部替换单 undo 步（栏聚焦时 Ctrl/Cmd+Z 直达编辑器撤销）。
  匹配结果缓存（文本哈希键控）不高频重扫。顺手修：查找栏打开
  但失焦时编辑器打字被 `accepts_text_input` 阻断。查找/替换框
  中文 IME 组词仍不支持（与搜索框一致，key_char 直入）。
  截图状态 `OBNOTE_DEMO=replace`。
- 滚动条（`src/scrollbar.rs` 纯几何）：编辑器/阅读/文件树/
  全局搜索/收藏/右栏 overlay 细滚动条，6px 半透明 thumb
  （最小 24px）、12px hover 轨道、容器 hover 显示、拖拽 thumb
  （根节点 mouse-move 跟踪）、点轨道按 90% 视口翻页、内容不
  溢出不显示。几何由 ScrollHandle bounds/max_offset/offset
  驱动，首帧 bounds 为零时下一帧出现。命令面板/设置/插件侧栏
  滚动区未加（次级面板）。
- 侧栏分隔线全高（zhao 反馈，Obsidian 实拍）：左右分隔线改
  绝对定位 overlay（x = ribbon+左宽 / 窗宽−右宽），线与 5px
  拖拽热区从窗口顶贯通顶栏、中间区、状态栏到底，hover/拖拽
  accent 高亮全高一致，双击复位保留；侧栏隐藏时不画。分屏
  分隔线检查：中央区全高（render_node h_full）、顶栏叶段间
  静态线与中央线 x 对齐贯通顶栏，顶栏段内不可拖（拖拽在
  中央区），状态栏不贯通分屏线（中央区范围）。截图状态
  `OBNOTE_DEMO=divider`（强制 accent 模拟 hover）。

## L 批第 3 子批（本次，L 批收尾）

- 快捷键重绑（`src/hotkeys.rs` 纯逻辑）：23 个可绑命令（新增
  切换右侧边栏默认未绑定、插入模板 Alt+E）；设置→快捷键点击
  chip 录制（需平台修饰键或 Alt、Esc 取消、Backspace 解绑、
  修饰键单独按下继续等待），与命令冲突弹横幅确认替换（占用者
  解绑）或取消，与固定编辑键（复制/剪切/粘贴/全选/撤销/重做/
  粗斜体/保存/切换任务）冲突红字拒绝；单项恢复默认（rotate-ccw，
  自定义带「已自定义」徽标）/全部恢复；覆盖项存
  `.obnote/hotkeys.json`（`mod+shift+f` 形式、null 解绑，缺失/
  损坏/未知 id/坏绑定回退默认）；路由走热键表（精确修饰键匹配，
  Shift/Alt 变体不穿透）；菜单/tooltip/空状态/顶栏提示与命令
  面板每项右侧 muted 快捷键列全部读当前绑定。无绑定的注册表
  命令在设置页下半区只读列出。截图状态
  `OBNOTE_DEMO=settings-hotkeys`（录制 + 冲突横幅 + 固定键错误
  三态同框）。
- 侧栏动画（`src/anim.rs` 纯插值）：展开/折叠 ~150ms ease-out
  cubic 宽度滑动，中央在 render 检测目标宽度变化启动（顶栏
  按钮/快捷键/命令/标签搜索等所有切换路径一致），顶栏段、
  全高分隔线、中央区 rect 同步跟随；内容按最终宽度渲染、容器
  按动画宽度 overflow 裁剪（右栏右锚定），文本不重排抖动；
  分隔线拖拽吸附指针不动画；中途反向从当前宽度重定向；16ms
  GPUI executor tick，动画结束自停。新开 Tab ~140ms 淡入；
  Tab 关闭无退出动画（原因见未修清单）。
- 模板核心插件（`src/templates.rs`）：core.templates 注册表
  插件（Ribbon layout-template 图标 +「插入模板」命令，可在
  核心插件页开关）；设置项模板文件夹（默认 `模板/`，递归列
  .md、显示相对名与找到计数）、新建笔记套用开关 + 默认模板
  路径；选择器复用命令面板 Templates 模式（模糊过滤、空状态
  引导设置）；变量 `{{title}}`/`{{date}}`/`{{time}}`（空格
  容忍、大小写不敏感、`{{date:YYYY年MM月DD日}}` 格式、未知
  占位符原样保留），本地时间经系统 `date`（无则 UTC 回退）；
  插入光标处一步撤销（阅读模式先切 LP）；新建笔记（文件树/
  命令/快速切换创建）套默认模板可选。
- 剩余 P1/P2：阅读选字跨块（`src/reading.rs`：anchor/head 为
  (块, 偏移) 点，块号为 parse 下标，callout 行带块内偏移；
  高亮按选区边界切分 span 不整段染色；复制按块拼接、空文本
  块跳过；Shift+单击扩选、全选同模型）；LP 光标行链接/标签
  语义（普通点击放光标编辑、Cmd/Ctrl+单击新标签跟随、中键
  新标签，其他行普通点击跟随；hover 手型/下划线仅非光标行）；
  历史持久化（workspace.json `histories` 按 leaf id 存栈、
  上限 100 截断、空栈不落盘、恢复时过滤已消失 leaf、旧格式
  回退空）；插件侧栏 tooltip 全量（schema button/toggle/
  input/textarea/select 选项/list 可点行，`tooltip` 字段优先、
  label/hint/placeholder 回退，500ms 深色 pill 与主 UI 一致）；
  子菜单 y 漂移（`menu::item_offset_y` 单源几何，渲染与子菜单
  定位共用，深菜单 19 行不漂移单测锁定——审计时的 28px 累加
  此前已改 30px，本批锁定防回归）；UI 字号滑杆真接线（根字号
  + 全仓 13px 级 chrome 文本改 `ui_fs()`，菜单/面板标题
  ui+1，schema 经 SchemaTheme 传入）；字体系统栈（mac
  `.SystemUIFont`+PingFang SC、Win Segoe UI+微软雅黑、Linux
  Noto Sans CJK SC，等宽 SF Mono/Consolas/Noto Sans Mono CJK，
  全部带 CJK 回退链，编辑器 shaping 与根节点同源）；加载
  spinner（索引构建中状态栏八点旋转 spinner +「索引构建中…」，
  120ms poll 驱动重绘）；命令面板/设置/插件侧栏滚动条补齐
  （overlay 细滚动条与 L2 同款，hover 显示、拖拽/翻页）。

## L 批待办

- 已清零。剩余为未修/限制清单中的简化语义与 Mac 待验项。

## Mac 待验点

- Cmd 修饰键全路径：Cmd+点击链接/文件新 Tab、Cmd+Alt+←/→ 历史、
  tooltip 中 Cmd 提示文案。
- tooltip 500ms 延迟与位置（GPUI 原生定位）在 Retina 下的表现。
- 中键新 Tab（触控板无中键时靠 Cmd+点击替代）。
- LP 链接单击跟随与编辑链接文本的冲突手感。
- 阅读拖选/Cmd+C、任务勾选写回、文件夹删除进 `.trash`。
- 点外失焦：查找栏/AI/属性/搜索框点编辑器后键盘归还编辑器。
- 默认应用打开 / 在访达中显示的失败提示。
- L1：Cmd+单击多选/Shift 范围选、拖拽移动手感、树键盘导航
  （Enter 后保持树聚焦、Esc 还键盘）与 Delete 批量确认。
- L2：Cmd+单击加光标（与链接跟随的区分手感）、多光标下中文
  IME 组字降级主光标的实际表现、折叠箭头 hover 区域、滚动条
  拖拽/轨道翻页手感、分隔线在顶栏/状态栏区的拖拽（红绿灯
  附近热区是否误触）、Cmd+H 替换栏 Tab/Enter 流。
- L3：快捷键录制时 Cmd 组合键的 GPUI key 名（符号键/Tab/方向键
  显示与路由）、⌘⇧⌥ 标签排版、侧栏动画在 Retina 下的流畅度与
  顶栏段跟随（红绿灯区）、系统字体栈实际观感（.SystemUIFont +
  PingFang 回退是否生效）、LP 光标行链接点击手感、模板
  {{date}} 本地时区正确性、阅读跨块拖选手感。

# ObNote 插件 SDK v1

**TSX 是 ObNote 唯一公开插件轨道。** 插件是 React 式 TSX 源码
（`kind: "tsx"`，入口 `main.tsx`），宿主 QuickJS 沙箱运行，JSX 映射
宿主组件原生渲染，见文末「TSX 插件」节。零构建：改 `.tsx` 即装，
开发期热重载保 hook 状态。

分发走 GitHub / 市场注册表（类似 Obsidian）：作者把源码包
（manifest + `.tsx`，`.obnote-plugin` 格式）发到 GitHub，用户在
应用内市场浏览安装，或在 设置 → 第三方插件 →「从 GitHub 安装」输入 owner/repo 从 Release 直接安装（资产约定见 docs/market-publishing.md「GitHub Release 直接发布」）；注册表钉 commit + Ed25519 签名 + 逐文件摘要 +
吊销列表，安装不自动启用，启用时逐项审批权限。源码包可审计是
刻意的设计：安装前能读代码、版本间能 diff，恶意插件藏不住。
外部 AI 工具（Claude Code 等）可按本文 + `docs/obnote.d.ts` 直接
写插件；应用内不再提供 AI 生成插件入口（AI 聊天/Agent/MCP 与
生成数据库视图保留）。

历史轨道处置：

- **WASM 已移除**：`kind: "wasm"`（`main.wasm`）拒载，宿主给出迁移
  提示——改用 TSX 重写（`obnote plugin scaffold <id>` 生成骨架）。
- **声明式退出公开面**：`kind: "declarative"`（`plugin.json` 动作
  DSL）为内部兼容轨道，已装插件保留运行（安全模型不变），但不再
  提供 scaffold、市场新装与 SDK 宣传；新插件一律 TSX。原声明式
  示例（daily-quote 等）已改写为 TSX。

示例（全部 TSX）：`examples/plugins/calendar/`（一方日历：宿主
Calendar 富组件 + 属性日期/每日笔记，含 `calendar.test.ts` mock
测试示范）、`task-board/`（任务看板）、
`word-stats/`（字数统计）、`note-browser/`、`daily-review/`、
`tag-cloud/`、`random-note/`、`daily-quote/`（网络+事件+定时+
菜单/热键/片段/字符串表）。

UI 由组件渲染为 Schema，宿主用原生组件渲染并跟随主题。

## 插件包

```
<vault>/.obnote/plugins/<id>/
├── manifest.json   # 必需（kind: "tsx"）
├── main.tsx        # 必需，可带同目录 .ts/.tsx 模块
├── README.md       # 可选
└── data.json       # 宿主维护：storage.get/set 的插件私有 KV
```

启动时扫描发现；坏 manifest、缺 `main.tsx`、`kind: "wasm"`（拒载并
提示迁移 TSX）、id 与文件夹不一致、未知权限、`minAppVersion` 过高、
TSX 包静态校验不过（见下）
都会在「设置 → 第三方插件」灰显并给出原因，不会崩溃。

**受限模式**：每 Vault 默认不运行第三方插件代码。信任开关存在 Vault 之外
（`~/.config/obnote/trusted-vaults.json`，macOS 为
`~/Library/Application Support/obnote/`，按 Vault 路径 + 创建时间键控），
Vault 不能自行开启。安装不自动启用；启用时逐项审批权限；manifest 权限扩大
需重新审批；审批记录同样存在 Vault 之外。

## manifest.json

```json
{
  "id": "word-stats",
  "name": "字数统计",
  "version": "0.1.0",
  "author": "ObNote",
  "description": "统计 Vault 字数与标签",
  "minAppVersion": "0.1.0",
  "apiVersion": "1.0",
  "permissions": ["vault:read", "editor:read", "editor:write"],
  "contributes": {
    "commands": [{"id": "insert-stats", "title": "插入字数统计", "hint": "可选", "hotkey": "mod+shift+j"}],
    "ribbon": [{"icon": "type", "tooltip": "字数统计", "command": "view:stats", "contextCommand": "refresh"}],
    "statusBar": [{"text": "字数统计已启用", "command": "view:stats"}],
    "views": [{"id": "stats", "title": "字数统计", "icon": "type", "placement": "sidebar"}],
    "settingsPage": true,
    "codeBlockProcessors": [{"language": "wordstats"}],
    "editorMenu": [{"id": "insert", "title": "插入字数", "command": "insert-stats", "icon": "type"}],
    "fileMenu": [{"id": "count", "title": "统计此文件", "command": "insert-stats"}],
    "events": ["noteChanged", "activeNoteChanged"],
    "schedules": [{"id": "morning", "title": "每天 9 点", "spec": "0 9 * * *", "command": "insert-stats"}],
    "snippets": [{"id": "quote", "name": "引用卡片", "trigger": ";quote", "body": "> [!quote] {{title}}\n> $0"}],
    "keybindings": [{"command": "insert-stats", "key": "mod+shift+u", "when": "editorHasSelection"}],
    "localizations": {"zh": {"title": "字数统计"}, "en": {"title": "Word Stats"}}
  }
}
```

- `id`：小写字母/数字/`-_.`，必须与文件夹名一致。
- `ribbon[].command`：`commands` 中的 id，或 `view:<viewId>` 打开视图；
  `contextCommand` 为 Ribbon 右键命令。`statusBar[].command` 使状态栏项可点击。
- `commands[].hotkey`：建议热键（如 `mod+shift+j`，`mod`=⌘/Ctrl）。进入
  设置 → 快捷键重绑表；与现有绑定冲突的建议会被丢弃（插件不能靠安装抢键），
  用户可改绑/解绑，改绑按 `plugin:<插件id>:<命令id>` 持久化。
- `editorMenu`/`fileMenu`：编辑器/文件树右键菜单项，`command` 必须是已声明
  命令；触发时命令 payload 带 `context`（editor：`{path, selection}`；
  file：`{path, isDir}`），handler 参数 `args.context` 读取。
- `events`：订阅宿主事件，见下「事件与定时任务」。
- `schedules`：定时任务，见下。
- `when`：`commands`/`ribbon`/`statusBar`/`editorMenu`/`fileMenu`/
  `snippets`/`keybindings` 每项可带上下文条件，false 时隐藏/不触发，
  见下「when 条件」。
- `snippets`：文本片段，见下「文本片段」。
- `keybindings`：命令的额外快捷键建议，见下「快捷键贡献」。
- `localizations`：中英字符串表，见下「本地化」。

## when 条件

贡献项的 `when` 是无副作用的上下文表达式，宿主在渲染/分发时
求值，false 则该项隐藏（命令面板/Ribbon/菜单/状态栏/片段补全）
或不触发（快捷键）。语法：`!`、`&&`、`||`、括号、
`键 == '值'` / `键 != null` / `函数('参数')`，`&&` 优先于 `||`。

| 键 | 类型 | 含义 |
|---|---|---|
| `activeNote` | string/null | 当前笔记 Vault 相对路径 |
| `hasActiveNote` | bool | 是否有当前笔记 |
| `view` | string | `markdown`/`canvas`/`base`/`graph`/`plugin`/`empty` |
| `mode` | string | `reading`/`livePreview`/`source`（非 Markdown 为空串） |
| `editorHasSelection` | bool | 编辑器有非空选区 |
| `vaultTrusted` | bool | 当前 Vault 已信任（非受限模式） |
| `noteHasTag('x')` | bool | 当前笔记带标签 x（`#` 可省，父标签匹配子标签） |
| `noteInFolder('项目')` | bool | 当前笔记在该文件夹下 |

例：`"when": "view == 'markdown' && mode != 'reading'"`、
`"when": "editorHasSelection || noteHasTag('项目')"`。
语法错误拒绝加载；未知键求值恒为 false（`plugin check` 警告）。

## 文本片段

`contributes.snippets`：`{id, name, trigger, body, description?, when?}`。
编辑器输入 `trigger` 前缀时弹出补全（↑↓ 选择、Enter/Tab 插入、
Esc 关闭），选中后触发词被 `body` 替换，一步 undo；命令面板
「插入片段：<name>」也可插入（替换选区）。`body` 支持模板变量
`{{title}}`/`{{date}}`/`{{time}}`（含 `{{date:YYYY-MM-DD}}` 格式）
与 `$0` 光标落点（`$$` 为字面 `$`）。贡献片段必须声明
`editor:write` 权限——插入是编辑器写，批准弹窗会展示触发词清单；
触发词同插件内不可重复、不可含空白。

## 快捷键贡献

`contributes.keybindings`：`{command, key, when?}`，为已声明命令
加额外建议键（`commands[].hotkey` 之外可多个）。与建议热键同规矩：
进设置 → 快捷键重绑表、冲突建议丢弃（不抢键）、用户可改绑/解绑。
带不同 `when` 的两个绑定可共用同一组合键，分发时取上下文匹配者。

## 本地化

`contributes.localizations`：`{"zh": {"title": "字数统计"},
"en": {"title": "Word Stats"}}`。跟随设置 → 外观 → 插件界面语言
（宿主界面暂未全量翻译，只影响插件文案）；回退顺序
应用语言 → en → zh → 任一表 → key 本身。取用方式：

- TSX：`await obnote.t("title")`、`await obnote.locale()`；
- host 方法 `i18n.t` 无需权限（只读插件自己的字符串表）。
- `networkDomains` / `allowLocalNetwork`：网络范围声明，见「网络围栏」。
- `views[].placement`：`sidebar`（右侧边栏）或 `center`（中央标签页）。
- `icon`：宿主图标名（search/file-search/graph/git-fork/calendar/calendar-days/calendar-clock/command/terminal/file/file-plus/folder/bookmark/settings/panel-left/panel-right/square-pen/pen-line/folder-plus/arrow-down-up/arrow-up-down/arrow-up-narrow-wide/fold/chevrons-down-up/chevrons-up-down/arrow-left/arrow-right/ellipsis/book-open/x/chevron-down/chevron-up/chevron-right/plus/link/list/tag/tags/sparkles/lightbulb/pen/eye/check/arrow-up-right/vault/columns/rows/keyboard/puzzle/plug/server/info/sliders/type/palette/sun/moon/table/lock/pin/hash/square-check/shield-check/image/paperclip/database/layout-grid/layout-dashboard/square-kanban/trash/filter/arrow-up/arrow-down/sigma/clock/upload/music/video/refresh-cw/crosshair/clipboard-list/circle-check/flame/circle-help/triangle-alert/circle-x/zap/bug/quote），未知图标渲染为圆圈。

## apiVersion 与弃用策略

manifest 声明 `"apiVersion": "1.0"`（`"主.次"` 字符串），表示插件
针对的 Host API contract 版本。选字符串而非整数：次版本承载
「只加不改」的增量（新方法/新可选参数），整数表达不了
「声明 1.0 的插件在 1.3 宿主照常跑、声明 1.3 的插件在 1.0 宿主
必须拒载」这组方向。

- **1.x 只加不改**：同一主版本内只新增方法/可选参数/新事件，
  不改已有方法的参数、结果与权限映射。任意 1.x 宿主可运行声明
  更低 1.y 的插件。
- **超范围拒载**：声明次版本高于宿主（可能用了宿主还没有的
  方法）、主版本不同、或低于宿主仍支持的最低版
  （当前宿主 contract 1.1，最低支持 1.0），发现（设置灰显）、
  市场安装、`obnote plugin check` 三处都拒载并给出中文原因与
  出路（升级 ObNote / 安装兼容版本）。格式不合法同样拒载。
- **缺省兼容**：未声明 `apiVersion` 的旧插件按最低支持版处理，
  照常运行；`plugin check` 会警告建议补声明，scaffold 与全部
  内置示例已带 `"apiVersion": "1.0"`。
- **弃用节奏**：方法弃用先在 contract 标记 `deprecated`
  （起始版本 + 计划移除版本 + 替代说明），d.ts/SDK 表同步标注，
  `plugin check` 对使用处警告；弃用方法至少保留一个次版本周期，
  只在主版本升级（2.0）时真正移除，移除时最低支持版随之上抬、
  旧声明插件按上条拒载并提示。当前无弃用方法；
  `network.fetch`/`ai.invoke` 为兼容别名（同权限同实现），
  新代码用 `net.fetch`/`ai.complete`。

`apiVersion` 与 `minAppVersion` 分工：前者管 Host API 形状，
后者管应用版本下限（主题/贡献点等非 API 变化），可同时声明。

## 权限

<!-- <contract:permissions> 由 scripts/gen-contract.py 从 docs/contract.json 生成，勿手改；改 contract 后重跑生成器。 -->
| 权限 | 含义 | 对应 host 方法 |
|---|---|---|
| `vault:read` | 列出/读取/搜索笔记 | `vault.listNotes`、`vault.readNote`、`vault.search`、`data.query`、`data.getProperties`；`noteChanged/noteCreated/noteDeleted` 事件 |
| `vault:write` | 新建/修改/删除/重命名笔记（安全写通道） | `vault.createNote`、`vault.updateNote`、`vault.deleteNote`、`vault.renameNote`、`data.setProperty` |
| `editor:read` | 当前笔记、选区与富文档块树 | `editor.getActiveNote`、`editor.getSelection`、`editor.getBlocks`；`activeNoteChanged` 事件 |
| `editor:write` | 插入/替换选区/移动光标/富文档块写 | `editor.insertText`、`editor.replaceSelection`、`editor.setCursor`、`editor.insertBlock`、`editor.updateBlock`、`editor.deleteBlock`、`editor.moveBlock` |
| `network` | 经宿主代理向已批准域名发起 HTTPS 请求 | `net.fetch`（别名 `network.fetch`）；域名受 manifest `networkDomains` 白名单约束，见 SDK「网络围栏」 |
| `clipboard` | 读取或写入系统剪贴板（读取记入权限使用日志） | `clipboard.read`、`clipboard.write` |
| `ai:invoke` | 通过宿主调用用户配置的大模型（拿不到 Key） | `ai.complete`（别名 `ai.invoke`） |
| `secrets` | 在系统钥匙串保存本插件自己的密钥 | `secrets.get`、`secrets.set`、`secrets.delete`；只能读写本插件命名空间（plugin.<id>）；卸载删除数据时一并清除 |
<!-- </contract:permissions> -->


**逐项撤销**：批准后用户可在设置 → 第三方插件对每个权限单独
撤销/恢复（网络域名与 `allowLocalNetwork` 也可单独收窄/恢复，
收窄永不超出 manifest 声明上限）。撤销不是卸载：插件继续运行，
需要该权限的 host 调用在每次调用复检时被拒
（`permission_denied`），其余功能不受影响；插件应优雅处理拒绝。
TSX / 声明式兼容 / Agent 入口共用同一 effective grants
（manifest ∩ 已批准）。旧版整包批准记录自动迁移为逐项全开。

未知权限字符串会使 manifest 解析失败并拒绝加载。无权限方法见
下「Host API」表中权限为「无」者（`ui.*`、`storage.*`、`i18n.t`、
`log`）。贡献 `snippets` 必须声明 `editor:write`（见「文本片段」）。

**权限使用日志**：`net.fetch`、`clipboard.read/write`、`ai.complete`、`secrets.*`、
`vault.deleteNote/renameNote` 的每次调用（成功/拒绝）记入内存日志
（方法/时间/结果摘要，绝不记录正文、剪贴板内容或凭据），设置 → 第三方
插件的插件卡片显示最近 8 条。

## Host API（contract 1.1）

下表、权限表、事件表与 `docs/obnote.d.ts` 的 Host 段、
`docs/schemas/manifest.schema.json` 的权限/事件枚举与
`apiVersion` 字段、宿主方法→权限表、声明式内部兼容轨白名单，
全部由单一事实源 `docs/contract.json` 经
`python3 scripts/gen-contract.py` 生成（生成段勿手改；
`scripts/gate.sh` 以 `--check` 校验未漂移）。加方法/改权限只改
contract 再重跑生成器。

<!-- <contract:host-api> 由 scripts/gen-contract.py 从 docs/contract.json 生成，勿手改；改 contract 后重跑生成器。 -->
| 方法 | 权限 | 参数 | 结果 |
|---|---|---|---|
| `vault.listNotes` | `vault:read` | `{}` | `{"notes": [{"path","title","wordCount","tags"}]}` |
| `vault.readNote` | `vault:read` | `{"path": "文件夹/笔记.md"}` | `{"path", "content"}` |
| `vault.createNote` | `vault:write` | `{"path", "content"}` | `{"path", "queued": true}`（已存在则宿主报错提示） |
| `vault.updateNote` | `vault:write` | `{"path", "content"}` | 同 createNote；打开中且有未保存修改时走冲突横幅，不静默覆盖 |
| `vault.deleteNote` | `vault:write` | `{"path"}` | `{"path","queued":true,"trash":true}`；移入 Vault `.trash`（可恢复），关闭相关标签/收藏 |
| `vault.renameNote` | `vault:write` | `{"from", "to"}`（别名 `path`/`newPath`） | 跨文件夹移动 + 全库链接重写（同 UI 重命名）；目标已存在则宿主报错 |
| `vault.search` | `vault:read` | `{"query", "limit"?: 20}`（≤100） | `{"hits": [{"path","title","hits","snippet"}]}`；复用常驻索引（标题/标签/全文，`#tag` 按标签） |
| `data.query` | `vault:read` | `{"filter"?, "folder"?, "tag"?, "sort"?, "order"?: "asc"\|"desc", "limit"?: 100, "offset"?: 0}`；或多维表 `{"source": {"kind": "sqlite", "path": "项目/项目管理.sqlite", "table"?}, "fields"?: [字段名], "where"?: {字段: 值 \| {op: eq\|ne\|gt\|gte\|lt\|lte\|contains, value}}, "sort"?: 字段名, "order"?, "limit"?, "offset"?}` | 笔记查询 `{"notes": [...], "total": N}`；多维表查询 `{"source", "table", "fields": [{name,type}], "records": [{"id", "values": {字段: 类型化值}}], "total"}`（单选为选项名数组、日期 ISO、Note 为 Vault 相对路径） |
| `data.getProperties` | `vault:read` | `{"path": "文件夹/笔记.md"}` | `{"path", "properties": {...}}` |
| `data.setProperty` | `vault:write` | `{"path", "key", "value"}` | `{"path","key","queued": true}`（value 类型决定属性类型，`null` 删除属性；只改该 key 的 frontmatter 行，复杂 YAML 拒绝） |
| `editor.getActiveNote` | `editor:read` | `{}` | `{"path", "title"}` 或 `null` |
| `editor.getSelection` | `editor:read` | `{}` | `{"text": "..."}` |
| `editor.insertText` | `editor:write` | `{"text": "..."}` | 在光标处插入（入撤销栈、自动保存） |
| `editor.replaceSelection` | `editor:write` | `{"text": "..."}` | 替换选区（无选区即插入） |
| `editor.setCursor` | `editor:write` | `{"offset": 字节偏移}` 或 `{"line": 1, "column": 1}`（1 基） | 移动光标并清除选区/多光标 |
| `editor.getBlocks` | `editor:read` | `{}` | `{path, title, blocks: BlockNode[]}`；块 id 为路径 id（`"0"`/`"0.2"`，写后会移位请重读）；当前文档非 .xml 时 error.code=`not_block_document` |
| `editor.insertBlock` | `editor:write` | `{block: {type, text?, props?, children?}, afterId?/beforeId?/parentId?, index?}`；type∈text/heading/bullet/ordered/todo/code/quote/callout/divider，文本 ≤20000 字符 | `{id, path, queued, summary}`（id 为新块路径 id） |
| `editor.updateBlock` | `editor:write` | `{id, text?, type?, props?: {done?, level?, lang?}}`；text 为纯文本替换（行内格式重置） | `{id, path, queued, summary}`；未知/未建模块 error.code=`readonly_block` |
| `editor.deleteBlock` | `editor:write` | `{id}` | `{id, path, queued, summary}`；子树含未知块时拒绝（readonly_block） |
| `editor.moveBlock` | `editor:write` | `{id, afterId?/beforeId?/parentId?, index?}`（缺省移到文末；不能移入自身子树） | `{id, path, queued, summary}`（id 为移动后新路径） |
| `ui.notice` | 无 | `{"message": "..."}` | 状态栏提示 |
| `ui.setStatusBar` | 无 | `{"text": "..."}` | 更新本插件状态栏项 |
| `ui.openNote` | 无 | `{"path", "newTab"?: false}` | 打开笔记（复用标签或新标签） |
| `ui.openView` | 无 | `{"viewId"}` | 打开本插件视图（按 placement） |
| `ui.setViewTitle` | 无 | `{"viewId", "title", "icon"?}` | 动态更新视图标题/图标（侧边栏头 + 中央标签） |
| `storage.get` | 无 | `{"key": "..."}` | `{"value": ...}`（无则 null） |
| `storage.set` | 无 | `{"key": "...", "value": ...}` | 存入插件目录 `data.json` |
| `secrets.get` | `secrets` | `{"key": "..."}` | `{"value": "..."}`（无则 null）；TSX 侧直接返回 value |
| `secrets.set` | `secrets` | `{"key": "...", "value": "..."}`（value ≤16KB） | 存入系统钥匙串（不可用时 Vault 外 0600 文件回退，设置页标注） |
| `secrets.delete` | `secrets` | `{"key": "..."}` | 删除本插件命名空间下的该密钥（不存在也成功） |
| `net.fetch`（别名 `network.fetch`） | `network` | `{"url", "method"?, "headers"?, "body"? \| "json"?}` | `{"status","headers","body","json","finalUrl","redirects"}`；围栏见 SDK「网络围栏」 |
| `clipboard.read` | `clipboard` | `{}` | `{"text"}`；仅命令/事件/定时入口可用，渲染期间拒绝（`unavailable`）；≤256KB |
| `clipboard.write` | `clipboard` | `{"text"}` | 写系统剪贴板（≤256KB） |
| `ai.complete`（别名 `ai.invoke`） | `ai:invoke` | `{"prompt"?, "system"?, "messages"?: [{"role","content"}], "maxTokens"?, "stream"?, "onChunk"?, "timeoutMs"?}` | `{"text", "chunks": [...], "model", "provider"}`；`onChunk(delta)` 逐段真流式回调（宿主 tick 合并），返回的 Promise 带 `cancel()`，取消/超时以 `code: cancelled/timeout` 拒绝；`stream:true` 时 chunks 为分片数组（兼容）；prompt ≤20000 字符、messages ≤64 条/总 60000 字符、20 次/分钟 |
| `i18n.t` | 无 | `{"key": "..."}` | `{"text", "language"}`；回退应用语言 → en → zh → key 本身 |
| `log` | 无 | `{"message": "..."}` | 写宿主日志（插件日志面板） |
<!-- </contract:host-api> -->


路径规则：必须是 Vault 相对 `.md` 路径，`..` 逃逸、绝对路径、配置目录
（`.obnote/`、`.obsidian/`）一律拒绝。写操作经宿主原子写 + 索引增量更新。


## 网络围栏（net.fetch）

插件没有直通网络：请求由宿主代理，逐跳复检。审批对话框展示并绑定
**网络范围**，范围扩大（域名增删、`allowLocalNetwork` 新开）必须重新审批。

- manifest 声明：`"permissions": ["network"]` +
  `"networkDomains": ["api.example.com", "*.example.com"]`（精确或
  `*.` 子域通配，不含 apex；最多 32 条）。留空 = 任意公网域名。
  未声明 `network` 权限却写 `networkDomains`/`allowLocalNetwork` 会被拒绝加载。
- 仅 **HTTPS + 443**；禁 userinfo、禁内网/保留 IP 字面量（含
  `::ffff:127.0.0.1`、`2130706433`、`0x7f000001` 等混淆写法）、
  禁 localhost。`"allowLocalNetwork": true` 经审批显式批准后，才允许
  localhost/127.0.0.0/8/::1 任意端口（含 HTTP）；审批 UI 红字警告。
- 重定向 ≤3 跳，每跳重新过围栏；禁 HTTPS→HTTP 降级、禁公网↔本地跨界；
  跨源自动摘除 `authorization` 头；303 与 301/302 的 POST 转 GET。
- 请求头白名单（accept/content-type/authorization 等，`cookie`/`host`/
  `user-agent` 等拒绝）、≤16 个、值 ≤2048 字符；请求体 ≤256KB；
  响应 ≤1MB（超限报错）、超时 10s；`set-cookie` 不回传插件。
- 速率：每插件 60 次/分钟（`rate_limited`）。每次调用记入权限使用日志
  （方法+主机+状态，不记正文/凭据）。
- 响应 `json` 为解析后的 JSON（非 JSON 时 null），`body` 为 UTF-8
  lossy 文本；二进制响应不适合此 API。试运行（dry-run）不发真实请求，
  返回 `{"status":200,"dryRun":true,...}`。
- 已知限制：纯逻辑围栏防不了 **DNS rebinding**（公网域名解析到内网 IP）；
  v1 未做解析后复检，不要把白名单当作内网隔离的唯一防线。

离线降级：`try/catch` 捕获 `net.fetch` 失败后用本地数据（见 daily-quote 示例）。

## 剪贴板

`clipboard` 权限审批文案明确「读取或写入系统剪贴板（读取会记入权限
使用日志）」。`clipboard.read` 只在命令/事件/定时入口提供快照——视图
渲染期间读取被拒绝，避免插件在后台静默轮询剪贴板。读写各 30 次/分钟、
单次 ≤256KB；日志只记字节数。

## 密钥存储（secrets.*）

第三方 API Key 等插件自己的密钥用 `obnote.secrets.get/set/delete(key)`
（权限 `secrets`，逐项审批、逐调用复检），不要放进 `storage` /
`data.json`（那在 Vault 内的插件目录里，明文且随 Vault 同步）。
宿主把密钥存进系统钥匙串（macOS Keychain / Windows Credential
Manager / Linux Secret Service），命名空间强制为 `plugin.<你的 id>`：
插件只能读写自己的密钥，读不到其他插件或宿主核心的 AI Key / MCP
token，也无法通过 key 名越界（key 只允许 `[A-Za-z0-9._-]`、≤64 字符，
value ≤16KB）。系统钥匙串不可用时（无桌面会话的 Linux 等）回退到
Vault 外应用配置目录的 `secrets.json`（0600），设置页会明确标注
回退与原因；钥匙串恢复可用后，首次读取自动迁移进去并清除文件副本。
卸载插件时选择「删除数据与密钥」会一并清除本插件全部密钥；
「保留」则保留。调用记入权限使用日志（只记 key 名，绝不记值）；
试运行（dry-run）不读不写真实密钥。宿主核心的 AI API Key 与 MCP
token 走同一存储与迁移规则（旧版明文配置首次启动自动迁入钥匙串
并从 JSON 清除，迁移失败保留明文并在设置页报错、保存时重试）。

## 事件与定时任务

`contributes.events` 订阅（权限映射见权限表，缺权限拒绝加载）：

<!-- <contract:events> 由 scripts/gen-contract.py 从 docs/contract.json 生成，勿手改；改 contract 后重跑生成器。 -->
| 事件 | 权限 | payload | 触发 |
|---|---|---|---|
| `noteChanged` | `vault:read` | `{"path", "coalesced"?, "renamedFrom"?}` | 保存、插件更新/重命名时触发 |
| `noteCreated` | `vault:read` | `{"path"}` | 新建笔记（UI/插件）时触发 |
| `noteDeleted` | `vault:read` | `{"path"}` | 笔记移入 .trash 时触发 |
| `activeNoteChanged` | `editor:read` | `{"path"}` | 当前笔记切换时触发 |
<!-- </contract:events> -->


投递经宿主节流：每插件每事件 500ms 最多一次，风暴期间合并，
`coalesced` 告知被合并次数。TSX 用 `obnote.events.on("noteChanged", (e) => ...)` 接收。

`contributes.schedules` 定时任务：`spec` 支持
`every:15m`（`s/m/h/d`，最小钳制 60s）或 5 段 cron
`分 时 日 月 周`（`*`、`*/n`、列表、`a-b`、`a-b/n`，周 0/7=周日，
日/周都受限时取「或」）。仅应用运行期触发，关机错过的运行不补跑；
设置页插件卡片显示下次运行并可暂停/恢复（持久化）。时区按本机
UTC 偏移（固定偏移，不处理夏令时切换瞬间）。

## 声明式 UI Schema

节点是 JSON 对象，`type` 决定渲染；未知节点降级为占位，不崩溃。
事件节点带 `event`（事件 id）与可选 `payload`，宿主回调插件并用
返回的新 Schema 重渲染（TSX 组件的 onClick 等由运行时映射到此）。

| type | 字段 | 事件 payload |
|---|---|---|
| `column` / `row` | `children[]` | — |
| `card` | `title?`, `children[]` | — |
| `heading` | `text`, `level?` (1–3) | — |
| `text` | `text`, `muted?` | — |
| `badge` | `text` | — |
| `divider` | — | — |
| `progress` | `value` (0–1 或 0–100), `label?` | — |
| `button` | `label`, `event`, `payload?`, `variant?` (`primary`) | `payload` |
| `toggle` | `label?`, `checked`, `event` | `{"value": bool}` |
| `input` / `textarea` | `label?`, `value`, `placeholder?`, `event` | 回车提交 `{"value": string}` |
| `select` | `label?`, `value`, `options[]`（字符串或 `{value,label}`）, `event` | `{"value": string}` |
| `list` | `items[]`（字符串 / `{label,hint?,event?,payload?}` / Schema 节点） | `payload` |
| `table` | `columns[]`, `rows[][]` | — |
| `calendar` | `view`（month/week/day）, `anchor`, `today?`, `selected?`, `weekStart?`（0/1）, `entries[]`（`{id,title,start,end?,color?,allDay?}`） | `eventSelect`/`eventOpen`/`eventNavigate`/`eventView`/`eventDouble` 各自 payload |

交互节点（`button` / `toggle` / `input` / `textarea` / `select`
选项 / `list` 可点行）均可带 `tooltip?` 字段，悬停 500ms 显示；
未提供时回退到节点的 `label` / `hint` / `placeholder`。

代码块处理器在阅读视图与 Live Preview（光标在块外时）把
` ```<language> ` 块渲染为 Schema，结果按内容哈希缓存；禁用插件即失效。

## 示例走通

```sh
cargo run
# 设置 → 第三方插件：点「安装示例插件（字数统计）」，打开「信任此 Vault」
# → 启用「字数统计」→ 逐项批准权限
# Ribbon 点「字数统计」看侧边栏视图；命令面板执行「插入字数统计到当前笔记」；
# 打开「项目/插件系统设计」看 wordstats 代码块渲染。
# 或从市场安装任意内置 TSX 示例（任务看板/每日一句/标签云…）。
```

## 声明式兼容轨道（kind: "declarative"，内部）

已退出公开面：不再生成 scaffold、市场不再新装、本文不再宣传。
已装声明式插件保留运行兼容，安全模型不变（restricted、逐权限
审批/逐项撤销、签名/吊销、网络围栏、权限最小化静态校验）。
`obnote plugin check` 对声明式包仍做兼容校验并警告迁移 TSX。
新插件请用 TSX；原声明式示例均已改写为 TSX 可作参照。

## 市场、签名与主题（P5）

### 插件包 `.obnote-plugin`

未压缩 ustar tar（选 tar 不选 zip：可审计、无压缩炸弹面），根目录
白名单文件：`manifest.json` + `main.tsx`（可带同目录扁平
`*.ts`/`*.tsx` 模块；旧声明式包的 `plugin.json` 兼容保留，
`main.wasm` 已拒）+ 可选 `README.md` +
可选 `signature.json`。解包严格围栏：普通文件 only、
无路径穿越/嵌套/重复、单文件 ≤16MB、整包 ≤32MB。

开发者 CLI（作者工具链）：

```sh
obnote plugin scaffold <id> [--out 目录]
# 生成可直接装的 TSX 示例插件（唯一公开轨道；拒绝覆盖非空目录；
# --kind wasm/declarative 报错并提示迁移 TSX）
obnote plugin check <插件目录>
# 静态校验：manifest schema、权限最小化、contributes 对齐、
# TSX 转译；kind "wasm" 报错给迁移提示；错误带定位，退出码非零
obnote plugin keygen [--out 密钥文件]          # Ed25519 密钥（私钥勿入库）
obnote plugin pack <插件目录> [--key 密钥] [--out 包]
# 打包前自动 check；输出 packageSha256/filesSha256 可直接填注册表
obnote plugin sign <插件包> --key 密钥 [--out 包]
obnote plugin verify <插件包>                  # 验签 + 信任等级
obnote plugin test <测试文件.ts>               # 跑插件单测（mock-host，见下）
```

manifest 字段的正式定义：`docs/schemas/manifest.schema.json`
（JSON Schema，编辑器可挂 `$schema` 获得补全；`check` 另做
Schema 表达不了的权限最小化与 contributes 对齐校验，复用
加载器同一套校验器，不会与安装时行为漂移）。

签名覆盖规范化文件哈希清单（`path␣sha256` 行）；包内任何文件被
篡改/增删即验签失败并拒绝安装。

### 信任等级（安装时）

| 等级 | 条件 | 行为 |
|---|---|---|
| 已验证（官方） | 内置包或官方公钥签名 | 直接确认安装 |
| 已信任作者 | 此前确认过的作者公钥（存 Vault 外 `trusted-authors.json`） | 直接确认安装 |
| 未知签名者 | 签名有效但密钥未知 | 展示指纹（SHA-256 前 8 字节分组），确认后可信任该作者 |
| 未签名 | 无 `signature.json` | 明确警告，仍可安装 |

任何等级都不跳过 restricted mode 与逐权限审批。市场注册表为远程
JSON catalog（设置可配 URL，离线用内置示例目录）；更新时旧版备份到
`.obnote/plugin-backups/` 可回滚，权限扩张需重新审批；卸载可保留/
删除插件数据。发布流程见 `docs/market-publishing.md`。

注册表条目可钉住 `commit`（packageUrl 必须引用该 commit）、
`packageSha256`（整包摘要）、`filesSha256`（逐文件摘要），下载后
任一不符拒绝安装；顶层 `revoked` 吊销列表使被吊销版本不可安装、
更新检查跳过、已装副本红色警告 + 一键禁用。digest/吊销是签名
之外的补充，签名仍是主信任。注册表不可达时按本地缓存吊销列表
拦截并提示无法核对，已装插件不自动禁用。

### 主题包与 Snippets

主题包 = design tokens JSON（`.obnote/themes/<id>.json`）：
`{id, name, author, base: "dark"|"light", tokens: {bgPrimary: "#1e1e1e", …}, radius, density, fontFamily}`，
token 合并在内置深/浅基底之上，只写改动项。Snippet =
`.obnote/snippets/<id>.json` 的 token 覆盖片段。优先级（高→低）：
Snippet > 用户强调色覆盖 > 主题包 > 内置基底；切换主题清除强调色
覆盖，界面字号始终以用户设置为准。插件 Schema UI 从同一套解析后
token 渲染，自动跟随主题。

Obsidian `theme.css` 导入只支持变量子集映射
（`--background-primary`→bgPrimary、`--text-normal`→text、
`--text-accent`→accent、`--interactive-accent`→accentDeep 等，
完整表见 `src/theme.rs` 的 `CSS_VAR_MAP`；hex/rgb() 颜色），
选择器/布局/动画规则忽略——ObNote 无 DOM/CSS 引擎。

### 开发体验

设置 → 第三方插件可开「开发者热重载」：监听已启用插件目录变化
自动重载，改坏保留旧版运行并在插件日志面板报错；`log` host 方法
汇聚到日志面板（按插件过滤）。插件卡片另显示网络范围、定时任务
（可暂停）与权限使用日志（最近调用方法/时间/结果）。JS 社区插件兼容评估见
`docs/js-compat-evaluation.md`（结论：完整兼容不可行，子集 shim 待决策）。

## TSX 插件（kind: "tsx"，唯一公开轨道）

TSX 插件用 React 式函数组件 + hooks 写界面，用 `async/await` 调 Host
API。源码在加载时由宿主转译（JSX → 宿主组件调用、剥除 TS 类型），在
每插件独立的 QuickJS 沙箱里运行：32MiB 内存、512KiB 栈、单次入口
执行超时中断（渲染 1.5s、命令/事件/加载 5s），无文件/网络直通，
唯一能力面是 `HostSession` 逐调用权限复检。崩溃/超时
只停用该插件并写入插件日志，视图渲染出错显示错误态卡片。

类型声明随仓：`docs/obnote.d.ts`（编辑器提示用；运行时非浏览器，
tsconfig `lib` 不要带 DOM）。

### 包结构与注册模型

```
<vault>/.obnote/plugins/<id>/
├── manifest.json   # kind: "tsx"，贡献点与权限在此声明
├── main.tsx        # 入口
└── util.ts         # 可选：同目录相对模块（import "./util"）
```

**贡献点在 manifest 声明、代码注册处理器**，两者必须对齐：注册了
manifest 未声明的命令/视图/代码块/设置页，或声明了却没注册命令/
视图/代码块/设置页，都是加载错误（灰显并给出原因）。这样审批与
注册表读到的永远是完整表面。Ribbon/状态栏/菜单/热键/定时任务仍走
manifest contributes。

只允许相对 import（同目录扁平文件，`./util` 自动补 `.tsx`/`.ts`）
与 `import ... from "obnote"`（`"react"` 为别名）；裸模块、URL import
在转译期报错。源码上限：单文件 512KB、最多 32 个文件、总计 2MB。
静态可见的 Host 调用若用了 manifest 未声明的权限，包校验直接拒绝
（动态分发仍由运行时逐调用复检兜底）。

### 快速开始

```tsx
import { useState, useEffect, View, Text, Button } from "obnote";

obnote.commands.register("open", async () => {
  await obnote.ui.openView("main");
});

obnote.views.register("main", () => {
  const [notes, setNotes] = useState([]);
  useEffect(() => {
    obnote.vault.listNotes().then((r) => setNotes(r.notes));
  }, []);
  return (
    <View style={{ gap: 8 }}>
      <Text>共 {notes.length} 篇笔记</Text>
      {notes.map((n) => (
        <Button key={n.path} onClick={() => obnote.ui.openNote(n.path)}>
          {n.title}
        </Button>
      ))}
    </View>
  );
});
```

组件与 hooks 也可不 import 直接用全局名；`obnote` 全局对象始终可用。
可选 `export default function activate(obnote) {}` 在加载时调用。

注册 API：`obnote.commands.register(id, handler)`（handler 可 async，
可返回 `{openView: "main"}`）、`obnote.views.register(id, Component)`、
`obnote.settings.register(Component)`（需 manifest `settingsPage: true`）、
`obnote.events.on(name, handler)`（需 manifest `events` 声明）、
`obnote.codeBlocks.register(language, ({source}) => JSX 或字符串)`。

### 组件

JSX 元素映射宿主 Schema UI 节点，原生渲染、跟随主题与字号。未知
组件（含 `div`/`span` 等裸标签）降级为提示文本，不崩溃。

组件全表（contract 单一事实源生成）：

<!-- <contract:components> 由 scripts/gen-contract.py 从 docs/contract.json 生成，勿手改；改 contract 后重跑生成器。 -->
| 组件 | Schema type | 说明 |
|---|---|---|
| `View` | `column` | 纵向容器 |
| `Column` | `column` | 纵向容器 |
| `Row` | `row` | 横向容器（flex wrap） |
| `Card` | `card` | 卡片容器 |
| `Text` | `text` | 文本 |
| `Heading` | `heading` | 标题 |
| `Button` | `button` | 按钮 |
| `Input` | `input` | 单行输入 |
| `Textarea` | `textarea` | 多行输入 |
| `Toggle` | `toggle` | 开关 |
| `Checkbox` | `checkbox` | 勾选框 |
| `Select` | `select` | 选项 chips |
| `List` | `list` | 列表 |
| `Table` | `table` | 表格 |
| `Badge` | `badge` | 徽标 |
| `Progress` | `progress` | 进度条 |
| `Divider` | `divider` | 分隔线 |
| `Image` | `image` | Vault 图片 |
| `Calendar` | `calendar` | 日历月/周/日网格（宿主富组件：条目着色、跨天条、今天高亮、导航与视图切换、拖拽改期） |
| `Menu` | `menu` | 行菜单/弹出菜单（宿主富组件：锚点定位、键盘导航、危险项、分隔线、勾选、快捷键提示、点外/Esc 关） |
| `DatePicker` | `date-picker` | 日期选择（宿主富组件：月历小面板、今天快捷、清除、键盘选日、点外/Esc 关） |
| `Editable` | `editable` | 行内编辑（点击变输入、Enter 提交、Esc 取消、失焦提交、IME 组合走编辑器内核） |
| `Markdown` | `markdown` | Markdown 渲染（宿主富组件：标题/列表/代码块高亮+复制/表格/引用/callout，链接点击回调，拖选复制） |
| `Composer` | `composer` | 聊天输入（宿主富组件：多行真输入 IME/选区/撤销、Enter 发送 Shift+Enter 换行、自适应高度、上下文 chips、附件按钮、发送/停止态、字数） |
| `VirtualList` | `virtual-list` | 虚拟列表（宿主富组件：变高行真虚拟化、实测行高缓存、滚动锚定、真实比例滚动条、键盘分页、followTail 跟随尾部；只构建可见±缓冲行） |
<!-- </contract:components> -->

| 组件 | props | 说明 |
|---|---|---|
| `View` / `Column` | `style` | 纵向容器 |
| `Row` | `style` | 横向容器 |
| `Card` | `title?`, `style` | 卡片容器 |
| `Text` | `muted?`, `size?`, `style` | 文本，children 拼接 |
| `Heading` | `level?`（默认 2） | 标题 |
| `Button` | `onClick`, `variant?: "primary"`, `disabled?`, `tooltip?` | children 为标签 |
| `Input` / `Textarea` | `value`, `placeholder?`, `label?`, `onChange(value)`, `onSubmit(value)`, `disabled?` | 回车提交时 onChange 与 onSubmit 都触发（宿主输入语义） |
| `Toggle` / `Checkbox` | `checked`, `label?`, `onChange(checked)`, `disabled?` | 开关 / 方形勾选框 |
| `Select` | `value`, `options: (string \| {value,label})[]`, `onChange(value)`, `label?`, `disabled?` | 下拉 |
| `List` | `items?: (string \| {label,hint?,onClick?})[]` 或 children | 列表 |
| `Table` | `columns: string[]`, `rows: string[][]` | 表格 |
| `Badge` | — | 徽标，children 为文本 |
| `Progress` | `value`（0..1 或 0..100）, `label?` | 进度条 |
| `Divider` | — | 分隔线 |
| `Image` | `src`（Vault 相对路径）, `alt?`, `width?` | Vault 图片；远程 URL 不联网加载，显示占位（alt + URL） |
| `Calendar` | `view`, `anchor`, `today?`, `selected?`, `weekStart?`, `entries`, `onSelect(date)`, `onOpenEntry(id)`, `onNavigate(anchor)`, `onViewChange(view)`, `onDoubleClickDate(date)`, `onEventDrop(info)`, `snapMinutes?` | 宿主富组件：月/周/日网格、条目着色、跨天条、今天高亮、选中日、‹ ›/今天导航与月周日切换由宿主绘制；周/日含全天条与小时轴、今天红线。条目 `start`/`end` 为本地墙钟 `YYYY-MM-DD[THH:mm]`，时区后缀忽略不换算 |
| `Menu` | `items`, `label?`, `icon?`, `onSelect({id,payload})`, `disabled?`, `tooltip?` | 宿主富组件：行菜单。无 `label` 为图标按钮（默认 `ellipsis`），有 `label` 为下拉按钮；点击在锚点打开宿主菜单（键盘导航、勾选、危险项、分隔线、快捷键提示、点外/Esc 关）。`items` 为字符串、`{separator:true}` 或 `{id,label,icon?,shortcut?,checked?,disabled?,danger?,separatorBefore?,payload?}`；`payload` 原样回传（16KB 上限） |
| `DatePicker` | `value?`, `placeholder?`, `today?`, `weekStart?`, `allowClear?`, `clearLabel?`, `todayLabel?`, `onChange(value)`, `disabled?` | 宿主富组件：日期选择。`value` 为 `YYYY-MM-DD` 或空；月历小面板含今天快捷与清除，方向键选日、PageUp/PageDown 翻月、Enter 确认、Esc/点外关；清除回调 `null` |
| `Editable` | `value`, `placeholder?`, `muted?`, `onSubmit(value)`, `onCancel?`, `disabled?` | 宿主富组件：行内编辑。点击变输入，IME 组合/选区/撤销走编辑器内核；Enter 提交、Esc 取消、失焦且改动时提交。`Input`/`Textarea` 同样走该内核（中文输入法可用） |
| `Markdown` | `text`（或 children 文本）, `onLink({href,external,text})?`, `selectable?`（默认 true） | 宿主富组件：Markdown 渲染（标题/列表/任务勾选/代码块高亮+复制按钮/表格/引用/callout/图片占位），与阅读模式同一解析器；链接点击只回调、宿主不导航（外部链接由插件决定是否提示）；拖选文本 Cmd/Ctrl+C 复制（代码块与表格单元格不参与选区）；frontmatter 不渲染；文本上限 64000 字符截断。远程图片不联网加载 |
| `Composer` | `value?`, `placeholder?`, `hint?`, `busy?`, `disabled?`, `maxLength?`, `maxRows?`（默认 8）, `chips?: {id,label,icon?}[]`, `attachLabel?`, `onSubmit(value)`, `onStop?`, `onAttach?`, `onChipRemove(id)?` | 宿主富组件：聊天输入。多行真输入（IME/选区/撤销走编辑器内核），Enter 发送、Shift+Enter 换行、自适应高度（达 maxRows 内滚）、字数计数（超限发送钮失效）、上下文 chips 可移除、附件按钮。`busy` 时发送钮变停止钮但**不禁用输入**：生成中回车仍触发 `onSubmit` 并清空输入，插件自行排队或丢弃 |
| `VirtualList` | `estimatedItemHeight?`（默认 64）, `followTail?`, `pinBottom?`, `style{gap,padding,flex,height}` | 宿主富组件：变高行真虚拟化。children 为行、每行给稳定 `key`（高度缓存跟随身份）；只构建可见±400px 缓冲行，行高实测缓存、宽度变化失效，内容原地变化（流式增长）只重测该行；滚动锚定保证视口上方增高不跳动；滚动条真实比例（未测行用估算、实测后收敛）可拖拽/点轨分页；点击列表后 PageUp/PageDown/Home/End。必须有确定高度（`style.height` 或父容器 `flex:1`）。`followTail`：底部时新内容自动跟随，上翻暂停、回到底恢复；`pinBottom` 变化滚到底并重新跟随（聊天发送时递增，流式分片不要递增）。行数上限 10000 |

通用 props：`key`（列表身份）、`tooltip`、`style`，以及拖拽表面
（见下节）。样式是受限子集，
禁止任意 CSS：`style={{ gap, padding, fontSize, color, weight, align,
flex, width, height, background, radius, border, alignSelf, justify,
textAlign }}`，`gap`/`padding` 钳制 0..64，`fontSize` 钳制 10..32，
`color` 只能是主题令牌 `"accent" | "muted" | "faint" | "text"` 或
`#rrggbb`，`weight` 为 `"bold" | "semibold" | "normal"`，`align` /
`alignSelf` 为 `"start" | "center" | "end" | "stretch"`，`flex > 0`
分享剩余空间（等宽列）、`flex: 0` 不伸缩，`background` 为表面令牌
`"primary" | "secondary" | "hover" | "active" | "accent"` 或 `#rrggbb`，
`justify` 为 `"start" | "center" | "end" | "between"`，`textAlign` 为
`"left" | "center" | "right"`。非法值被忽略。
`style.overflow: "scroll"` 让容器成为独立纵向滚动区（位置跨
重渲染保留），适合短内容；长列表用 `VirtualList`（见上表）：
真虚拟化只构建可见行，`followTail` + `pinBottom`（只在发送时
递增）做聊天跟随，用户上翻暂停、回到底自动恢复，不会被流式
分片拉回。注意 VirtualList 省的是宿主元素构建，插件 JS 仍会
渲染全部行的 vnode——行组件保持轻量、重计算用 useMemo。

### 拖拽（draggable / dropTarget）

任意宿主组件可声明拖拽：`draggable` + `dragPayload`（插件自有
JSON）+ `dragLabel?`（幽灵文案）+ `onDragStart(payload)` /
`onDragEnd({payload, dropped, cancelled})`；目标声明 `dropTarget`
+ `dropPayload` + `onDragOver({payload, target})`（进入时一次）
/ `onDrop({payload, target})`。宿主绘制跟随幽灵与目标高亮；
移动超过 2px 才启动拖拽，点击/双击/滚动不冲突；Esc 取消
（`cancelled: true`），拖出窗口或松手在空白处取消
（`dropped: false`），`onDrop` 先于 `onDragEnd`。

安全边界：payload 只在**同插件**内流转（跨插件目标不高亮、
不接收），不进系统剪贴板、不做平台拖拽；序列化上限 16KB，
超限该节点拖拽禁用（节点本身照常渲染点击）。Schema 声明式
节点同名字段：`draggable`/`dragPayload`/`dropTarget`/
`dropPayload` + 事件 `eventDragStart`/`eventDragEnd`/
`eventDragOver`/`eventDrop`。

`Calendar` 条目拖拽改期：给 `onEventDrop(info)` 即启用，
`snapMinutes`（默认 30）控制小时轴吸附；月/全天条落点整段
平移变全天，小时轴落点时长保持（跨天整段平移、全天条目变
1 小时定时），无变化落点不触发；条目 `draggable: false`
退出。宿主只算新起止 `{entryId, from, to}`，写回由插件决定
（一方日历插件写 Properties 并提供撤销条）。

```tsx
<Row draggable dragPayload={{ taskId: t.id }} dragLabel={t.text}>…</Row>
<Column dropTarget dropPayload={{ done: true }}
  onDrop={({ payload, target }) => toggle(payload.taskId, target.done)}>
  …
</Column>
```

### Hooks 与状态

`useState` / `useEffect(fn, deps)`（支持清理函数，fn 可 async）/
`useMemo` / `useRef` / `useCallback`。函数组件可任意嵌套，实例
身份 = 渲染路径 + `key`；hooks 必须无条件、顺序稳定地调用（与
React 相同），违反时视图显示错误态。`setState` 标记视图脏，宿主
在下一 tick（120ms）批量重渲染已打开的视图；事件回调后立即重渲染。

热重载（设置 → 第三方插件开启开发热重载后改 `.tsx` 保存即重载）：
JSON 可序列化的 `useState` 值按实例路径尽力保留；不可序列化的
状态会重置——持久状态请用 `obnote.storage`。改坏的编辑保留旧版
运行并报告转译错误（文件:行:列）。

### Host API（`obnote.*`，全部 Promise 化）

与 Host API v1 同一能力面、同一权限映射、同一围栏（网络域名白名单、
剪贴板仅命令/事件入口可读、限速、权限使用日志）。失败时 Promise
reject，`error.message` 为宿主错误文案，`error.code` 如
`"permission_denied"`。

- `obnote.vault.listNotes()` → `{notes:[{path,title,wordCount,tags}]}`
- `obnote.vault.readNote(path)` → `{path,content}`；`createNote(path,content)`；
  `updateNote(path,content)`；`deleteNote(path)`（移入 .trash）；
  `renameNote(from,to)`（重写链接）；`search(query,limit?)` → `{hits:[...]}`
- `obnote.data.query({filter?,folder?,tag?,sort?,order?,limit?,offset?,computed?})`
  → `{notes:[{path,title,tags,properties}],total}`；
  `getProperties(path)`；`setProperty(path,key,value)`（null 删除）
- **多维表查询（apiVersion 1.2）**：`data.query` 带
  `source:{kind:"sqlite",path,table?}` 时查 `.sqlite` 多维表记录
  （`vault:read` 复检不变）：`fields?` 投影、`where?`
  `{字段: 值 | {op: eq|ne|gt|gte|lt|lte|contains, value}}`、
  `sort?` 字段名 + `order?`、`limit?/offset?` 分页 →
  `{source,table,fields:[{name,type}],records:[{id,values}],total}`。
  值类型化：数字/布尔原样、日期 ISO、单选/多选为选项名数组、
  Note 为 Vault 相对路径、公式/查找引用为计算结果。例：

  ```ts
  const r = await obnote.data.query({
    source: { kind: "sqlite", path: "项目/项目管理.sqlite" },
    where: { 状态: "进行中", 工时: { op: "gt", value: 10 } },
    fields: ["项目", "工时", "关联笔记"],
    sort: "工时", order: "desc", limit: 20,
  });
  // r.records[0].values → { 项目: "GPUI 复刻计划", 工时: 64, 关联笔记: "项目/GPUI 复刻计划.md" }
  ```

  MCP `data.query` 同参数同步支持。
- `obnote.editor.getActiveNote()` → `{path,title} | null`；
  `getSelection()` → `{text}`；`insertText(text)`；
  `replaceSelection(text)`；`setCursor({offset} | {line,column})`
- **富文档块寻址（apiVersion 1.1）**：当前文档为 `.xml` 时
  `getBlocks()` → `{path,title,blocks}` 块树（节点
  `{id,type,text,props,readonly,children}`，表格子节点为单元格块
  展平、`props.cell=[行,列]`）；`insertBlock({block,afterId?/
  beforeId?/parentId?,index?})`、`updateBlock({id,text?,type?,
  props?})`、`deleteBlock(id)`、`moveBlock({id,afterId?/...})`
  块写（`editor:write` 逐次复检，原子落盘+索引增量）。块 id 是
  **路径 id**（`"0"`/`"0.2"`），插入/删除/移动后移位，写后
  请重新 `getBlocks`（写结果带新 id 与中文 summary）。可写类型
  text/heading/bullet/ordered/todo/code/quote/callout/divider，
  单块文本 ≤20000 字符、一次插入 ≤200 块；未知/未建模块
  （`readonly:true`，含表格/画板/数据表/图片）不可改写，子树
  含只读块的删除/移动整体拒绝（`error.code="readonly_block"`），
  不静默丢数据。当前文档为 `.md` 时五方法以
  `error.code="not_block_document"` 拒绝（.md 用文本 API）；
  `.xml` 上文本 API 仍走投影翻译（只认属性/待办勾选）。
  Agent 经插件命令触发的块写不直接落盘，进审核中心为块
  ChangeSet（文本投影 diff 预览+块操作清单，批准时重演操作）。
  示例：`examples/plugins/block-outline`（块大纲+一键加待办，
  内置市场可装，manifest 声明 `"apiVersion": "1.1"`）。
- `obnote.ui.notice(msg)`；`setStatusBar(text)`；
  `openNote(path,{newTab?})`；`openView(viewId)`；
  `setViewTitle(viewId,title,icon?)`
- `obnote.storage.get(key)` → 值或 null；`set(key,value)`（插件私有
  `data.json`，更新/重装保留）
- `obnote.secrets.get(key)` → 字符串或 null；`set(key,value)`；
  `delete(key)`（系统钥匙串、仅本插件命名空间，见「密钥存储」）
- `obnote.net.fetch(url,{method?,headers?,body?})` →
  `{status,headers,body,json,finalUrl}`；全局 `fetch(url,opts)` 为
  浏览器习惯别名（返回 `{ok,status,headers,json(),text()}`），同样
  走 network 权限与域名围栏
- `obnote.clipboard.read()` → `{text}`（渲染期间拒绝）；`write(text)`
- `obnote.ai.complete({prompt?,system?,messages?,maxTokens?,onChunk?,timeoutMs?})`
  → `{text,chunks,model,provider}`（用户配置的模型，插件拿不到
  Key；20 次/分钟；prompt ≤20000 字符）。`messages` 为多轮
  `[{role:"system"|"user"|"assistant",content}]`（≤64 条、总
  ≤60000 字符），与 `prompt` 可同用（prompt 作为最后一条
  user）。传 `onChunk(delta)` 即真流式：宿主按 tick（约
  120ms）合并分片回调，顺序与最终 `text` 一致；返回的
  Promise 带 `cancel()`，取消/超时（`timeoutMs` 默认 120s）
  以 `error.code` 为 `cancelled`/`timeout` 拒绝，已推送的
  部分文本保留在插件侧。`stream:true` 的 `chunks` 数组为
  兼容形态，新代码用 `onChunk`。未配置 Provider 时宿主
  Mock 离线流式演示，结果 `provider` 会如实标注。聊天呈现
  层参考一方插件 `examples/plugins/ai-chat`（Markdown 气泡
  + Composer + 引用卡片）；Key/Provider/ChangeSet/Agent
  编排留宿主核心。
- `obnote.log(msg)` 同步写插件日志；`console.log/warn/error` 同路

**异步模型**：除 `net.fetch`/`ai.complete` 外的 Host 调用在入口内
同步完成（索引/内存级），Promise 只是 `async/await` 语法糖；
`net.fetch` 与 `ai.complete` 在工作线程执行、完成时 resolve，
不阻塞 UI。同一插件的长调用串行排队（限速窗口记账精确）。微任务
在每次入口后与每个 tick 泵送；`setTimeout`/`setInterval` 为宿主
泵送的定时器（上限 64 个，interval 最小 50ms），不是后台线程——
应用退出或插件卸载即停。命令 handler 返回的 Promise 完成后，
返回值里的 `{openView}` 仍会生效。

Agent 调用 TSX 插件命令同规则：同步写效果转 ChangeSet
待审核；Agent 触发的异步工作产生的写效果同样隔离进审核中心，
删除/重命名/编辑器/剪贴板请求忽略。

### 转译子集与限制

自研轻量转译器（不引入 oxc/swc 依赖面）：JSX → 宿主组件调用、
剥除 TS 类型（interface/type/注解/泛型/`as`/`satisfies`/非空断言/
可选参数等）、import/export → 宿主模块系统。其余 ES2020 语法
（async/await、class、私有字段、`?.`/`??`、展开、模板字符串、
解构）原样交给 QuickJS。`enum`/`namespace`/装饰器不支持，报错带
行列。嵌套三元、括号 consequent（`(a ?? b) : c`）、
三元内类型谓词 filter（`cond ? xs.filter((f): f is string => …) : []`）、
`: null` 分支、小写单名 call 泛型
（`foo<bar>(x)`）、`catch (e: any)` 均支持；完全相邻的
`a<b>(c)` 按 TS 语义解析为泛型调用，比较请写空格
（`a < b > (c)`）。复杂拖拽/Canvas 类交互不在 Schema UI 表面内，仍属核心功能；
面板型插件是 TSX 的主场。

市场包格式与签名：`.obnote-plugin` 内允许扁平 `*.tsx`/`*.ts`
源码文件，签名覆盖全部文件；安装不自动启用，信任 + 逐权限审批
不变。分发走 GitHub / 市场注册表（见文首）；应用内 AI 生成插件
入口已移除，外部 AI 工具按本文与 `docs/obnote.d.ts` 写源码包。

## 插件单测（mock-host）

`examples/mock-host/obnote-mock.ts` 是可复制的宿主模拟：覆盖
contract 全部 host 方法、状态全内存、权限复检同宿主语义
（缺权限 reject `permission_denied`）。把被测逻辑写成接收
`obnote` 的普通函数，测试里 `createMockHost(seed)` 注入，
断言 `host.state` / `host.calls` / `host.registry`。运行用宿主
自带 QuickJS + 转译器，无 Node 依赖：

```bash
obnote plugin test <测试文件.ts>   # 全局 test/assert/assertEqual 注册用例
cargo run -- plugin test examples/mock-host/example.test.ts  # 仓库内示例
```

边界：不渲染视图组件（hooks 不在 mock 内，组件逻辑抽纯函数测）、
不落盘/不走安全写通道、`data.query` filter 不实现、
`net.fetch`/`ai.complete` 用 seed handler 注入假响应、
search/wordCount 为近似。细节见 `examples/mock-host/README.md`。
mock 的方法覆盖与权限表由 contract 生成器校验，contract 加方法
而 mock 未跟上时 gate 变红。

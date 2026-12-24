# ObNote 插件 SDK v1

第三方插件有三种形态，同一注册表、同一权限审批与逐调用复检：

- **WASM 沙箱模块**（`kind` 缺省或 `"wasm"`）：无 WASI、无文件/网络直通，
  唯一能力面是宿主 `env.host_call`。示例：`examples/plugins/word-stats/`
  （Rust，零依赖，展示原始 ABI；正式开发建议用 serde_json）。示例的预编译
  模块以 base64 文本 `main.wasm.b64` 随仓（仓库不放二进制），`build.sh`
  构建后可再生该文件，应用内「安装示例插件」时解码写出真 `main.wasm`。
- **声明式插件**（`kind: "declarative"`，P4）：无任意代码，`plugin.json`
  动作 DSL 由宿主解释执行，见「声明式插件」节。示例：
  `examples/plugins/note-browser/`、`examples/plugins/daily-quote/`
  （network+events+schedules+菜单/热键/状态栏点击）。
- **TSX 插件**（`kind: "tsx"`，主力形态）：React 式 TSX 源码，宿主
  QuickJS 沙箱运行，JSX 映射宿主组件原生渲染，见文末「TSX 插件」节。
  AI 生成插件的 TSX 目标产出的就是这种形态。示例：
  `examples/plugins/task-board/`（任务看板）。

UI 均走声明式 Schema，宿主用原生组件渲染并跟随主题。

## 插件包

```
<vault>/.obnote/plugins/<id>/
├── manifest.json   # 必需
├── main.wasm       # WASM 插件必需，wasm32 核心模块（非 component）
├── plugin.json     # 声明式插件必需（kind: "declarative"）
├── main.tsx        # TSX 插件必需（kind: "tsx"），可带同目录 .ts/.tsx 模块
├── README.md       # 可选
└── data.json       # 宿主维护：storage.get/set 的插件私有 KV
```

启动时扫描发现；坏 manifest、缺 `main.wasm`/`plugin.json`/`main.tsx`、id
与文件夹不一致、未知权限、`minAppVersion` 过高、声明式/TSX 包静态校验
不过（见下）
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
  file：`{path, isDir}`），声明式插件在 `{{args.context.path}}` 读取。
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

- 声明式：`{{t.title}}`（另有 `{{language}}` 变量），或
  `{"call": "i18n.t", "params": {"key": "title"}}`；
- TSX：`await obnote.t("title")`、`await obnote.locale()`；
- WASM/任意轨 Schema UI 文本中的 `{{t.title}}` 由宿主渲染时替换；
- host 方法 `i18n.t` 无需权限（只读插件自己的字符串表）。
- `networkDomains` / `allowLocalNetwork`：网络范围声明，见「网络围栏」。
- `views[].placement`：`sidebar`（右侧边栏）或 `center`（中央标签页）。
- `icon`：宿主图标名（search/file-search/graph/git-fork/calendar/calendar-days/calendar-clock/command/terminal/file/file-plus/folder/bookmark/settings/panel-left/panel-right/square-pen/pen-line/folder-plus/arrow-down-up/arrow-up-down/arrow-up-narrow-wide/fold/chevrons-down-up/chevrons-up-down/arrow-left/arrow-right/ellipsis/book-open/x/chevron-down/chevron-up/chevron-right/plus/link/list/tag/tags/sparkles/lightbulb/pen/eye/check/arrow-up-right/vault/columns/rows/keyboard/puzzle/plug/server/info/sliders/type/palette/sun/moon/table/lock/pin/hash/square-check/shield-check/image/paperclip/database/layout-grid/layout-dashboard/square-kanban/trash/filter/arrow-up/arrow-down/sigma/clock/upload/music/video/refresh-cw/crosshair/clipboard-list/circle-check/flame/circle-help/triangle-alert/circle-x/zap/bug/quote），未知图标渲染为圆圈。

## 权限

| 权限 | 含义 | 对应 host 方法 |
|---|---|---|
| `vault:read` | 列出/读取/搜索笔记 | `vault.listNotes`、`vault.readNote`、`vault.search`、`data.query`、`data.getProperties`；`noteChanged/noteCreated/noteDeleted` 事件 |
| `vault:write` | 新建/修改/删除/重命名笔记（安全写通道） | `vault.createNote`、`vault.updateNote`、`vault.deleteNote`、`vault.renameNote`、`data.setProperty` |
| `editor:read` | 当前笔记与选区 | `editor.getActiveNote`、`editor.getSelection`；`activeNoteChanged` 事件 |
| `editor:write` | 插入/替换选区/移动光标 | `editor.insertText`、`editor.replaceSelection`、`editor.setCursor` |
| `network` | 经宿主代理向已批准域名发起 HTTPS 请求 | `net.fetch`（别名 `network.fetch`） |
| `clipboard` | 读取或写入系统剪贴板（读取记入权限使用日志） | `clipboard.read`、`clipboard.write` |
| `ai:invoke` | 通过宿主调用用户配置的大模型（拿不到 Key） | `ai.complete` |

**逐项撤销**：批准后用户可在设置 → 第三方插件对每个权限单独
撤销/恢复（网络域名与 `allowLocalNetwork` 也可单独收窄/恢复，
收窄永不超出 manifest 声明上限）。撤销不是卸载：插件继续运行，
需要该权限的 host 调用在每次调用复检时被拒
（`permission_denied`），其余功能不受影响；插件应优雅处理拒绝。
WASM / 声明式 / TSX / Agent 四个入口共用同一 effective grants
（manifest ∩ 已批准）。旧版整包批准记录自动迁移为逐项全开。

未知权限字符串会使 manifest 解析失败并拒绝加载。无权限方法：`ui.notice`、
`ui.setStatusBar`、`ui.openNote`、`ui.openView`、`ui.setViewTitle`、
`storage.get`、`storage.set`、`i18n.t`、`log`。贡献 `snippets`
必须声明 `editor:write`（见「文本片段」）。

**权限使用日志**：`net.fetch`、`clipboard.read/write`、`ai.complete`、
`vault.deleteNote/renameNote` 的每次调用（成功/拒绝）记入内存日志
（方法/时间/结果摘要，绝不记录正文、剪贴板内容或凭据），设置 → 第三方
插件的插件卡片显示最近 8 条。

## ABI

导出（必需）：

| 导出 | 签名 | 说明 |
|---|---|---|
| `memory` | memory | 线性内存 |
| `obnote_alloc` | `(len: i32) -> i32` | 分配 len 字节，返回指针 |
| `obnote_free` | `(ptr: i32, len: i32)` | 释放 alloc 的内存 |

导出（按贡献点可选）：

| 导出 | 入参 JSON | 返回 JSON |
|---|---|---|
| `obnote_on_load` / `obnote_on_unload` | `() -> i32` | 0 = 成功 |
| `obnote_on_command` | `{"commandId": "...", "context"?: {...}}`（菜单触发带 context） | `{"ok": true}`，可带 `{"openView": "<viewId>"}` 让宿主打开视图 |
| `obnote_on_view_render` | `{"viewId": "..."}` | Schema 树；`viewId="__settings"` 为插件设置页 |
| `obnote_on_event` | `{"viewId": "...", "eventId": "...", "payload": {...}}`；宿主事件时 `viewId="__event"`、`eventId` 为事件名 | 新的 Schema 树（重渲染）；宿主事件可返回任意 JSON |
| `obnote_on_code_block` | `{"language": "...", "source": "..."}` | Schema 树 |

JSON 进出约定：宿主把入参 JSON 写入 `obnote_alloc` 的内存后调用
`fn(ptr, len) -> i64`，返回值打包 `(ptr << 32) | len` 指向响应 JSON，
宿主读完后调 `obnote_free`。插件调宿主同理：导入
`env.host_call(ptr, len) -> i64`，请求
`{"method": "vault.listNotes", "params": {...}}`，响应信封
`{"ok": true, "result": ...}` 或
`{"ok": false, "error": {"code": "...", "message": "..."}}`
（code：`permission_denied` / `invalid_path` / `invalid_property` / `not_found` /
`not_implemented` / `unknown_method` / `bad_request` / `io`）。

资源限额：每次入口调用有 fuel 上限（超时 trap 并停用插件、设置页显示
错误）、内存上限 16 MiB。插件 panic/trap 被隔离，不拖垮宿主。

## Host API v1

| 方法 | 参数 | 结果 |
|---|---|---|
| `vault.listNotes` | `{}` | `{"notes": [{"path","title","wordCount","tags"}]}` |
| `vault.readNote` | `{"path": "文件夹/笔记.md"}` | `{"path", "content"}` |
| `vault.createNote` | `{"path", "content"}` | `{"path", "queued": true}`（已存在则宿主报错提示） |
| `vault.updateNote` | `{"path", "content"}` | 同上；打开中且有未保存修改时走冲突横幅，不静默覆盖 |
| `vault.deleteNote` | `{"path"}` | `{"path","queued":true,"trash":true}`；移入 Vault `.trash`（可恢复），关闭相关标签/收藏 |
| `vault.renameNote` | `{"from", "to"}`（别名 `path`/`newPath`） | 跨文件夹移动 + 全库链接重写（同 UI 重命名）；目标已存在则宿主报错 |
| `vault.search` | `{"query", "limit"?: 20}`（≤100） | `{"hits": [{"path","title","hits","snippet"}]}`；复用常驻索引（标题/标签/全文，`#tag` 按标签） |
| `editor.getActiveNote` | `{}` | `{"path", "title"}` 或 `null` |
| `editor.getSelection` | `{}` | `{"text": "..."}` |
| `editor.insertText` | `{"text": "..."}` | 在光标处插入（入撤销栈、自动保存） |
| `editor.replaceSelection` | `{"text": "..."}` | 替换选区（无选区即插入） |
| `editor.setCursor` | `{"offset": 字节偏移}` 或 `{"line": 1, "column": 1}`（1 基） | 移动光标并清除选区/多光标 |
| `ui.notice` | `{"message": "..."}` | 状态栏提示 |
| `ui.setStatusBar` | `{"text": "..."}` | 更新本插件状态栏项 |
| `ui.openNote` | `{"path", "newTab"?: false}` | 打开笔记（复用标签或新标签） |
| `ui.openView` | `{"viewId"}` | 打开本插件视图（按 placement） |
| `ui.setViewTitle` | `{"viewId", "title", "icon"?}` | 动态更新视图标题/图标（侧边栏头 + 中央标签） |
| `net.fetch` | `{"url", "method"?, "headers"?, "body"? \| "json"?}` | `{"status","headers","body","json","finalUrl","redirects"}`；围栏见下 |
| `clipboard.read` | `{}` | `{"text"}`；仅命令/事件/定时入口可用，渲染期间拒绝（`unavailable`）；≤256KB |
| `clipboard.write` | `{"text"}` | 写系统剪贴板（≤256KB） |
| `storage.get` | `{"key": "..."}` | `{"value": ...}`（无则 null） |
| `storage.set` | `{"key": "...", "value": ...}` | 存入插件目录 `data.json` |
| `log` | `{"message": "..."}` | 写宿主日志 |
| `data.query` | `{"filter"?, "folder"?, "tag"?, "sort"?, "order"?: "asc"\|"desc", "limit"?: 100, "offset"?: 0}` | `{"notes": [...], "total": N}`；sort 可为 `title/path/mtime/ctime/size` 或属性名（数字按数值）；filter 为 .base 表达式语言 |
| `data.getProperties` | `{"path": "文件夹/笔记.md"}` | `{"path", "properties": {...}}`（P2） |
| `data.setProperty` | `{"path", "key", "value"}` | `{"path","key","queued": true}`（P2；value 类型决定属性类型，`null` 删除属性；只改该 key 的 frontmatter 行，复杂 YAML 拒绝） |
| `ai.complete` | `{"prompt", "system"?, "maxTokens"?, "stream"?: false}` | `{"text", "chunks": [...], "model", "provider"}`；`stream:true` 时 chunks 为 Provider 流式分片数组（同步 ABI 无法中途回调，分片随结果返回）；prompt ≤20000 字符、20 次/分钟 |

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

声明式插件同样可用 `net.fetch`；离线降级用 `"optional": true` +
`{{#if}}` 式条件（见 daily-quote 示例）。

## 剪贴板

`clipboard` 权限审批文案明确「读取或写入系统剪贴板（读取会记入权限
使用日志）」。`clipboard.read` 只在命令/事件/定时入口提供快照——视图
渲染期间读取被拒绝，避免插件在后台静默轮询剪贴板。读写各 30 次/分钟、
单次 ≤256KB；日志只记字节数。

## 事件与定时任务

`contributes.events` 订阅（权限映射见权限表，缺权限拒绝加载）：

| 事件 | payload | 触发 |
|---|---|---|
| `noteChanged` | `{"path", "coalesced"?, "renamedFrom"?}` | 保存、插件更新/重命名 |
| `noteCreated` | `{"path"}` | 新建（UI/插件） |
| `noteDeleted` | `{"path"}` | 移入 .trash |
| `activeNoteChanged` | `{"path"}` | 当前笔记切换 |

投递经宿主节流：每插件每事件 500ms 最多一次，风暴期间合并，
`coalesced` 告知被合并次数。WASM 在 `obnote_on_event`
（`viewId="__event"`）接收；声明式在 `plugin.json` 的
`events: {"noteChanged": {"actions": [...]}}` 定义处理器，
变量 `{{event.path}}`、`{{eventId}}`。

`contributes.schedules` 定时任务：`spec` 支持
`every:15m`（`s/m/h/d`，最小钳制 60s）或 5 段 cron
`分 时 日 月 周`（`*`、`*/n`、列表、`a-b`、`a-b/n`，周 0/7=周日，
日/周都受限时取「或」）。仅应用运行期触发，关机错过的运行不补跑；
设置页插件卡片显示下次运行并可暂停/恢复（持久化）。时区按本机
UTC 偏移（固定偏移，不处理夏令时切换瞬间）。

## 声明式 UI Schema

节点是 JSON 对象，`type` 决定渲染；未知节点降级为占位，不崩溃。
事件节点带 `event`（事件 id）与可选 `payload`，宿主回调
`obnote_on_event` 并用返回的新 Schema 重渲染。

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

交互节点（`button` / `toggle` / `input` / `textarea` / `select`
选项 / `list` 可点行）均可带 `tooltip?` 字段，悬停 500ms 显示；
未提供时回退到节点的 `label` / `hint` / `placeholder`。

代码块处理器在阅读视图与 Live Preview（光标在块外时）把
` ```<language> ` 块渲染为 Schema，结果按内容哈希缓存；禁用插件即失效。

## 示例走通

```sh
# 构建示例插件并安装到 sample-vault（或在设置页点「安装示例插件」）
examples/plugins/word-stats/build.sh
cargo run
# 设置 → 第三方插件：打开「信任此 Vault」→ 启用「字数统计」→ 批准权限
# Ribbon 点「字数统计」看侧边栏视图；命令面板执行「插入字数统计到当前笔记」；
# 打开「项目/插件系统设计」看 wordstats 代码块渲染。
```

## 声明式插件（kind: "declarative"，P4）

manifest 与 WASM 插件相同，仅多 `"kind": "declarative"`，包内以
`plugin.json` 代替 `main.wasm`。`contributes` 声明的每个
command/view/codeBlockProcessor/settingsPage 必须在 `plugin.json`
有对应定义，否则拒绝加载。

```json
{
  "commands":   { "<commandId>": { "actions": [ ... ] } },
  "views":      { "<viewId>":    { "actions": [ ... ], "schema": { ... } } },
  "codeBlocks": { "<language>":  { "actions": [ ... ], "schema": { ... } } },
  "settingsPage": { "actions": [ ... ], "schema": { ... } },
  "events":     { "<eventId>":   { "actions": [ ... ], "schema": { ... } } }
}
```

入口执行顺序：先跑 `actions`，再以变量表渲染 `schema` 模板（视图/
设置页/代码块）。事件：Schema 控件事件带 `payload` 变量进入
`events[<eventId>]`；未定义该事件时重跑当前视图（表单提交语义）。

### 动作 DSL

| 动作 | 形状 | 说明 |
|---|---|---|
| host 调用 | `{"call": "vault.listNotes", "params": {...}, "as": "notes"}` | 白名单方法见下；`"optional": true` 时失败置 null 不中断 |
| 赋值 | `{"set": "x", "value": <模板>}` | |
| 通知 | `{"notice": "文本 {{x}}"}` | |
| 打开视图 | `{"openView": "<viewId>"}` | |
| 条件 | `{"if": "n > 0", "then": [...], "else": [...]}` | |
| 循环 | `{"forEach": "{{notes}}", "as": "n", "do": [...], "collect": "rows", "value": {...}}` | `index` 变量可用；collect 收集每轮 value |
| 返回 | `{"return": <模板>}` | 命令返回值 |

模板 `{{expr}}`：变量路径（`a.b.0`、`a.length`）、字面量、`!`、
比较 `== != > < >= <=`、`contains`、算术 `+ - * /`（`+` 可拼字符串）、
布尔 `&& ||`、括号。整串模板保留 JSON 类型，嵌入字符串时转文本。
内置变量 `today`（UTC 日期 `YYYY-MM-DD`）。无 eval、无函数调用。

host 方法白名单（与权限映射同 WASM 插件）：`vault.listNotes/readNote/
createNote/updateNote/deleteNote/renameNote/search`、
`data.query/getProperties/setProperty`、
`editor.getActiveNote/getSelection/insertText/replaceSelection/setCursor`、
`ui.notice/setStatusBar/openNote/openView/setViewTitle`、
`storage.get/set`、`net.fetch`、`clipboard.read/write`、`ai.complete`、`log`。
事件处理器写在 `events` 键下（键名即事件名，如 `noteChanged`）；
菜单/定时触发的命令在 `{{args.context.*}}` 读上下文。

**权限最小化（静态校验）**：manifest `permissions` 必须恰好等于动作
实际用到的权限集合（事件订阅映射的权限计入），多要或少要都拒绝加载并说明。运行时每次 host
调用仍按批准权限复检。上限：包 ≤512KB、动作步数 ≤500、嵌套深度 ≤8、
Schema 深度 ≤16、forEach ≤500 项。

**沙箱试运行（dry-run）**：AI 生成插件安装前在 dry-run 模式执行全部
入口——写操作只记录为待应用效果不落盘，`storage.set` 不持久化，
`ai.complete` 返回模拟文本；视图 Schema 真实预览。试运行通过也仍需
用户审核权限、安装后默认不启用。

## 市场、签名与主题（P5）

### 插件包 `.obnote-plugin`

未压缩 ustar tar（选 tar 不选 zip：可审计、无压缩炸弹面），根目录
白名单文件：`manifest.json` + `main.wasm`/`plugin.json`/`main.tsx`
（TSX 可带同目录扁平 `*.ts`/`*.tsx` 模块）+ 可选 `README.md` +
可选 `signature.json`。解包严格围栏：普通文件 only、
无路径穿越/嵌套/重复、单文件 ≤16MB、整包 ≤32MB。

开发者 CLI（作者工具链）：

```sh
obnote plugin scaffold <id> [--kind tsx|declarative|wasm] [--out 目录]
# 生成可直接装的示例插件（默认 tsx；拒绝覆盖非空目录）
obnote plugin check <插件目录>
# 静态校验：manifest schema、权限最小化、contributes 对齐、
# TSX 转译、声明式 DSL；错误带定位，有错误退出码非零
obnote plugin keygen [--out 密钥文件]          # Ed25519 密钥（私钥勿入库）
obnote plugin pack <插件目录> [--key 密钥] [--out 包]
# 打包前自动 check；输出 packageSha256/filesSha256 可直接填注册表
obnote plugin sign <插件包> --key 密钥 [--out 包]
obnote plugin verify <插件包>                  # 验签 + 信任等级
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

## TSX 插件（kind: "tsx"，主力形态）

TSX 插件用 React 式函数组件 + hooks 写界面，用 `async/await` 调 Host
API。源码在加载时由宿主转译（JSX → 宿主组件调用、剥除 TS 类型），在
每插件独立的 QuickJS 沙箱里运行：32MiB 内存、512KiB 栈、单次入口
执行超时中断（渲染 1.5s、命令/事件/加载 5s），无文件/网络直通，
唯一能力面与另外两轨相同——`HostSession` 逐调用权限复检。崩溃/超时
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
manifest contributes，与另外两轨完全一致。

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

通用 props：`key`（列表身份）、`tooltip`、`style`。样式是受限子集，
禁止任意 CSS：`style={{ gap, padding, fontSize, color, weight, align }}`，
`gap`/`padding` 钳制 0..64，`fontSize` 钳制 10..32，`color` 只能是
主题令牌 `"accent" | "muted" | "faint" | "text"` 或 `#rrggbb`，
`weight` 为 `"bold" | "semibold" | "normal"`，`align` 为
`"start" | "center" | "end" | "stretch"`。非法值被忽略。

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
- `obnote.data.query({filter?,folder?,tag?,sort?,order?,limit?,offset?})`
  → `{notes:[{path,title,tags,properties}],total}`；
  `getProperties(path)`；`setProperty(path,key,value)`（null 删除）
- `obnote.editor.getActiveNote()` → `{path,title} | null`；
  `getSelection()` → `{text}`；`insertText(text)`；
  `replaceSelection(text)`；`setCursor({offset} | {line,column})`
- `obnote.ui.notice(msg)`；`setStatusBar(text)`；
  `openNote(path,{newTab?})`；`openView(viewId)`；
  `setViewTitle(viewId,title,icon?)`
- `obnote.storage.get(key)` → 值或 null；`set(key,value)`（插件私有
  `data.json`，更新/重装保留）
- `obnote.net.fetch(url,{method?,headers?,body?})` →
  `{status,headers,body,json,finalUrl}`；全局 `fetch(url,opts)` 为
  浏览器习惯别名（返回 `{ok,status,headers,json(),text()}`），同样
  走 network 权限与域名围栏
- `obnote.clipboard.read()` → `{text}`（渲染期间拒绝）；`write(text)`
- `obnote.ai.complete({prompt,system?,maxTokens?})` → `{text,model,provider}`
  （用户配置的模型，插件拿不到 Key；20 次/分钟）
- `obnote.log(msg)` 同步写插件日志；`console.log/warn/error` 同路

**异步模型**：除 `net.fetch`/`ai.complete` 外的 Host 调用在入口内
同步完成（索引/内存级），Promise 只是 `async/await` 语法糖；
`net.fetch` 与 `ai.complete` 在工作线程执行、完成时 resolve，
不阻塞 UI。同一插件的长调用串行排队（限速窗口记账精确）。微任务
在每次入口后与每个 tick 泵送；`setTimeout`/`setInterval` 为宿主
泵送的定时器（上限 64 个，interval 最小 50ms），不是后台线程——
应用退出或插件卸载即停。命令 handler 返回的 Promise 完成后，
返回值里的 `{openView}` 仍会生效。

Agent 调用 TSX 插件命令与另外两轨同规则：同步写效果转 ChangeSet
待审核；Agent 触发的异步工作产生的写效果同样隔离进审核中心，
删除/重命名/编辑器/剪贴板请求忽略。

### 转译子集与限制

自研轻量转译器（不引入 oxc/swc 依赖面）：JSX → 宿主组件调用、
剥除 TS 类型（interface/type/注解/泛型/`as`/`satisfies`/非空断言/
可选参数等）、import/export → 宿主模块系统。其余 ES2020 语法
（async/await、class、私有字段、`?.`/`??`、展开、模板字符串、
解构）原样交给 QuickJS。`enum`/`namespace`/装饰器不支持，报错带
行列。复杂拖拽/Canvas 类交互不在 Schema UI 表面内，仍属核心或
WASM 轨；面板型插件是 TSX 的主场。

市场包格式与签名同另外两轨：`.obnote-plugin` 内允许扁平
`*.tsx`/`*.ts` 源码文件，签名覆盖全部文件；安装不自动启用，
信任 + 逐权限审批不变。AI 侧边栏「✦ TSX 插件」可按描述生成
TSX 插件：生成 → 转译与注册对齐校验 → 沙箱试运行预览 → 审核
权限安装（默认不启用）。

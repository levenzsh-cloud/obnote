# ObNote 插件 SDK v1

第三方插件有两种形态，同一注册表、同一权限审批与逐调用复检：

- **WASM 沙箱模块**（`kind` 缺省或 `"wasm"`）：无 WASI、无文件/网络直通，
  唯一能力面是宿主 `env.host_call`。示例：`examples/plugins/word-stats/`
  （Rust，零依赖，展示原始 ABI；正式开发建议用 serde_json）。示例的预编译
  模块以 base64 文本 `main.wasm.b64` 随仓（仓库不放二进制），`build.sh`
  构建后可再生该文件，应用内「安装示例插件」时解码写出真 `main.wasm`。
- **声明式插件**（`kind: "declarative"`，P4）：无任意代码，`plugin.json`
  动作 DSL 由宿主解释执行，见文末「声明式插件」节。AI 生成插件产出的
  就是这种形态。示例：`examples/plugins/note-browser/`。

UI 均走声明式 Schema，宿主用原生组件渲染并跟随主题。

## 插件包

```
<vault>/.obnote/plugins/<id>/
├── manifest.json   # 必需
├── main.wasm       # WASM 插件必需，wasm32 核心模块（非 component）
├── plugin.json     # 声明式插件必需（kind: "declarative"）
├── README.md       # 可选
└── data.json       # 宿主维护：storage.get/set 的插件私有 KV
```

启动时扫描发现；坏 manifest、缺 `main.wasm`/`plugin.json`、id 与文件夹
不一致、未知权限、`minAppVersion` 过高、声明式包静态校验不过（见下）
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
    "commands": [{"id": "insert-stats", "title": "插入字数统计", "hint": "可选"}],
    "ribbon": [{"icon": "type", "tooltip": "字数统计", "command": "view:stats"}],
    "statusBar": [{"text": "字数统计已启用"}],
    "views": [{"id": "stats", "title": "字数统计", "icon": "type", "placement": "sidebar"}],
    "settingsPage": true,
    "codeBlockProcessors": [{"language": "wordstats"}]
  }
}
```

- `id`：小写字母/数字/`-_.`，必须与文件夹名一致。
- `ribbon[].command`：`commands` 中的 id，或 `view:<viewId>` 打开视图。
- `views[].placement`：`sidebar`（右侧边栏）或 `center`（中央标签页）。
- `icon`：宿主图标名（search/file-search/graph/git-fork/calendar/calendar-days/calendar-clock/command/terminal/file/file-plus/folder/bookmark/settings/panel-left/panel-right/square-pen/pen-line/folder-plus/arrow-down-up/arrow-up-down/arrow-up-narrow-wide/fold/chevrons-down-up/chevrons-up-down/arrow-left/arrow-right/ellipsis/book-open/x/chevron-down/chevron-up/chevron-right/plus/link/list/tag/tags/sparkles/lightbulb/pen/eye/check/arrow-up-right/vault/columns/rows/keyboard/puzzle/plug/server/info/sliders/type/palette/sun/moon/table/lock/pin/hash/square-check/shield-check/image/paperclip/database/layout-grid/layout-dashboard/square-kanban/trash/filter/arrow-up/arrow-down/sigma/clock/upload/music/video/refresh-cw/crosshair/clipboard-list/circle-check/flame/circle-help/triangle-alert/circle-x/zap/bug/quote），未知图标渲染为圆圈。

## 权限

| 权限 | 含义 | 对应 host 方法 |
|---|---|---|
| `vault:read` | 列出并读取笔记 | `vault.listNotes`、`vault.readNote`、`data.query`、`data.getProperties` |
| `vault:write` | 新建/修改笔记（安全写通道） | `vault.createNote`、`vault.updateNote`、`data.setProperty` |
| `editor:read` | 当前笔记与选区 | `editor.getActiveNote`、`editor.getSelection` |
| `editor:write` | 向当前笔记插入文本 | `editor.insertText` |
| `network` | 网络（宿主代理，v1 未开放） | `network.fetch` |
| `clipboard` | 剪贴板（v1 未开放） | `clipboard.read/write` |
| `ai:invoke` | 通过宿主调用用户配置的大模型（拿不到 Key） | `ai.complete` |

未知权限字符串会使 manifest 解析失败并拒绝加载。无权限方法：`ui.notice`、
`ui.setStatusBar`、`storage.get`、`storage.set`、`log`。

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
| `obnote_on_command` | `{"commandId": "..."}` | `{"ok": true}`，可带 `{"openView": "<viewId>"}` 让宿主打开视图 |
| `obnote_on_view_render` | `{"viewId": "..."}` | Schema 树；`viewId="__settings"` 为插件设置页 |
| `obnote_on_event` | `{"viewId": "...", "eventId": "...", "payload": {...}}` | 新的 Schema 树（重渲染） |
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
| `editor.getActiveNote` | `{}` | `{"path", "title"}` 或 `null` |
| `editor.getSelection` | `{}` | `{"text": "..."}` |
| `editor.insertText` | `{"text": "..."}` | 在光标处插入（入撤销栈、自动保存） |
| `ui.notice` | `{"message": "..."}` | 状态栏提示 |
| `ui.setStatusBar` | `{"text": "..."}` | 更新本插件状态栏项 |
| `storage.get` | `{"key": "..."}` | `{"value": ...}`（无则 null） |
| `storage.set` | `{"key": "...", "value": ...}` | 存入插件目录 `data.json` |
| `log` | `{"message": "..."}` | 写宿主日志 |
| `data.query` | `{"filter"?: "status == \"进行中\"", "folder"?: "项目", "tag"?: "x", "limit"?: 100}` | `{"notes": [{"path","title","tags","properties"}]}`（P2；filter 为 .base 表达式语言） |
| `data.getProperties` | `{"path": "文件夹/笔记.md"}` | `{"path", "properties": {...}}`（P2） |
| `data.setProperty` | `{"path", "key", "value"}` | `{"path","key","queued": true}`（P2；value 类型决定属性类型，`null` 删除属性；只改该 key 的 frontmatter 行，复杂 YAML 拒绝） |
| `ai.complete` | `{"prompt", "system"?, "maxTokens"?}` | `{"text", "model", "provider"}`（P3；权限 `ai:invoke` 逐调用复检；走用户配置的 Provider，Key 不出宿主；prompt ≤20000 字符、20 次/分钟限流，超限 `rate_limited`/`too_large`，未配置 `not_configured`） |

路径规则：必须是 Vault 相对 `.md` 路径，`..` 逃逸、绝对路径、配置目录
（`.obnote/`、`.obsidian/`）一律拒绝。写操作经宿主原子写 + 索引增量更新。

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
createNote/updateNote`、`data.query/getProperties/setProperty`、
`editor.getActiveNote/getSelection/insertText`、`ui.notice/setStatusBar`、
`storage.get/set`、`ai.complete`、`log`。`network`/`clipboard` 未开放。

**权限最小化（静态校验）**：manifest `permissions` 必须恰好等于动作
实际用到的权限集合，多要或少要都拒绝加载并说明。运行时每次 host
调用仍按批准权限复检。上限：包 ≤512KB、动作步数 ≤500、嵌套深度 ≤8、
Schema 深度 ≤16、forEach ≤500 项。

**沙箱试运行（dry-run）**：AI 生成插件安装前在 dry-run 模式执行全部
入口——写操作只记录为待应用效果不落盘，`storage.set` 不持久化，
`ai.complete` 返回模拟文本；视图 Schema 真实预览。试运行通过也仍需
用户审核权限、安装后默认不启用。

## 市场、签名与主题（P5）

### 插件包 `.obnote-plugin`

未压缩 ustar tar（选 tar 不选 zip：可审计、无压缩炸弹面），根目录
白名单文件：`manifest.json` + `main.wasm`/`plugin.json` + 可选
`README.md` + 可选 `signature.json`。解包严格围栏：普通文件 only、
无路径穿越/嵌套/重复、单文件 ≤16MB、整包 ≤32MB。

开发者 CLI：

```sh
obnote plugin keygen [--out 密钥文件]          # Ed25519 密钥（私钥勿入库）
obnote plugin pack <插件目录> [--key 密钥] [--out 包]
obnote plugin sign <插件包> --key 密钥 [--out 包]
obnote plugin verify <插件包>                  # 验签 + 信任等级
```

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
汇聚到日志面板（按插件过滤）。JS 社区插件兼容评估见
`docs/js-compat-evaluation.md`（结论：完整兼容不可行，子集 shim 待决策）。

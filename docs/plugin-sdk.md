# ObNote 插件 SDK v1

第三方插件是 **WASM 沙箱模块**：无 WASI、无文件/网络直通，唯一能力面是宿主
`env.host_call`，每次调用按用户批准的权限复检。UI 走声明式 Schema，宿主用
原生组件渲染并跟随主题。示例：`examples/plugins/word-stats/`（Rust，零依赖，
展示原始 ABI；正式开发建议用 serde_json）。示例的预编译模块以 base64 文本
`main.wasm.b64` 随仓（仓库不放二进制），`build.sh` 构建后可再生该文件，
应用内「安装示例插件」时解码写出真 `main.wasm`。

## 插件包

```
<vault>/.obnote/plugins/<id>/
├── manifest.json   # 必需
├── main.wasm       # 必需，wasm32 核心模块（非 component）
├── README.md       # 可选
└── data.json       # 宿主维护：storage.get/set 的插件私有 KV
```

启动时扫描发现；坏 manifest、缺 `main.wasm`、id 与文件夹不一致、未知权限、
`minAppVersion` 过高都会在「设置 → 第三方插件」灰显并给出原因，不会崩溃。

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
- `icon`：宿主图标名（search/graph/calendar/file/folder/bookmark/settings/
  panel-left/panel-right/square-pen/folder-plus/arrow-down-up/fold/arrow-left/
  arrow-right/ellipsis/book-open/x/chevron-down/chevron-right/plus/link/list/
  tag/sparkles/pen/eye/check/arrow-up-right/vault/columns/rows/keyboard/puzzle/
  info/sliders/type/palette/sun/moon），未知图标渲染为圆圈。

## 权限

| 权限 | 含义 | 对应 host 方法 |
|---|---|---|
| `vault:read` | 列出并读取笔记 | `vault.listNotes`、`vault.readNote` |
| `vault:write` | 新建/修改笔记（安全写通道） | `vault.createNote`、`vault.updateNote` |
| `editor:read` | 当前笔记与选区 | `editor.getActiveNote`、`editor.getSelection` |
| `editor:write` | 向当前笔记插入文本 | `editor.insertText` |
| `network` | 网络（宿主代理，v1 未开放） | `network.fetch` |
| `clipboard` | 剪贴板（v1 未开放） | `clipboard.read/write` |
| `ai:invoke` | 调用大模型（P3 起） | `ai.invoke` |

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
（code：`permission_denied` / `invalid_path` / `not_found` /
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

## 后续（P5）

插件市场目录与 Ed25519 签名、JS 社区插件兼容层、热重载、AI 生成插件
（聊天生成 → 静态检查 → 沙箱试运行 → 能力审批 → 热安装）。

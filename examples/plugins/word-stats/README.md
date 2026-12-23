# 字数统计（word-stats）

WASM 插件示例（Rust，零依赖，展示原始 ABI；正式开发建议用 serde_json，
见 `docs/plugin-sdk.md`）。统计 Vault 笔记数、总字数与标签分布。

## 功能

- 侧边栏视图「字数统计」：Vault 概览表（笔记数、总字数、平均每篇、
  标签种类）、字数最多的 5 篇、标签分布表（前 8，可在设置页开关）、
  「刷新」与「插入统计到当前笔记」按钮。
- 命令「打开字数统计视图」/ Ribbon 图标：打开视图。
- 命令「插入字数统计到当前笔记」：在光标处插入一行统计引用块
  （经宿主插入、入撤销栈、自动保存），并弹出通知。
- 代码块处理器：阅读视图与 Live Preview 中渲染 ` ```wordstats ` 代码块。
- 设置页：开关「在视图中显示标签分布」，经 `storage.get/set` 存入插件
  私有 `data.json`。
- 状态栏项：「字数统计已启用」。

## 权限

manifest 申请 `vault:read`、`editor:read`、`editor:write`：

| 调用 | 用途 | 权限 |
|---|---|---|
| `vault.listNotes` | 笔记数、字数、标签统计 | `vault:read` |
| `editor.insertText` | 插入统计行 | `editor:write` |
| `storage.get/set`、`ui.notice`、`log` | 设置、通知、日志 | 无 |

注：当前源码未调用 `editor.getActiveNote/getSelection`，`editor:read`
实际未使用——WASM 插件没有声明式插件的静态权限最小化校验，所以能正常
加载，但按最小化原则新插件不应申请用不到的权限（见
`docs/market-publishing.md`）。

## 构建与安装

仓库不放二进制：预编译模块以 base64 文本 `main.wasm.b64` 随仓，
应用内「安装示例插件」时解码写出真 `main.wasm`。手动构建：

```sh
examples/plugins/word-stats/build.sh
```

脚本会添加 `wasm32-unknown-unknown` target、release 构建、再生
`main.wasm.b64`，并把 `manifest.json` + `main.wasm` 安装到
`sample-vault/.obnote/plugins/word-stats/`。安装到自己的 Vault 则把
`manifest.json` 与 `main.wasm` 复制到 `<你的Vault>/.obnote/plugins/word-stats/`
（文件夹名必须与 manifest 的 `id` 一致）。

然后在 ObNote「设置 → 第三方插件」中打开「信任此 Vault」，启用「字数统计」
并逐项批准权限。安装不自动启用；权限扩大需重新审批。WASM 沙箱无 WASI、
无文件/网络直通，唯一能力面是宿主 `env.host_call`，每次调用按批准权限复检；
单次入口调用有 fuel 与 16 MiB 内存上限。

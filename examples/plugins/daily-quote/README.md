# 每日一句（daily-quote）

TSX 示例插件，演示贡献点补全能力：

- `net.fetch` 经宿主代理请求 `https://v1.hitokoto.cn/`，manifest 用
  `networkDomains: ["v1.hitokoto.cn"]` 限定域名，审批弹窗会展示该
  范围；网络不可用/未批准时降级为本地句子。
- 事件订阅：`noteChanged` 更新状态栏、`activeNoteChanged` 记日志。
- 定时任务：每天 9 点（`0 9 * * *`）自动刷新（`refresh` 命令），
  仅应用运行期，设置页可暂停。
- 编辑器右键菜单「插入每日一句」、命令建议热键 `mod+shift+j`、
  Ribbon 右键刷新、状态栏点击打开。
- `when` 条件：插入命令/编辑器菜单只在 Markdown 编辑态出现。
- 文本片段：编辑器输入 `;quote` / `;date` 弹出补全。
- 快捷键贡献：`mod+shift+u` 插入一句（带 when，不抢占已有绑定）。
- 字符串表：`localizations` 中英两套，视图文案经 `obnote.t(key)`
  跟随设置 → 外观 → 插件界面语言。

权限：`vault:read`、`editor:read`、`editor:write`、`network`。

安装：应用内市场一键安装，或把本目录复制到
`<你的Vault>/.obnote/plugins/daily-quote/`，再到设置 → 第三方插件
信任 Vault、启用并逐项批准权限。安装不自动启用。

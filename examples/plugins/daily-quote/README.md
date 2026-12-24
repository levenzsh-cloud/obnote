# 每日一句（daily-quote）

声明式示例插件，演示插件 API 补全刀的新能力：

- `net.fetch` 经宿主代理请求 `https://v1.hitokoto.cn/`，manifest 用
  `networkDomains: ["v1.hitokoto.cn"]` 限定域名，审批弹窗会展示该范围；
  网络不可用/未批准时 `optional: true` 调用降级为本地句子。
- 事件订阅：`noteChanged` 更新状态栏、`activeNoteChanged` 记日志
  （宿主节流合并，防风暴）。
- 定时任务：每天 9 点（`0 9 * * *`）自动刷新，仅应用运行期，
  设置页可暂停。
- 编辑器右键菜单「插入每日一句」、命令建议热键 `mod+shift+j`
  （进快捷键重绑表，冲突自动让位）、Ribbon 右键刷新、状态栏点击打开。

权限：`vault:read`（noteChanged 事件）、`editor:read`
（activeNoteChanged 事件）、`editor:write`（插入）、`network`（取句）。

- `when` 条件：插入命令/编辑器菜单只在 Markdown 编辑态出现
  （`view == 'markdown' && mode != 'reading'`）。
- 文本片段：编辑器输入 `;quote` / `;date` 弹出补全，Enter 插入
  （支持 `{{title}}`/`{{date}}` 变量与 `$0` 光标落点；需
  `editor:write`，批准弹窗会展示）。
- 快捷键贡献：`mod+shift+u` 插入一句（带 when，进重绑表，
  不抢占已有绑定）。
- 字符串表：`localizations` 中英两套，视图文案用 `{{t.title}}`
  跟随设置 → 外观 → 插件界面语言。

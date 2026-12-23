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

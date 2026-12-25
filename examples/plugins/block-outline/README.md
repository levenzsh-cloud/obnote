# 块大纲（block-outline）

apiVersion 1.1 块寻址示例插件：演示 `editor.getBlocks` /
`insertBlock` / `updateBlock`。

- 打开一篇富文档（.xml），侧边栏「块大纲」显示标题大纲与待办。
- 勾选待办经 `updateBlock` 写回；输入框一键在文末加待办
  （`insertBlock`）；命令面板也有「在当前富文档末尾加一条待办」。
- 当前文档是 .md 时，`getBlocks` 以 `not_block_document` 拒绝，
  视图给出提示。
- 块 id 是路径 id，写后移位，示例每次写完重新 `getBlocks`。

权限：`vault:read`（noteChanged 事件）+ `editor:read`（读块树）+ `editor:write`（块写），逐次复检。
Agent 经本插件触发的块写会进入审核中心（块 ChangeSet），不直接落盘。

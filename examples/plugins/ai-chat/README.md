# AI 对话（ai-chat）

ObNote 一方 TSX 插件：聊天**呈现层**走插件边界吃狗粮，证明
noura 式聊天 UI 在 TSX 单轨上可达。API Key / Provider 配置、
ChangeSet 审核、Agent 编排留宿主核心（核心 AI 侧边栏不受
影响）；本插件经 `ai:invoke` 权限调用 `ai.complete`，拿不到
Key。未配置 Provider 时宿主 Mock 离线演示（消息下会标注
provider/model）。

## 功能

- 命令「打开 AI 对话」（建议热键 `mod+alt+j`）/ Ribbon 图标；
  「AI 对话：新对话」清空会话。
- 用户消息右对齐气泡；助手消息宿主 `Markdown` 组件渲染
  （标题/列表/代码块高亮+复制/表格/callout，链接点击回调，
  拖选 Cmd/Ctrl+C 复制）。
- 真流式：`ai.complete({messages, onChunk})` 逐段上屏，
  Composer 停止钮调 `handle.cancel()`，已生成部分保留并标
  「已停止生成」；生成中继续输入回车会排队，逐条发送。
- Composer：真多行输入（IME/选区/撤销）、Enter 发送
  Shift+Enter 换行、自适应高度、字数上限、上下文 chips。
- 引用 Vault（可关）：发送前 `vault.search` 取前 3 条拼成
  【资料 n｜标题】上下文（与核心 RAG 同格式，Mock 也能拼
  带引用回答），回答下引用卡片点击打开笔记。
- 「当前笔记」附件：把当前笔记作为 chip 附加，发送时读入
  上下文（editor:read + vault:read）。
- 会话与设置存插件 storage，重启恢复；长会话只渲染最近
  60 条（「显示更早的消息」展开）。

## 权限

`ai:invoke`（调用用户配置的模型）、`vault:read`（检索引用、
读附件笔记）、`editor:read`（当前笔记）。逐项审批，可逐项
撤销；撤销 ai:invoke 后发送会报错并可重试。

## 开发

纯逻辑在 `chat-core.ts`，单测：

```sh
cargo run -- plugin test examples/plugins/ai-chat/chat.test.ts
```

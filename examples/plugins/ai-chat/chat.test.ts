/**
 * AI 对话插件单测：chat-core 纯逻辑（历史组装/裁剪、引用
 * 上下文、队列、持久化往返、渲染窗口、错误文案）。
 *
 * 运行（仓库根目录，宿主自带 QuickJS + 转译器，无 Node 依赖）：
 *   cargo run -- plugin test examples/plugins/ai-chat/chat.test.ts
 */
import {
  DEFAULT_SETTINGS,
  SendQueue,
  attachmentsBlock,
  buildHistory,
  describeChatError,
  deserializeChat,
  normalizeSettings,
  serializeChat,
  sourcesBlock,
  windowMessages,
} from "./chat-core";
import type { ChatMessage } from "./chat-core";

function msg(
  role: "user" | "assistant",
  text: string,
  status: ChatMessage["status"] = "done",
): ChatMessage {
  return { id: `${role}-${text}`, role, text, status };
}

test("buildHistory keeps completed turns, drops streaming/error", () => {
  const history = buildHistory([
    msg("user", "第一问"),
    msg("assistant", "第一答"),
    msg("user", "第二问"),
    msg("assistant", "生成中", "streaming"),
    msg("assistant", "", "error"),
    msg("assistant", "部分回答", "cancelled"),
  ]);
  assertEqual(history.length, 4);
  assertEqual(history[3].content, "部分回答");
});

test("buildHistory trims oldest turns to the char budget", () => {
  const many: ChatMessage[] = [];
  for (let i = 0; i < 10; i++) {
    many.push(msg("user", `问题${i}` + "x".repeat(100)));
    many.push(msg("assistant", `回答${i}` + "y".repeat(100)));
  }
  const history = buildHistory(many, 500);
  const total = history.reduce((sum, t) => sum + t.content.length, 0);
  assert(total <= 500 || history.length <= 2, `total=${total}`);
  assertEqual(history[history.length - 1].content.startsWith("回答9"), true);
});

test("sourcesBlock uses the core RAG format Mock understands", () => {
  const block = sourcesBlock([
    { title: "插件系统设计", snippet: "插件经能力审批运行。" },
    { title: "双链与图谱", snippet: "双链连接笔记。" },
  ]);
  assert(block.includes("【资料 1｜插件系统设计】"), block);
  assert(block.includes("【资料 2｜双链与图谱】"), block);
  assertEqual(sourcesBlock([]), "");
});

test("attachmentsBlock caps note content", () => {
  const block = attachmentsBlock([
    { title: "长笔记", content: "z".repeat(9000) },
  ]);
  assert(block.includes("【附件笔记｜长笔记】"), block);
  assert(block.length < 4500, `len=${block.length}`);
  assertEqual(attachmentsBlock([]), "");
});

test("SendQueue is FIFO and ignores blanks", () => {
  const q = new SendQueue();
  q.push("  ");
  q.push("一");
  q.push("二");
  assertEqual(q.length, 2);
  assertEqual(q.shift(), "一");
  assertEqual(q.shift(), "二");
  assertEqual(q.shift(), null);
});

test("windowMessages renders the tail", () => {
  const messages = Array.from({ length: 100 }, (_, i) =>
    msg("user", `m${i}`),
  );
  const { shown, hidden } = windowMessages(messages, 60);
  assertEqual(hidden, 40);
  assertEqual(shown.length, 60);
  assertEqual(shown[0].text, "m40");
  const small = windowMessages(messages.slice(0, 3), 60);
  assertEqual(small.hidden, 0);
});

test("persistence roundtrip; streaming restores as cancelled", () => {
  const saved = serializeChat(
    [
      msg("user", "你好"),
      {
        id: "a1",
        role: "assistant",
        text: "部分",
        status: "streaming",
        citations: [{ path: "项目/甲.md", title: "甲" }],
      },
    ],
    { citeVault: false, systemPrompt: "自定义" },
    ["排队的问题", "  "],
  );
  const restored = deserializeChat(JSON.parse(JSON.stringify(saved)));
  assertEqual(restored.messages.length, 2);
  assertEqual(restored.messages[1].status, "cancelled");
  assertEqual(restored.messages[1].citations?.[0].path, "项目/甲.md");
  assertEqual(restored.settings.citeVault, false);
  assertEqual(restored.settings.systemPrompt, "自定义");
  assertEqual(restored.queue.length, 1);
  assertEqual(restored.queue[0], "排队的问题");
});

test("deserializeChat tolerates garbage", () => {
  assertEqual(deserializeChat(null).messages.length, 0);
  assertEqual(deserializeChat("nope").messages.length, 0);
  const restored = deserializeChat({
    messages: [
      { role: "tool", text: "x" },
      { role: "user", text: 42 },
      { role: "user", text: "好" },
    ],
  });
  assertEqual(restored.messages.length, 1);
  assertEqual(restored.settings.citeVault, DEFAULT_SETTINGS.citeVault);
});

test("normalizeSettings clamps and defaults", () => {
  assertEqual(normalizeSettings(null).citeVault, true);
  assertEqual(normalizeSettings({ citeVault: "yes" }).citeVault, true);
  assertEqual(
    normalizeSettings({ systemPrompt: "x".repeat(5000) }).systemPrompt.length,
    2000,
  );
});

test("describeChatError maps codes to guidance", () => {
  assert(describeChatError({ code: "not_configured" }).includes("设置 → AI"));
  assert(describeChatError({ code: "rate_limited" }).includes("20 次/分钟"));
  assert(describeChatError({ code: "timeout" }).includes("超时"));
  assertEqual(describeChatError(new Error("boom")), "boom");
});

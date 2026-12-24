/**
 * AI 对话（ai-chat）插件核心逻辑：消息模型、历史组装/裁剪、
 * 引用上下文拼装、发送队列与持久化形状。
 *
 * 本文件不引用全局 obnote、不渲染组件，纯函数可被
 * chat.test.ts 直接单测；main.tsx 负责把真实 obnote 传进来
 * 并渲染（Markdown 气泡 / Composer / 引用卡片走宿主富组件）。
 *
 * 边界（与核心 AI 侧边栏的分工）：本插件只做呈现层与自己的
 * 会话数据；API Key / Provider 配置、ChangeSet 审核、Agent
 * 编排都在宿主核心，插件经 ai:invoke 权限调用 ai.complete，
 * 拿不到 Key。引用检索用 vault.search（vault:read），拼成
 * 【资料 n｜标题】上下文块——与核心 RAG 同一格式，Mock
 * Provider 也能据此拼出带引用的离线回答。
 */

export type ChatRole = "user" | "assistant";
export type MessageStatus = "streaming" | "done" | "cancelled" | "error";

export interface Citation {
  path: string;
  title: string;
}

export interface ChatMessage {
  id: string;
  role: ChatRole;
  text: string;
  status: MessageStatus;
  citations?: Citation[];
  error?: string;
  /** Provider/model label for assistant messages (Mock honesty). */
  model?: string;
}

export interface ChatSettings {
  /** Search the vault and cite sources with each answer. */
  citeVault: boolean;
  systemPrompt: string;
}

export const DEFAULT_SETTINGS: ChatSettings = {
  citeVault: true,
  systemPrompt:
    "你是 ObNote 里的 AI 助手。回答简洁准确，用 Markdown 排版；引用资料时标注 [n]。",
};

export function normalizeSettings(raw: unknown): ChatSettings {
  const out: ChatSettings = { ...DEFAULT_SETTINGS };
  if (raw && typeof raw === "object") {
    const r = raw as Record<string, unknown>;
    if (typeof r.citeVault === "boolean") out.citeVault = r.citeVault;
    if (typeof r.systemPrompt === "string" && r.systemPrompt.trim()) {
      out.systemPrompt = r.systemPrompt.slice(0, 2000);
    }
  }
  return out;
}

let idSeq = 0;
export function nextId(prefix: string): string {
  idSeq += 1;
  return `${prefix}-${Date.now().toString(36)}-${idSeq}`;
}

/**
 * History for ai.complete: completed turns only (streaming /
 * error placeholders excluded; cancelled partials kept when they
 * have text, they are part of the conversation). Trimmed from
 * the front to a char budget so long sessions stay in bounds.
 */
export function buildHistory(
  messages: ChatMessage[],
  maxChars = 24000,
): { role: ChatRole; content: string }[] {
  const turns: { role: ChatRole; content: string }[] = [];
  for (const m of messages) {
    if (m.status === "streaming" || m.status === "error") continue;
    if (!m.text.trim()) continue;
    turns.push({ role: m.role, content: m.text });
  }
  let total = turns.reduce((sum, t) => sum + t.content.length, 0);
  while (turns.length > 2 && total > maxChars) {
    const dropped = turns.shift();
    if (dropped) total -= dropped.content.length;
  }
  return turns.slice(-64);
}

/** 【资料 n｜标题】 context block (core RAG format). */
export function sourcesBlock(
  sources: { title: string; snippet: string }[],
): string {
  if (sources.length === 0) return "";
  const parts = sources.map(
    (s, i) => `【资料 ${i + 1}｜${s.title}】\n${s.snippet.slice(0, 1200)}`,
  );
  return (
    "\n\n以下是从用户 Vault 检索到的资料，回答时优先依据并标注 [n]：\n\n" +
    parts.join("\n\n")
  );
}

/** Attached-note context (user explicitly pinned notes). */
export function attachmentsBlock(
  notes: { title: string; content: string }[],
): string {
  if (notes.length === 0) return "";
  const parts = notes.map(
    (n) => `【附件笔记｜${n.title}】\n${n.content.slice(0, 4000)}`,
  );
  return "\n\n用户附加了以下笔记作为上下文：\n\n" + parts.join("\n\n");
}

/**
 * Send queue: while a reply streams, further submits queue up
 * (Composer contract: host clears the buffer either way).
 */
export class SendQueue {
  private items: string[] = [];
  push(text: string): void {
    if (text.trim()) this.items.push(text);
  }
  shift(): string | null {
    const next = this.items.shift();
    return next === undefined ? null : next;
  }
  get length(): number {
    return this.items.length;
  }
  clear(): void {
    this.items = [];
  }
}

/** Render window: long sessions render the tail, earlier
 * messages behind a "show earlier" affordance (host caps
 * schema children; a VirtualList node is future work). */
export function windowMessages(
  messages: ChatMessage[],
  limit: number,
): { shown: ChatMessage[]; hidden: number } {
  if (messages.length <= limit) return { shown: messages, hidden: 0 };
  return {
    shown: messages.slice(messages.length - limit),
    hidden: messages.length - limit,
  };
}

// ---------------------------------------------------------------------------
// Persistence (plugin storage; streaming placeholders never persist
// as streaming — a reload mid-stream restores them as cancelled)
// ---------------------------------------------------------------------------

export interface PersistedChat {
  messages: ChatMessage[];
  settings: ChatSettings;
  /** Queued-but-unsent user messages; restored and sent on load. */
  queue: string[];
}

export function serializeChat(
  messages: ChatMessage[],
  settings: ChatSettings,
  queue: string[] = [],
): PersistedChat {
  return {
    messages: messages.slice(-200).map((m) => ({
      ...m,
      status: m.status === "streaming" ? "cancelled" : m.status,
    })),
    settings,
    queue: queue.filter((q) => q.trim()).slice(0, 20),
  };
}

export function deserializeChat(raw: unknown): PersistedChat {
  const empty: PersistedChat = {
    messages: [],
    settings: { ...DEFAULT_SETTINGS },
    queue: [],
  };
  if (!raw || typeof raw !== "object") return empty;
  const r = raw as Record<string, unknown>;
  const settings = normalizeSettings(r.settings);
  const queue: string[] = [];
  if (Array.isArray(r.queue)) {
    for (const q of r.queue) {
      if (typeof q === "string" && q.trim()) queue.push(q);
    }
  }
  if (!Array.isArray(r.messages)) return { messages: [], settings, queue };
  const messages: ChatMessage[] = [];
  for (const item of r.messages) {
    if (!item || typeof item !== "object") continue;
    const m = item as Record<string, unknown>;
    if (m.role !== "user" && m.role !== "assistant") continue;
    if (typeof m.text !== "string") continue;
    const status =
      m.status === "done" || m.status === "cancelled" || m.status === "error"
        ? m.status
        : "done";
    messages.push({
      id: typeof m.id === "string" ? m.id : nextId("m"),
      role: m.role,
      text: m.text.slice(0, 40000),
      status,
      citations: Array.isArray(m.citations)
        ? (m.citations as Citation[]).filter(
            (c) => c && typeof c.path === "string" && typeof c.title === "string",
          )
        : undefined,
      error: typeof m.error === "string" ? m.error : undefined,
      model: typeof m.model === "string" ? m.model : undefined,
    });
  }
  return { messages, settings, queue };
}

/** Error → user-facing line (cancelled is not an error). */
export function describeChatError(err: unknown): string {
  const e = err as { code?: string; message?: string };
  if (e && e.code === "not_configured") {
    return "尚未配置 AI Provider：到设置 → AI 选择 Provider 并填 Key（或用 Mock 离线演示）。";
  }
  if (e && e.code === "rate_limited") return "调用太频繁（20 次/分钟上限），稍后再试。";
  if (e && e.code === "timeout") return "生成超时，已停止。可以重试或缩短问题。";
  if (e && e.message) return e.message;
  return String(err);
}

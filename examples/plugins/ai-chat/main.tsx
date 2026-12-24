/**
 * AI 对话（ai-chat）—— ObNote 一方 TSX 插件
 *
 * 证明聊天呈现层可以完全走插件边界：Markdown 气泡（宿主
 * Markdown 组件）、真流式逐字（ai.complete onChunk + cancel）、
 * Composer 输入（IME/Enter 发送/停止钮/chips）、Vault 引用
 * 卡片（vault.search + 【资料】上下文，与核心 RAG 同格式）。
 *
 * 边界：API Key / Provider / ChangeSet / Agent 编排留宿主
 * 核心；本插件经 ai:invoke 调用，拿不到 Key。核心 AI 侧边栏
 * 不受影响。纯逻辑在同目录 chat-core.ts。
 */
import {
  useState,
  useEffect,
  useRef,
  View,
  Row,
  Column,
  Text,
  Heading,
  Button,
  Toggle,
  Badge,
  Markdown,
  Composer,
} from "obnote";
import type { ChatMessage, ChatSettings, Citation } from "./chat-core";
import {
  DEFAULT_SETTINGS,
  attachmentsBlock,
  buildHistory,
  describeChatError,
  deserializeChat,
  nextId,
  serializeChat,
  sourcesBlock,
  windowMessages,
} from "./chat-core";

// ---------------------------------------------------------------------------
// 文案（manifest localizations，经 obnote.t 取；中文兜底）
// ---------------------------------------------------------------------------

const DEFAULT_STRINGS = {
  title: "AI 对话",
  newChat: "新对话",
  citeVault: "引用 Vault",
  placeholder: "问点什么…（Enter 发送，Shift+Enter 换行）",
  hint: "Enter 发送 · Shift+Enter 换行 · 生成中可继续输入排队",
  attach: "当前笔记",
  attachNone: "当前没有打开的笔记可附加",
  attached: "已附加",
  empty: "开始一段对话。回答会引用 Vault 中的相关笔记（可在上方关闭）。",
  suggest1: "总结一下这个 Vault 的主要内容",
  suggest2: "我的项目笔记里有哪些待办？",
  suggest3: "用 Markdown 表格对比 Live Preview 和阅读模式",
  streaming: "生成中…",
  stopped: "已停止生成",
  retry: "重试",
  queued: "已排队",
  earlier: "显示更早的消息",
  sources: "引用",
  openFailed: "没有找到对应笔记",
  externalLink: "外部链接（插件不自动打开浏览器）",
  settingsCite: "回答时检索并引用 Vault 笔记",
  settingsSystem: "系统提示词（在对话页设置里改）",
};

type Strings = typeof DEFAULT_STRINGS;

async function loadStrings(): Promise<Strings> {
  const out = { ...DEFAULT_STRINGS };
  for (const key of Object.keys(DEFAULT_STRINGS) as (keyof Strings)[]) {
    try {
      const text = await obnote.t(key);
      if (text && text !== key) out[key] = text;
    } catch {
      // keep fallback
    }
  }
  return out;
}

// ---------------------------------------------------------------------------
// 模块级状态：发送队列、取消句柄、新对话信号（命令入口共用）
// ---------------------------------------------------------------------------

let cancelCurrent: (() => void) | null = null;
const resetListeners = new Set<() => void>();

interface Chip {
  id: string;
  label: string;
  icon: string;
}

function ChatView() {
  const [strings, setStrings] = useState<Strings>(DEFAULT_STRINGS);
  const [messages, setMessages] = useState<ChatMessage[]>([]);
  const [settings, setSettings] = useState<ChatSettings>(DEFAULT_SETTINGS);
  const [busy, setBusy] = useState(false);
  const [chips, setChips] = useState<Chip[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [pin, setPin] = useState(1);
  const [showLimit, setShowLimit] = useState(60);
  const [queued, setQueued] = useState<string[]>([]);
  const queuedRef = useRef<string[]>([]);
  queuedRef.current = queued;
  const messagesRef = useRef<ChatMessage[]>([]);
  messagesRef.current = messages;
  const settingsRef = useRef<ChatSettings>(settings);
  settingsRef.current = settings;
  const busyRef = useRef(false);
  const runTurnRef = useRef<
    (text: string, attached: Chip[]) => Promise<void>
  >(async () => {});

  useEffect(() => {
    void loadStrings().then(setStrings);
    void (async () => {
      try {
        const raw = await obnote.storage.get("chat");
        const restored = deserializeChat(raw);
        setMessages(restored.messages);
        setSettings(restored.settings);
        if (restored.queue.length > 0) {
          // Unsent queued messages survive a restart: send the
          // first now, keep the rest queued.
          const [first, ...rest] = restored.queue;
          setQueued(rest);
          setMessages((prev) => [
            ...prev,
            { id: nextId("u"), role: "user", text: first, status: "done" },
          ]);
          setTimeout(() => void runTurnRef.current(first, []), 50);
        }
      } catch {
        // fresh chat
      }
      setLoaded(true);
      setPin((p) => p + 1);
    })();
    const onReset = () => {
      setQueued([]);
      if (cancelCurrent) cancelCurrent();
      setMessages([]);
      setChips([]);
    };
    resetListeners.add(onReset);
    return () => {
      resetListeners.delete(onReset);
    };
  }, []);

  useEffect(() => {
    if (!loaded) return;
    void obnote.storage.set(
      "chat",
      serializeChat(messages, settings, queued),
    );
  }, [messages, settings, queued, loaded]);

  const patchMessage = (id: string, patch: Partial<ChatMessage>) => {
    setMessages((prev) =>
      prev.map((m) => (m.id === id ? { ...m, ...patch } : m)),
    );
  };

  const runTurn = async (userText: string, attached: Chip[]) => {
    busyRef.current = true;
    setBusy(true);
    const assistantId = nextId("a");
    setMessages((prev) => [
      ...prev,
      { id: assistantId, role: "assistant", text: "", status: "streaming" },
    ]);
    setPin((p) => p + 1);
    try {
      const cfg = settingsRef.current;
      let citations: Citation[] = [];
      let context = "";
      if (cfg.citeVault) {
        try {
          let found = await obnote.vault.search(userText, 3);
          if (!found.hits || found.hits.length === 0) {
            // The resident index may still be building right
            // after app start; one short retry covers that race.
            await new Promise((resolve) => setTimeout(resolve, 700));
            found = await obnote.vault.search(userText, 3);
          }
          const hits = found.hits || [];
          citations = hits.map((h) => ({ path: h.path, title: h.title }));
          context += sourcesBlock(
            hits.map((h) => ({ title: h.title, snippet: h.snippet })),
          );
        } catch {
          // search is best-effort context, never blocks the chat
        }
      }
      if (attached.length > 0) {
        const notes: { title: string; content: string }[] = [];
        for (const chip of attached) {
          try {
            const note = await obnote.vault.readNote(chip.id);
            notes.push({ title: chip.label, content: note.content });
          } catch {
            // note vanished; skip it
          }
        }
        context += attachmentsBlock(notes);
      }
      const history = buildHistory(messagesRef.current);
      const handle = obnote.ai.complete({
        messages: history,
        system: cfg.systemPrompt + context,
        onChunk: (delta) => {
          setMessages((prev) =>
            prev.map((m) =>
              m.id === assistantId ? { ...m, text: m.text + delta } : m,
            ),
          );
          setPin((p) => p + 1);
        },
      });
      cancelCurrent = () => handle.cancel();
      const result = await handle;
      patchMessage(assistantId, {
        text: result.text,
        status: "done",
        citations: citations.length > 0 ? citations : undefined,
        model: result.provider
          ? `${result.provider}${result.model ? " · " + result.model : ""}`
          : undefined,
      });
    } catch (err) {
      const code = (err as { code?: string }).code;
      if (code === "cancelled") {
        patchMessage(assistantId, { status: "cancelled" });
      } else {
        patchMessage(assistantId, {
          status: "error",
          error: describeChatError(err),
        });
      }
    } finally {
      cancelCurrent = null;
      busyRef.current = false;
      setBusy(false);
      setPin((p) => p + 1);
      const [next, ...rest] = queuedRef.current;
      setQueued(rest);
      if (next) {
        setMessages((prev) => [
          ...prev,
          { id: nextId("u"), role: "user", text: next, status: "done" },
        ]);
        void runTurn(next, []);
      }
    }
  };

  runTurnRef.current = runTurn;

  const submit = (value: string) => {
    const text = value.trim();
    if (!text) return;
    if (busyRef.current) {
      setQueued((prev) => [...prev, text]);
      return;
    }
    const attached = chips;
    setChips([]);
    setMessages((prev) => [
      ...prev,
      { id: nextId("u"), role: "user", text, status: "done" },
    ]);
    setPin((p) => p + 1);
    void runTurn(text, attached);
  };

  const attachCurrent = async () => {
    try {
      const active = await obnote.editor.getActiveNote();
      if (!active) {
        await obnote.ui.notice(strings.attachNone);
        return;
      }
      setChips((prev) =>
        prev.some((c) => c.id === active.path)
          ? prev
          : [...prev, { id: active.path, label: active.title, icon: "file" }],
      );
    } catch (err) {
      await obnote.ui.notice(describeChatError(err));
    }
  };

  const onLink = async (link: { href: string; external: boolean }) => {
    if (link.external) {
      await obnote.ui.notice(`${strings.externalLink}：${link.href}`);
      return;
    }
    if (link.href.startsWith("#")) {
      await obnote.ui.notice(link.href);
      return;
    }
    try {
      const found = await obnote.vault.search(link.href, 5);
      const hit = (found.hits || []).find(
        (h) => h.title === link.href || h.path === link.href,
      );
      const target = hit || (found.hits || [])[0];
      if (target) await obnote.ui.openNote(target.path);
      else await obnote.ui.notice(`${strings.openFailed}：${link.href}`);
    } catch (err) {
      await obnote.ui.notice(describeChatError(err));
    }
  };

  const retry = (failed: ChatMessage) => {
    const idx = messagesRef.current.findIndex((m) => m.id === failed.id);
    const prevUser = [...messagesRef.current.slice(0, idx)]
      .reverse()
      .find((m) => m.role === "user");
    if (!prevUser || busyRef.current) return;
    setMessages((prev) => prev.filter((m) => m.id !== failed.id));
    void runTurn(prevUser.text, []);
  };

  const { shown, hidden } = windowMessages(messages, showLimit);

  return (
    <Column style={{ height: 780, gap: 10 }}>
      <Row style={{ align: "center", gap: 10 }}>
        <Heading level={2}>{strings.title}</Heading>
        <View style={{ flex: 1 }} />
        <Toggle
          label={strings.citeVault}
          checked={settings.citeVault}
          onChange={(checked) =>
            setSettings((prev) => ({ ...prev, citeVault: checked }))
          }
        />
        <Button
          onClick={() => {
            setQueued([]);
            if (cancelCurrent) cancelCurrent();
            setMessages([]);
            setChips([]);
          }}
        >
          {strings.newChat}
        </Button>
      </Row>

      <Column
        style={{ flex: 1, overflow: "scroll", gap: 14, padding: 4 }}
        pinBottom={pin}
      >
        {hidden > 0 ? (
          <Row style={{ justify: "center" }}>
            <Button onClick={() => setShowLimit((n) => n + 60)}>
              {`${strings.earlier}（${hidden}）`}
            </Button>
          </Row>
        ) : null}
        {messages.length === 0 ? (
          <Column style={{ gap: 10, padding: 16 }}>
            <Text muted>{strings.empty}</Text>
            <Row style={{ gap: 8 }}>
              <Button onClick={() => submit(strings.suggest1)}>
                {strings.suggest1}
              </Button>
              <Button onClick={() => submit(strings.suggest2)}>
                {strings.suggest2}
              </Button>
              <Button onClick={() => submit(strings.suggest3)}>
                {strings.suggest3}
              </Button>
            </Row>
          </Column>
        ) : null}
        {shown.map((m) =>
          m.role === "user" ? (
            <Row key={m.id} style={{ justify: "end" }}>
              <Column
                style={{
                  background: "accent",
                  radius: 14,
                  padding: 12,
                  width: 520,
                }}
              >
                <Text style={{ color: "#ffffff" }}>{m.text}</Text>
              </Column>
            </Row>
          ) : (
            <Column key={m.id} style={{ gap: 6, padding: 4 }}>
              {m.text ? (
                <Markdown text={m.text} onLink={(link) => void onLink(link)} />
              ) : (
                <Text muted>{strings.streaming}</Text>
              )}
              {m.citations && m.citations.length > 0 ? (
                <Row style={{ gap: 6, align: "center" }}>
                  <Text muted size={11}>
                    {strings.sources}
                  </Text>
                  {m.citations.map((c, i) => (
                    <Button
                      key={c.path}
                      onClick={() => void obnote.ui.openNote(c.path)}
                    >
                      {`[${i + 1}] ${c.title}`}
                    </Button>
                  ))}
                </Row>
              ) : null}
              <Row style={{ gap: 8, align: "center" }}>
                {m.status === "streaming" ? (
                  <Badge>{strings.streaming}</Badge>
                ) : null}
                {m.status === "cancelled" ? (
                  <Badge>{strings.stopped}</Badge>
                ) : null}
                {m.model ? (
                  <Text muted size={11}>
                    {m.model}
                  </Text>
                ) : null}
                {m.status === "error" ? (
                  <Text size={12} style={{ color: "#e5534b" }}>
                    {m.error || ""}
                  </Text>
                ) : null}
                {m.status === "error" ? (
                  <Button onClick={() => retry(m)}>{strings.retry}</Button>
                ) : null}
              </Row>
            </Column>
          ),
        )}
        {queued.length > 0 ? (
          <Row style={{ justify: "center" }}>
            <Badge>{`${strings.queued} ${queued.length}`}</Badge>
          </Row>
        ) : null}
      </Column>

      <Composer
        placeholder={strings.placeholder}
        hint={strings.hint}
        busy={busy}
        maxLength={4000}
        chips={chips}
        attachLabel={strings.attach}
        onAttach={() => void attachCurrent()}
        onChipRemove={(id) =>
          setChips((prev) => prev.filter((c) => c.id !== id))
        }
        onSubmit={submit}
        onStop={() => {
          if (cancelCurrent) cancelCurrent();
        }}
      />
    </Column>
  );
}

function SettingsView() {
  const [strings, setStrings] = useState<Strings>(DEFAULT_STRINGS);
  const [settings, setSettings] = useState<ChatSettings>(DEFAULT_SETTINGS);
  useEffect(() => {
    void loadStrings().then(setStrings);
    void (async () => {
      try {
        const raw = await obnote.storage.get("chat");
        setSettings(deserializeChat(raw).settings);
      } catch {
        // defaults
      }
    })();
  }, []);
  const save = async (next: ChatSettings) => {
    setSettings(next);
    try {
      const raw = await obnote.storage.get("chat");
      const restored = deserializeChat(raw);
      await obnote.storage.set(
        "chat",
        serializeChat(restored.messages, next),
      );
    } catch {
      // best effort
    }
  };
  return (
    <Column style={{ gap: 12 }}>
      <Heading level={3}>{strings.title}</Heading>
      <Toggle
        label={strings.settingsCite}
        checked={settings.citeVault}
        onChange={(checked) => void save({ ...settings, citeVault: checked })}
      />
      <Text muted size={12}>
        {strings.settingsSystem}
      </Text>
      <Text muted size={12}>{settings.systemPrompt}</Text>
    </Column>
  );
}

obnote.commands.register("open", async () => {
  await obnote.ui.openView("main");
});
obnote.commands.register("new-chat", async () => {
  for (const fn of resetListeners) fn();
  await obnote.ui.openView("main");
});
obnote.views.register("main", ChatView);
obnote.settings.register(SettingsView);

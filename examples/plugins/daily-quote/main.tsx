/**
 * 每日一句（daily-quote）—— ObNote TSX 插件示例
 *
 * 经宿主 net.fetch 从一言 API 取一句（manifest networkDomains 限定
 * v1.hitokoto.cn，审批时展示该范围），离线自动降级为本地句子。
 * 演示：事件订阅、定时任务（manifest schedules 每天 9 点跑 refresh）、
 * 编辑器菜单、命令热键、when 条件、文本片段、快捷键贡献、中英字符串表
 * （obnote.t 跟随插件界面语言）。
 */
import { useState, useEffect, View, Row, Column, Card, Text, Heading, Button } from "obnote";

const FALLBACK = "离线降级：把今天过成值得记录的一天。";
const QUOTE_URL = "https://v1.hitokoto.cn/?c=d&c=i&c=k";

interface Quote {
  text: string;
  source: string;
}

async function fetchQuote(): Promise<Quote> {
  try {
    const resp = await obnote.net.fetch(QUOTE_URL);
    const json = resp.json as { hitokoto?: string; from?: string } | null;
    if (json && typeof json.hitokoto === "string" && json.hitokoto !== "") {
      return { text: json.hitokoto, source: `一言 · ${json.from ?? ""}` };
    }
  } catch (err) {
    obnote.log(`每日一句取句失败，降级本地：${(err as Error).message}`);
  }
  return { text: FALLBACK, source: "本地降级（网络不可用或未批准域名）" };
}

obnote.commands.register("open", async () => {
  await obnote.ui.openView("main");
});
obnote.commands.register("insert-quote", async () => {
  const quote = await fetchQuote();
  await obnote.editor.insertText(`> ${quote.text}\n`);
  await obnote.ui.notice("已插入每日一句");
});
obnote.commands.register("refresh", async () => {
  const quote = await fetchQuote();
  await obnote.storage.set("lastQuote", quote.text);
  await obnote.ui.setStatusBar(`每日一句：${quote.text}`);
  obnote.log("每日一句已刷新");
});

// 事件订阅（manifest contributes.events 声明、逐项审批对应权限）。
obnote.events.on("noteChanged", async () => {
  await obnote.ui.setStatusBar("每日一句 · 笔记已更新");
});
obnote.events.on("activeNoteChanged", () => {
  obnote.log("activeNoteChanged 事件收到");
});

function DailyQuote() {
  const [quote, setQuote] = useState<Quote | null>(null);
  const [labels, setLabels] = useState({ title: "每日一句", today: "今日", again: "换一句", insert: "插入到笔记" });

  const reload = async (): Promise<void> => {
    setQuote(await fetchQuote());
  };
  useEffect(() => {
    void reload();
    // 字符串表跟随设置 → 外观 → 插件界面语言（回退 en → zh → key）。
    void Promise.all([
      obnote.t("title"),
      obnote.t("today"),
      obnote.t("again"),
      obnote.t("insert"),
    ]).then(([title, today, again, insert]) => setLabels({ title, today, again, insert }));
  }, []);

  return (
    <View style={{ gap: 12, padding: 12 }}>
      <Heading level={2}>{labels.title}</Heading>
      <Card title={labels.today}>
        <Column style={{ gap: 6 }}>
          <Text>{quote ? quote.text : "取句中…"}</Text>
          <Text muted size={12}>{quote ? quote.source : ""}</Text>
        </Column>
      </Card>
      <Text muted size={12}>
        经宿主 net.fetch 请求 v1.hitokoto.cn（审批时限定域名）；离线自动降级。每天 9 点定时刷新，笔记变更事件会更新状态栏。
      </Text>
      <Row style={{ gap: 8 }}>
        <Button variant="primary" onClick={() => void reload()}>
          {labels.again}
        </Button>
        <Button
          onClick={() =>
            void (async () => {
              const current = quote ?? (await fetchQuote());
              await obnote.editor.insertText(`> ${current.text}\n`);
              await obnote.ui.notice("已插入每日一句");
            })()
          }
        >
          {labels.insert}
        </Button>
      </Row>
    </View>
  );
}
obnote.views.register("main", () => <DailyQuote />);

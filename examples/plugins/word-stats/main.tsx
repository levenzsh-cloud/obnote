/**
 * 字数统计（word-stats）—— ObNote TSX 插件示例
 *
 * 统计 Vault 笔记数、总字数与标签分布：侧边栏视图 + 插入统计命令 +
 * wordstats 代码块 + 设置页开关。TSX 是 ObNote 唯一公开插件轨道；
 * 本示例原为 WASM 实现，功能等价改写（见 docs/plugin-sdk.md）。
 *
 * 类型提示：把 docs/obnote.d.ts 放到本目录即可。
 */
import {
  useState,
  useEffect,
  View,
  Row,
  Column,
  Card,
  Text,
  Heading,
  Button,
  Toggle,
  Table,
  List,
} from "obnote";
import type { NoteInfo } from "obnote";

interface Stats {
  notes: number;
  words: number;
  tagKinds: number;
  tags: [string, number][];
  top: { title: string; words: number }[];
}

async function collectStats(): Promise<Stats> {
  const { notes } = await obnote.vault.listNotes();
  const tagCounts = new Map<string, number>();
  let words = 0;
  for (const note of notes) {
    words += note.wordCount;
    for (const tag of note.tags) {
      tagCounts.set(tag, (tagCounts.get(tag) ?? 0) + 1);
    }
  }
  const tags = [...tagCounts.entries()].sort((a, b) => b[1] - a[1]);
  const top = [...notes]
    .sort((a: NoteInfo, b: NoteInfo) => b.wordCount - a.wordCount)
    .slice(0, 5)
    .map((n) => ({ title: n.title, words: n.wordCount }));
  return { notes: notes.length, words, tagKinds: tags.length, tags, top };
}

async function insertStats(): Promise<void> {
  try {
    const stats = await collectStats();
    await obnote.editor.insertText(
      `\n> [!info] 字数统计\n> Vault 共 ${stats.notes} 篇笔记、${stats.words} 字、${stats.tagKinds} 种标签（word-stats 插件插入）。\n`,
    );
    await obnote.ui.notice("字数统计已插入当前笔记");
  } catch (err) {
    await obnote.ui.notice("插入失败：需要 editor:write 权限且打开一篇笔记");
  }
}

obnote.commands.register("insert-stats", async () => {
  await insertStats();
});
obnote.commands.register("open-stats", async () => {
  await obnote.ui.openView("stats");
});

function StatsView() {
  const [stats, setStats] = useState<Stats | null>(null);
  const [showTags, setShowTags] = useState(true);
  const [error, setError] = useState("");

  const reload = async (): Promise<void> => {
    try {
      const [found, stored] = await Promise.all([
        collectStats(),
        obnote.storage.get("showTags"),
      ]);
      setStats(found);
      setShowTags(stored !== false);
      setError("");
    } catch (err) {
      setError(`统计失败：${(err as Error).message}`);
    }
  };
  useEffect(() => {
    void reload();
  }, []);

  if (error) return <Text>{error}</Text>;
  if (!stats) return <Text muted>统计中…</Text>;
  let avg = 0;
  if (stats.notes > 0) avg = Math.floor(stats.words / stats.notes);
  return (
    <View style={{ gap: 12, padding: 12 }}>
      <Heading level={2}>字数统计</Heading>
      <Text muted>由 TSX 示例插件 word-stats 通过 vault:read 权限实时统计。</Text>
      <Card title="Vault 概览">
        <Table
          columns={["指标", "数值"]}
          rows={[
            ["笔记数", String(stats.notes)],
            ["总字数", String(stats.words)],
            ["平均每篇", `${avg} 字`],
            ["标签种类", String(stats.tagKinds)],
          ]}
        />
      </Card>
      <Card title="字数最多的笔记">
        <List
          items={stats.top.map((n) => ({ label: n.title, hint: `${n.words} 字` }))}
        />
      </Card>
      {showTags ? (
        <Card title="标签分布">
          <Table
            columns={["标签", "笔记数"]}
            rows={stats.tags.slice(0, 8).map((entry) => [`#${entry[0]}`, String(entry[1])])}
          />
        </Card>
      ) : null}
      <Row style={{ gap: 8 }}>
        <Button onClick={() => void reload()}>刷新</Button>
        <Button variant="primary" onClick={() => void insertStats()}>
          插入统计到当前笔记
        </Button>
      </Row>
    </View>
  );
}
obnote.views.register("stats", () => <StatsView />);

function StatsSettings() {
  const [showTags, setShowTags] = useState(true);
  useEffect(() => {
    obnote.storage.get("showTags").then((v) => setShowTags(v !== false));
  }, []);
  return (
    <Column style={{ gap: 8, padding: 12 }}>
      <Heading level={3}>字数统计设置</Heading>
      <Toggle
        checked={showTags}
        label="在视图中显示标签分布"
        onChange={(checked) => {
          setShowTags(checked);
          void obnote.storage.set("showTags", checked);
        }}
      />
      <Text muted>设置经 storage.get/set 存入插件私有 data.json。</Text>
    </Column>
  );
}
obnote.settings.register(() => <StatsSettings />);

obnote.codeBlocks.register("wordstats", (props) => {
  const source = props.source ?? "";
  const lines = source === "" ? 0 : source.split("\n").length;
  const words = source.split(/\s+/).filter((w) => w !== "").length;
  const chars = [...source].length;
  return (
    <Card title="wordstats 代码块">
      <Column style={{ gap: 8 }}>
        <Table
          columns={["指标", "数值"]}
          rows={[
            ["行数", String(lines)],
            ["词数", String(words)],
            ["字符数", String(chars)],
          ]}
        />
        <Text muted>由 word-stats 插件的 codeBlockProcessors 渲染。</Text>
      </Column>
    </Card>
  );
});

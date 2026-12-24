/**
 * 每日回顾（daily-review）—— ObNote TSX 插件示例
 * 显示今日日期与笔记总数，每天固定抽一篇旧笔记回顾；「换一篇」前进一格。
 * 轮换状态（counter / lastDate）存插件私有 storage。
 */
import { useState, useEffect, View, Row, Column, Card, Text, Heading, Button, Badge } from "obnote";
import type { NoteInfo } from "obnote";

obnote.commands.register("open", async () => {
  await obnote.ui.openView("main");
});

function todayKey(): string {
  return new Date().toISOString().slice(0, 10);
}

function DailyReview() {
  const [notes, setNotes] = useState<NoteInfo[]>([]);
  const [counter, setCounter] = useState(0);
  const [loaded, setLoaded] = useState(false);

  const reload = async (advance: boolean): Promise<void> => {
    const [{ notes: found }, storedCounter, lastDate] = await Promise.all([
      obnote.vault.listNotes(),
      obnote.storage.get("counter"),
      obnote.storage.get("lastDate"),
    ]);
    let next = typeof storedCounter === "number" ? storedCounter : 0;
    if (advance || lastDate !== todayKey()) {
      next += 1;
      await obnote.storage.set("counter", next);
      await obnote.storage.set("lastDate", todayKey());
    }
    setNotes(found);
    setCounter(next);
    setLoaded(true);
  };
  useEffect(() => {
    void reload(false);
  }, []);

  let picked: NoteInfo | null = null;
  if (notes.length > 0) picked = notes[counter % notes.length];
  return (
    <View style={{ gap: 12, padding: 12 }}>
      <Heading level={2}>每日回顾</Heading>
      <Text muted>
        {loaded ? `今天是 ${todayKey()}，Vault 共 ${notes.length} 篇笔记。` : "加载中…"}
      </Text>
      <Card title="今日抽一篇">
        {picked ? (
          <Column style={{ gap: 6 }}>
            <Text>{picked.title}</Text>
            <Text muted size={12}>{picked.path}</Text>
            <Row style={{ gap: 6 }}>
              {picked.tags.map((tag) => (
                <Badge key={tag}>{`#${tag}`}</Badge>
              ))}
            </Row>
            <Row style={{ gap: 8 }}>
              <Button variant="primary" onClick={() => void obnote.ui.openNote(picked.path)}>
                打开这篇
              </Button>
              <Button onClick={() => void reload(true)}>换一篇</Button>
              <Button onClick={() => void reload(false)}>刷新</Button>
            </Row>
          </Column>
        ) : (
          <Text muted>{loaded ? "（暂无笔记）" : "抽选…"}</Text>
        )}
      </Card>
      <Text muted size={12}>
        同一天内固定展示同一篇；日期变化时自动轮换到下一篇。
      </Text>
    </View>
  );
}
obnote.views.register("main", () => <DailyReview />);

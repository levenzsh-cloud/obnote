/**
 * 随机笔记（random-note）—— ObNote TSX 插件示例
 * 命令真随机抽一篇并通知；侧边栏视图展示当前抽中篇目，可换一篇/打开。
 * 当前抽中路径存插件私有 storage，视图与命令共享。
 */
import { useState, useEffect, View, Row, Column, Card, Text, Heading, Button, Badge } from "obnote";
import type { NoteInfo } from "obnote";

async function pickRandom(): Promise<NoteInfo | null> {
  const { notes } = await obnote.vault.listNotes();
  if (notes.length === 0) return null;
  const picked = notes[Math.floor(Math.random() * notes.length)];
  await obnote.storage.set("pickedPath", picked.path);
  return picked;
}

obnote.commands.register("pick", async () => {
  const picked = await pickRandom();
  await obnote.ui.notice(
    picked ? `随机笔记：《${picked.title}》（${picked.path}）` : "随机笔记：（暂无笔记）",
  );
  await obnote.ui.openView("main");
});
obnote.commands.register("open", async () => {
  await obnote.ui.openView("main");
});

function RandomNote() {
  const [notes, setNotes] = useState<NoteInfo[]>([]);
  const [pickedPath, setPickedPath] = useState("");
  const [loaded, setLoaded] = useState(false);

  const reload = async (): Promise<void> => {
    const [{ notes: found }, stored] = await Promise.all([
      obnote.vault.listNotes(),
      obnote.storage.get("pickedPath"),
    ]);
    setNotes(found);
    setPickedPath(typeof stored === "string" ? stored : "");
    setLoaded(true);
  };
  useEffect(() => {
    void reload();
  }, []);

  const picked = notes.find((n) => n.path === pickedPath) ?? null;
  return (
    <View style={{ gap: 12, padding: 12 }}>
      <Heading level={2}>随机笔记</Heading>
      <Text muted>
        {loaded ? `候选池共 ${notes.length} 篇，每次抽取真随机（Math.random）。` : "加载中…"}
      </Text>
      <Card title="当前抽中">
        {picked ? (
          <Column style={{ gap: 6 }}>
            <Text>{picked.title}</Text>
            <Text muted size={12}>{picked.path}</Text>
            <Row style={{ gap: 6 }}>
              {picked.tags.map((tag) => (
                <Badge key={tag}>{`#${tag}`}</Badge>
              ))}
            </Row>
          </Column>
        ) : (
          <Text muted>{loaded ? "还没抽过，点「换一篇」开始。" : "加载中…"}</Text>
        )}
      </Card>
      <Row style={{ gap: 8 }}>
        <Button
          variant="primary"
          onClick={() =>
            void pickRandom().then((p) => setPickedPath(p ? p.path : ""))
          }
        >
          换一篇
        </Button>
        {picked ? (
          <Button onClick={() => void obnote.ui.openNote(picked.path)}>打开这篇</Button>
        ) : null}
        <Button onClick={() => void reload()}>刷新</Button>
      </Row>
    </View>
  );
}
obnote.views.register("main", () => <RandomNote />);

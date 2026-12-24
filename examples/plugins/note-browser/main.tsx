/**
 * 笔记浏览器（note-browser）—— ObNote TSX 插件示例
 * 最小示例：一条命令打开侧边栏视图，列出全部笔记及字数，点击打开。
 */
import { useState, useEffect, View, Row, Text, Heading, Button, List } from "obnote";
import type { NoteInfo } from "obnote";

obnote.commands.register("open", async () => {
  await obnote.ui.openView("main");
});

function NoteBrowser() {
  const [notes, setNotes] = useState<NoteInfo[]>([]);
  const [loaded, setLoaded] = useState(false);
  const reload = async (): Promise<void> => {
    const result = await obnote.vault.listNotes();
    setNotes(result.notes);
    setLoaded(true);
  };
  useEffect(() => {
    void reload();
  }, []);
  const today = new Date().toISOString().slice(0, 10);
  return (
    <View style={{ gap: 12, padding: 12 }}>
      <Row style={{ gap: 8, align: "center" }}>
        <Heading level={2}>笔记浏览器</Heading>
        <Button onClick={() => void reload()}>刷新</Button>
      </Row>
      <Text muted>{loaded ? `共 ${notes.length} 篇（${today}）` : "加载中…"}</Text>
      <List
        items={notes.map((n) => ({
          label: n.title,
          hint: `${n.wordCount} 字`,
          onClick: () => void obnote.ui.openNote(n.path),
        }))}
      />
    </View>
  );
}
obnote.views.register("main", () => <NoteBrowser />);

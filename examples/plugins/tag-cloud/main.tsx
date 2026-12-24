/**
 * 标签云（tag-cloud）—— ObNote TSX 插件示例
 * 按标签聚合频次（TSX 有 map 计数，做得到真正的频次云），并逐篇列出标签。
 */
import { useState, useEffect, View, Row, Column, Card, Text, Heading, Button, Badge } from "obnote";
import type { NoteInfo } from "obnote";

obnote.commands.register("open", async () => {
  await obnote.ui.openView("main");
});

function TagCloud() {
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

  const counts = new Map<string, number>();
  let tagged = 0;
  let total = 0;
  for (const note of notes) {
    if (note.tags.length > 0) tagged += 1;
    for (const tag of note.tags) {
      counts.set(tag, (counts.get(tag) ?? 0) + 1);
      total += 1;
    }
  }
  const cloud = [...counts.entries()].sort((a, b) => b[1] - a[1]);

  return (
    <View style={{ gap: 12, padding: 12 }}>
      <Row style={{ gap: 8, align: "center" }}>
        <Heading level={2}>标签云</Heading>
        <Button onClick={() => void reload()}>刷新</Button>
      </Row>
      <Text muted>
        {loaded
          ? `扫描 ${notes.length} 篇，其中 ${tagged} 篇有标签，共 ${total} 个标签次、${cloud.length} 种标签。`
          : "加载中…"}
      </Text>
      {cloud.length > 0 ? (
        <Card title="标签频次">
          <Row style={{ gap: 6 }}>
            {cloud.map(([tag, count]) => (
              <Badge key={tag}>{`#${tag} ×${count}`}</Badge>
            ))}
          </Row>
        </Card>
      ) : null}
      <Column style={{ gap: 8 }}>
        {notes.map((note) => (
          <Card key={note.path} title={note.title}>
            <Row style={{ gap: 6 }}>
              {note.tags.length > 0 ? (
                note.tags.map((tag) => <Badge key={tag}>{`#${tag}`}</Badge>)
              ) : (
                <Badge>无标签</Badge>
              )}
            </Row>
          </Card>
        ))}
      </Column>
    </View>
  );
}
obnote.views.register("main", () => <TagCloud />);

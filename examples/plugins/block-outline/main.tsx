/**
 * 块大纲（block-outline）—— apiVersion 1.1 块寻址示例
 *
 * 演示 editor.getBlocks / insertBlock / updateBlock：
 * 读取当前富文档（.xml）块树，侧边栏显示标题大纲与待办；
 * 勾选待办经 updateBlock 写回，一键在文末加待办经 insertBlock。
 * 当前文档是 .md 时 getBlocks reject（error.code =
 * "not_block_document"），视图给出提示而不是报错崩溃。
 *
 * 块 id 是路径 id（"0" / "0.2"）：写操作后会移位，所以每次
 * 写完都重新 getBlocks 刷新，不缓存旧 id。
 */
import {
  useState,
  useEffect,
  View,
  Row,
  Column,
  Text,
  Heading,
  Button,
  Input,
  Checkbox,
  Divider,
} from "obnote";
import type { BlockNode } from "obnote";

interface OutlineItem {
  id: string;
  type: string;
  text: string;
  level: number;
  done: boolean;
}

function flatten(blocks: BlockNode[], out: OutlineItem[]): void {
  for (const block of blocks) {
    if (block.type === "heading" || block.type === "todo") {
      out.push({
        id: block.id,
        type: block.type,
        text: block.text,
        level: Number(block.props.level || 1),
        done: block.props.done === true,
      });
    }
    flatten(block.children || [], out);
  }
}

async function loadOutline(): Promise<{ title: string; items: OutlineItem[] }> {
  const tree = await obnote.editor.getBlocks();
  const items: OutlineItem[] = [];
  flatten(tree.blocks, items);
  return { title: tree.title, items };
}

async function addTodo(text: string): Promise<void> {
  await obnote.editor.insertBlock({
    block: { type: "todo", text: text || "新待办" },
  });
}

obnote.commands.register("open", async () => {
  await obnote.ui.openView("main");
});
obnote.commands.register("add-todo", async () => {
  try {
    await addTodo("新待办");
    await obnote.ui.notice("已在当前富文档末尾加一条待办");
  } catch (err) {
    await obnote.ui.notice(
      (err as any).code === "not_block_document"
        ? "当前文档不是富文档（.xml），请先打开一篇富文档"
        : `加待办失败：${(err as Error).message}`,
    );
  }
});

let refreshOutline: () => void = () => {};
obnote.events.on("noteChanged", () => refreshOutline());
obnote.events.on("activeNoteChanged", () => refreshOutline());

function OutlineView() {
  const [title, setTitle] = useState("");
  const [items, setItems] = useState<OutlineItem[]>([]);
  const [draft, setDraft] = useState("");
  const [error, setError] = useState("");

  const reload = async (): Promise<void> => {
    try {
      const found = await loadOutline();
      setTitle(found.title);
      setItems(found.items);
      setError("");
    } catch (err) {
      setItems([]);
      setError(
        (err as any).code === "not_block_document"
          ? "当前文档不是富文档（.xml）。打开一篇富文档后这里显示它的大纲与待办。"
          : `读取块树失败：${(err as Error).message}`,
      );
    }
  };

  useEffect(() => {
    void reload();
    refreshOutline = () => void reload();
  }, []);

  const toggle = async (item: OutlineItem): Promise<void> => {
    await obnote.editor.updateBlock({
      id: item.id,
      props: { done: !item.done },
    });
    await reload();
  };

  const submit = async (): Promise<void> => {
    if (!draft.trim()) return;
    await addTodo(draft.trim());
    setDraft("");
    await reload();
  };

  return (
    <View style={{ gap: 10, padding: 12 }}>
      <Heading level={2}>块大纲</Heading>
      {error ? <Text muted>{error}</Text> : <Text muted>{title}</Text>}
      {items.map((item) =>
        item.type === "heading" ? (
          <Text key={item.id} style={{ fontWeight: 600 }}>
            {"　".repeat(Math.max(0, item.level - 1))}
            {item.text}
          </Text>
        ) : (
          <Row key={item.id} style={{ gap: 8, align: "center" }}>
            <Checkbox
              checked={item.done}
              onChange={() => void toggle(item)}
            />
            <Text muted={item.done}>{item.text}</Text>
          </Row>
        ),
      )}
      {!error && items.length === 0 ? (
        <Text muted>这篇富文档还没有标题或待办块。</Text>
      ) : null}
      <Divider />
      <Column style={{ gap: 8 }}>
        <Input
          value={draft}
          placeholder="新待办内容"
          onChange={(value: string) => setDraft(value)}
        />
        <Button onClick={() => void submit()}>加到文末</Button>
        <Button onClick={() => void reload()}>刷新</Button>
      </Column>
    </View>
  );
}

obnote.views.register("main", OutlineView);

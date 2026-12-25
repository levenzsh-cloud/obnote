/**
 * block-outline 逻辑测试（mock-host 块树）。
 * 运行：cargo run -- plugin test examples/mock-host/block-outline.test.ts
 */
import { createMockHost } from "./obnote-mock";

test("getBlocks + insertBlock + updateBlock 往返", async () => {
  const host = createMockHost({
    activePath: "演示.xml",
    activeBlocks: [
      { id: "0", type: "heading", text: "标题", props: { level: 1 }, readonly: false, children: [] },
      { id: "1", type: "todo", text: "待办一", props: { done: false }, readonly: false, children: [] },
    ],
    permissions: ["editor:read", "editor:write"],
  });
  const tree = await host.obnote.editor.getBlocks();
  assertEqual(tree.blocks.length, 2);
  const added = await host.obnote.editor.insertBlock({
    block: { type: "todo", text: "新待办" },
  });
  assertEqual(added.id, "2");
  await host.obnote.editor.updateBlock({ id: "1", props: { done: true } });
  const after = await host.obnote.editor.getBlocks();
  assertEqual(after.blocks[1].props.done, true);
  assertEqual(after.blocks[2].text, "新待办");
});

test(".md 活动文档报 not_block_document，缺权限报 permission_denied", async () => {
  const md = createMockHost({ activePath: "笔记.md" });
  let code = "";
  try {
    await md.obnote.editor.getBlocks();
  } catch (e) {
    code = (e as any).code;
  }
  assertEqual(code, "not_block_document");

  const denied = createMockHost({ activePath: "演示.xml", permissions: [] });
  code = "";
  try {
    await denied.obnote.editor.insertBlock({ block: { type: "text", text: "x" } });
  } catch (e) {
    code = (e as any).code;
  }
  assertEqual(code, "permission_denied");
});

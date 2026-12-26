/**
 * mock-host 示例测试：被测逻辑是普通函数，obnote 由 mock 注入。
 * 运行（在 ObNote 仓库根目录，无 Node 依赖）：
 *   cargo run -- plugin test examples/mock-host/example.test.ts
 * 或用已安装的 obnote 二进制：
 *   obnote plugin test examples/mock-host/example.test.ts
 */
import { createMockHost } from "./obnote-mock";

/** 示例被测逻辑：统计总字数并通知（真实插件里 obnote 是全局对象）。 */
async function reportWordCount(obnote: any): Promise<number> {
  const { notes } = await obnote.vault.listNotes();
  const total = notes.reduce((sum: number, n: any) => sum + n.wordCount, 0);
  await obnote.ui.notice(`共 ${notes.length} 篇，${total} 字`);
  await obnote.storage.set("lastTotal", total);
  return total;
}

test("listNotes + notice + storage 注入与断言", async () => {
  const host = createMockHost({
    notes: [
      { path: "甲.md", content: "# 甲\n你好世界" },
      { path: "项目/乙.md", content: "# 乙\nhello" },
    ],
  });
  const total = await reportWordCount(host.obnote);
  assert(total > 0, "总字数应大于 0");
  assertEqual(host.state.notices.length, 1, "应发一条通知");
  assertEqual(await host.obnote.storage.get("lastTotal"), total, "storage 应存下总数");
  assert(host.calls.some((c: any) => c.method === "vault.listNotes"), "调用记录应含 vault.listNotes");
});

test("缺权限时 reject permission_denied（同真实宿主）", async () => {
  const host = createMockHost({
    notes: [{ path: "甲.md", content: "# 甲" }],
    permissions: ["vault:read"],
  });
  let code = "";
  try {
    await host.obnote.vault.createNote("乙.md", "# 乙");
  } catch (e) {
    code = (e as any).code;
  }
  assertEqual(code, "permission_denied");
  assertEqual(host.state.notes.size, 1, "被拒的写不应落状态");
});

test("命令注册与事件投递", async () => {
  const host = createMockHost({ notes: [{ path: "甲.md", content: "# 甲" }] });
  host.obnote.commands.register("open", async () => {
    await host.obnote.ui.openView("main");
  });
  let changed = "";
  host.obnote.events.on("noteChanged", (e: any) => {
    changed = e.path;
  });
  await host.runCommand("open");
  await host.emit("noteChanged", { path: "甲.md" });
  assertEqual(host.state.openedViews, ["main"]);
  assertEqual(changed, "甲.md");
});

test("net.fetch 用 fetchHandler 注入假响应（不发真实请求）", async () => {
  const host = createMockHost({
    fetchHandler: (url: string) => ({ status: 200, headers: {}, body: "{}", json: { url }, finalUrl: url }),
  });
  const r = await host.obnote.net.fetch("https://api.example.com/x");
  assertEqual(r.status, 200);
  assertEqual(r.json.url, "https://api.example.com/x");
});

test("secrets 注入/读写/删除 + 权限复检", async () => {
  const host = createMockHost({
    secrets: { "api-key": "sk-seeded" },
    permissions: ["secrets"],
  });
  assertEqual(await host.obnote.secrets.get("api-key"), "sk-seeded");
  await host.obnote.secrets.set("api-key", "sk-new");
  assertEqual(host.state.secrets.get("api-key"), "sk-new");
  await host.obnote.secrets.delete("api-key");
  assertEqual(await host.obnote.secrets.get("api-key"), null);

  const denied = createMockHost({ permissions: ["vault:read"] });
  let code = "";
  try {
    await denied.obnote.secrets.get("api-key");
  } catch (e) {
    code = (e as any).code;
  }
  assertEqual(code, "permission_denied", "未批准 secrets 权限应被拒");
});

test("data.query source 查多维表（seed.qbase）", async () => {
  const host = createMockHost({
    qbase: {
      "项目/项目管理.sqlite": {
        table: "项目管理",
        fields: [
          { name: "项目", type: "text" },
          { name: "状态", type: "single-select" },
          { name: "工时", type: "number" },
        ],
        records: [
          { id: 1, values: { 项目: "甲", 状态: ["进行中"], 工时: 64 } },
          { id: 2, values: { 项目: "乙", 状态: ["已完成"], 工时: 32 } },
        ],
      },
    },
  });
  const r = await host.obnote.data.query({
    source: { kind: "sqlite", path: "项目/项目管理.sqlite" },
    where: { 状态: "进行中" },
    fields: ["项目", "工时"],
  });
  assertEqual(r.total, 1);
  assertEqual(r.records[0].values.项目, "甲");
  assertEqual(r.records[0].values.工时, 64);
});

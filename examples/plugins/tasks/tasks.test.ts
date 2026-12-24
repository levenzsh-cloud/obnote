/**
 * 任务插件单测：纯逻辑（tasks-core.ts）+ 注入假 host 的操作。
 *
 * 运行（仓库根目录，宿主自带 QuickJS + 转译器，无 Node 依赖）：
 *   cargo run -- plugin test examples/plugins/tasks/tasks.test.ts
 *
 * 假 host 形状仿 examples/mock-host（state 可断言、缺权限 reject
 * permission_denied），只覆盖本插件用到的方法；不直接 import
 * mock-host 的原因同 calendar.test.ts（模块解析与权限扫描）。
 */
import type { TasksHost } from "./tasks-core";
import {
  DEFAULT_SETTINGS,
  TaskConflictError,
  addTask,
  appendTaskToContent,
  applyPatchToContent,
  applyPatchToLine,
  bucketOf,
  filterTasks,
  groupTasks,
  moveInOrder,
  normalizeSettings,
  parseNoteTasks,
  parseTaskLine,
  pickDefaultNote,
  scanTasks,
  sortTasks,
  viewCounts,
  writeTaskPatch,
} from "./tasks-core";

// ---------------------------------------------------------------------------
// 最小假 host
// ---------------------------------------------------------------------------

interface FakeNote {
  path: string;
  title: string;
  tags: string[];
  properties: Record<string, unknown>;
  content: string;
}

function createFakeHost(seed: { notes?: FakeNote[]; denyWrite?: boolean }) {
  const notes = new Map<string, FakeNote>();
  for (const note of seed.notes ?? []) notes.set(note.path, { ...note });
  const storage = new Map<string, unknown>();
  const calls: string[] = [];
  const denyIfNeeded = (write: boolean) => {
    if (write && seed.denyWrite) {
      const err = new Error("未批准权限") as Error & { code?: string };
      err.code = "permission_denied";
      throw err;
    }
  };
  const host: TasksHost = {
    vault: {
      listNotes: async () => ({
        notes: [...notes.values()].map((n) => ({
          path: n.path,
          title: n.title,
          tags: n.tags,
        })),
      }),
      readNote: async (path) => {
        const note = notes.get(path);
        if (!note) throw new Error(`笔记不存在：${path}`);
        return { path, content: note.content };
      },
      updateNote: async (path, content) => {
        calls.push("vault.updateNote");
        denyIfNeeded(true);
        const note = notes.get(path);
        if (!note) throw new Error(`笔记不存在：${path}`);
        note.content = content;
      },
      createNote: async (path, content) => {
        calls.push("vault.createNote");
        denyIfNeeded(true);
        if (notes.has(path)) throw new Error(`笔记已存在：${path}`);
        notes.set(path, {
          path,
          title: path.split("/").pop()!.replace(/\.md$/, ""),
          tags: [],
          properties: {},
          content,
        });
      },
    },
    data: {
      query: async (params) => {
        const all = [...notes.values()].sort((a, b) =>
          a.path.localeCompare(b.path),
        );
        const limit = typeof params.limit === "number" ? params.limit : 100;
        const offset = typeof params.offset === "number" ? params.offset : 0;
        return {
          notes: all.slice(offset, offset + limit).map((n) => ({
            path: n.path,
            title: n.title,
            tags: n.tags,
            properties: n.properties,
          })),
          total: all.length,
        };
      },
    },
    storage: {
      get: async (key) => (storage.has(key) ? storage.get(key) : null),
      set: async (key, value) => {
        storage.set(key, value);
      },
    },
    ui: {
      openNote: async () => undefined,
      notice: async () => undefined,
    },
    editor: {
      getActiveNote: async () => null,
    },
    log: () => undefined,
  };
  return { host, notes, calls };
}

function fakeNote(
  path: string,
  content: string,
  properties: Record<string, unknown> = {},
): FakeNote {
  return {
    path,
    title: path.split("/").pop()!.replace(/\.md$/, ""),
    tags: [],
    properties,
    content,
  };
}

const TODAY = "2026-12-24";

// ---------------------------------------------------------------------------
// 解析
// ---------------------------------------------------------------------------

test("parseTaskLine：勾选/日期/优先级/标签与展示文本", () => {
  assertEqual(parseTaskLine("- [ ] 写周报 📅 2026-12-25 ⏫ #工作"), {
    done: false,
    text: "写周报 #工作",
    due: "2026-12-25",
    priority: "high",
    tags: ["工作"],
  });
  assertEqual(parseTaskLine("  * [x] 已完成 🔽")?.done, true);
  assertEqual(parseTaskLine("- [ ] 中优先级 🔼")?.priority, "medium");
  assertEqual(parseTaskLine("- [ ] 无标记"), {
    done: false,
    text: "无标记",
    due: null,
    priority: null,
    tags: [],
  });
  // 非法日期不认作 due，文本保留日期串
  assertEqual(parseTaskLine("- [ ] 假日期 📅 2026-02-30")?.due, null);
  assertEqual(parseTaskLine("- 普通列表"), null);
  assertEqual(parseTaskLine("# 标题"), null);
  assertEqual(parseTaskLine("- [ ]   "), null);
});

test("parseNoteTasks：Properties 兜底、行内优先、标签合并、身份稳定", () => {
  const content = [
    "# 项目",
    "- [ ] 甲任务",
    "- [ ] 乙任务 📅 2026-12-20 #前端",
    "- [x] 甲任务",
  ].join("\n");
  const tasks = parseNoteTasks(
    { path: "项目/计划.md", title: "计划", tags: ["项目"] },
    content,
    { due: "2026-12-24", priority: "high", tags: ["项目"] },
  );
  assertEqual(tasks.length, 3);
  assertEqual(tasks[0].due, "2026-12-24");
  assertEqual(tasks[0].dueSource, "property");
  assertEqual(tasks[0].priority, "high");
  assertEqual(tasks[0].folder, "项目");
  assertEqual(tasks[1].due, "2026-12-20");
  assertEqual(tasks[1].dueSource, "line");
  assertEqual(tasks[1].tags, ["前端", "项目"]);
  // 同文本两行身份靠 occurrence 区分；勾选不改变身份归一化
  assert(tasks[0].id !== tasks[2].id, "同文本任务 id 应不同");
  assertEqual(tasks[2].occurrence, 1);
});

// ---------------------------------------------------------------------------
// 分组 / 排序 / 过滤
// ---------------------------------------------------------------------------

function sampleTasks() {
  const content = [
    "- [ ] 逾期任务 📅 2026-12-20",
    "- [ ] 今天任务 📅 2026-12-24 ⏫",
    "- [ ] 明天任务 📅 2026-12-25",
    "- [ ] 远期任务 📅 2027-02-01",
    "- [ ] 无日期任务 #生活",
    "- [x] 已完成任务 📅 2026-12-24",
  ].join("\n");
  return parseNoteTasks({ path: "项目/计划.md", title: "计划" }, content);
}

test("bucketOf / groupTasks / viewCounts：五视图分组", () => {
  const tasks = sampleTasks();
  assertEqual(bucketOf(tasks[0], TODAY, 7), "overdue");
  assertEqual(bucketOf(tasks[1], TODAY, 7), "today");
  assertEqual(bucketOf(tasks[2], TODAY, 7), "upcoming");
  assertEqual(bucketOf(tasks[3], TODAY, 7), "later");
  assertEqual(bucketOf(tasks[4], TODAY, 7), "nodate");
  assertEqual(bucketOf(tasks[5], TODAY, 7), "done");

  const todayGroups = groupTasks(tasks, "today", TODAY, DEFAULT_SETTINGS);
  assertEqual(
    todayGroups.map((g) => g.key),
    ["overdue", "today"],
  );
  const allGroups = groupTasks(tasks, "all", TODAY, DEFAULT_SETTINGS);
  assertEqual(
    allGroups.map((g) => g.key),
    ["overdue", "today", "upcoming", "later", "nodate", "done"],
  );
  const counts = viewCounts(tasks, TODAY, DEFAULT_SETTINGS);
  assertEqual(counts.today, 2);
  assertEqual(counts.upcoming, 3);
  assertEqual(counts.done, 1);
  assertEqual(counts.all, 6);

  const projectGroups = groupTasks(tasks, "projects", TODAY, DEFAULT_SETTINGS);
  assertEqual(projectGroups.length, 1);
  assertEqual(projectGroups[0].key, "project:项目");
  const tagGroups = groupTasks(tasks, "projects", TODAY, {
    ...DEFAULT_SETTINGS,
    projectBy: "tag",
  });
  assert(tagGroups.some((g) => g.key === "project:生活"), "按标签分组");
});

test("sortTasks / moveInOrder / filterTasks", () => {
  const tasks = sampleTasks();
  const sorted = sortTasks(tasks);
  assertEqual(sorted[0].text, "逾期任务");
  const manual = moveInOrder(
    tasks.map((t) => t.id),
    tasks[4].id,
    tasks[0].id,
  );
  assertEqual(manual[0], tasks[4].id);
  assertEqual(sortTasks(tasks, manual)[0].id, tasks[4].id);
  assertEqual(filterTasks(tasks, "生活").length, 1);
  assertEqual(filterTasks(tasks, "计划").length, 6);
  assertEqual(filterTasks(tasks, "").length, 6);
});

// ---------------------------------------------------------------------------
// 写回
// ---------------------------------------------------------------------------

test("applyPatchToLine：勾选保字节、编辑重组、设日期/优先级/删除", () => {
  const line = "  - [ ]  写周报   📅 2026-12-25 ⏫ #工作";
  // 只勾选：其余字节原样（含多余空格）
  assertEqual(applyPatchToLine(line, { done: true }), "  - [x]  写周报   📅 2026-12-25 ⏫ #工作");
  assertEqual(
    applyPatchToLine(line, { text: "写月报 #工作" }),
    "  - [ ]  写月报 #工作 ⏫ 📅 2026-12-25",
  );
  assertEqual(
    applyPatchToLine(line, { due: null }),
    "  - [ ]  写周报 #工作 ⏫",
  );
  assertEqual(
    applyPatchToLine("- [ ] 任务", { due: "2026-12-24", priority: "low" }),
    "- [ ] 任务 🔽 📅 2026-12-24",
  );
  assertEqual(
    applyPatchToLine("- [ ] 任务 #旧", { addTag: "新项目" }),
    "- [ ] 任务 #旧 #新项目",
  );
  assertEqual(applyPatchToLine(line, { delete: true }), null);
});

test("applyPatchToContent：只动目标行、CRLF 保留、冲突拒绝", () => {
  const content = "# 标题\r\n- [ ] 甲\r\n- [ ] 乙 📅 2026-12-24\r\n尾行\r\n";
  const tasks = parseNoteTasks({ path: "a.md", title: "a" }, content);
  const next = applyPatchToContent(content, tasks[1], { done: true });
  assertEqual(next, "# 标题\r\n- [ ] 甲\r\n- [x] 乙 📅 2026-12-24\r\n尾行\r\n");
  const deleted = applyPatchToContent(content, tasks[0], { delete: true });
  assertEqual(deleted, "# 标题\r\n- [ ] 乙 📅 2026-12-24\r\n尾行\r\n");
  // 外部改动同一行：冲突拒绝
  const changed = content.replace("- [ ] 乙", "- [ ] 乙（已改）");
  let conflict = false;
  try {
    applyPatchToContent(changed, tasks[1], { done: true });
  } catch (err) {
    conflict = err instanceof TaskConflictError;
  }
  assert(conflict, "外部改动应抛 TaskConflictError");
  // 行号漂移（上方插入新行）同样拒绝，不猜测重定位
  let drift = false;
  try {
    applyPatchToContent(`新行\n${content}`, tasks[1], { done: true });
  } catch (err) {
    drift = err instanceof TaskConflictError;
  }
  assert(drift, "行号漂移应拒绝");
});

test("appendTaskToContent：末尾追加与空笔记", () => {
  assertEqual(appendTaskToContent("# 收集箱\n", "买牛奶", null), "# 收集箱\n- [ ] 买牛奶\n");
  assertEqual(
    appendTaskToContent("正文", "交报告", "2026-12-25"),
    "正文\n- [ ] 交报告 📅 2026-12-25\n",
  );
  assertEqual(appendTaskToContent("", "第一条", null), "- [ ] 第一条\n");
});

// ---------------------------------------------------------------------------
// host 操作端到端
// ---------------------------------------------------------------------------

test("scanTasks + writeTaskPatch：聚合、勾选、设日期、删除写回", async () => {
  const { host, notes } = createFakeHost({
    notes: [
      fakeNote(
        "项目/计划.md",
        "# 计划\n- [ ] 今天任务 📅 2026-12-24\n- [ ] 无日期任务\n",
      ),
      fakeNote("收集箱.md", "- [x] 已完成\n", { due: "2026-12-24" }),
    ],
  });
  const tasks = await scanTasks(host);
  assertEqual(tasks.length, 3);
  const todayTask = tasks.find((t) => t.text === "今天任务")!;
  await writeTaskPatch(host, todayTask, { done: true });
  assert(
    notes.get("项目/计划.md")!.content.includes("- [x] 今天任务"),
    "勾选写回原行",
  );
  const rescanned = await scanTasks(host);
  const undated = rescanned.find((t) => t.text === "无日期任务")!;
  await writeTaskPatch(host, undated, { due: "2026-12-25", priority: "high" });
  assert(
    notes.get("项目/计划.md")!.content.includes("- [ ] 无日期任务 ⏫ 📅 2026-12-25"),
    "设日期/优先级写行内标记",
  );
  const done = (await scanTasks(host)).find((t) => t.text === "已完成")!;
  await writeTaskPatch(host, done, { delete: true });
  assertEqual(notes.get("收集箱.md")!.content, "");
});

test("writeTaskPatch：并发外部修改冲突拒绝且不覆盖", async () => {
  const { host, notes } = createFakeHost({
    notes: [fakeNote("a.md", "- [ ] 原任务\n")],
  });
  const [task] = await scanTasks(host);
  // 模拟外部编辑器改了同一行
  notes.get("a.md")!.content = "- [ ] 外部改过的任务\n";
  let conflict = false;
  try {
    await writeTaskPatch(host, task, { done: true });
  } catch (err) {
    conflict = (err as Error & { code?: string }).code === "conflict";
  }
  assert(conflict, "应报 conflict");
  assertEqual(notes.get("a.md")!.content, "- [ ] 外部改过的任务\n");
});

test("addTask + pickDefaultNote + normalizeSettings", async () => {
  const { host, notes } = createFakeHost({
    notes: [fakeNote("收集箱.md", "# 收集箱\n")],
  });
  assertEqual(pickDefaultNote([{ path: "收集箱.md" }], DEFAULT_SETTINGS), "收集箱.md");
  assertEqual(pickDefaultNote([], DEFAULT_SETTINGS), "收集箱.md");
  await addTask(host, "收集箱.md", "新任务", "2026-12-24");
  assertEqual(notes.get("收集箱.md")!.content, "# 收集箱\n- [ ] 新任务 📅 2026-12-24\n");
  await addTask(host, "项目/新笔记.md", "第一条", null);
  assert(notes.has("项目/新笔记.md"), "目标不存在时创建");
  assertEqual(normalizeSettings({ projectBy: "tag", upcomingDays: 999 }).upcomingDays, 7);
  assertEqual(normalizeSettings({ weekStart: 0 }).weekStart, 0);
});

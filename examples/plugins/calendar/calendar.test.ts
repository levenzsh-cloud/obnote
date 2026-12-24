/**
 * 日历插件单测：纯逻辑（calendar-core.ts）+ 注入假 host 的操作。
 *
 * 运行（仓库根目录，宿主自带 QuickJS + 转译器，无 Node 依赖）：
 *   cargo run -- plugin test examples/plugins/calendar/calendar.test.ts
 * 或用已安装的 obnote 二进制：
 *   obnote plugin test examples/plugins/calendar/calendar.test.ts
 *
 * 为什么不直接 import examples/mock-host/obnote-mock.ts：
 * - 宿主模块解析只认同目录扁平模块（相对 import 按 basename 在
 *   插件目录内找），跨目录 import 解析不到；
 * - 把 obnote-mock.ts 复制进插件目录会被当作插件源码转译并做静态
 *   权限扫描，它覆盖全部 Host 方法，扫描会要求 manifest 声明
 *   本插件并不需要的权限，插件将无法加载。
 * 所以这里按 mock-host 的形状（state / calls 记录、缺权限 reject
 * 且 error.code 为 permission_denied）内联一个只覆盖日历所用
 * 方法的最小假 host，注入 calendar-core 的操作函数断言。
 * 视图组件不渲染（hooks 不在测试运行时内），组件逻辑靠抽纯函数测。
 */
import type { CalendarHost, DataNoteLike } from "./calendar-core";
import {
  DEFAULT_SETTINGS,
  addDays,
  applyWrites,
  buildEntries,
  dailyNotePath,
  describeError,
  ensureDailyNote,
  entriesOnDate,
  loadAllNotes,
  loadSettings,
  normalizeSettings,
  optimisticEntry,
  parseDateFieldsInput,
  planDrop,
  toCalendarEntry,
  parseDateValue,
  setNoteDate,
  todayKey,
  weekdayOf,
} from "./calendar-core";

// ---------------------------------------------------------------------------
// 最小假 host（形状仿 mock-host：state 可断言、calls 记录、权限可拒）
// ---------------------------------------------------------------------------

interface FakeNote {
  path: string;
  title: string;
  properties: Record<string, unknown>;
  content?: string;
}

function createFakeHost(seed: {
  notes?: FakeNote[];
  storage?: Record<string, unknown>;
  denyWrite?: boolean;
}) {
  const notes = new Map<string, FakeNote>();
  for (const note of seed.notes ?? []) notes.set(note.path, { ...note });
  const storage = new Map<string, unknown>(Object.entries(seed.storage ?? {}));
  const state = {
    notes,
    storage,
    openedNotes: [] as string[],
    notices: [] as string[],
  };
  const calls: string[] = [];

  function denyIfNeeded(write: boolean): void {
    if (write && seed.denyWrite) {
      const err = new Error("未批准权限") as Error & { code?: string };
      err.code = "permission_denied";
      throw err;
    }
  }

  const host: CalendarHost = {
    data: {
      query: async (params) => {
        calls.push("data.query");
        const all = [...notes.values()].sort((a, b) => a.path.localeCompare(b.path));
        const limit = typeof params.limit === "number" ? params.limit : 100;
        const offset = typeof params.offset === "number" ? params.offset : 0;
        return {
          notes: all.slice(offset, offset + limit).map(
            (n): DataNoteLike => ({
              path: n.path,
              title: n.title,
              tags: [],
              properties: n.properties,
            }),
          ),
          total: all.length,
        };
      },
      setProperty: async (path, key, value) => {
        calls.push("data.setProperty");
        denyIfNeeded(true);
        const note = notes.get(path);
        if (!note) throw new Error(`笔记不存在：${path}`);
        if (value === null) delete note.properties[key];
        else note.properties[key] = value;
      },
    },
    vault: {
      listNotes: async () => {
        calls.push("vault.listNotes");
        return {
          notes: [...notes.values()].map((n) => ({ path: n.path, title: n.title })),
        };
      },
      createNote: async (path, content) => {
        calls.push("vault.createNote");
        denyIfNeeded(true);
        if (notes.has(path)) {
          const err = new Error(`笔记已存在：${path}`) as Error & { code?: string };
          err.code = "already_exists";
          throw err;
        }
        notes.set(path, {
          path,
          title: path.split("/").pop()!.replace(/\.md$/, ""),
          properties: {},
          content,
        });
      },
    },
    storage: {
      get: async (key) => (storage.has(key) ? storage.get(key) : null),
      set: async (key, value) => {
        storage.set(key, value);
      },
    },
    ui: {
      openNote: async (path) => {
        state.openedNotes.push(path);
      },
      notice: async (message) => {
        state.notices.push(message);
      },
    },
  };
  return { host, state, calls };
}

function note(
  path: string,
  properties: Record<string, unknown> = {},
  title?: string,
): DataNoteLike {
  return {
    path,
    title: title ?? path.split("/").pop()!.replace(/\.md$/, ""),
    tags: [],
    properties,
  };
}

// ---------------------------------------------------------------------------
// 日期解析与工具
// ---------------------------------------------------------------------------

test("parseDateValue：全天 / 带时间 / 空格分隔 / 斜杠 / 数组 / Date", () => {
  assertEqual(parseDateValue("2026-12-24"), { value: "2026-12-24", allDay: true });
  assertEqual(parseDateValue("2026-12-24T09:30"), {
    value: "2026-12-24T09:30",
    allDay: false,
  });
  assertEqual(parseDateValue("2026-12-24 09:30:00"), {
    value: "2026-12-24T09:30",
    allDay: false,
  });
  assertEqual(parseDateValue("2026/12/4"), { value: "2026-12-04", allDay: true });
  assertEqual(parseDateValue(["不是日期", "2026-12-25"]), {
    value: "2026-12-25",
    allDay: true,
  });
  assertEqual(parseDateValue(new Date(2026, 11, 24, 8, 5)), {
    value: "2026-12-24T08:05",
    allDay: false,
  });
});

test("parseDateValue：非法值返回 null（继续试下一个字段）", () => {
  assertEqual(parseDateValue("2026-02-30"), null, "不存在的日期应拒绝");
  assertEqual(parseDateValue("2026-13-01"), null);
  assertEqual(parseDateValue("明天"), null);
  assertEqual(parseDateValue(""), null);
  assertEqual(parseDateValue(null), null);
  assertEqual(parseDateValue(undefined), null);
  assertEqual(parseDateValue(true), null);
  assertEqual(parseDateValue("2026-12-24T25:00"), null, "非法小时应拒绝");
});

test("addDays / weekdayOf / todayKey：本地时区构造，不走 UTC", () => {
  assertEqual(addDays("2026-12-24", 1), "2026-12-25");
  assertEqual(addDays("2026-12-31", 1), "2027-01-01");
  assertEqual(addDays("2026-03-01", -1), "2026-02-28");
  assertEqual(addDays("2028-02-28", 1), "2028-02-29", "闰年");
  assertEqual(weekdayOf("2026-12-24"), 4, "2026-12-24 是周四");
  assertEqual(weekdayOf("2026-12-25"), 5, "2026-12-25 是周五");
  assertEqual(todayKey(new Date(2026, 11, 24, 23, 59)), "2026-12-24");
});

// ---------------------------------------------------------------------------
// 设置
// ---------------------------------------------------------------------------

test("设置归一化：默认、逗号输入、storage 分键读取", async () => {
  assertEqual(normalizeSettings({}), DEFAULT_SETTINGS);
  assertEqual(parseDateFieldsInput("due, date，deadline due"), [
    "due",
    "date",
    "deadline",
  ]);
  assertEqual(
    normalizeSettings({ dateFields: [], weekStart: 0, dailyFolder: "/日记/", showDaily: false }),
    { dateFields: ["due", "date"], weekStart: 0, dailyFolder: "日记", showDaily: false },
    "空字段列表回退默认、文件夹去斜杠",
  );
  const fake = createFakeHost({
    storage: { dateFields: ["deadline"], weekStart: 0, dailyFolder: "", showDaily: true },
  });
  assertEqual(await loadSettings(fake.host), {
    dateFields: ["deadline"],
    weekStart: 0,
    dailyFolder: "",
    showDaily: true,
  });
});

// ---------------------------------------------------------------------------
// 条目构建
// ---------------------------------------------------------------------------

test("buildEntries：字段顺序、跨天 end、颜色覆盖、非法日期跳过", () => {
  const entries = buildEntries(
    [
      note("项目/甲.md", { due: "2026-12-27", date: "2026-12-20", end: "2026-12-29" }),
      note("项目/乙.md", { date: "2026-12-24T14:00", color: "#ff8800" }),
      note("项目/丙.md", { due: "待定" }),
      note("项目/丁.md", { due: "2026-12-24", dueEnd: "2026-12-23" }),
    ],
    DEFAULT_SETTINGS,
  );
  assertEqual(entries.length, 3, "丙的 due 不可解析应跳过");
  const jia = entries.find((e) => e.path === "项目/甲.md")!;
  assertEqual(jia.start, "2026-12-27", "due 优先于 date");
  assertEqual(jia.end, "2026-12-29");
  assertEqual(jia.field, "due");
  assertEqual(jia.allDay, true);
  const yi = entries.find((e) => e.path === "项目/乙.md")!;
  assertEqual(yi.start, "2026-12-24T14:00");
  assertEqual(yi.allDay, false);
  assertEqual(yi.color, "#ff8800", "properties.color 覆盖默认色");
  const ding = entries.find((e) => e.path === "项目/丁.md")!;
  assertEqual(ding.end, undefined, "结束早于开始时忽略 end");
  assertEqual(entriesOnDate(entries, "2026-12-28").map((e) => e.title), ["甲"],
    "跨天条目在区间内每一天都出现");
});

test("buildEntries：每日笔记识别、文件夹过滤、同日去重、开关", () => {
  const notes = [
    note("日记/2026-12-24.md", { due: "2026-12-24" }),
    note("日记/2026-12-25.md", {}, "圣诞计划"),
    note("别处/2026-12-24.md"),
    note("日记/随手记.md"),
  ];
  const entries = buildEntries(notes, DEFAULT_SETTINGS);
  assertEqual(entries.length, 2, "别处同名日期文件不算每日笔记、随手记无日期");
  assertEqual(entries[0].kind, "daily");
  assertEqual(entries[0].title, "每日笔记", "标题就是日期时显示每日笔记");
  assertEqual(entries[1].title, "圣诞计划", "有真实标题时用标题");

  const anyFolder = buildEntries(notes, { ...DEFAULT_SETTINGS, dailyFolder: "" });
  assertEqual(anyFolder.length, 3, "dailyFolder 为空 = 任意文件夹识别");

  const hidden = buildEntries(notes, { ...DEFAULT_SETTINGS, showDaily: false });
  assertEqual(hidden.length, 1, "关掉 showDaily 后只剩属性条目");
  assertEqual(hidden[0].kind, "property");
});

// ---------------------------------------------------------------------------
// 注入 host 的操作
// ---------------------------------------------------------------------------

test("loadAllNotes：按 total 分页拉满（单页上限 1000）", async () => {
  const many: FakeNote[] = [];
  for (let i = 0; i < 1005; i++) {
    many.push({ path: `笔记/${i}.md`, title: `${i}`, properties: {} });
  }
  const fake = createFakeHost({ notes: many });
  const all = await loadAllNotes(fake.host);
  assertEqual(all.length, 1005);
  assertEqual(fake.calls.filter((c) => c === "data.query").length, 2, "应拉两页");
});

test("ensureDailyNote：不存在先建后开、已存在只开", async () => {
  const fake = createFakeHost({ notes: [] });
  const first = await ensureDailyNote(fake.host, DEFAULT_SETTINGS, "2026-12-24");
  assertEqual(first, { path: "日记/2026-12-24.md", created: true });
  assertEqual(fake.state.openedNotes, ["日记/2026-12-24.md"]);
  assert(
    (fake.state.notes.get("日记/2026-12-24.md")!.content ?? "").includes("# 2026-12-24"),
    "新建内容应含日期标题",
  );
  const second = await ensureDailyNote(fake.host, DEFAULT_SETTINGS, "2026-12-24");
  assertEqual(second.created, false);
  assertEqual(fake.calls.filter((c) => c === "vault.createNote").length, 1);
  assertEqual(dailyNotePath({ ...DEFAULT_SETTINGS, dailyFolder: "" }, "2026-12-24"),
    "2026-12-24.md", "文件夹为空时落在根目录");
});

test("setNoteDate 写回属性；缺权限时中文提示含 permission_denied 分支", async () => {
  const fake = createFakeHost({
    notes: [{ path: "项目/甲.md", title: "甲", properties: { due: "2026-12-20" } }],
  });
  await setNoteDate(fake.host, "项目/甲.md", "due", "2026-12-24");
  assertEqual(fake.state.notes.get("项目/甲.md")!.properties.due, "2026-12-24");

  const denied = createFakeHost({
    notes: [{ path: "项目/甲.md", title: "甲", properties: {} }],
    denyWrite: true,
  });
  let caught: unknown = null;
  try {
    await setNoteDate(denied.host, "项目/甲.md", "due", "2026-12-24");
  } catch (err) {
    caught = err;
  }
  assert(caught !== null, "缺权限应 reject");
  assert(describeError(caught, "设日期").includes("没有相应权限"), "应给权限专门文案");
  assertEqual(
    denied.state.notes.get("项目/甲.md")!.properties.due,
    undefined,
    "被拒的写不应落状态",
  );
});

// ---------------------------------------------------------------------------
// 拖拽改期：写回计划 / 乐观更新 / 撤销 / 每日笔记不可拖
// ---------------------------------------------------------------------------

test("planDrop：跨天条目整体平移写 start+end，撤销恢复", async () => {
  const entries = buildEntries(
    [note("项目/验收.md", { due: "2026-12-24", end: "2026-12-26" })],
    DEFAULT_SETTINGS,
  );
  const entry = entries[0];
  assertEqual(entry.endField, "end");
  const info = {
    entryId: entry.id,
    from: { start: "2026-12-24", end: "2026-12-26", allDay: true, hadEnd: true },
    to: { start: "2026-12-28", end: "2026-12-30", allDay: true },
  };
  const plan = planDrop(entry, info);
  assert(plan !== null, "属性条目应可拖");
  assertEqual(plan.writes, [
    { field: "due", value: "2026-12-28" },
    { field: "end", value: "2026-12-30" },
  ]);
  const { host, state } = createFakeHost({
    notes: [{ path: "项目/验收.md", title: "验收", properties: { due: "2026-12-24", end: "2026-12-26" } }],
  });
  await applyWrites(host, plan.path, plan.writes);
  assertEqual(state.notes.get("项目/验收.md")!.properties, {
    due: "2026-12-28",
    end: "2026-12-30",
  });
  await applyWrites(host, plan.path, plan.undoWrites);
  assertEqual(state.notes.get("项目/验收.md")!.properties, {
    due: "2026-12-24",
    end: "2026-12-26",
  });
  // 乐观 UI 与宿主条目形状
  const moved = optimisticEntry(entry, info);
  assertEqual(moved.start, "2026-12-28");
  assertEqual(moved.end, "2026-12-30");
  assertEqual(toCalendarEntry(entry).draggable, true);
});

test("planDrop：全天拖到小时轴新建 end，撤销删除它；每日笔记不可拖", async () => {
  const entries = buildEntries(
    [
      note("任务.md", { date: "2026-12-24" }),
      note("日记/2026-12-24.md", {}),
    ],
    DEFAULT_SETTINGS,
  );
  const task = entries.find((e) => e.kind === "property")!;
  const daily = entries.find((e) => e.kind === "daily")!;
  assertEqual(toCalendarEntry(daily).draggable, false);
  const info = {
    entryId: task.id,
    from: { start: "2026-12-24", end: "2026-12-24", allDay: true, hadEnd: false },
    to: { start: "2026-12-25T14:00", end: "2026-12-25T15:00", allDay: false },
  };
  const plan = planDrop(task, info)!;
  assertEqual(plan.writes, [
    { field: "date", value: "2026-12-25T14:00" },
    { field: "end", value: "2026-12-25T15:00" },
  ]);
  assertEqual(plan.undoWrites, [
    { field: "date", value: "2026-12-24" },
    { field: "end", value: null },
  ]);
  assertEqual(planDrop(daily, { ...info, entryId: daily.id }), null);
});

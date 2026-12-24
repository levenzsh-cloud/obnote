/**
 * 任务（tasks）插件核心逻辑：任务行解析、分组/排序/过滤、
 * 行级写回（勾选/编辑/设日期/优先级/删除）与注入式 host 操作。
 *
 * 本文件不引用全局 obnote、不渲染组件，纯函数与注入式操作可被
 * tasks.test.ts 直接单测；main.tsx 负责把真实 obnote 传进来。
 *
 * 数据约定（行内标记与 Properties 都支持，行内优先）：
 * - 任务行：`- [ ] 文本` / `- [x] 文本`（任意缩进，- / * / + 均可）
 * - 到期：行内 `📅 2026-12-24`，或笔记 Properties 的 `due`
 * - 优先级：行内 `⏫` 高 / `🔼` 中 / `🔽` 低，
 *   或 Properties 的 `priority`（high/medium/low/高/中/低）
 * - 标签：行内 `#标签` 与 Properties 的 `tags` 合并
 * - 项目：默认取所在文件夹，可在设置里改按第一个标签分组
 *
 * 写回铁律：只替换目标行，其余内容逐字节保留；写前比对原行
 * 内容（行号 + 原文），外部已改动则抛 conflict 错误拒绝覆盖，
 * 由调用方提示刷新。只改勾选状态时连目标行其余部分也不动。
 */

// ---------------------------------------------------------------------------
// 类型
// ---------------------------------------------------------------------------

export type Priority = "high" | "medium" | "low";
export type Bucket = "overdue" | "today" | "upcoming" | "later" | "nodate" | "done";
export type TaskView = "today" | "upcoming" | "all" | "done" | "projects";

export interface TaskItem {
  /** 稳定身份：path + 出现序号 + 归一化原行（勾选状态不计）。 */
  id: string;
  path: string;
  noteTitle: string;
  folder: string;
  /** 0 基行号（写回定位，与 rawLine 一起做冲突比对）。 */
  line: number;
  /** 原行全文（不含行尾 \r）。 */
  rawLine: string;
  /** 展示文本：已剥离 📅/优先级标记，保留 #标签。 */
  text: string;
  done: boolean;
  due: string | null;
  /** due 来自行内标记还是笔记 Properties（写回时决定改哪处）。 */
  dueSource: "line" | "property" | null;
  priority: Priority | null;
  tags: string[];
  occurrence: number;
}

export interface TaskPatch {
  done?: boolean;
  text?: string;
  due?: string | null;
  priority?: Priority | null;
  /** 追加标签（拖到标签项目分组时用），已存在则忽略。 */
  addTag?: string;
  delete?: boolean;
}

export interface TasksSettings {
  /** 快速新建的默认目标笔记（空 = 自动选收集箱/第一篇）。 */
  defaultNote: string;
  /** 项目分组依据：文件夹或第一个标签。 */
  projectBy: "folder" | "tag";
  /** 0 = 周日起，1 = 周一起（DatePicker 用）。 */
  weekStart: 0 | 1;
  /** 「全部」视图是否显示已完成分组。 */
  showCompleted: boolean;
  /** 「即将到期」窗口天数（含今天之后）。 */
  upcomingDays: number;
}

export const DEFAULT_SETTINGS: TasksSettings = {
  defaultNote: "",
  projectBy: "folder",
  weekStart: 1,
  showCompleted: true,
  upcomingDays: 7,
};

/** 本插件用到的 Host API 子集（结构类型，形状同 obnote.d.ts）。 */
export interface TasksHost {
  vault: {
    listNotes(): Promise<{ notes: { path: string; title: string; tags: string[] }[] }>;
    readNote(path: string): Promise<{ path: string; content: string }>;
    updateNote(path: string, content: string): Promise<void>;
    createNote(path: string, content: string): Promise<void>;
  };
  data: {
    query(params: Record<string, unknown>): Promise<{
      notes: {
        path: string;
        title: string;
        tags: string[];
        properties: Record<string, unknown>;
      }[];
      total: number;
    }>;
  };
  storage: {
    get(key: string): Promise<unknown>;
    set(key: string, value: unknown): Promise<void>;
  };
  ui: {
    openNote(path: string): Promise<void>;
    notice(message: string): Promise<void>;
  };
  editor: {
    getActiveNote(): Promise<{ path: string; title: string } | null>;
  };
  log(message: string): void;
}

// ---------------------------------------------------------------------------
// 日期工具（本地时区，手动拼接不用 toISOString）
// ---------------------------------------------------------------------------

function pad2(n: number): string {
  return n < 10 ? `0${n}` : String(n);
}

export function dateKeyOf(date: Date): string {
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())}`;
}

export function todayKey(now: Date = new Date()): string {
  return dateKeyOf(now);
}

const DATE_KEY_RE = /^(\d{4})-(\d{2})-(\d{2})$/;

export function isDateKey(key: string): boolean {
  const m = DATE_KEY_RE.exec(key.trim());
  if (!m) return false;
  const d = new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]));
  return (
    d.getFullYear() === Number(m[1]) &&
    d.getMonth() === Number(m[2]) - 1 &&
    d.getDate() === Number(m[3])
  );
}

export function addDays(key: string, days: number): string {
  const m = DATE_KEY_RE.exec(key);
  if (!m) return key;
  const d = new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]));
  d.setDate(d.getDate() + days);
  return dateKeyOf(d);
}

/** a - b 的天数（同为日期键时精确；非法键返回 0）。 */
export function diffDays(a: string, b: string): number {
  if (!isDateKey(a) || !isDateKey(b)) return 0;
  const toUtc = (key: string) => {
    const m = DATE_KEY_RE.exec(key) as RegExpExecArray;
    return Date.UTC(Number(m[1]), Number(m[2]) - 1, Number(m[3]));
  };
  return Math.round((toUtc(a) - toUtc(b)) / 86400000);
}

// ---------------------------------------------------------------------------
// 任务行解析
// ---------------------------------------------------------------------------

const TASK_LINE = /^(\s*[-*+] \[)([ xX])(\]\s+)(.*)$/;
const DUE_MARKER = /📅\s*(\d{4}-\d{2}-\d{2})/;
const PRIORITY_MARKERS: { marker: string; priority: Priority }[] = [
  { marker: "🔺", priority: "high" },
  { marker: "⏫", priority: "high" },
  { marker: "🔼", priority: "medium" },
  { marker: "🔽", priority: "low" },
];
const TAG_RE = /(?:^|\s)#([\p{L}\p{N}_][\p{L}\p{N}_/-]*)/gu;

export const PRIORITY_MARKER: Record<Priority, string> = {
  high: "⏫",
  medium: "🔼",
  low: "🔽",
};

export interface ParsedTaskLine {
  done: boolean;
  /** 展示文本（剥离日期/优先级标记，保留标签）。 */
  text: string;
  due: string | null;
  priority: Priority | null;
  tags: string[];
}

/** 解析一行任务；不是任务行或文本为空返回 null。 */
export function parseTaskLine(line: string): ParsedTaskLine | null {
  const m = TASK_LINE.exec(line.replace(/\r$/, ""));
  if (!m) return null;
  const body = m[4];
  let due: string | null = null;
  const dueMatch = DUE_MARKER.exec(body);
  if (dueMatch && isDateKey(dueMatch[1])) due = dueMatch[1];
  let priority: Priority | null = null;
  for (const entry of PRIORITY_MARKERS) {
    if (body.includes(entry.marker)) {
      priority = entry.priority;
      break;
    }
  }
  const tags: string[] = [];
  for (const tagMatch of body.matchAll(TAG_RE)) {
    if (!tags.includes(tagMatch[1])) tags.push(tagMatch[1]);
  }
  let text = body.replace(DUE_MARKER, " ");
  for (const entry of PRIORITY_MARKERS) {
    text = text.split(entry.marker).join(" ");
  }
  text = text.replace(/\s+/g, " ").trim();
  if (!text) return null;
  return { done: m[2].toLowerCase() === "x", text, due, priority, tags };
}

/** Properties 的 due 值归一化（字符串日期/带时间取日期部分）。 */
export function propertyDue(properties: Record<string, unknown>): string | null {
  const raw = properties["due"];
  const value = Array.isArray(raw) ? raw[0] : raw;
  if (typeof value !== "string") return null;
  const key = value.trim().slice(0, 10);
  return isDateKey(key) ? key : null;
}

/** Properties 的 priority 值归一化。 */
export function propertyPriority(
  properties: Record<string, unknown>,
): Priority | null {
  const raw = properties["priority"];
  if (typeof raw === "number") {
    return raw <= 1 ? "high" : raw === 2 ? "medium" : "low";
  }
  if (typeof raw !== "string") return null;
  const text = raw.trim().toLowerCase();
  if (["high", "高", "⏫", "🔺", "p0", "p1"].includes(text)) return "high";
  if (["medium", "mid", "中", "🔼", "p2"].includes(text)) return "medium";
  if (["low", "低", "🔽", "p3"].includes(text)) return "low";
  return null;
}

export function folderOf(path: string): string {
  const idx = path.lastIndexOf("/");
  return idx < 0 ? "" : path.slice(0, idx);
}

/** 归一化身份行：勾选框统一成 [ ]，勾选/取消不改变身份。 */
function identityLine(rawLine: string): string {
  return rawLine.replace(/^(\s*[-*+] \[)[ xX](\])/, "$1 $2");
}

/** 解析一篇笔记的全部任务（合并 Properties 兜底）。 */
export function parseNoteTasks(
  note: { path: string; title: string; tags?: string[] },
  content: string,
  properties: Record<string, unknown> = {},
): TaskItem[] {
  const tasks: TaskItem[] = [];
  const seen = new Map<string, number>();
  const propDue = propertyDue(properties);
  const propPriority = propertyPriority(properties);
  const propTags: string[] = Array.isArray(properties["tags"])
    ? properties["tags"].filter((t): t is string => typeof t === "string")
    : (note.tags ?? []);
  const lines = content.split("\n");
  for (let i = 0; i < lines.length; i++) {
    const rawLine = lines[i].replace(/\r$/, "");
    const parsed = parseTaskLine(rawLine);
    if (!parsed) continue;
    const identity = identityLine(rawLine);
    const occurrence = seen.get(identity) ?? 0;
    seen.set(identity, occurrence + 1);
    const tags = [...parsed.tags];
    for (const tag of propTags) {
      const clean = tag.replace(/^#/, "");
      if (clean && !tags.includes(clean)) tags.push(clean);
    }
    tasks.push({
      id: `${note.path}#${occurrence}#${identity}`,
      path: note.path,
      noteTitle: note.title,
      folder: folderOf(note.path),
      line: i,
      rawLine,
      text: parsed.text,
      done: parsed.done,
      due: parsed.due ?? propDue,
      dueSource: parsed.due ? "line" : propDue ? "property" : null,
      priority: parsed.priority ?? propPriority,
      tags,
      occurrence,
    });
  }
  return tasks;
}

// ---------------------------------------------------------------------------
// 分组 / 排序 / 过滤
// ---------------------------------------------------------------------------

export function bucketOf(task: TaskItem, today: string, upcomingDays: number): Bucket {
  if (task.done) return "done";
  if (!task.due) return "nodate";
  const diff = diffDays(task.due, today);
  if (diff < 0) return "overdue";
  if (diff === 0) return "today";
  if (diff <= upcomingDays) return "upcoming";
  return "later";
}

const PRIORITY_RANK: Record<Priority, number> = { high: 0, medium: 1, low: 2 };

/** 组内排序：手动顺序（拖拽）优先，其次到期、优先级、来源位置。 */
export function sortTasks(tasks: TaskItem[], manualOrder: string[] = []): TaskItem[] {
  const manual = new Map(manualOrder.map((id, i) => [id, i]));
  return [...tasks].sort((a, b) => {
    const ma = manual.get(a.id);
    const mb = manual.get(b.id);
    if (ma !== undefined && mb !== undefined && ma !== mb) return ma - mb;
    if (ma !== undefined && mb === undefined) return -1;
    if (ma === undefined && mb !== undefined) return 1;
    const dueA = a.due ?? "9999-12-31";
    const dueB = b.due ?? "9999-12-31";
    if (dueA !== dueB) return dueA < dueB ? -1 : 1;
    const pa = a.priority ? PRIORITY_RANK[a.priority] : 3;
    const pb = b.priority ? PRIORITY_RANK[b.priority] : 3;
    if (pa !== pb) return pa - pb;
    if (a.path !== b.path) return a.path < b.path ? -1 : 1;
    return a.line - b.line;
  });
}

export interface TaskGroup {
  key: string;
  tasks: TaskItem[];
}

const BUCKET_ORDER: Bucket[] = ["overdue", "today", "upcoming", "later", "nodate", "done"];

/**
 * 按视图分组。today = 逾期+今天；upcoming = 逾期+今天+窗口内；
 * all = 全部按桶（可隐藏已完成）；done = 已完成；
 * projects = 按文件夹/标签分组（组内未完成在前）。
 */
export function groupTasks(
  tasks: TaskItem[],
  view: TaskView,
  today: string,
  settings: TasksSettings,
  manualOrder: string[] = [],
): TaskGroup[] {
  if (view === "projects") {
    const byProject = new Map<string, TaskItem[]>();
    for (const task of tasks) {
      const firstTag = task.tags[0] ?? "";
      const project = settings.projectBy === "tag" ? firstTag : task.folder;
      const list = byProject.get(project) ?? [];
      list.push(task);
      byProject.set(project, list);
    }
    return [...byProject.entries()]
      .sort((a, b) => {
        if (a[0] === "" && b[0] !== "") return 1;
        if (b[0] === "" && a[0] !== "") return -1;
        return a[0] < b[0] ? -1 : 1;
      })
      .map(([key, list]) => ({
        key: `project:${key}`,
        tasks: sortTasks(list, manualOrder).sort(
          (a, b) => Number(a.done) - Number(b.done),
        ),
      }))
      .filter((group) => group.tasks.length > 0);
  }
  const wanted: Bucket[] =
    view === "today"
      ? ["overdue", "today"]
      : view === "upcoming"
        ? ["overdue", "today", "upcoming"]
        : view === "done"
          ? ["done"]
          : BUCKET_ORDER.filter(
              (bucket) => settings.showCompleted || bucket !== "done",
            );
  return wanted
    .map((bucket) => ({
      key: bucket,
      tasks: sortTasks(
        tasks.filter(
          (task) => bucketOf(task, today, settings.upcomingDays) === bucket,
        ),
        manualOrder,
      ),
    }))
    .filter((group) => group.tasks.length > 0);
}

/** 各视图计数（标签页徽标）。 */
export function viewCounts(
  tasks: TaskItem[],
  today: string,
  settings: TasksSettings,
): Record<TaskView, number> {
  const counts: Record<TaskView, number> = {
    today: 0,
    upcoming: 0,
    all: tasks.length,
    done: 0,
    projects: tasks.filter((t) => !t.done).length,
  };
  for (const task of tasks) {
    const bucket = bucketOf(task, today, settings.upcomingDays);
    if (bucket === "overdue" || bucket === "today") {
      counts.today += 1;
      counts.upcoming += 1;
    } else if (bucket === "upcoming") {
      counts.upcoming += 1;
    } else if (bucket === "done") {
      counts.done += 1;
    }
  }
  return counts;
}

export function filterTasks(tasks: TaskItem[], query: string): TaskItem[] {
  const keyword = query.trim().toLowerCase();
  if (!keyword) return tasks;
  return tasks.filter(
    (task) =>
      task.text.toLowerCase().includes(keyword) ||
      task.noteTitle.toLowerCase().includes(keyword) ||
      task.path.toLowerCase().includes(keyword) ||
      task.tags.some((tag) => tag.toLowerCase().includes(keyword)),
  );
}

/** 拖拽排序：把 dragged 移到 target 之前，返回新顺序 id 列表。 */
export function moveInOrder(ids: string[], draggedId: string, targetId: string): string[] {
  const without = ids.filter((id) => id !== draggedId);
  const at = without.indexOf(targetId);
  if (at < 0) return [...without, draggedId];
  without.splice(at, 0, draggedId);
  return without;
}

// ---------------------------------------------------------------------------
// 行级写回（纯函数；冲突抛错，绝不覆盖外部改动）
// ---------------------------------------------------------------------------

export class TaskConflictError extends Error {
  code = "conflict";
  constructor(path: string) {
    super(`「${path}」中的任务行已被外部修改，已拒绝覆盖，请刷新后重试`);
    this.name = "TaskConflictError";
  }
}

/**
 * 把 patch 应用到一行任务，返回新行（delete 返回 null）。
 * 只改 done 时其余字节原样；改 text/due/priority/addTag 时
 * 重组为「文本 ⏫ 📅 日期」规范形（标签留在文本里）。
 */
export function applyPatchToLine(rawLine: string, patch: TaskPatch): string | null {
  if (patch.delete) return null;
  const m = TASK_LINE.exec(rawLine);
  if (!m) throw new Error(`不是任务行：${rawLine}`);
  const parsed = parseTaskLine(rawLine);
  if (!parsed) throw new Error(`任务行文本为空：${rawLine}`);
  const done = patch.done ?? parsed.done;
  const check = done ? "x" : " ";
  const touchesBody =
    patch.text !== undefined ||
    patch.due !== undefined ||
    patch.priority !== undefined ||
    patch.addTag !== undefined;
  if (!touchesBody) {
    return `${m[1]}${check}${m[3]}${m[4]}`;
  }
  let text = (patch.text ?? parsed.text).replace(/\s+/g, " ").trim();
  if (!text) throw new Error("任务文本不能为空");
  if (patch.addTag) {
    const tag = patch.addTag.replace(/^#/, "");
    if (tag && !parsed.tags.includes(tag) && !text.includes(`#${tag}`)) {
      text = `${text} #${tag}`;
    }
  }
  const priority = patch.priority !== undefined ? patch.priority : parsed.priority;
  const due = patch.due !== undefined ? patch.due : parsed.due;
  const suffix = [
    priority ? PRIORITY_MARKER[priority] : "",
    due ? `📅 ${due}` : "",
  ]
    .filter(Boolean)
    .join(" ");
  return `${m[1]}${check}${m[3]}${text}${suffix ? ` ${suffix}` : ""}`;
}

/**
 * 把 patch 应用到整篇内容：先比对目标行原文（冲突拒绝），
 * 只替换/删除该行，其余内容逐字节保留（含 CRLF 行尾）。
 */
export function applyPatchToContent(
  content: string,
  task: { path: string; line: number; rawLine: string },
  patch: TaskPatch,
): string {
  const lines = content.split("\n");
  const current = lines[task.line];
  if (current === undefined || current.replace(/\r$/, "") !== task.rawLine) {
    throw new TaskConflictError(task.path);
  }
  const crlf = current.endsWith("\r");
  const next = applyPatchToLine(task.rawLine, patch);
  if (next === null) {
    lines.splice(task.line, 1);
  } else {
    lines[task.line] = next + (crlf ? "\r" : "");
  }
  return lines.join("\n");
}

/** 快速新建：把任务行追加到笔记末尾（保证恰好一个换行分隔）。 */
export function appendTaskToContent(
  content: string,
  text: string,
  due: string | null,
): string {
  const clean = text.replace(/\s+/g, " ").trim();
  if (!clean) throw new Error("任务文本不能为空");
  const line = `- [ ] ${clean}${due ? ` 📅 ${due}` : ""}`;
  if (content === "") return `${line}\n`;
  return content.endsWith("\n") ? `${content}${line}\n` : `${content}\n${line}\n`;
}

// ---------------------------------------------------------------------------
// 设置
// ---------------------------------------------------------------------------

export function normalizeSettings(raw: {
  defaultNote?: unknown;
  projectBy?: unknown;
  weekStart?: unknown;
  showCompleted?: unknown;
  upcomingDays?: unknown;
}): TasksSettings {
  const days = Number(raw.upcomingDays);
  return {
    defaultNote:
      typeof raw.defaultNote === "string" ? raw.defaultNote.trim() : "",
    projectBy: raw.projectBy === "tag" ? "tag" : "folder",
    weekStart: raw.weekStart === 0 || raw.weekStart === "0" ? 0 : 1,
    showCompleted: raw.showCompleted !== false,
    upcomingDays:
      Number.isFinite(days) && days >= 1 && days <= 60
        ? Math.round(days)
        : DEFAULT_SETTINGS.upcomingDays,
  };
}

export async function loadSettings(host: TasksHost): Promise<TasksSettings> {
  const [defaultNote, projectBy, weekStart, showCompleted, upcomingDays] =
    await Promise.all([
      host.storage.get("defaultNote"),
      host.storage.get("projectBy"),
      host.storage.get("weekStart"),
      host.storage.get("showCompleted"),
      host.storage.get("upcomingDays"),
    ]);
  return normalizeSettings({
    defaultNote,
    projectBy,
    weekStart,
    showCompleted,
    upcomingDays,
  });
}

export async function loadManualOrder(host: TasksHost): Promise<string[]> {
  const raw = await host.storage.get("manualOrder");
  if (!Array.isArray(raw)) return [];
  const ids: string[] = raw.filter((id): id is string => typeof id === "string");
  return ids.slice(0, 2000);
}

// ---------------------------------------------------------------------------
// 注入式 host 操作
// ---------------------------------------------------------------------------

/** 扫描全 Vault 任务：data.query 取 Properties，分批读正文。 */
export async function scanTasks(host: TasksHost): Promise<TaskItem[]> {
  const PAGE = 1000;
  const notes: {
    path: string;
    title: string;
    tags: string[];
    properties: Record<string, unknown>;
  }[] = [];
  for (let page = 0; page < 50; page++) {
    const result = await host.data.query({
      limit: PAGE,
      offset: page * PAGE,
      sort: "path",
    });
    notes.push(...result.notes);
    if (result.notes.length === 0 || notes.length >= result.total) break;
  }
  const all: TaskItem[] = [];
  const BATCH = 8;
  for (let i = 0; i < notes.length; i += BATCH) {
    const batch = notes.slice(i, i + BATCH);
    const contents = await Promise.all(
      batch.map(async (note) => {
        try {
          const { content } = await host.vault.readNote(note.path);
          return parseNoteTasks(note, content, note.properties);
        } catch (err) {
          host.log(
            `任务：读取 ${note.path} 失败：${(err as Error).message}`,
          );
          return [];
        }
      }),
    );
    for (const tasks of contents) all.push(...tasks);
  }
  return all;
}

/**
 * 写回一条任务 patch：重读笔记、比对原行、行级替换。
 * due 来自 Properties 且 patch 改 due 时，行内标记会写进任务行
 * 并覆盖 Properties 兜底（不改 frontmatter，避免动整篇属性）。
 */
export async function writeTaskPatch(
  host: TasksHost,
  task: TaskItem,
  patch: TaskPatch,
): Promise<void> {
  const { content } = await host.vault.readNote(task.path);
  const next = applyPatchToContent(content, task, patch);
  if (next !== content) {
    await host.vault.updateNote(task.path, next);
  }
}

/** 快速新建任务到目标笔记（不存在则创建）。 */
export async function addTask(
  host: TasksHost,
  path: string,
  text: string,
  due: string | null,
): Promise<void> {
  let content: string | null = null;
  try {
    content = (await host.vault.readNote(path)).content;
  } catch (err) {
    content = null;
  }
  if (content === null) {
    const title = path.split("/").pop()?.replace(/\.md$/i, "") ?? "任务";
    await host.vault.createNote(
      path,
      appendTaskToContent(`# ${title}\n`, text, due),
    );
    return;
  }
  await host.vault.updateNote(path, appendTaskToContent(content, text, due));
}

/** 快速新建目标笔记的自动选择：设置 > 收集箱 > 第一篇。 */
export function pickDefaultNote(
  notes: { path: string }[],
  settings: TasksSettings,
): string {
  if (settings.defaultNote) return settings.defaultNote;
  const inbox = notes.find((note) => note.path === "收集箱.md");
  if (inbox) return inbox.path;
  return notes[0]?.path ?? "收集箱.md";
}

export function describeError(err: unknown, action: string): string {
  const e = err as Error & { code?: string };
  if (e && e.code === "permission_denied") {
    return `${action}失败：没有相应权限，请在插件设置里批准 vault:read / vault:write。`;
  }
  if (e && e.code === "conflict") {
    return e.message;
  }
  const message = e && e.message ? e.message : String(err);
  return `${action}失败：${message}`;
}

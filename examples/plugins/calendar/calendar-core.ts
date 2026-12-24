/**
 * 日历（calendar）插件核心逻辑：日期工具、设置归一化、条目构建，
 * 以及接收注入 host 的异步操作（拉数据 / 建每日笔记 / 写日期）。
 *
 * 本文件不引用全局 obnote、不渲染组件，纯函数与注入式操作可被
 * calendar.test.ts 直接单测；main.tsx 负责把真实 obnote 传进来。
 *
 * 日期约定（与宿主 Calendar 组件接口一致）：
 * - 日期键 "YYYY-MM-DD"，带时间 "YYYY-MM-DDTHH:mm"，均为本地墙钟，
 *   无时区后缀按本地时间理解。
 * - 构造 Date 一律用 new Date(y, m - 1, d)（本地时区），格式化手动
 *   拼接，绝不用 toISOString（UTC 偏移会让日期差一天）。
 */

// ---------------------------------------------------------------------------
// 类型
// ---------------------------------------------------------------------------

export type CalendarViewKind = "month" | "week" | "day";

/** 宿主 Calendar 组件的条目形状（接口已定，勿改字段名）。 */
export interface CalendarEntry {
  id: string;
  title: string;
  /** "YYYY-MM-DD" 或 "YYYY-MM-DDTHH:mm"（本地墙钟）。 */
  start: string;
  end?: string;
  color?: string;
  allDay?: boolean;
  /** false = 不可拖拽改期（每日笔记）。 */
  draggable?: boolean;
}

/** 插件内部条目：在宿主条目上多带来源信息，供列表与写回使用。 */
export interface PluginEntry extends CalendarEntry {
  /** 来源笔记路径（点条目 / 打开 / 设日期都靠它）。 */
  path: string;
  kind: "property" | "daily";
  /** kind=property 时命中的日期字段名（如 due）。 */
  field?: string;
  /** 命中的跨天结束字段名（end / dueEnd）。 */
  endField?: string;
}

/** data.query 返回的笔记行（只取本插件用到的字段）。 */
export interface DataNoteLike {
  path: string;
  title: string;
  tags: string[];
  properties: Record<string, unknown>;
}

export interface CalendarSettings {
  /** 按顺序取第一个可解析日期的 frontmatter 字段名。 */
  dateFields: string[];
  /** 0 = 周日起，1 = 周一起。 */
  weekStart: 0 | 1;
  /** 每日笔记文件夹；空字符串 = 任意文件夹都识别、新建落在根目录。 */
  dailyFolder: string;
  /** 是否把每日笔记显示为条目。 */
  showDaily: boolean;
}

export const DEFAULT_SETTINGS: CalendarSettings = {
  dateFields: ["due", "date"],
  weekStart: 1,
  dailyFolder: "日记",
  showDaily: true,
};

/** 跨天结束字段（按顺序取第一个可解析的）。 */
export const END_FIELDS = ["end", "dueEnd"];

/** 条目颜色：克制两色区分来源；笔记 properties.color 可覆盖属性条目。 */
export const DAILY_COLOR = "#7c5cff";
export const PROPERTY_COLOR = "#2f9e6e";

/**
 * 本插件用到的 Host API 子集（结构类型）。main.tsx 传真实 obnote，
 * 测试传假 host；形状与 docs/obnote.d.ts 的对应方法一致。
 */
export interface CalendarHost {
  data: {
    query(params: Record<string, unknown>): Promise<{ notes: DataNoteLike[]; total: number }>;
    setProperty(path: string, key: string, value: unknown): Promise<void>;
  };
  vault: {
    listNotes(): Promise<{ notes: { path: string; title: string }[] }>;
    createNote(path: string, content: string): Promise<void>;
  };
  storage: {
    get(key: string): Promise<unknown>;
    set(key: string, value: unknown): Promise<void>;
  };
  ui: {
    openNote(path: string): Promise<void>;
    notice(message: string): Promise<void>;
  };
}

// ---------------------------------------------------------------------------
// 日期工具（纯函数，本地时区）
// ---------------------------------------------------------------------------

function pad2(n: number): string {
  return n < 10 ? `0${n}` : String(n);
}

/** 年/月/日 -> "YYYY-MM-DD"。 */
export function formatDateKey(year: number, month: number, day: number): string {
  return `${year}-${pad2(month)}-${pad2(day)}`;
}

/** 本地 Date -> "YYYY-MM-DD"（手动拼接，不走 UTC）。 */
export function dateKeyOf(date: Date): string {
  return formatDateKey(date.getFullYear(), date.getMonth() + 1, date.getDate());
}

/** 今天的日期键（本地时区）。 */
export function todayKey(now: Date = new Date()): string {
  return dateKeyOf(now);
}

const DATE_KEY_RE = /^(\d{4})-(\d{2})-(\d{2})$/;

/** 解析并校验 "YYYY-MM-DD"（含真实日期校验，如 2026-02-30 不合法）。 */
export function parseDateKey(
  key: string,
): { year: number; month: number; day: number } | null {
  const m = DATE_KEY_RE.exec(key.trim());
  if (!m) return null;
  const year = Number(m[1]);
  const month = Number(m[2]);
  const day = Number(m[3]);
  const d = new Date(year, month - 1, day);
  if (d.getFullYear() !== year || d.getMonth() !== month - 1 || d.getDate() !== day) {
    return null;
  }
  return { year, month, day };
}

export function isDateKey(key: string): boolean {
  return parseDateKey(key) !== null;
}

/** 日期键加减天数（跨月/年/DST 安全：本地构造后 setDate）。非法键原样返回。 */
export function addDays(key: string, days: number): string {
  const p = parseDateKey(key);
  if (!p) return key;
  const d = new Date(p.year, p.month - 1, p.day);
  d.setDate(d.getDate() + days);
  return dateKeyOf(d);
}

/** 日期键的星期：0 = 周日 … 6 = 周六。非法键返回 -1。 */
export function weekdayOf(key: string): number {
  const p = parseDateKey(key);
  if (!p) return -1;
  return new Date(p.year, p.month - 1, p.day).getDay();
}

/** 取 start/end 字符串的日期部分（前 10 位）。 */
export function datePartOf(value: string): string {
  return value.slice(0, 10);
}

export interface ParsedDateValue {
  /** 归一化后传给宿主的值："YYYY-MM-DD" 或 "YYYY-MM-DDTHH:mm"。 */
  value: string;
  allDay: boolean;
}

const DATE_TIME_RE =
  /^(\d{4})[-/](\d{1,2})[-/](\d{1,2})(?:[T ](\d{1,2}):(\d{2})(?::(\d{2}))?)?\s*(Z|[+-]\d{2}:?\d{2})?$/;

/**
 * 解析 frontmatter 日期属性值，支持：
 * - "YYYY-MM-DD"（全天）、"YYYY-MM-DDTHH:mm" / 空格分隔 / 带秒（本地墙钟）
 * - 带时区后缀（Z / +08:00 等）：按真实时刻换算到本地墙钟
 * - "YYYY/MM/DD" 斜杠写法
 * - Date 对象、epoch 毫秒数字
 * - 数组（取第一个可解析元素，兼容列表型属性）
 * 解析不了返回 null（调用方继续试下一个字段）。
 */
export function parseDateValue(raw: unknown): ParsedDateValue | null {
  if (raw === null || raw === undefined) return null;
  if (Array.isArray(raw)) {
    for (const item of raw) {
      const parsed = parseDateValue(item);
      if (parsed) return parsed;
    }
    return null;
  }
  if (raw instanceof Date) {
    if (Number.isNaN(raw.getTime())) return null;
    return { value: formatDateTimeLocal(raw), allDay: false };
  }
  if (typeof raw === "number" && Number.isFinite(raw) && raw > 0) {
    const d = new Date(raw);
    if (Number.isNaN(d.getTime())) return null;
    return { value: formatDateTimeLocal(d), allDay: false };
  }
  if (typeof raw !== "string") return null;
  const text = raw.trim();
  if (!text) return null;
  const m = DATE_TIME_RE.exec(text);
  if (!m) return null;
  const year = Number(m[1]);
  const month = Number(m[2]);
  const day = Number(m[3]);
  const key = formatDateKey(year, month, day);
  if (!isDateKey(key)) return null;
  const hasTime = m[4] !== undefined;
  const zone = m[7];
  if (!hasTime && !zone) return { value: key, allDay: true };
  const hour = hasTime ? Number(m[4]) : 0;
  const minute = hasTime ? Number(m[5]) : 0;
  if (hour > 23 || minute > 59) return null;
  if (zone) {
    // 有时区后缀：交给 Date 解析真实时刻，再格式化回本地墙钟。
    const iso = `${key}T${pad2(hour)}:${pad2(minute)}:00${zone === "Z" ? "Z" : zone}`;
    const d = new Date(iso);
    if (Number.isNaN(d.getTime())) return null;
    return { value: formatDateTimeLocal(d), allDay: false };
  }
  return { value: `${key}T${pad2(hour)}:${pad2(minute)}`, allDay: false };
}

/** 本地 Date -> "YYYY-MM-DDTHH:mm"。 */
export function formatDateTimeLocal(date: Date): string {
  return `${dateKeyOf(date)}T${pad2(date.getHours())}:${pad2(date.getMinutes())}`;
}

// ---------------------------------------------------------------------------
// 设置
// ---------------------------------------------------------------------------

/** 设置页输入框的逗号分隔文本 -> 字段名数组（去空、去重、保序）。 */
export function parseDateFieldsInput(text: string): string[] {
  const out: string[] = [];
  for (const part of text.split(/[,，、\s]+/)) {
    const field = part.trim();
    if (field && !out.includes(field)) out.push(field);
  }
  return out;
}

/** 归一化文件夹：去首尾空白与斜杠；空 = 任意文件夹。 */
export function normalizeFolder(folder: string): string {
  return folder.trim().replace(/^\/+|\/+$/g, "");
}

/** 把 storage 里读到的零散值归一化成完整设置（缺失/类型不对走默认）。 */
export function normalizeSettings(raw: {
  dateFields?: unknown;
  weekStart?: unknown;
  dailyFolder?: unknown;
  showDaily?: unknown;
}): CalendarSettings {
  let dateFields = DEFAULT_SETTINGS.dateFields;
  if (Array.isArray(raw.dateFields)) {
    const fields = raw.dateFields.filter(
      (f): f is string => typeof f === "string" && f.trim() !== "",
    );
    if (fields.length > 0) dateFields = fields.map((f) => f.trim());
  } else if (typeof raw.dateFields === "string") {
    const fields = parseDateFieldsInput(raw.dateFields);
    if (fields.length > 0) dateFields = fields;
  }
  return {
    dateFields,
    weekStart: raw.weekStart === 0 || raw.weekStart === "0" ? 0 : 1,
    dailyFolder:
      typeof raw.dailyFolder === "string"
        ? normalizeFolder(raw.dailyFolder)
        : DEFAULT_SETTINGS.dailyFolder,
    showDaily: raw.showDaily !== false,
  };
}

/** 从插件 storage 读设置（四个键分开存，与设置页一一对应）。 */
export async function loadSettings(host: CalendarHost): Promise<CalendarSettings> {
  const [dateFields, weekStart, dailyFolder, showDaily] = await Promise.all([
    host.storage.get("dateFields"),
    host.storage.get("weekStart"),
    host.storage.get("dailyFolder"),
    host.storage.get("showDaily"),
  ]);
  return normalizeSettings({ dateFields, weekStart, dailyFolder, showDaily });
}

// ---------------------------------------------------------------------------
// 条目构建
// ---------------------------------------------------------------------------

/** 路径 -> 文件名（去 .md）。 */
export function basenameOf(path: string): string {
  const name = path.split("/").pop() ?? path;
  return name.replace(/\.md$/i, "");
}

/**
 * 是否每日笔记：basename 恰为合法 "YYYY-MM-DD"，且（dailyFolder 非空时）
 * 位于该文件夹下（含子文件夹）。返回日期键或 null。
 */
export function dailyDateOf(path: string, dailyFolder: string): string | null {
  const base = basenameOf(path);
  if (!isDateKey(base)) return null;
  const folder = normalizeFolder(dailyFolder);
  if (folder && !path.startsWith(`${folder}/`)) return null;
  return base;
}

const HEX_COLOR_RE = /^#[0-9a-fA-F]{6}$/;

/**
 * 全部笔记 -> 日历条目。
 * - 每日笔记（showDaily 时）：紫色全天条目，标题优先笔记标题，
 *   标题就是日期本身时显示「每日笔记」。
 * - 属性条目：按 dateFields 顺序取第一个可解析日期；end/dueEnd
 *   可选跨天（结束早于开始则忽略结束）。绿色，properties.color
 *   为 #rrggbb 时覆盖。
 * - 每日笔记若同时有同日日期属性，只保留每日条目，避免重复。
 * 结果按 start、标题排序。
 */
export function buildEntries(
  notes: DataNoteLike[],
  settings: CalendarSettings,
): PluginEntry[] {
  const entries: PluginEntry[] = [];
  for (const note of notes) {
    const props = note.properties ?? {};
    const title = (note.title ?? "").trim() || basenameOf(note.path);
    const dailyDate = settings.showDaily
      ? dailyDateOf(note.path, settings.dailyFolder)
      : null;
    if (dailyDate) {
      entries.push({
        id: `daily:${note.path}`,
        title: title === dailyDate ? "每日笔记" : title,
        start: dailyDate,
        color: DAILY_COLOR,
        allDay: true,
        path: note.path,
        kind: "daily",
      });
    }
    let start: ParsedDateValue | null = null;
    let field: string | undefined;
    for (const candidate of settings.dateFields) {
      const parsed = parseDateValue(props[candidate]);
      if (parsed) {
        start = parsed;
        field = candidate;
        break;
      }
    }
    if (!start || !field) continue;
    if (dailyDate && datePartOf(start.value) === dailyDate) continue;
    let end: ParsedDateValue | null = null;
    let endField: string | undefined;
    for (const candidate of END_FIELDS) {
      const parsed = parseDateValue(props[candidate]);
      if (parsed) {
        end = parsed;
        endField = candidate;
        break;
      }
    }
    const entry: PluginEntry = {
      id: `note:${note.path}`,
      title,
      start: start.value,
      color:
        typeof props.color === "string" && HEX_COLOR_RE.test(props.color.trim())
          ? props.color.trim()
          : PROPERTY_COLOR,
      allDay: start.allDay && (end === null || end.allDay),
      path: note.path,
      kind: "property",
      field,
      endField,
    };
    if (end && datePartOf(end.value) >= datePartOf(start.value)) {
      // 同日且都带时间但结束不晚于开始时不传 end，避免宿主画出零长条。
      if (!(datePartOf(end.value) === datePartOf(start.value) && end.value <= start.value)) {
        entry.end = end.value;
      }
    }
    entries.push(entry);
  }
  entries.sort((a, b) =>
    a.start === b.start ? a.title.localeCompare(b.title) : a.start < b.start ? -1 : 1,
  );
  return entries;
}

/** 某日覆盖的条目（跨天条目在区间内每一天都出现）。 */
export function entriesOnDate(entries: PluginEntry[], dateKey: string): PluginEntry[] {
  return entries.filter((entry) => {
    const startDay = datePartOf(entry.start);
    const endDay = entry.end ? datePartOf(entry.end) : startDay;
    return startDay <= dateKey && dateKey <= endDay;
  });
}

/**
 * 宿主条目形状（剥掉插件内部字段再传给 Calendar 组件）。
 * 每日笔记不可拖：它的日期就是文件名身份，拖拽改期等于重命名
 * 文件，会断开指向它的链接与每日笔记语义；属性条目才可拖。
 */
export function toCalendarEntry(entry: PluginEntry): CalendarEntry {
  const out: CalendarEntry = {
    id: entry.id,
    title: entry.title,
    start: entry.start,
    color: entry.color,
    allDay: entry.allDay,
    draggable: entry.kind !== "daily",
  };
  if (entry.end) out.end = entry.end;
  return out;
}

/** 条目时间范围的人读文本（列表副标题用）。 */
export function entryRangeText(entry: PluginEntry): string {
  const startDay = datePartOf(entry.start);
  const startTime = entry.start.length > 10 ? entry.start.slice(11, 16) : "";
  if (!entry.end) return startTime ? `${startDay} ${startTime}` : startDay;
  const endDay = datePartOf(entry.end);
  const endTime = entry.end.length > 10 ? entry.end.slice(11, 16) : "";
  if (startDay === endDay) {
    return startTime || endTime
      ? `${startDay} ${startTime}${endTime ? `–${endTime}` : ""}`
      : startDay;
  }
  return `${startDay}${startTime ? ` ${startTime}` : ""} → ${endDay}${endTime ? ` ${endTime}` : ""}`;
}

// ---------------------------------------------------------------------------
// 注入 host 的操作
// ---------------------------------------------------------------------------

/**
 * 拉全部笔记（含 properties）。宿主单页默认 100、上限 1000，
 * 这里按 total 分页拉满（页数封顶防失控）。
 */
export async function loadAllNotes(host: CalendarHost): Promise<DataNoteLike[]> {
  const PAGE = 1000;
  const MAX_PAGES = 50;
  const all: DataNoteLike[] = [];
  for (let page = 0; page < MAX_PAGES; page++) {
    const { notes, total } = await host.data.query({
      limit: PAGE,
      offset: page * PAGE,
      sort: "path",
    });
    all.push(...notes);
    if (notes.length === 0 || all.length >= total) break;
  }
  return all;
}

/** 每日笔记路径：dailyFolder 为空时落在 Vault 根目录。 */
export function dailyNotePath(settings: CalendarSettings, dateKey: string): string {
  const folder = normalizeFolder(settings.dailyFolder);
  return folder ? `${folder}/${dateKey}.md` : `${dateKey}.md`;
}

/** 新建每日笔记的初始内容（与 sample-vault 日记风格一致）。 */
export function dailyNoteContent(dateKey: string): string {
  return `---\ntags: [日记]\n---\n\n# ${dateKey}\n\n## 今天\n\n- \n\n## 明天\n\n- \n`;
}

/**
 * 打开某日每日笔记：已存在直接打开，不存在先建后开。
 * 存在性以 listNotes 为准（同名文件在别的目录不算）。
 */
export async function ensureDailyNote(
  host: CalendarHost,
  settings: CalendarSettings,
  dateKey: string,
): Promise<{ path: string; created: boolean }> {
  const path = dailyNotePath(settings, dateKey);
  const { notes } = await host.vault.listNotes();
  const exists = notes.some((note) => note.path === path);
  if (!exists) {
    await host.vault.createNote(path, dailyNoteContent(dateKey));
  }
  await host.ui.openNote(path);
  return { path, created: !exists };
}

/** 给笔记写日期属性（走宿主安全写通道；value 为日期键字符串）。 */
export async function setNoteDate(
  host: CalendarHost,
  path: string,
  field: string,
  dateKey: string,
): Promise<void> {
  await host.data.setProperty(path, field, dateKey);
}

// ---------------------------------------------------------------------------
// 拖拽改期（宿主 onEventDrop -> 写回计划）
// ---------------------------------------------------------------------------

/** 宿主 Calendar onEventDrop 回调形状（与 docs/obnote.d.ts 一致）。 */
export interface CalendarDropInfo {
  entryId: string;
  from: { start: string; end: string; allDay: boolean; hadEnd: boolean };
  to: { start: string; end: string; allDay: boolean };
}

export interface PropertyWrite {
  field: string;
  /** null = 删除该属性。 */
  value: string | null;
}

export interface MovePlan {
  path: string;
  /** 正向写回（start 必写；end 在原本有/新跨度需要时写）。 */
  writes: PropertyWrite[];
  /** 撤销写回（恢复 from；原本没 end 则删除拖拽新建的 end）。 */
  undoWrites: PropertyWrite[];
}

/**
 * 把一次 drop 变成属性写回计划。每日笔记返回 null（不可拖，
 * 理由见 toCalendarEntry）；其余保留原时间/跨天时长由宿主的
 * to 起止保证，这里只决定写哪些字段。
 */
export function planDrop(entry: PluginEntry, info: CalendarDropInfo): MovePlan | null {
  if (entry.kind === "daily") return null;
  const field = entry.field ?? "due";
  const endField = entry.endField ?? "end";
  const writes: PropertyWrite[] = [{ field, value: info.to.start }];
  const undoWrites: PropertyWrite[] = [{ field, value: info.from.start }];
  const needsEnd =
    info.from.hadEnd || entry.endField !== undefined || info.to.end !== info.to.start;
  if (needsEnd) {
    writes.push({ field: endField, value: info.to.end });
    undoWrites.push({
      field: endField,
      value: info.from.hadEnd ? info.from.end : null,
    });
  }
  return { path: entry.path, writes, undoWrites };
}

/** 乐观 UI：drop 后先本地挪条目，写回失败再 reload 回滚。 */
export function optimisticEntry(entry: PluginEntry, info: CalendarDropInfo): PluginEntry {
  const next: PluginEntry = {
    ...entry,
    start: info.to.start,
    allDay: info.to.allDay,
  };
  if (info.to.end !== info.to.start || info.from.hadEnd) {
    next.end = info.to.end;
  } else {
    delete next.end;
  }
  return next;
}

/** 执行写回计划（顺序写；中途失败抛错，调用方 reload 回滚 UI）。 */
export async function applyWrites(
  host: CalendarHost,
  path: string,
  writes: PropertyWrite[],
): Promise<void> {
  for (const write of writes) {
    await host.data.setProperty(path, write.field, write.value);
  }
}

/** Host API 错误 -> 中文提示（含 permission_denied 专门文案）。 */
export function describeError(err: unknown, action: string): string {
  const e = err as Error & { code?: string };
  if (e && e.code === "permission_denied") {
    return `${action}失败：没有相应权限，请在插件设置里批准所需权限（vault:read / vault:write / editor:read）。`;
  }
  const message = e && e.message ? e.message : String(err);
  return `${action}失败：${message}`;
}

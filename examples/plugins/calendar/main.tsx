/**
 * 日历（calendar）—— ObNote 一方 TSX 插件
 *
 * 月/周/日日历（宿主 Calendar 组件绘制网格与条目），数据来自全 Vault
 * 笔记的日期属性（默认 due、date，可在设置页改）与每日笔记
 * （默认「日记/YYYY-MM-DD.md」）。点条目打开笔记，双击日期新建/打开
 * 当日每日笔记，选中日下方列表可把条目改到选中日（写回日期属性）。
 * 订阅 noteChanged，笔记一变自动刷新；设置改动经模块级 listeners
 * 通知主视图。
 *
 * 纯逻辑（日期解析 / 条目构建 / 设置归一化）在同目录 calendar-core.ts，
 * 本文件只做注册与渲染。类型提示见仓库 docs/obnote.d.ts（Calendar
 * 组件与扩展 style 字段由宿主提供）。
 */
import {
  useState,
  useEffect,
  useRef,
  View,
  Row,
  Column,
  Card,
  Text,
  Heading,
  Button,
  Input,
  Toggle,
  Select,
  Badge,
  Divider,
  Calendar,
} from "obnote";
import type {
  CalendarDropInfo,
  CalendarHost,
  CalendarSettings,
  CalendarViewKind,
  MovePlan,
  PluginEntry,
} from "./calendar-core";
import {
  DEFAULT_SETTINGS,
  applyWrites,
  buildEntries,
  datePartOf,
  describeError,
  ensureDailyNote,
  entriesOnDate,
  entryRangeText,
  loadAllNotes,
  loadSettings,
  normalizeFolder,
  optimisticEntry,
  parseDateFieldsInput,
  planDrop,
  setNoteDate,
  toCalendarEntry,
  todayKey,
} from "./calendar-core";

/** 真实 obnote 全局对象即 core 需要的 host（结构兼容）。 */
const host = obnote as unknown as CalendarHost;

// ---------------------------------------------------------------------------
// 模块级状态：刷新订阅、设置缓存、最近选中日（命令入口共用）
// ---------------------------------------------------------------------------

const refreshListeners = new Set<() => void>();
function emitRefresh(): void {
  for (const fn of refreshListeners) fn();
}

let cachedSettings: CalendarSettings | null = null;
async function ensureSettings(): Promise<CalendarSettings> {
  if (!cachedSettings) cachedSettings = await loadSettings(host);
  return cachedSettings;
}

/** 日历视图最近选中的日期；「给当前笔记设日期」命令以它为目标日。 */
let lastSelectedDate = todayKey();

async function noticeError(err: unknown, action: string): Promise<void> {
  try {
    await obnote.ui.notice(describeError(err, action));
  } catch (noticeErr) {
    obnote.log(`日历：${describeError(err, action)}（通知也失败：${(noticeErr as Error).message}）`);
  }
}

/** 新建/打开某日每日笔记（命令、双击日期、工具栏按钮共用）。 */
async function openDailyNote(dateKey: string): Promise<void> {
  try {
    const settings = await ensureSettings();
    const { created } = await ensureDailyNote(host, settings, dateKey);
    if (created) await obnote.ui.notice(`已新建每日笔记 ${dateKey}`);
  } catch (err) {
    await noticeError(err, "打开每日笔记");
  }
}

// ---------------------------------------------------------------------------
// 注册：manifest 里声明了什么，这里就给什么挂 handler。
// ---------------------------------------------------------------------------

obnote.commands.register("open", async () => {
  await obnote.ui.openView("main");
});

obnote.commands.register("open-today", async () => {
  await openDailyNote(todayKey());
});

obnote.commands.register("set-date", async () => {
  try {
    const active = await obnote.editor.getActiveNote();
    if (!active) {
      await obnote.ui.notice("请先打开一篇笔记，再给它设日期。");
      return;
    }
    const settings = await ensureSettings();
    const field = settings.dateFields[0] ?? "due";
    await setNoteDate(host, active.path, field, lastSelectedDate);
    await obnote.ui.notice(
      `已把「${active.title}」的 ${field} 设为 ${lastSelectedDate}`,
    );
    emitRefresh();
  } catch (err) {
    await noticeError(err, "给当前笔记设日期");
  }
});

// 笔记保存 / 被插件更新 / 重命名都会触发；含本插件自己写回的那次，
// 重新拉取是幂等的，正好让日历与笔记保持一致。
obnote.events.on("noteChanged", () => {
  emitRefresh();
});

obnote.views.register("main", () => <CalendarView />);
obnote.settings.register(() => <CalendarSettingsPage />);

// ---------------------------------------------------------------------------
// 文案（manifest localizations，经 obnote.t 按应用语言取；先中文兜底）
// ---------------------------------------------------------------------------

interface Strings {
  title: string;
  today: string;
  newNote: string;
  refresh: string;
  open: string;
  setToSelected: string;
  emptyDay: string;
  loading: string;
  retry: string;
  moved: string;
  undo: string;
}

const DEFAULT_STRINGS: Strings = {
  title: "日历",
  today: "今天",
  newNote: "新建当日笔记",
  refresh: "刷新",
  open: "打开",
  setToSelected: "设为选中日",
  emptyDay: "这一天还没有条目。给笔记加 due / date 属性，或新建当日每日笔记。",
  loading: "正在加载日历…",
  retry: "重试",
  moved: "已把「{title}」移到 {date}",
  undo: "撤销",
};

async function loadStrings(): Promise<Strings> {
  const keys = Object.keys(DEFAULT_STRINGS) as (keyof Strings)[];
  const values = await Promise.all(
    keys.map(async (key) => {
      try {
        const text = await obnote.t(key);
        return text && text !== key ? text : DEFAULT_STRINGS[key];
      } catch (err) {
        return DEFAULT_STRINGS[key];
      }
    }),
  );
  const out = { ...DEFAULT_STRINGS };
  keys.forEach((key, i) => {
    out[key] = values[i];
  });
  return out;
}

// ---------------------------------------------------------------------------
// 主视图
// ---------------------------------------------------------------------------

function CalendarView() {
  const [settings, setSettings] = useState<CalendarSettings>(DEFAULT_SETTINGS);
  const [entries, setEntries] = useState<PluginEntry[]>([]);
  const [strings, setStrings] = useState<Strings>(DEFAULT_STRINGS);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [view, setView] = useState<CalendarViewKind>("month");
  const [anchor, setAnchor] = useState(todayKey());
  const [selected, setSelected] = useState(todayKey());
  const [busyPath, setBusyPath] = useState<string | null>(null);
  // 最近一次拖拽改期（宿主 toast 无按钮，撤销条放在视图内）。
  const [lastMove, setLastMove] = useState<{
    title: string;
    toStart: string;
    plan: MovePlan;
  } | null>(null);

  // 并发控制同 task-board：加载中又来刷新只记 pending，generation 弃过期结果。
  const loadingRef = useRef(false);
  const pendingRef = useRef(false);
  const generationRef = useRef(0);

  const reload = async (): Promise<void> => {
    if (loadingRef.current) {
      pendingRef.current = true;
      return;
    }
    loadingRef.current = true;
    const gen = ++generationRef.current;
    setLoading(true);
    try {
      const [freshSettings, notes] = await Promise.all([
        loadSettings(host),
        loadAllNotes(host),
      ]);
      if (gen !== generationRef.current) return;
      cachedSettings = freshSettings;
      setSettings(freshSettings);
      setEntries(buildEntries(notes, freshSettings));
      setError(null);
    } catch (err) {
      if (gen !== generationRef.current) return;
      setError(describeError(err, "加载日历"));
    } finally {
      loadingRef.current = false;
      if (gen === generationRef.current) setLoading(false);
      if (pendingRef.current) {
        pendingRef.current = false;
        void reload();
      }
    }
  };

  useEffect(() => {
    // 记住上次的月/周/日视图（storage 偏好）。
    void obnote.storage
      .get<string>("calendar.view")
      .then((saved) => {
        if (saved === "month" || saved === "week" || saved === "day") {
          setView(saved);
        }
      })
      .catch(() => undefined);
    void reload();
    void loadStrings().then(setStrings);
    const onRefresh = () => void reload();
    refreshListeners.add(onRefresh);
    return () => {
      refreshListeners.delete(onRefresh);
    };
  }, []);

  const selectDate = (dateKey: string): void => {
    setSelected(dateKey);
    lastSelectedDate = dateKey;
  };

  const goToday = (): void => {
    const today = todayKey();
    setAnchor(today);
    selectDate(today);
  };

  const openEntry = (entryId: string): void => {
    const entry = entries.find((e) => e.id === entryId);
    if (entry) {
      void obnote.ui.openNote(entry.path).catch((err) => noticeError(err, "打开笔记"));
    }
  };

  const moveEntryToSelected = async (entry: PluginEntry): Promise<void> => {
    const field = settings.dateFields[0] ?? "due";
    setBusyPath(entry.path);
    try {
      await setNoteDate(host, entry.path, field, selected);
      await obnote.ui.notice(`已把「${entry.title}」的 ${field} 设为 ${selected}`);
      void reload();
    } catch (err) {
      await noticeError(err, "设日期");
    } finally {
      setBusyPath(null);
    }
  };

  /**
   * 拖拽改期：宿主算好新起止，这里写回 Properties。乐观更新
   * 先挪 UI，写回失败 reload 回滚并报错；成功留撤销条。
   * 每日笔记 draggable=false，宿主根本不会拖起它。
   */
  const handleEventDrop = async (info: CalendarDropInfo): Promise<void> => {
    const entry = entries.find((e) => e.id === info.entryId);
    if (!entry) return;
    const plan = planDrop(entry, info);
    if (!plan) return;
    setEntries((prev) =>
      prev.map((e) => (e.id === entry.id ? optimisticEntry(e, info) : e)),
    );
    setBusyPath(entry.path);
    try {
      await applyWrites(host, plan.path, plan.writes);
      setLastMove({ title: entry.title, toStart: info.to.start, plan });
      void reload();
    } catch (err) {
      await noticeError(err, "拖拽改期");
      void reload();
    } finally {
      setBusyPath(null);
    }
  };

  const undoLastMove = async (): Promise<void> => {
    if (!lastMove) return;
    const { plan } = lastMove;
    setLastMove(null);
    try {
      await applyWrites(host, plan.path, plan.undoWrites);
      void reload();
    } catch (err) {
      await noticeError(err, "撤销改期");
      void reload();
    }
  };

  const dayEntries = entriesOnDate(entries, selected);
  const today = todayKey();

  return (
    <View style={{ gap: 12, padding: 12 }}>
      <Row style={{ gap: 8, align: "center", justify: "between" }}>
        <Row style={{ gap: 8, align: "center", flex: 1 }}>
          <Heading level={2}>{strings.title}</Heading>
          <Badge>{`${entries.length}`}</Badge>
          {loading ? <Text muted>{strings.loading}</Text> : null}
        </Row>
        <Row style={{ gap: 8, align: "center" }}>
          <Button onClick={goToday}>{strings.today}</Button>
          <Button variant="primary" onClick={() => void openDailyNote(selected)}>
            {strings.newNote}
          </Button>
          <Button disabled={loading} onClick={() => void reload()}>
            {strings.refresh}
          </Button>
        </Row>
      </Row>

      {error ? (
        <Card title="出错了">
          <Column style={{ gap: 8 }}>
            <Text>{error}</Text>
            <Button onClick={() => void reload()}>{strings.retry}</Button>
          </Column>
        </Card>
      ) : null}

      <Calendar
        view={view}
        anchor={anchor}
        today={today}
        selected={selected}
        weekStart={settings.weekStart}
        entries={entries.map(toCalendarEntry)}
        onSelect={selectDate}
        onNavigate={setAnchor}
        onViewChange={(next) => {
          if (next === "month" || next === "week" || next === "day") {
            setView(next);
            void obnote.storage.set("calendar.view", next).catch(() => undefined);
          }
        }}
        onOpenEntry={openEntry}
        onDoubleClickDate={(dateKey) => {
          selectDate(dateKey);
          void openDailyNote(dateKey);
        }}
        onEventDrop={(info) => void handleEventDrop(info)}
      />

      {lastMove ? (
        <Row
          style={{
            gap: 8,
            padding: 8,
            radius: 8,
            border: true,
            background: "secondary",
            align: "center",
            justify: "between",
          }}
        >
          <Text>
            {strings.moved
              .replace("{title}", lastMove.title)
              .replace("{date}", lastMove.toStart.replace("T", " "))}
          </Text>
          <Row style={{ gap: 8, align: "center" }}>
            <Button onClick={() => void undoLastMove()}>{strings.undo}</Button>
            <Button onClick={() => setLastMove(null)}>×</Button>
          </Row>
        </Row>
      ) : null}

      <Divider />

      <Row style={{ gap: 8, align: "center", justify: "between" }}>
        <Row style={{ gap: 8, align: "center" }}>
          <Heading level={3}>{selected}</Heading>
          <Badge>{`${dayEntries.length}`}</Badge>
          {selected === today ? <Badge>{strings.today}</Badge> : null}
        </Row>
        <Button onClick={() => void openDailyNote(selected)}>{strings.newNote}</Button>
      </Row>

      {dayEntries.length === 0 ? (
        <Column style={{ gap: 8, align: "start" }}>
          <Text muted>{strings.emptyDay}</Text>
          <Button variant="primary" onClick={() => void openDailyNote(selected)}>
            {strings.newNote}
          </Button>
        </Column>
      ) : (
        <Column style={{ gap: 8 }}>
          {dayEntries.map((entry) => (
            <Row
              key={entry.id}
              style={{
                gap: 8,
                padding: 8,
                radius: 8,
                border: true,
                background: "secondary",
                align: "center",
                justify: "between",
              }}
            >
              <Row style={{ gap: 8, align: "center", flex: 1 }}>
                <Text style={{ color: entry.color ?? "accent" }}>●</Text>
                <Column style={{ gap: 2, flex: 1 }}>
                  <Text>{entry.title}</Text>
                  <Text muted size={12}>
                    {entry.kind === "daily"
                      ? `每日笔记 · ${entryRangeText(entry)}`
                      : `${entry.field ?? ""} · ${entryRangeText(entry)}`}
                  </Text>
                </Column>
              </Row>
              <Row style={{ gap: 8, align: "center" }}>
                <Button
                  tooltip={`打开「${entry.title}」`}
                  onClick={() => openEntry(entry.id)}
                >
                  {strings.open}
                </Button>
                <Button
                  tooltip={`把 ${settings.dateFields[0] ?? "due"} 写为 ${selected}`}
                  disabled={
                    busyPath === entry.path || datePartOf(entry.start) === selected
                  }
                  onClick={() => void moveEntryToSelected(entry)}
                >
                  {busyPath === entry.path ? "保存中…" : strings.setToSelected}
                </Button>
              </Row>
            </Row>
          ))}
        </Column>
      )}

      <Text muted size={12}>
        拖拽条目可改期（每日笔记不可拖）；双击日期新建/打开当日每日笔记；条目来自日期属性（
        {settings.dateFields.join("、")}）
        {settings.showDaily
          ? `与每日笔记（${settings.dailyFolder || "任意文件夹"}）`
          : ""}
        。
      </Text>
    </View>
  );
}

// ---------------------------------------------------------------------------
// 设置页：改动即存 storage，并通知主视图刷新
// ---------------------------------------------------------------------------

function CalendarSettingsPage() {
  const [loaded, setLoaded] = useState(false);
  const [dateFieldsText, setDateFieldsText] = useState(
    DEFAULT_SETTINGS.dateFields.join(", "),
  );
  const [weekStart, setWeekStart] = useState<string>(String(DEFAULT_SETTINGS.weekStart));
  const [dailyFolder, setDailyFolder] = useState(DEFAULT_SETTINGS.dailyFolder);
  const [showDaily, setShowDaily] = useState(DEFAULT_SETTINGS.showDaily);
  const [status, setStatus] = useState("");
  const timerRef = useRef<unknown>(null);

  useEffect(() => {
    void loadSettings(host).then((settings) => {
      cachedSettings = settings;
      setDateFieldsText(settings.dateFields.join(", "));
      setWeekStart(String(settings.weekStart));
      setDailyFolder(settings.dailyFolder);
      setShowDaily(settings.showDaily);
      setLoaded(true);
    });
  }, []);

  const save = async (key: string, value: unknown): Promise<void> => {
    try {
      await obnote.storage.set(key, value);
      cachedSettings = await loadSettings(host);
      setStatus("已保存，日历视图已刷新。");
      emitRefresh();
    } catch (err) {
      setStatus(describeError(err, "保存设置"));
    }
  };

  /** 输入类设置防抖保存（停顿 600ms 后落盘），回车立即保存。 */
  const scheduleSave = (fn: () => void): void => {
    if (timerRef.current !== null) clearTimeout(timerRef.current as number);
    timerRef.current = setTimeout(fn, 600);
  };

  const saveDateFields = (text: string): void => {
    const fields = parseDateFieldsInput(text);
    if (fields.length === 0) {
      setStatus("日期字段至少保留一个，当前输入未保存。");
      return;
    }
    void save("dateFields", fields);
  };

  if (!loaded) {
    return (
      <Column style={{ gap: 8, padding: 12 }}>
        <Heading level={3}>日历设置</Heading>
        <Text muted>正在加载设置…</Text>
      </Column>
    );
  }

  return (
    <Column style={{ gap: 12, padding: 12 }}>
      <Heading level={3}>日历设置</Heading>

      <Column style={{ gap: 4 }}>
        <Text>日期字段（逗号分隔，按顺序取第一个可解析的）</Text>
        <Input
          value={dateFieldsText}
          placeholder="due, date"
          onChange={(value) => {
            setDateFieldsText(value);
            scheduleSave(() => saveDateFields(value));
          }}
          onSubmit={saveDateFields}
        />
        <Text muted size={12}>
          跨天结束字段固定识别 end、dueEnd；「设为选中日」写回第一个字段。
        </Text>
      </Column>

      <Column style={{ gap: 4 }}>
        <Text>周起始</Text>
        <Select
          value={weekStart}
          options={[
            { value: "1", label: "周一" },
            { value: "0", label: "周日" },
          ]}
          onChange={(value) => {
            setWeekStart(value);
            void save("weekStart", value === "0" ? 0 : 1);
          }}
        />
      </Column>

      <Column style={{ gap: 4 }}>
        <Text>每日笔记文件夹</Text>
        <Input
          value={dailyFolder}
          placeholder="日记（留空 = 任意文件夹识别、新建在根目录）"
          onChange={(value) => {
            setDailyFolder(value);
            scheduleSave(() => void save("dailyFolder", normalizeFolder(value)));
          }}
          onSubmit={(value) => void save("dailyFolder", normalizeFolder(value))}
        />
      </Column>

      <Toggle
        checked={showDaily}
        label="在日历上显示每日笔记"
        onChange={(checked) => {
          setShowDaily(checked);
          void save("showDaily", checked);
        }}
      />

      {status ? <Text muted>{status}</Text> : null}
      <Text muted size={12}>设置经 storage 存入插件私有数据，更新/重装保留。</Text>
    </Column>
  );
}

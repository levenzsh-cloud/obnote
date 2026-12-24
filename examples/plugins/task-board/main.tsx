/**
 * 任务看板（task-board）—— ObNote TSX 插件示例
 *
 * 聚合全 Vault 的 Markdown 任务（`- [ ]` / `- [x]`），在侧边栏视图里
 * 分组显示未完成 / 已完成；勾选 Checkbox 直接写回原笔记对应行；
 * 订阅 noteChanged，笔记一变自动刷新。
 *
 * 演示点：
 * - manifest contributes 声明命令 / Ribbon / 视图 / 事件，代码只注册 handler
 * - 从 "obnote" import 组件与 hooks（它们也是全局变量，不 import 也能用）
 * - Host API 全部是 Promise，async/await 使用；失败 reject，error.code 可判别
 * - useState / useEffect / useMemo / useRef 管理视图状态
 *
 * 类型提示：把 docs/obnote.d.ts 放到本目录（或 tsconfig include 它）即可。
 */
import {
  useState,
  useEffect,
  useMemo,
  useRef,
  View,
  Row,
  Column,
  Card,
  Text,
  Heading,
  Button,
  Input,
  Checkbox,
  Toggle,
  Badge,
  Progress,
  Divider,
} from "obnote";
import type { NoteInfo } from "obnote";

/** 一条聚合出来的任务。occurrence 是它在所属笔记内「同文本任务」中的序号（从 0 起），
 *  写回时靠 path + text + occurrence 定位原行，不依赖行号，笔记被编辑过也不易错位。 */
interface TaskItem {
  path: string;
  noteTitle: string;
  text: string;
  done: boolean;
  occurrence: number;
}

/** 任务行：允许缩进，项目符号 - / * / +，勾选框 [ ] / [x] / [X]。 */
const TASK_LINE = /^(\s*[-*+] \[)([ xX])(\]\s+)(.*)$/;

/** 解析一篇笔记的全部任务行。 */
function parseTasks(note: NoteInfo, content: string): TaskItem[] {
  const tasks: TaskItem[] = [];
  const seen = new Map<string, number>(); // 同文本出现计数 -> occurrence
  for (const line of content.split("\n")) {
    const m = TASK_LINE.exec(line.replace(/\r$/, ""));
    if (!m) continue;
    const text = m[4].trim();
    if (!text) continue;
    const occurrence = seen.get(text) ?? 0;
    seen.set(text, occurrence + 1);
    tasks.push({
      path: note.path,
      noteTitle: note.title,
      text,
      done: m[2].toLowerCase() === "x",
      occurrence,
    });
  }
  return tasks;
}

/** 扫描全 Vault：先列笔记，再分批读内容（避免一次性并发读爆大 Vault）。 */
async function scanAllTasks(): Promise<TaskItem[]> {
  const { notes } = await obnote.vault.listNotes();
  const all: TaskItem[] = [];
  const BATCH = 8;
  for (let i = 0; i < notes.length; i += BATCH) {
    const batch = notes.slice(i, i + BATCH);
    const contents = await Promise.all(
      batch.map(async (note) => {
        try {
          const { content } = await obnote.vault.readNote(note.path);
          return parseTasks(note, content);
        } catch (err) {
          // 单篇读失败（刚被删、权限等）不拖垮整板，记日志跳过。
          obnote.log(`任务看板：读取 ${note.path} 失败：${(err as Error).message}`);
          return [];
        }
      }),
    );
    for (const tasks of contents) all.push(...tasks);
  }
  return all;
}

/**
 * 把勾选状态写回原笔记：重新读一遍，按「任务文本 + 出现序号」定位那一行，
 * 只翻转勾选框字符，其余内容（缩进、符号、原文）原样保留。
 * 找不到（任务已被改名/删除）则抛错，由调用方提示用户刷新。
 */
async function writeBackDone(task: TaskItem, done: boolean): Promise<void> {
  const { content } = await obnote.vault.readNote(task.path);
  const lines = content.split("\n");
  let seen = 0;
  for (let i = 0; i < lines.length; i++) {
    const crlf = lines[i].endsWith("\r");
    const m = TASK_LINE.exec(crlf ? lines[i].slice(0, -1) : lines[i]);
    if (!m || m[4].trim() !== task.text) continue;
    if (seen++ !== task.occurrence) continue;
    const current = m[2].toLowerCase() === "x";
    if (current === done) return; // 已是目标状态（可能已被别处改过），无需写
    lines[i] = `${m[1]}${done ? "x" : " "}${m[3]}${m[4]}${crlf ? "\r" : ""}`;
    await obnote.vault.updateNote(task.path, lines.join("\n"));
    return;
  }
  throw new Error(`在「${task.noteTitle}」里找不到任务「${task.text}」，可能已被修改或删除`);
}

/** 视图刷新订阅：noteChanged 事件在模块层触发，视图挂载时订阅、卸载时退订。 */
const refreshListeners = new Set<() => void>();
function emitRefresh(): void {
  for (const fn of refreshListeners) fn();
}

// ---------------------------------------------------------------------------
// 注册：manifest 里声明了什么，这里就给什么挂 handler。
// ---------------------------------------------------------------------------

obnote.commands.register("open", async () => {
  await obnote.ui.openView("main");
});

// 笔记保存 / 被插件更新 / 重命名都会触发；含本插件自己写回的那次，
// 重新扫描是幂等的，正好让看板与笔记保持一致。
obnote.events.on("noteChanged", () => {
  emitRefresh();
});

obnote.views.register("main", () => <TaskBoard />);

// ---------------------------------------------------------------------------
// 视图组件
// ---------------------------------------------------------------------------

function TaskBoard() {
  const [tasks, setTasks] = useState<TaskItem[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [filter, setFilter] = useState("");
  const [showDone, setShowDone] = useState(true);

  // 并发控制：扫描进行中又来刷新请求时只记 pending，扫完再补扫一轮；
  // generation 丢弃过期结果，避免慢扫描覆盖新数据。
  const scanning = useRef(false);
  const pending = useRef(false);
  const generation = useRef(0);

  const reload = async (): Promise<void> => {
    if (scanning.current) {
      pending.current = true;
      return;
    }
    scanning.current = true;
    const gen = ++generation.current;
    setLoading(true);
    try {
      const found = await scanAllTasks();
      if (gen !== generation.current) return;
      setTasks(found);
      setError(null);
    } catch (err) {
      const e = err as Error & { code?: string };
      if (gen !== generation.current) return;
      setError(
        e.code === "permission_denied"
          ? "没有读取 Vault 的权限，请在插件设置里批准 vault:read。"
          : `扫描失败：${e.message}`,
      );
    } finally {
      scanning.current = false;
      if (gen === generation.current) setLoading(false);
      if (pending.current) {
        pending.current = false;
        void reload();
      }
    }
  };

  // 挂载时首扫 + 订阅 noteChanged 刷新；返回清理函数退订。
  useEffect(() => {
    void reload();
    const onRefresh = () => void reload();
    refreshListeners.add(onRefresh);
    return () => {
      refreshListeners.delete(onRefresh);
    };
  }, []);

  const toggleTask = async (task: TaskItem, done: boolean): Promise<void> => {
    // 先乐观更新界面，写回失败再提示并重新扫描对齐真相。
    setTasks((prev) =>
      prev.map((t) =>
        t.path === task.path && t.text === task.text && t.occurrence === task.occurrence
          ? { ...t, done }
          : t,
      ),
    );
    try {
      await writeBackDone(task, done);
      // 成功后 noteChanged 会触发自动刷新，这里不用手动 reload。
    } catch (err) {
      const e = err as Error & { code?: string };
      await obnote.ui.notice(
        e.code === "permission_denied"
          ? "没有写入 Vault 的权限，请在插件设置里批准 vault:write。"
          : `写回失败：${e.message}。已为你刷新看板。`,
      );
      void reload();
    }
  };

  const keyword = filter.trim().toLowerCase();
  const visible = useMemo(
    () =>
      keyword
        ? tasks.filter(
            (t) =>
              t.text.toLowerCase().includes(keyword) ||
              t.noteTitle.toLowerCase().includes(keyword),
          )
        : tasks,
    [tasks, keyword],
  );
  const openTasks = visible.filter((t) => !t.done);
  const doneTasks = visible.filter((t) => t.done);
  const doneCount = tasks.filter((t) => t.done).length;
  const ratio = tasks.length === 0 ? 0 : doneCount / tasks.length;

  const renderTask = (task: TaskItem) => (
    <Row
      key={`${task.path}#${task.occurrence}#${task.text}`}
      style={{ gap: 8, align: "start" }}
      draggable
      dragPayload={{
        path: task.path,
        text: task.text,
        occurrence: task.occurrence,
      }}
      dragLabel={task.text}
    >
      <Checkbox
        checked={task.done}
        tooltip={task.done ? "标记为未完成" : "标记为已完成"}
        onChange={(checked) => void toggleTask(task, checked)}
      />
      <Column style={{ gap: 2 }}>
        <Text muted={task.done}>{task.text}</Text>
        <Text muted size={12}>
          {task.noteTitle}
        </Text>
      </Column>
      <Button
        tooltip={`打开「${task.noteTitle}」`}
        onClick={() => void obnote.ui.openNote(task.path)}
      >
        打开
      </Button>
    </Row>
  );

  return (
    <View style={{ gap: 12, padding: 12 }}>
      <Row style={{ gap: 8, align: "center" }}>
        <Heading level={2}>任务看板</Heading>
        <Badge>{`${tasks.length} 个任务`}</Badge>
        <Button variant="primary" disabled={loading} onClick={() => void reload()}>
          {loading ? "扫描中…" : "刷新"}
        </Button>
      </Row>

      <Progress value={ratio} label={`完成率 ${doneCount} / ${tasks.length}`} />

      <Input
        value={filter}
        placeholder="过滤任务或笔记名…"
        onChange={setFilter}
      />
      <Toggle checked={showDone} label="显示已完成" onChange={setShowDone} />

      {error ? (
        <Card title="出错了">
          <Column style={{ gap: 8 }}>
            <Text>{error}</Text>
            <Button onClick={() => void reload()}>重试</Button>
          </Column>
        </Card>
      ) : tasks.length === 0 && !loading ? (
        <Text muted>
          还没有任务。在任意笔记里写一行「- [ ] 待办事项」，它就会出现在这里。
        </Text>
      ) : visible.length === 0 ? (
        <Text muted>{`没有匹配「${filter.trim()}」的任务。`}</Text>
      ) : (
        <Column style={{ gap: 16 }}>
          <Column
            style={{ gap: 8 }}
            dropTarget
            dropPayload={{ done: false }}
            onDrop={({ payload, target }) => {
              const p = payload as { path: string; text: string; occurrence: number };
              const task = tasks.find(
                (t) =>
                  t.path === p.path &&
                  t.text === p.text &&
                  t.occurrence === p.occurrence,
              );
              const done = (target as { done: boolean }).done;
              if (task && task.done !== done) void toggleTask(task, done);
            }}
          >
            <Row style={{ gap: 8, align: "center" }}>
              <Heading level={3}>未完成</Heading>
              <Badge>{String(openTasks.length)}</Badge>
            </Row>
            {openTasks.length === 0 ? (
              <Text muted>全部完成，干得漂亮。</Text>
            ) : (
              openTasks.map(renderTask)
            )}
          </Column>

          {showDone ? (
            <Column
              style={{ gap: 8 }}
              dropTarget
              dropPayload={{ done: true }}
              onDrop={({ payload, target }) => {
                const p = payload as {
                  path: string;
                  text: string;
                  occurrence: number;
                };
                const task = tasks.find(
                  (t) =>
                    t.path === p.path &&
                    t.text === p.text &&
                    t.occurrence === p.occurrence,
                );
                const done = (target as { done: boolean }).done;
                if (task && task.done !== done) void toggleTask(task, done);
              }}
            >
              <Divider />
              <Row style={{ gap: 8, align: "center" }}>
                <Heading level={3}>已完成</Heading>
                <Badge>{String(doneTasks.length)}</Badge>
              </Row>
              {doneTasks.length > 0 ? (
                doneTasks.map(renderTask)
              ) : (
                <Text muted>把任务拖到这里标记完成。</Text>
              )}
            </Column>
          ) : null}
        </Column>
      )}
    </View>
  );
}

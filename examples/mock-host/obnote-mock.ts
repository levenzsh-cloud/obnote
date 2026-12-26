/**
 * ObNote mock-host：插件作者单测用的宿主模拟（最小版）。
 *
 * 把本文件复制到插件目录，在测试里 createMockHost(seed) 拿到一个
 * 形状与真实 `obnote` 全局对象一致的 mock，注入被测逻辑即可：
 *
 *   import { createMockHost } from "./obnote-mock";
 *   const host = createMockHost({ notes: [{ path: "甲.md", content: "# 甲" }] });
 *   await myLogic(host.obnote);
 *   assert(host.state.notices.length === 1);
 *
 * 运行：`obnote plugin test <测试文件.ts>`（宿主自带 QuickJS +
 * 转译器，无 Node 依赖；同目录 .ts/.tsx 相对 import 可用）。
 * 测试文件里可用全局 test(name, fn) / assert(cond, msg) /
 * assertEqual(actual, expected, msg)，fn 可 async。
 *
 * 边界（与真实宿主的差异，刻意保持最小）：
 * - 覆盖 contract 全部 36 个 host 方法（docs/contract.json），
 *   权限表段由生成器注入，与宿主同源；seed.permissions 给定后
 *   缺权限调用 reject 且 error.code === "permission_denied"，同宿主。
 * - 状态全内存：notes/storage/secrets/clipboard/选区/状态栏/通知/打开记录
 *   都在 host.state 里，可注入、可断言；不落盘、不走安全写通道、
 *   不做链接重写（renameNote 只改键）、不校验路径围栏细节。
 * - data.query 只实现 folder/tag/sort(title|path)/limit/offset；
 *   filter 表达式语言不实现（抛错），需要时用 seed.handlers 覆盖。
 *   source={kind:"sqlite",path} 查 seed.qbase[path] 的内存表
 *   （fields/where eq|gt|contains/sort/limit/offset，apiVersion 1.2）。
 * - net.fetch / ai.complete 不发真实请求：默认 reject/罐头回复，
 *   用 seed.fetchHandler / seed.aiHandler 注入假响应。
 * - 注册类 API（commands/views/settings/events/codeBlocks）只记录
 *   到 host.registry，可 host.runCommand(id) / host.emit(name, payload)
 *   触发；视图组件不渲染（hooks 运行时不在 mock 内），组件逻辑请
 *   抽成纯函数测，或在真实应用里看。
 * - vault.search 为子串匹配近似（真实宿主走常驻索引分词/标签语义）；
 *   wordCount 为非空白字符数近似。
 */

// <contract:mock-permissions> 由 scripts/gen-contract.py 从 docs/contract.json 生成，勿手改；改 contract 后重跑生成器。
const MOCK_METHOD_PERMISSIONS = {
  "vault.listNotes": "vault:read",
  "vault.readNote": "vault:read",
  "vault.createNote": "vault:write",
  "vault.updateNote": "vault:write",
  "vault.deleteNote": "vault:write",
  "vault.renameNote": "vault:write",
  "vault.search": "vault:read",
  "data.query": "vault:read",
  "data.getProperties": "vault:read",
  "data.setProperty": "vault:write",
  "editor.getActiveNote": "editor:read",
  "editor.getSelection": "editor:read",
  "editor.insertText": "editor:write",
  "editor.replaceSelection": "editor:write",
  "editor.setCursor": "editor:write",
  "editor.getBlocks": "editor:read",
  "editor.insertBlock": "editor:write",
  "editor.updateBlock": "editor:write",
  "editor.deleteBlock": "editor:write",
  "editor.moveBlock": "editor:write",
  "ui.notice": null,
  "ui.setStatusBar": null,
  "ui.openNote": null,
  "ui.openView": null,
  "ui.setViewTitle": null,
  "storage.get": null,
  "storage.set": null,
  "secrets.get": "secrets",
  "secrets.set": "secrets",
  "secrets.delete": "secrets",
  "net.fetch": "network",
  "clipboard.read": "clipboard",
  "clipboard.write": "clipboard",
  "ai.complete": "ai:invoke",
  "i18n.t": null,
  "log": null,
};
// </contract:mock-permissions>

function fail(code: string, message: string): Error {
  const e = new Error(message) as Error & { code?: string };
  e.code = code;
  return e;
}

function titleOf(path: string, content: string): string {
  const m = content.match(/^#\s+(.+)$/m);
  if (m) return m[1].trim();
  return path.split("/").pop()!.replace(/\.md$/, "");
}

function tagsOf(content: string): string[] {
  const out: string[] = [];
  const re = /(?:^|\s)#([^\s#]+)/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(content))) if (!out.includes(m[1])) out.push(m[1]);
  return out;
}

export interface MockNote {
  path: string;
  content: string;
  properties?: Record<string, unknown>;
}

export interface MockSeed {
  notes?: MockNote[];
  activePath?: string | null;
  selection?: string;
  /** editor.getBlocks 的块树种子（activePath 为 .xml 时生效）。 */
  activeBlocks?: any[];
  storage?: Record<string, unknown>;
  secrets?: Record<string, string>;
  clipboard?: string;
  locale?: string;
  localizations?: Record<string, Record<string, string>>;
  /** 给定后按真实宿主规则复检权限；省略 = 全部批准。 */
  permissions?: string[];
  fetchHandler?: (url: string, options: any) => any;
  aiHandler?: (options: any) => any;
  /** 多维表种子：path -> {table, fields:[{name,type}], records:[{id,values}]}。 */
  qbase?: Record<string, { table: string; fields: { name: string; type: string }[]; records: { id: number; values: Record<string, unknown> }[] }>;
  /** 按 host 方法名覆盖实现（参数为 params 对象）。 */
  handlers?: Record<string, (params: any) => any>;
}

export function createMockHost(seed: MockSeed = {}) {
  const notes = new Map<string, Required<MockNote>>();
  for (const n of seed.notes || []) {
    notes.set(n.path, { path: n.path, content: n.content, properties: n.properties || {} });
  }
  const state: any = {
    notes,
    activePath: seed.activePath ?? null,
    selection: seed.selection || "",
    storage: new Map(Object.entries(seed.storage || {})),
    secrets: new Map(Object.entries(seed.secrets || {})),
    clipboard: seed.clipboard || "",
    statusBar: "",
    notices: [] as string[],
    openedNotes: [] as any[],
    openedViews: [] as string[],
    viewTitles: {} as Record<string, string>,
    logs: [] as string[],
    cursor: null as any,
    blocks: JSON.parse(JSON.stringify(seed.activeBlocks || [])),
    inserted: [] as string[],
    locale: seed.locale || "zh",
  };
  const calls: any[] = [];
  const registry: any = { commands: {}, views: {}, settings: null, events: {}, codeBlocks: {} };
  let granted = null;
  if (seed.permissions) granted = new Set(seed.permissions);

  const noteInfo = (n: Required<MockNote>) => ({
    path: n.path,
    title: titleOf(n.path, n.content),
    wordCount: n.content.replace(/\s/g, "").length,
    tags: tagsOf(n.content),
  });
  const mustNote = (path: string) => {
    const n = notes.get(path);
    if (!n) throw fail("not_found", `笔记不存在：${path}`);
    return n;
  };

  // 块寻址（路径 id，与真实宿主一致）：state.blocks 为块树。
  const blockList = (parentId: string | null) => {
    if (!parentId) return state.blocks;
    const node = findBlock(parentId);
    if (!node) throw fail("block_not_found", `块不存在：${parentId}`);
    node.children = node.children || [];
    return node.children;
  };
  const findBlock = (id: string) => {
    let list = state.blocks;
    let node = null;
    for (const seg of String(id).split(".")) {
      node = list[Number(seg)];
      if (!node) return null;
      list = node.children || [];
    }
    return node;
  };
  const mustBlockDoc = () => {
    if (!state.activePath || !state.activePath.endsWith(".xml")) {
      throw fail("not_block_document", "当前文档不是富文档（.xml）");
    }
  };
  const reindex = (list: any[], prefix: string) => {
    list.forEach((b: any, i: number) => {
      b.id = prefix ? `${prefix}.${i}` : String(i);
      reindex(b.children || [], b.id);
    });
  };
  const landing = (p: any) => {
    if (p.afterId) {
      const parts = String(p.afterId).split(".");
      const idx = Number(parts.pop());
      return { list: blockList(parts.join(".") || null), index: idx + 1, prefix: parts.join(".") };
    }
    if (p.beforeId) {
      const parts = String(p.beforeId).split(".");
      const idx = Number(parts.pop());
      return { list: blockList(parts.join(".") || null), index: idx, prefix: parts.join(".") };
    }
    if (p.parentId) {
      return { list: blockList(p.parentId), index: p.index ?? Number.MAX_SAFE_INTEGER, prefix: p.parentId };
    }
    return { list: state.blocks, index: Number.MAX_SAFE_INTEGER, prefix: "" };
  };

  // host 方法分发表：键名即 contract 方法名（生成器校验覆盖完整）。
  const dispatch: Record<string, any> = {
    "vault.listNotes": () => ({ notes: [...notes.values()].map(noteInfo) }),
    "vault.readNote": (p) => ({ path: p.path, content: mustNote(p.path).content }),
    "vault.createNote": (p) => {
      if (notes.has(p.path)) throw fail("already_exists", `笔记已存在：${p.path}`);
      notes.set(p.path, { path: p.path, content: p.content || "", properties: {} });
      return { path: p.path, queued: true };
    },
    "vault.updateNote": (p) => {
      mustNote(p.path).content = p.content || "";
      return { path: p.path, queued: true };
    },
    "vault.deleteNote": (p) => {
      mustNote(p.path);
      notes.delete(p.path);
      return { path: p.path, queued: true, trash: true };
    },
    "vault.renameNote": (p) => {
      const from = p.from || p.path;
      const to = p.to || p.newPath;
      const n = mustNote(from);
      if (notes.has(to)) throw fail("already_exists", `目标已存在：${to}`);
      notes.delete(from);
      n.path = to;
      notes.set(to, n);
      return { path: to, queued: true };
    },
    "vault.search": (p) => {
      const q = String(p.query || "");
      const hits = [...notes.values()]
        .map((n) => {
          let count = 0;
          if (q) {
            count = n.content.split(q).length - 1;
            if (titleOf(n.path, n.content).includes(q)) count += 1;
          }
          return { path: n.path, title: titleOf(n.path, n.content), hits: count, snippet: n.content.slice(0, 80) };
        })
        .filter((h) => h.hits > 0)
        .slice(0, p.limit || 20);
      return { hits };
    },
    "data.query": (p) => {
      if (p.source) {
        if (p.source.kind !== "sqlite") throw fail("invalid_params", "source.kind 只支持 sqlite");
        const t = (seed.qbase || {})[p.source.path];
        if (!t) throw fail("invalid_params", `多维表文件不存在或不是多维表：${p.source.path}`);
        let rows = [...t.records];
        for (const [name, cond] of Object.entries(p.where || {})) {
          const op = cond && typeof cond === "object" && "op" in (cond as any) ? (cond as any).op : "eq";
          const want = op === "eq" && !(cond && typeof cond === "object" && "op" in (cond as any)) ? cond : (cond as any).value;
          rows = rows.filter((r) => {
            const cell = r.values[name];
            if (op === "eq") return Array.isArray(cell) ? cell.includes(want) : cell === want;
            if (op === "ne") return cell !== want;
            if (op === "contains") return typeof cell === "string" && cell.includes(String(want));
            if (op === "gt") return (cell as any) > want;
            if (op === "gte") return (cell as any) >= want;
            if (op === "lt") return (cell as any) < want;
            if (op === "lte") return (cell as any) <= want;
            return false;
          });
        }
        const total = rows.length;
        if (p.sort) {
          rows.sort((a, b) => {
            const [x, y] = [a.values[p.sort], b.values[p.sort]];
            if (x == null) return 1;
            if (y == null) return -1;
            return x < y ? -1 : x > y ? 1 : a.id - b.id;
          });
          if (p.order === "desc") rows.reverse();
        }
        const offset = p.offset || 0;
        rows = rows.slice(offset, offset + (p.limit || 100));
        const fields = p.fields ? t.fields.filter((f) => p.fields.includes(f.name)) : t.fields;
        return {
          source: { kind: "sqlite", path: p.source.path },
          table: t.table,
          fields,
          records: rows.map((r) => ({
            id: r.id,
            values: Object.fromEntries(fields.map((f) => [f.name, r.values[f.name] ?? null])),
          })),
          total,
        };
      }
      if (p.filter) throw fail("unavailable", "mock-host 不实现 data.query filter 表达式，请用 seed.handlers 覆盖");
      let rows = [...notes.values()];
      if (p.folder) rows = rows.filter((n) => n.path.startsWith(p.folder));
      if (p.tag) rows = rows.filter((n) => tagsOf(n.content).includes(String(p.tag).replace(/^#/, "")));
      const total = rows.length;
      rows.sort((a, b) => {
        if (p.sort === "path") return a.path.localeCompare(b.path);
        return titleOf(a.path, a.content).localeCompare(titleOf(b.path, b.content));
      });
      if (p.order === "desc") rows.reverse();
      const offset = p.offset || 0;
      rows = rows.slice(offset, offset + (p.limit || 100));
      return {
        notes: rows.map((n) => ({ path: n.path, title: titleOf(n.path, n.content), tags: tagsOf(n.content), properties: n.properties })),
        total,
      };
    },
    "data.getProperties": (p) => ({ path: p.path, properties: mustNote(p.path).properties }),
    "data.setProperty": (p) => {
      const n = mustNote(p.path);
      if (p.value === null) delete n.properties[p.key];
      else n.properties[p.key] = p.value;
      return { path: p.path, key: p.key, queued: true };
    },
    "editor.getActiveNote": () => {
      if (!state.activePath) return null;
      const n = mustNote(state.activePath);
      return { path: n.path, title: titleOf(n.path, n.content), selection: state.selection || null };
    },
    "editor.getSelection": () => ({ text: state.selection }),
    "editor.insertText": (p) => {
      state.inserted.push(p.text);
      if (state.activePath) mustNote(state.activePath).content += p.text;
      return { queued: true };
    },
    "editor.replaceSelection": (p) => {
      state.inserted.push(p.text);
      state.selection = "";
      return { queued: true };
    },
    "editor.setCursor": (p) => {
      state.cursor = p;
      return { queued: true };
    },
    "editor.getBlocks": () => {
      mustBlockDoc();
      reindex(state.blocks, "");
      return { path: state.activePath, title: titleOf(state.activePath, ""), blocks: state.blocks };
    },
    "editor.insertBlock": (p) => {
      mustBlockDoc();
      const spec = p.block || p;
      const node = {
        id: "", type: spec.type || "text", text: spec.text || "",
        props: spec.props || {}, readonly: false, children: spec.children || [],
      };
      const at = landing(p);
      const index = Math.min(at.index, at.list.length);
      at.list.splice(index, 0, node);
      reindex(state.blocks, "");
      return { id: node.id, path: state.activePath, queued: true, summary: `插入${node.type}块` };
    },
    "editor.updateBlock": (p) => {
      mustBlockDoc();
      const node = findBlock(p.id);
      if (!node) throw fail("block_not_found", `块不存在：${p.id}`);
      if (node.readonly) throw fail("readonly_block", "未知块只读");
      if (p.type) node.type = p.type;
      if (p.text !== undefined) node.text = p.text;
      if (p.props) node.props = { ...(node.props || {}), ...p.props };
      return { id: p.id, path: state.activePath, queued: true, summary: "更新块" };
    },
    "editor.deleteBlock": (p) => {
      mustBlockDoc();
      const node = findBlock(p.id);
      if (!node) throw fail("block_not_found", `块不存在：${p.id}`);
      if (node.readonly) throw fail("readonly_block", "未知块只读");
      const parts = String(p.id).split(".");
      const idx = Number(parts.pop());
      blockList(parts.join(".") || null).splice(idx, 1);
      reindex(state.blocks, "");
      return { id: p.id, path: state.activePath, queued: true, summary: "删除块" };
    },
    "editor.moveBlock": (p) => {
      mustBlockDoc();
      const node = findBlock(p.id);
      if (!node) throw fail("block_not_found", `块不存在：${p.id}`);
      if (node.readonly) throw fail("readonly_block", "未知块只读");
      const parts = String(p.id).split(".");
      const idx = Number(parts.pop());
      const src = blockList(parts.join(".") || null);
      const at = landing(p);
      src.splice(idx, 1);
      let index = Math.min(at.index, at.list.length);
      at.list.splice(index, 0, node);
      reindex(state.blocks, "");
      return { id: node.id, path: state.activePath, queued: true, summary: "移动块" };
    },
    "ui.notice": (p) => {
      state.notices.push(p.message);
      return {};
    },
    "ui.setStatusBar": (p) => {
      state.statusBar = p.text;
      return {};
    },
    "ui.openNote": (p) => {
      state.openedNotes.push({ path: p.path, newTab: !!p.newTab });
      state.activePath = p.path;
      return {};
    },
    "ui.openView": (p) => {
      state.openedViews.push(p.viewId);
      return {};
    },
    "ui.setViewTitle": (p) => {
      state.viewTitles[p.viewId] = p.title;
      return {};
    },
    "storage.get": (p) => {
      if (!state.storage.has(p.key)) return { value: null };
      return { value: state.storage.get(p.key) };
    },
    "storage.set": (p) => {
      state.storage.set(p.key, p.value);
      return {};
    },
    "secrets.get": (p) => {
      if (!state.secrets.has(p.key)) return { value: null };
      return { value: state.secrets.get(p.key) };
    },
    "secrets.set": (p) => {
      state.secrets.set(p.key, String(p.value));
      return {};
    },
    "secrets.delete": (p) => {
      state.secrets.delete(p.key);
      return {};
    },
    "net.fetch": (p) => {
      if (!seed.fetchHandler) throw fail("unavailable", "mock-host 不发真实网络请求，请用 seed.fetchHandler 注入假响应");
      return seed.fetchHandler(p.url, p);
    },
    "clipboard.read": () => ({ text: state.clipboard }),
    "clipboard.write": (p) => {
      state.clipboard = p.text;
      return { queued: true };
    },
    "ai.complete": (p) => {
      if (seed.aiHandler) return seed.aiHandler(p);
      return { text: "（mock AI 回复）", chunks: ["（mock AI 回复）"], model: "mock", provider: "Mock" };
    },
    "i18n.t": (p) => {
      const table = (seed.localizations || {})[state.locale] || {};
      const fallback = (seed.localizations || {})["en"] || {};
      return { text: table[p.key] ?? fallback[p.key] ?? p.key, language: state.locale };
    },
    "log": (p) => {
      state.logs.push(p.message);
      return {};
    },
  };

  async function call(method: string, params: any = {}): Promise<any> {
    calls.push({ method, params });
    const needed = (MOCK_METHOD_PERMISSIONS as Record<string, string | null>)[method];
    if (granted && needed && !granted.has(needed)) {
      throw fail("permission_denied", `未批准权限 ${needed}，拒绝 ${method}`);
    }
    if (seed.handlers && seed.handlers[method]) return seed.handlers[method](params);
    const fn = dispatch[method];
    if (!fn) throw fail("unknown_method", `未知 host 方法 ${method}`);
    return fn(params);
  }

  const obnote: any = {
    commands: { register: (id: string, handler: any) => { registry.commands[id] = handler; } },
    views: { register: (id: string, component: any) => { registry.views[id] = component; } },
    settings: { register: (component: any) => { registry.settings = component; } },
    events: { on: (name: string, handler: any) => { registry.events[name] = handler; } },
    codeBlocks: { register: (language: string, handler: any) => { registry.codeBlocks[language] = handler; } },
    vault: {
      listNotes: () => call("vault.listNotes"),
      readNote: (path: string) => call("vault.readNote", { path }),
      createNote: (path: string, content: string) => call("vault.createNote", { path, content }),
      updateNote: (path: string, content: string) => call("vault.updateNote", { path, content }),
      deleteNote: (path: string) => call("vault.deleteNote", { path }),
      renameNote: (from: string, to: string) => call("vault.renameNote", { from, to }),
      search: (query: string, limit?: number) => call("vault.search", { query, limit }),
    },
    data: {
      query: (params: any) => call("data.query", params || {}),
      getProperties: (path: string) => call("data.getProperties", { path }),
      setProperty: (path: string, key: string, value: any) => call("data.setProperty", { path, key, value }),
    },
    editor: {
      getActiveNote: () => call("editor.getActiveNote"),
      getSelection: () => call("editor.getSelection"),
      insertText: (text: string) => call("editor.insertText", { text }),
      replaceSelection: (text: string) => call("editor.replaceSelection", { text }),
      setCursor: (pos: any) => call("editor.setCursor", pos || {}),
      getBlocks: () => call("editor.getBlocks"),
      insertBlock: (params: any) => call("editor.insertBlock", params || {}),
      updateBlock: (params: any) => call("editor.updateBlock", params || {}),
      deleteBlock: (id: string) => call("editor.deleteBlock", { id }),
      moveBlock: (params: any) => call("editor.moveBlock", params || {}),
    },
    ui: {
      notice: (message: string) => call("ui.notice", { message: String(message) }),
      setStatusBar: (text: string) => call("ui.setStatusBar", { text: String(text) }),
      openNote: (path: string, options?: any) => call("ui.openNote", { path, newTab: !!(options && options.newTab) }),
      openView: (viewId: string) => call("ui.openView", { viewId }),
      setViewTitle: (viewId: string, title: string, icon?: string) => call("ui.setViewTitle", { viewId, title, icon }),
    },
    storage: {
      get: (key: string) => call("storage.get", { key }).then((r: any) => r.value),
      set: (key: string, value: any) => call("storage.set", { key, value }),
    },
    secrets: {
      get: (key: string) => call("secrets.get", { key }).then((r: any) => r.value),
      set: (key: string, value: string) => call("secrets.set", { key, value: String(value) }),
      delete: (key: string) => call("secrets.delete", { key }),
    },
    net: {
      fetch: (url: string, options?: any) => call("net.fetch", { url, ...(options || {}) }),
    },
    clipboard: {
      read: () => call("clipboard.read"),
      write: (text: string) => call("clipboard.write", { text: String(text) }),
    },
    ai: {
      // Mirrors the host: onChunk receives deltas in order,
      // the returned Promise carries cancel() (rejects with
      // code "cancelled", partial chunks stay delivered).
      complete: (options: any) => {
        const opts = options || {};
        const onChunk = typeof opts.onChunk === "function" ? opts.onChunk : null;
        const clean = { ...opts };
        delete clean.onChunk;
        let cancelled = false;
        const promise: any = (async () => {
          const result = await call("ai.complete", clean);
          if (onChunk) {
            const chunks =
              result.chunks && result.chunks.length
                ? result.chunks
                : [String(result.text || "")];
            for (const chunk of chunks) {
              await Promise.resolve();
              if (cancelled) throw fail("cancelled", "已取消生成");
              onChunk(chunk);
            }
          }
          if (cancelled) throw fail("cancelled", "已取消生成");
          return result;
        })();
        promise.cancel = () => {
          cancelled = true;
        };
        return promise;
      },
    },
    log: (message: string) => {
      calls.push({ method: "log", params: { message: String(message) } });
      state.logs.push(String(message));
    },
    t: (key: string) => call("i18n.t", { key }).then((r: any) => r.text),
    locale: () => call("i18n.t", { key: "" }).then((r: any) => r.language),
  };

  return {
    obnote,
    state,
    calls,
    registry,
    /** 触发已注册命令（模拟命令面板/菜单入口）。 */
    runCommand: async (id: string, args: any = {}) => {
      const handler = registry.commands[id];
      if (!handler) throw fail("not_found", `命令未注册：${id}`);
      return handler(args);
    },
    /** 投递宿主事件给已订阅 handler。 */
    emit: async (name: string, payload: any = {}) => {
      const handler = registry.events[name];
      if (handler) return handler(payload);
    },
  };
}

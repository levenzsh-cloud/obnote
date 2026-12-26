/**
 * ObNote TSX 插件类型声明（kind: "tsx" + main.tsx，QuickJS 运行时）
 *
 * 用法：把本文件复制到插件目录，或在插件的 tsconfig.json 里 include 它，
 * 编辑器即可获得组件、hooks 与 obnote Host API 的补全与类型检查。
 * 建议 tsconfig：{ "compilerOptions": { "jsx": "preserve", "module": "esnext",
 * "moduleResolution": "bundler", "strict": true, "lib": ["es2022"] } }
 * 注意 lib 不要带 DOM：插件运行时不是浏览器，且全局组件 Text / Image
 * 会与 DOM lib 的同名声明冲突。
 * 本文件只供编辑器提示，运行时由宿主注入实现，不需要打包进插件。
 * Host 接口段由 docs/contract.json 生成（单一事实源），勿手改生成段。
 *
 * 两种写法都成立：
 *   import { useState, View, Button } from "obnote";   // 显式 import
 *   const [n, setN] = useState(0);                      // 全局变量，不 import 也能用
 * obnote 全局对象始终可用。Host API 全部返回 Promise（await 使用），
 * 失败时 reject，Error.message 为宿主错误信息，error.code 可能存在
 * （如 "permission_denied"）。唯一同步的是 obnote.log。
 */

declare namespace ObNote {
  // -------------------------------------------------------------------------
  // 节点与样式
  // -------------------------------------------------------------------------

  /** JSX 表达式求值后的节点：宿主元素是不透明对象，文本/数字直接渲染，
   *  null / undefined / false 不渲染（可写 {cond ? <Text/> : null}）。 */
  type Node =
    | string
    | number
    | boolean
    | null
    | undefined
    | Element
    | Node[];

  /** 宿主元素（JSX 编译产物），插件代码一般不直接构造。 */
  interface Element {
    type: unknown;
    props: Record<string, unknown>;
    key?: string | number;
  }

  /** 颜色：语义色名或 #rrggbb。 */
  type Color = "accent" | "muted" | "faint" | "text" | `#${string}`;

  /** 所有组件通用的 style。数值单位为逻辑像素。 */
  interface Style {
    gap?: number;
    padding?: number;
    fontSize?: number;
    color?: Color;
    /** 字重：数字（如 600）或语义名。 */
    weight?: number | "normal" | "medium" | "semibold" | "bold";
    /** 子元素对齐（交叉轴）。 */
    align?: "start" | "center" | "end" | "stretch" | "baseline" | (string & {});
    /** >0 分享剩余空间（等宽列），0 不伸缩。 */
    flex?: number;
    width?: number;
    height?: number;
    /** 背景：表面令牌或 #rrggbb。 */
    background?: "primary" | "secondary" | "hover" | "active" | "accent" | `#${string}`;
    radius?: number;
    border?: boolean;
    alignSelf?: "start" | "center" | "end" | "stretch";
    justify?: "start" | "center" | "end" | "between";
    textAlign?: "left" | "center" | "right";
    /** "scroll" 给节点自己的纵向滚动区（配合父级固定高度 +
     *  flex:1，如聊天消息列表）；滚动位置跨重渲染保留。 */
    overflow?: "scroll" | "auto" | "visible";
  }

  /** 拖拽结束信息。dropped = 落在同插件 dropTarget 上；
   *  cancelled = Esc 取消（拖出窗口/松手在空白处两者皆 false）。 */
  interface DragEndInfo {
    payload: unknown;
    dropped: boolean;
    cancelled: boolean;
  }

  /** drop / dragOver 事件：payload 是拖拽源的 dragPayload，
   *  target 是本节点的 dropPayload。payload 只在同插件内流转，
   *  不跨插件、不进系统剪贴板；序列化上限 16KB，超限拖拽禁用。 */
  interface DropInfo {
    payload: unknown;
    target: unknown;
  }

  /** 所有组件都可带的通用 props。 */
  interface BaseProps {
    key?: string | number;
    tooltip?: string;
    style?: Style;
    children?: Node;
    /** 可拖拽（移动超过 2px 才启动，点击/双击不受影响）。 */
    draggable?: boolean;
    /** 插件自有 JSON，drop 时原样回到同插件。 */
    dragPayload?: unknown;
    /** 幽灵预览文案，缺省取节点文本。 */
    dragLabel?: string;
    onDragStart?: (payload: unknown) => void;
    onDragEnd?: (info: DragEndInfo) => void;
    /** 可接收同插件拖拽（悬停高亮由宿主绘制）。 */
    dropTarget?: boolean;
    dropPayload?: unknown;
    /** 进入目标时触发一次（不是每像素）。 */
    onDragOver?: (info: DropInfo) => void;
    onDrop?: (info: DropInfo) => void;
    /** overflow:"scroll" / VirtualList 专用：值变化时滚到底部
     *  并重新启用 followTail 跟随（聊天发送时递增）。 */
    pinBottom?: number;
  }

  type Component<P> = (props: P) => Node;

  // -------------------------------------------------------------------------
  // 组件 props
  // -------------------------------------------------------------------------

  /** 容器：View（纵向块）/ Column（纵向）/ Row（横向）。children + style{gap,padding,align}。 */
  type ContainerProps = BaseProps;

  interface CardProps extends BaseProps {
    title?: string;
  }

  interface TextProps extends BaseProps {
    muted?: boolean;
    /** 字号（逻辑像素）。 */
    size?: number;
  }

  interface HeadingProps extends BaseProps {
    level?: 1 | 2 | 3 | 4 | 5 | 6;
  }

  interface ButtonProps extends BaseProps {
    /** "primary" 为主按钮样式；省略为普通按钮。children 为标签。 */
    variant?: "primary" | (string & {});
    onClick?: () => void;
    disabled?: boolean;
  }

  interface InputProps extends BaseProps {
    value: string;
    placeholder?: string;
    label?: string;
    /** 输入变化时回调，参数为新值。 */
    onChange?: (value: string) => void;
    /** 回车提交时回调，参数为当前值。 */
    onSubmit?: (value: string) => void;
  }

  /** 多行输入，props 同 Input。 */
  type TextareaProps = InputProps;

  interface ToggleProps extends BaseProps {
    checked: boolean;
    label?: string;
    onChange?: (checked: boolean) => void;
  }

  type CheckboxProps = ToggleProps;

  interface SelectOption {
    value: string;
    label: string;
  }

  interface SelectProps extends BaseProps {
    value: string;
    options: (string | SelectOption)[];
    label?: string;
    onChange?: (value: string) => void;
  }

  interface ListItem {
    label: string;
    hint?: string;
    onClick?: () => void;
  }

  interface ListProps extends BaseProps {
    /** 数据式列表；也可不用 items，直接放 children。 */
    items?: (string | ListItem)[];
  }

  interface TableProps extends BaseProps {
    columns: string[];
    rows: string[][];
  }

  type BadgeProps = BaseProps;

  interface ProgressProps extends BaseProps {
    /** 进度：0..1 或 0..100 均可。 */
    value: number;
    label?: string;
  }

  type DividerProps = BaseProps;

  interface ImageProps extends BaseProps {
    src: string;
    alt?: string;
    width?: number;
  }

  /** 日历条目。start/end 为本地墙钟 "YYYY-MM-DD" 或 "YYYY-MM-DDTHH:mm"
   *  （时区后缀被忽略、不做 UTC 换算，插件决定条目属于哪一天）。 */
  interface CalendarEntry {
    id: string;
    title: string;
    start: string;
    /** 缺省 = start；end > start 为跨天条。 */
    end?: string;
    /** #rrggbb，缺省主题 accent。 */
    color?: string;
    /** 缺省：无时间部分即全天。 */
    allDay?: boolean;
    /** 缺省 true（Calendar 给了 onEventDrop 时可拖改期）；
     *  false 退出，如每日笔记（日期即文件名身份）。 */
    draggable?: boolean;
  }

  /** 日历拖拽改期结果：宿主算好新起止，插件决定写回。
   *  月/全天条落点变全天；小时轴落点吸附 snapMinutes、
   *  时长保持、全天条目变 1 小时定时条目；无变化落点不触发。 */
  interface CalendarDropInfo {
    entryId: string;
    from: { start: string; end: string; allDay: boolean; hadEnd: boolean };
    to: { start: string; end: string; allDay: boolean };
  }

  /** 宿主富组件：月/周/日网格、条目着色跨天条、今天高亮、导航与
   *  视图切换都由宿主绘制，插件只喂数据。 */
  interface CalendarProps extends BaseProps {
    view: "month" | "week" | "day";
    /** 当前锚点日 "YYYY-MM-DD"。 */
    anchor: string;
    today?: string;
    selected?: string;
    /** 0 = 周日起，1 = 周一起（默认）。 */
    weekStart?: 0 | 1;
    entries: CalendarEntry[];
    onSelect?: (date: string) => void;
    onOpenEntry?: (entryId: string) => void;
    /** ‹ › / 今天导航后新锚点。 */
    onNavigate?: (anchor: string) => void;
    onViewChange?: (view: "month" | "week" | "day") => void;
    onDoubleClickDate?: (date: string) => void;
    /** 给了才启用条目拖拽改期（幽灵/目标高亮/吸附由宿主做）。 */
    onEventDrop?: (info: CalendarDropInfo) => void;
    /** 小时轴吸附分钟，默认 30，范围 5–120。 */
    snapMinutes?: number;
  }

  /** 菜单项：字符串即标签；{separator:true} 为分隔线。 */
  type MenuItem =
    | string
    | { separator: true }
    | {
        id: string;
        label: string;
        /** 宿主图标名（见 plugin-sdk 图标表），未知图标不显示。 */
        icon?: string;
        shortcut?: string;
        checked?: boolean;
        disabled?: boolean;
        /** 危险项（红色，如删除）。 */
        danger?: boolean;
        separatorBefore?: boolean;
        /** 选择时原样回传的插件 JSON（16KB 上限）。 */
        payload?: unknown;
      };

  /** 宿主富组件：行菜单/弹出菜单。无 label 时为图标按钮
   *  （默认 ellipsis），有 label 为带下拉箭头的按钮。点击在
   *  锚点打开宿主菜单（键盘导航、点外/Esc 关），选择回调
   *  onSelect({id, payload})。 */
  interface MenuProps extends BaseProps {
    items: MenuItem[];
    label?: string;
    icon?: string;
    disabled?: boolean;
    onSelect?: (item: { id: string; payload: unknown }) => void;
  }

  /** 宿主富组件：日期选择。value 为 "YYYY-MM-DD" 或空；
   *  点击打开月历小面板（今天快捷、清除、方向键选日、
   *  Enter 确认、Esc/点外关），onChange 回调日期键或 null（清除）。 */
  interface DatePickerProps extends BaseProps {
    value?: string | null;
    placeholder?: string;
    label?: string;
    /** 缺省宿主按本地今天注入；也可显式传 "YYYY-MM-DD"。 */
    today?: string;
    /** 0 = 周日起，1 = 周一起（默认）。 */
    weekStart?: 0 | 1;
    /** 默认 true：面板带清除按钮。 */
    allowClear?: boolean;
    clearLabel?: string;
    todayLabel?: string;
    disabled?: boolean;
    onChange?: (value: string | null) => void;
  }

  /** 宿主富组件：行内编辑。点击变输入（IME 组合、选区、
   *  撤销走编辑器内核），Enter 提交 onSubmit(value)，
   *  Esc 取消 onCancel()，失焦且改动时提交。 */
  interface EditableProps extends BaseProps {
    value: string;
    placeholder?: string;
    muted?: boolean;
    disabled?: boolean;
    onSubmit?: (value: string) => void;
    onCancel?: () => void;
  }

  /** Markdown 链接点击载荷：href 为 wikilink 目标 / URL /
   *  #标签，external 区分外链与 Vault 内链接。宿主不自动
   *  导航，插件决定打开笔记/提示/忽略。 */
  interface MarkdownLink {
    href: string;
    external: boolean;
    text: string;
  }

  /** 宿主富组件：Markdown 渲染（标题/列表含任务项/代码块
   *  高亮+复制按钮/表格/引用/callout/规则线/Vault 图片；
   *  frontmatter 不渲染，远程图片不加载）。文本可拖选，
   *  Cmd/Ctrl+C 复制（代码块/表格单元格不起选，代码块有
   *  复制按钮）。text 上限 64000 字符，超限截断并提示。 */
  interface MarkdownProps extends BaseProps {
    /** Markdown 源码；省略时取 children 文本。 */
    text?: string;
    /** 默认 true：允许拖选复制。 */
    selectable?: boolean;
    onLink?: (link: MarkdownLink) => void;
  }

  /** Composer 上下文 chip（附件/引用笔记等）：宿主绘制，
   *  × 点击回调 onChipRemove(id)。 */
  interface ComposerChip {
    id: string;
    label: string;
    /** 宿主图标名，未知图标不显示。 */
    icon?: string;
  }

  /** 宿主富组件：聊天输入。真多行编辑（IME 组合/选区/撤销
   *  走编辑器内核），Enter 发送（onSubmit 后宿主清空并保持
   *  焦点）、Shift+Enter 换行，高度随行数自适应（maxRows
   *  后内部滚动）。busy 时发送钮变停止钮（onStop）；busy
   *  期间 Enter 仍触发 onSubmit，插件决定排队或丢弃（宿主
   *  照常清空）。maxLength 超限发送钮禁用并红字计数。 */
  interface ComposerProps extends BaseProps {
    value?: string;
    placeholder?: string;
    /** 底栏左侧提示文案（如「Enter 发送，Shift+Enter 换行」）。 */
    hint?: string;
    busy?: boolean;
    disabled?: boolean;
    maxLength?: number;
    /** 自适应高度上限行数，默认 8（1–16）。 */
    maxRows?: number;
    chips?: ComposerChip[];
    onChipRemove?: (id: string) => void;
    /** 给了才显示附件按钮；点击回调（插件决定加什么上下文）。 */
    onAttach?: () => void;
    attachLabel?: string;
    onSubmit?: (value: string) => void;
    onStop?: () => void;
  }

  /** 宿主富组件：虚拟列表。children 为行（每行给稳定 key，
   *  高度缓存跟随身份而非位置）；只构建可见±缓冲行，变高行
   *  （Markdown 气泡）实测缓存、宽度变化失效；滚动锚定保证
   *  视口上方内容增高/重测不跳动；滚动条真实比例可拖拽；
   *  点击列表后 PageUp/PageDown/Home/End 分页。必须有确定
   *  高度：style.height 或父容器内 flex:1。行数上限 10000。 */
  interface VirtualListProps extends BaseProps {
    /** 未测行高估算（滚动条比例初值，实测后收敛），默认 64。 */
    estimatedItemHeight?: number;
    /** 跟随尾部：底部时新内容自动滚，上翻暂停、回到底恢复。
     *  缺省：给了 pinBottom 时为 true，否则 false。 */
    followTail?: boolean;
  }

  /** 任意宿主组件名（IntrinsicElements 兜底）的 props。 */
  interface IntrinsicProps extends BaseProps {
    [prop: string]: unknown;
  }

  // -------------------------------------------------------------------------
  // Hooks
  // 视图组件在打开与状态变化时重渲染；useEffect 在渲染后运行，可返回清理函数。
  // -------------------------------------------------------------------------

  type SetState<T> = (next: T | ((prev: T) => T)) => void;

  interface Ref<T> {
    current: T;
  }

  interface Hooks {
    useState<T>(initial: T | (() => T)): [T, SetState<T>];
    /** deps 省略 = 每次渲染后都运行；返回函数为清理函数（重跑前 / 卸载时调用）。 */
    useEffect(effect: () => void | (() => void), deps?: unknown[]): void;
    useMemo<T>(factory: () => T, deps: unknown[]): T;
    useRef<T>(initial: T): Ref<T>;
    useRef<T>(initial: T | null): Ref<T | null>;
    useCallback<T extends (...args: never[]) => unknown>(fn: T, deps: unknown[]): T;
  }

  // -------------------------------------------------------------------------
  // Host API 数据类型
  // -------------------------------------------------------------------------

  /** Host API 失败时 reject 的错误；code 可能存在，如 "permission_denied"。 */
  interface ObNoteError extends Error {
    code?: string;
  }

  interface NoteInfo {
    path: string;
    title: string;
    wordCount: number;
    tags: string[];
  }

  interface SearchHit {
    path: string;
    title: string;
    /** 命中次数。 */
    hits: number;
    snippet: string;
  }

  /** data.query 的结果行。properties 为 frontmatter 属性表。 */
  interface DataNote {
    path: string;
    title: string;
    tags: string[];
    properties: Record<string, unknown>;
  }

  /** data.query 参数：不带 source 查笔记（Bases 式）；带
   *  source={kind:"sqlite",path,table?} 查多维表记录
   *  （apiVersion 1.2，fields 投影、where 条件、sort/order、
   *  limit/offset 分页）。 */
  interface DataQueryParams {
    filter?: string;
    folder?: string;
    tag?: string;
    computed?: Record<string, string>;
    source?: { kind: "sqlite"; path: string; table?: string };
    fields?: string[];
    where?: Record<string, unknown>;
    sort?: string;
    order?: "asc" | "desc";
    limit?: number;
    offset?: number;
    [key: string]: unknown;
  }

  /** data.query 结果：笔记查询或多维表查询二选一。 */
  type DataQueryResult =
    | { notes: DataNote[]; total: number }
    | {
        source: { kind: "sqlite"; path: string };
        table: string;
        fields: { name: string; type: string }[];
        records: { id: number; values: Record<string, unknown> }[];
        total: number;
      };

  /** 富文档块节点（editor.getBlocks，apiVersion 1.1）。id 为路径 id
   *  （"0" / "0.2"），插入/删除/移动后会移位，写后请重新 getBlocks。
   *  readonly 块（未知/未建模）不可 update/delete/move。 */
  interface BlockNode {
    id: string;
    type: string;
    text: string;
    props: Record<string, unknown>;
    readonly: boolean;
    children: BlockNode[];
  }

  interface BlockTree {
    path: string;
    title: string;
    blocks: BlockNode[];
  }

  interface BlockSpec {
    type: "text" | "heading" | "bullet" | "ordered" | "todo" | "code" | "quote" | "callout" | "divider";
    text?: string;
    props?: { level?: number; done?: boolean; lang?: string; emoji?: string };
    children?: BlockSpec[];
  }

  interface InsertBlockParams {
    block: BlockSpec;
    afterId?: string;
    beforeId?: string;
    parentId?: string;
    index?: number;
  }

  interface UpdateBlockParams {
    id: string;
    /** 纯文本替换（行内格式重置）。 */
    text?: string;
    type?: BlockSpec["type"];
    props?: { done?: boolean; level?: number; lang?: string };
  }

  interface MoveBlockParams {
    id: string;
    afterId?: string;
    beforeId?: string;
    parentId?: string;
    index?: number;
  }

  interface BlockWriteResult {
    id: string;
    path: string;
    queued: boolean;
    summary: string;
  }

  interface ActiveNote {
    path: string;
    title: string;
    /** 当前选区文本，无选区为 null。 */
    selection: string | null;
  }

  interface AiMessage {
    role: "system" | "user" | "assistant";
    content: string;
  }

  interface AiCompleteOptions {
    /** 单轮提问；与 messages 至少给一个（prompt 追加为最后一条 user）。 */
    prompt?: string;
    system?: string;
    /** 多轮历史（≤64 条、总 ≤60000 字符），聊天插件用。 */
    messages?: AiMessage[];
    maxTokens?: number;
    /** 兼容形态：结果带 chunks 分片数组。 */
    stream?: boolean;
    /** 真流式：provider 文本逐段回调（宿主 tick 合并，约 120ms 一批）。 */
    onChunk?: (delta: string) => void;
    /** 生成超时（毫秒，1000–300000，默认 120000），超时 reject code "timeout"。 */
    timeoutMs?: number;
  }

  interface AiCompleteResult {
    text: string;
    chunks?: string[];
    model?: string;
    provider?: string;
  }

  /** ai.complete 返回的 Promise 带 cancel()：停止生成，
   *  Promise 以 code "cancelled" reject；已 onChunk 送达的
   *  部分文本保留在调用方。 */
  type AiCompleteHandle = Promise<AiCompleteResult> & { cancel: () => void };

  interface FetchOptions {
    method?: string;
    headers?: Record<string, string>;
    body?: string;
  }

  interface FetchResult {
    status: number;
    headers: Record<string, string>;
    body: string;
    /** body 能解析为 JSON 时的解析结果，否则为 null。 */
    json: unknown;
    /** 跟随重定向后的最终 URL。 */
    finalUrl: string;
  }

  /** noteChanged 事件载荷：保存、插件更新 / 重命名时触发。 */
  interface NoteChangedEvent {
    path: string;
    /** 多次变化被合并为一次通知时为 true。 */
    coalesced?: boolean;
    /** 重命名时为原路径。 */
    renamedFrom?: string;
  }

  interface ActiveNoteChangedEvent {
    path: string;
  }

  /** 宿主事件名（须先在 manifest contributes.events 里声明并获批对应权限）。 */
  type EventName = "noteChanged" | "activeNoteChanged" | (string & {});

  /** 视图组件收到的 props（宿主注入，具体字段以宿主版本为准）。 */
  interface ViewProps {
    viewId?: string;
    [key: string]: unknown;
  }

  /** 代码块组件收到的 props：source 为代码块原文。 */
  interface CodeBlockProps {
    source: string;
    [key: string]: unknown;
  }

  // -------------------------------------------------------------------------
  // obnote 全局对象
  // 注册类方法（commands/views/settings/codeBlocks/events）同步调用；
  // 其余 Host API 全部返回 Promise。权限在 manifest 里声明、启用时逐项审批，
  // 每次调用宿主还会复检，缺权限 reject（error.code === "permission_denied"）。
  // -------------------------------------------------------------------------

  interface Host {
    commands: {
      /** 注册 manifest contributes.commands 里声明的命令 handler。 */
      register(id: string, handler: (args: Record<string, unknown>) => void | Promise<void>): void;
    };
    views: {
      /** 注册 manifest contributes.views 里声明的视图组件。 */
      register(id: string, component: Component<ViewProps>): void;
    };
    settings: {
      /** 注册设置页组件（manifest 需声明 settingsPage）。 */
      register(component: Component<Record<string, unknown>>): void;
    };
    events: {
      /** 订阅 manifest contributes.events 里声明的宿主事件。 */
      on(event: "noteChanged", handler: (e: NoteChangedEvent) => void | Promise<void>): void;
      on(event: "activeNoteChanged", handler: (e: ActiveNoteChangedEvent) => void | Promise<void>): void;
      on(event: EventName, handler: (e: Record<string, unknown>) => void | Promise<void>): void;
    };
    codeBlocks: {
      /** 注册代码块渲染组件，language 为围栏语言名（如 "taskboard"）。 */
      register(language: string, component: Component<CodeBlockProps>): void;
    };

    // <contract:host> 由 scripts/gen-contract.py 从 docs/contract.json 生成，勿手改；改 contract 后重跑生成器。
    vault: {
      /** 列出 Vault 全部笔记（路径/标题/字数/标签）。 */
      listNotes(): Promise<{ notes: NoteInfo[] }>;
      /** 读取一篇笔记全文。 */
      readNote(path: string): Promise<{ path: string; content: string }>;
      /** 新建笔记（经宿主安全写通道）。 */
      createNote(path: string, content: string): Promise<void>;
      /** 覆盖写一篇笔记全文。 */
      updateNote(path: string, content: string): Promise<void>;
      /** 删除笔记（移入 .trash，可恢复）。 */
      deleteNote(path: string): Promise<void>;
      /** 重命名/移动笔记并重写全库链接。 */
      renameNote(from: string, to: string): Promise<void>;
      /** 全文搜索（标题/标签/正文）。 */
      search(query: string, limit?: number): Promise<{ hits: SearchHit[] }>;
    };

    data: {
      /** 按标签/属性等条件查询笔记（Bases 式数据查询）；带 source 时查询多维表（.sqlite）记录。apiVersion 1.2。 */
      query(params: DataQueryParams): Promise<DataQueryResult>;
      /** 读取笔记 frontmatter 属性表。 */
      getProperties(path: string): Promise<{ properties: Record<string, unknown> }>;
      /** 写单个 frontmatter 属性（null 删除）。 */
      setProperty(path: string, key: string, value: unknown): Promise<void>;
    };

    editor: {
      /** 当前活动笔记，无则为 null（TSX 侧另带 selection）。 */
      getActiveNote(): Promise<ActiveNote | null>;
      /** 编辑器当前选区文本。 */
      getSelection(): Promise<{ text: string }>;
      /** 在光标处插入文本。 */
      insertText(text: string): Promise<void>;
      /** 以文本替换当前选区。 */
      replaceSelection(text: string): Promise<void>;
      /** 按字节偏移或行列定位光标。 */
      setCursor(pos: { offset: number } | { line: number; column: number }): Promise<void>;
      /** 读取当前富文档（.xml）块树（id/type/text/props/readonly/children）。apiVersion 1.1。 */
      getBlocks(): Promise<BlockTree>;
      /** 向当前富文档插入块（缺省追加到文末）。apiVersion 1.1。 */
      insertBlock(params: InsertBlockParams): Promise<BlockWriteResult>;
      /** 更新当前富文档某块的文本/类型/属性。apiVersion 1.1。 */
      updateBlock(params: UpdateBlockParams): Promise<BlockWriteResult>;
      /** 删除当前富文档某块（含子树）。apiVersion 1.1。 */
      deleteBlock(id: string): Promise<BlockWriteResult>;
      /** 移动当前富文档某块（含子树）到新位置。apiVersion 1.1。 */
      moveBlock(params: MoveBlockParams): Promise<BlockWriteResult>;
    };

    ui: {
      /** 在状态栏显示一条提示。 */
      notice(message: string): Promise<void>;
      /** 设置本插件状态栏项文本（manifest 需声明 contributes.statusBar）。 */
      setStatusBar(text: string): Promise<void>;
      /** 打开一篇笔记。 */
      openNote(path: string, options?: { newTab?: boolean }): Promise<void>;
      /** 打开 manifest contributes.views 里声明的视图。 */
      openView(viewId: string): Promise<void>;
      /** 动态更新本插件视图标题/图标。 */
      setViewTitle(viewId: string, title: string, icon?: string): Promise<void>;
    };

    storage: {
      /** 插件私有键值存储读取；键不存在返回 null（TSX 侧直接返回 value）。 */
      get<T = unknown>(key: string): Promise<T | null>;
      /** 插件私有键值存储写入（更新/重装保留）。 */
      set(key: string, value: unknown): Promise<void>;
    };

    secrets: {
      /** 读取本插件保存在系统钥匙串中的密钥（仅本插件命名空间）。 */
      get(key: string): Promise<string | null>;
      /** 把密钥（如第三方 API Key）存入系统钥匙串，不要放进 storage/data.json。 */
      set(key: string, value: string): Promise<void>;
      /** 删除本插件保存的密钥。 */
      delete(key: string): Promise<void>;
    };

    net: {
      /** 经宿主发 HTTP 请求（域名受 manifest networkDomains 白名单约束）。 */
      fetch(url: string, options?: FetchOptions): Promise<FetchResult>;
    };

    clipboard: {
      /** 读取系统剪贴板（仅命令/事件/定时入口）。 */
      read(): Promise<{ text: string }>;
      /** 写入系统剪贴板。 */
      write(text: string): Promise<void>;
    };

    ai: {
      /** 调用宿主配置的 AI 模型做一次补全，支持 onChunk 真流式与 cancel（插件拿不到 Key）。 */
      complete(options: AiCompleteOptions): AiCompleteHandle;
    };

    /** 插件字符串表（manifest contributes.localizations）按应用语言取文案；obnote.locale() 取当前应用语言（"zh" | "en"）。 */
    t(key: string): Promise<string>;
    /** 插件字符串表（manifest contributes.localizations）按应用语言取文案；obnote.locale() 取当前应用语言（"zh" | "en"）。 */
    locale(): Promise<string>;
    /** 同步日志（唯一不返回 Promise 的 Host API；console.log/warn/error 同路）。 */
    log(message: string): void;
    // </contract:host>
  }
}

// ---------------------------------------------------------------------------
// 全局变量：obnote 对象、组件、hooks 不 import 也能直接用。
// ---------------------------------------------------------------------------

declare const obnote: ObNote.Host;

declare const View: ObNote.Component<ObNote.ContainerProps>;
declare const Row: ObNote.Component<ObNote.ContainerProps>;
declare const Column: ObNote.Component<ObNote.ContainerProps>;
declare const Card: ObNote.Component<ObNote.CardProps>;
declare const Text: ObNote.Component<ObNote.TextProps>;
declare const Heading: ObNote.Component<ObNote.HeadingProps>;
declare const Button: ObNote.Component<ObNote.ButtonProps>;
declare const Input: ObNote.Component<ObNote.InputProps>;
declare const Textarea: ObNote.Component<ObNote.TextareaProps>;
declare const Toggle: ObNote.Component<ObNote.ToggleProps>;
declare const Checkbox: ObNote.Component<ObNote.CheckboxProps>;
declare const Select: ObNote.Component<ObNote.SelectProps>;
declare const List: ObNote.Component<ObNote.ListProps>;
declare const Table: ObNote.Component<ObNote.TableProps>;
declare const Badge: ObNote.Component<ObNote.BadgeProps>;
declare const Progress: ObNote.Component<ObNote.ProgressProps>;
declare const Divider: ObNote.Component<ObNote.DividerProps>;
declare const Image: ObNote.Component<ObNote.ImageProps>;
declare const Calendar: ObNote.Component<ObNote.CalendarProps>;
declare const Menu: ObNote.Component<ObNote.MenuProps>;
declare const DatePicker: ObNote.Component<ObNote.DatePickerProps>;
declare const Editable: ObNote.Component<ObNote.EditableProps>;
declare const Markdown: ObNote.Component<ObNote.MarkdownProps>;
declare const Composer: ObNote.Component<ObNote.ComposerProps>;
declare const VirtualList: ObNote.Component<ObNote.VirtualListProps>;

declare const useState: ObNote.Hooks["useState"];
declare const useEffect: ObNote.Hooks["useEffect"];
declare const useMemo: ObNote.Hooks["useMemo"];
declare const useRef: ObNote.Hooks["useRef"];
declare const useCallback: ObNote.Hooks["useCallback"];

// ---------------------------------------------------------------------------
// JSX 命名空间（最小可用版）：元素类型为 ObNote.Node，
// IntrinsicElements 放行任意宿主组件名，children 走通用 props。
// ---------------------------------------------------------------------------

declare namespace JSX {
  type Element = ObNote.Node;
  interface IntrinsicElements {
    [elemName: string]: ObNote.IntrinsicProps;
  }
  interface ElementChildrenAttribute {
    children: Record<string, never>;
  }
}

// ---------------------------------------------------------------------------
// 模块 "obnote"：显式 import 组件 / hooks / 类型时走这里。
// 注意 obnote 对象本身不在模块导出里，它是全局变量。
// ---------------------------------------------------------------------------

declare module "obnote" {
  export const View: ObNote.Component<ObNote.ContainerProps>;
  export const Row: ObNote.Component<ObNote.ContainerProps>;
  export const Column: ObNote.Component<ObNote.ContainerProps>;
  export const Card: ObNote.Component<ObNote.CardProps>;
  export const Text: ObNote.Component<ObNote.TextProps>;
  export const Heading: ObNote.Component<ObNote.HeadingProps>;
  export const Button: ObNote.Component<ObNote.ButtonProps>;
  export const Input: ObNote.Component<ObNote.InputProps>;
  export const Textarea: ObNote.Component<ObNote.TextareaProps>;
  export const Toggle: ObNote.Component<ObNote.ToggleProps>;
  export const Checkbox: ObNote.Component<ObNote.CheckboxProps>;
  export const Select: ObNote.Component<ObNote.SelectProps>;
  export const List: ObNote.Component<ObNote.ListProps>;
  export const Table: ObNote.Component<ObNote.TableProps>;
  export const Badge: ObNote.Component<ObNote.BadgeProps>;
  export const Progress: ObNote.Component<ObNote.ProgressProps>;
  export const Divider: ObNote.Component<ObNote.DividerProps>;
  export const Image: ObNote.Component<ObNote.ImageProps>;
  export const Calendar: ObNote.Component<ObNote.CalendarProps>;
  export const Menu: ObNote.Component<ObNote.MenuProps>;
  export const DatePicker: ObNote.Component<ObNote.DatePickerProps>;
  export const Editable: ObNote.Component<ObNote.EditableProps>;
  export const Markdown: ObNote.Component<ObNote.MarkdownProps>;
  export const Composer: ObNote.Component<ObNote.ComposerProps>;
  export const VirtualList: ObNote.Component<ObNote.VirtualListProps>;

  export const useState: ObNote.Hooks["useState"];
  export const useEffect: ObNote.Hooks["useEffect"];
  export const useMemo: ObNote.Hooks["useMemo"];
  export const useRef: ObNote.Hooks["useRef"];
  export const useCallback: ObNote.Hooks["useCallback"];

  export type Node = ObNote.Node;
  export type Element = ObNote.Element;
  export type Color = ObNote.Color;
  export type Style = ObNote.Style;
  export type BaseProps = ObNote.BaseProps;
  export type Component<P> = ObNote.Component<P>;
  export type ContainerProps = ObNote.ContainerProps;
  export type CardProps = ObNote.CardProps;
  export type TextProps = ObNote.TextProps;
  export type HeadingProps = ObNote.HeadingProps;
  export type ButtonProps = ObNote.ButtonProps;
  export type InputProps = ObNote.InputProps;
  export type TextareaProps = ObNote.TextareaProps;
  export type ToggleProps = ObNote.ToggleProps;
  export type CheckboxProps = ObNote.CheckboxProps;
  export type SelectOption = ObNote.SelectOption;
  export type SelectProps = ObNote.SelectProps;
  export type ListItem = ObNote.ListItem;
  export type ListProps = ObNote.ListProps;
  export type TableProps = ObNote.TableProps;
  export type BadgeProps = ObNote.BadgeProps;
  export type ProgressProps = ObNote.ProgressProps;
  export type DividerProps = ObNote.DividerProps;
  export type ImageProps = ObNote.ImageProps;
  export type CalendarEntry = ObNote.CalendarEntry;
  export type CalendarProps = ObNote.CalendarProps;
  export type MenuItem = ObNote.MenuItem;
  export type MenuProps = ObNote.MenuProps;
  export type DatePickerProps = ObNote.DatePickerProps;
  export type EditableProps = ObNote.EditableProps;
  export type MarkdownProps = ObNote.MarkdownProps;
  export type ComposerProps = ObNote.ComposerProps;
  export type AiCompleteOptions = ObNote.AiCompleteOptions;
  export type AiCompleteHandle = ObNote.AiCompleteHandle;
  export type SetState<T> = ObNote.SetState<T>;
  export type Ref<T> = ObNote.Ref<T>;
  export type ObNoteError = ObNote.ObNoteError;
  export type NoteInfo = ObNote.NoteInfo;
  export type SearchHit = ObNote.SearchHit;
  export type DataNote = ObNote.DataNote;
  export type DataQueryParams = ObNote.DataQueryParams;
  export type DataQueryResult = ObNote.DataQueryResult;
  export type ActiveNote = ObNote.ActiveNote;
  export type BlockNode = ObNote.BlockNode;
  export type BlockTree = ObNote.BlockTree;
  export type BlockSpec = ObNote.BlockSpec;
  export type FetchOptions = ObNote.FetchOptions;
  export type FetchResult = ObNote.FetchResult;
  export type NoteChangedEvent = ObNote.NoteChangedEvent;
  export type ActiveNoteChangedEvent = ObNote.ActiveNoteChangedEvent;
  export type EventName = ObNote.EventName;
  export type ViewProps = ObNote.ViewProps;
  export type CodeBlockProps = ObNote.CodeBlockProps;
  export type Host = ObNote.Host;
}

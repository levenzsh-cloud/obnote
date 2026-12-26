//! obnote — S0 spike: a pure-Rust GPUI desktop notes app with an
//! Obsidian-style layout (ribbon / sidedocks / tabbed workspace / status
//! bar / command palette) over a folder of Markdown files.
//!
//! Run: `cargo run -- [vault-path]` (defaults to ./sample-vault).
//! Set OBNOTE_DEMO=palette to start with the command palette open
//! (used for screenshot verification).

mod ai;
mod ai_generate;
mod ai_ui;
mod anim;
mod assets;
mod base;
#[allow(dead_code)] // bench budgets run via the ignored gate test
mod bench;
#[allow(dead_code)] // format API surface (tests + future plugin API)
mod canvas;
mod canvas_ui;
mod changeset_store;
mod contract_gen;
mod csv_import;
mod data_ui;
mod declarative;
mod editor;
mod find_replace;
mod fold;
#[allow(dead_code)] // graph API surface (tests + future plugin API)
mod github_install;
mod graph;
mod graph_ui;
mod hotkeys;
mod icons;
mod index;
mod markdown;
mod market;
mod market_ui;
mod mcp_client;
mod mcp_server;
mod mcp_ui;
mod md_convert;
mod menu;
mod plugin;
mod plugin_api;
mod plugin_host;
mod properties;
// Ported engine: keep upstream API surface for later slices/sync.
#[allow(dead_code)]
mod qbase;
mod qbase_field_panel;
mod qbase_query;
mod qbase_ui;
mod qdoc;
mod qdoc_blocks;
mod qdoc_index;
mod qdoc_ui;
mod reading;
mod release;
mod rendering;
mod schema_calendar;
mod schema_drag;
mod schema_markdown;
mod schema_popover;
mod schema_ui;
mod schema_virtual;
mod scrollbar;
mod secrets;
mod settings;
mod templates;
mod theme;
mod tree_select;
mod tsx;
mod tsx_transpile;
mod vault;
mod vaultfs;
mod watcher;
mod welcome_ui;
mod when;
mod workspace;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    canvas, div, point, prelude::*, px, rgb, size, AnyElement, App, Bounds, ClickEvent,
    ClipboardItem, Context, CursorStyle, Div, ElementInputHandler, Entity, EntityInputHandler,
    FocusHandle, Font, FontStyle, FontWeight, HighlightStyle, Hsla, InteractiveText, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollHandle, SharedString,
    Stateful, StyledText, TextRun, UTF16Selection, UnderlineStyle, Window, WindowBounds,
    WindowControlArea, WindowOptions, WrappedLine,
};
use gpui_platform::application;

use editor::{
    display_line, link_at, task_checkbox_range, toggle_task_line, EditorMode, EditorState,
    InlineTarget, SpanKind,
};
use icons::icon;
use index::{NoteEntry, VaultIndex};
use markdown::{Block, Span};
use plugin::{CommandAction, PluginOptions, Registry, ViewPlacement};
use plugin_host::{DiscoveredPlugin, Effect, HostContext, PluginRuntime, TrustStore};
use settings::{DefaultEditor, DefaultMode, LinkFormat, Settings, ThemeKind, WorkspaceState};
use vault::TreeNode;
use workspace::{Leaf, NavHistory, Node, OpenMode, SplitDir, TabMode};

/// Design tokens mirroring Obsidian's default themes. Every color in the
/// UI comes from here; accent is user-configurable in settings.
#[derive(Clone, Copy)]
struct Theme {
    bg_primary: u32,
    bg_primary_alt: u32,
    bg_secondary: u32,
    header_bg: u32,
    bg_hover: u32,
    bg_active: u32,
    border: u32,
    text: u32,
    text_muted: u32,
    text_faint: u32,
    accent: u32,
    accent_deep: u32,
    modal_bg: u32,
    modal_border: u32,
    code_bg: u32,
    code_fg: u32,
    inline_code_bg: u32,
    inline_code_fg: u32,
    scrim: f32,
    radius: f32,
    density: f32,
}

impl Theme {
    fn from_resolved(r: theme::ResolvedTheme) -> Theme {
        Theme {
            bg_primary: r.bg_primary,
            bg_primary_alt: r.bg_primary_alt,
            bg_secondary: r.bg_secondary,
            header_bg: r.header_bg,
            bg_hover: r.bg_hover,
            bg_active: r.bg_active,
            border: r.border,
            text: r.text,
            text_muted: r.text_muted,
            text_faint: r.text_faint,
            accent: r.accent,
            accent_deep: r.accent_deep,
            modal_bg: r.modal_bg,
            modal_border: r.modal_border,
            code_bg: r.code_bg,
            code_fg: r.code_fg,
            inline_code_bg: r.inline_code_bg,
            inline_code_fg: r.inline_code_fg,
            scrim: r.scrim,
            radius: r.radius,
            density: r.density,
        }
    }
}

/// System font stack (L3): platform UI font first (Obsidian's
/// -apple-system / Segoe UI feel), CJK fallbacks after it so
/// Chinese text never drops to a mismatched default. GPUI's
/// ".SystemUIFont" names the macOS system font; on Linux the
/// Noto CJK family leads, matching the previous look.
pub(crate) fn ui_font() -> Font {
    let (family, fallbacks): (&str, &[&str]) = if cfg!(target_os = "macos") {
        (
            ".SystemUIFont",
            &["PingFang SC", "Hiragino Sans GB", "Noto Sans CJK SC"],
        )
    } else if cfg!(target_os = "windows") {
        (
            "Segoe UI",
            &["Microsoft YaHei UI", "Microsoft YaHei", "Noto Sans CJK SC"],
        )
    } else {
        (
            "Noto Sans CJK SC",
            &["Noto Sans", "PingFang SC", "Microsoft YaHei"],
        )
    };
    let mut font = gpui::font(family);
    font.fallbacks = Some(gpui::FontFallbacks::from_fonts(
        fallbacks.iter().map(|f| f.to_string()).collect(),
    ));
    font
}

pub(crate) fn mono_font() -> Font {
    let (family, fallbacks): (&str, &[&str]) = if cfg!(target_os = "macos") {
        (
            "SF Mono",
            &["Menlo", "Noto Sans Mono CJK SC", "PingFang SC"],
        )
    } else if cfg!(target_os = "windows") {
        ("Consolas", &["Microsoft YaHei UI", "Noto Sans Mono CJK SC"])
    } else {
        (
            "Noto Sans Mono CJK SC",
            &["DejaVu Sans Mono", "Noto Sans CJK SC"],
        )
    };
    let mut font = gpui::font(family);
    font.fallbacks = Some(gpui::FontFallbacks::from_fonts(
        fallbacks.iter().map(|f| f.to_string()).collect(),
    ));
    font
}

#[derive(Clone, Copy, PartialEq)]
enum LeftView {
    Files,
    Search,
    Bookmarks,
    Assets,
}

impl LeftView {
    fn as_str(&self) -> &'static str {
        match self {
            LeftView::Files => "files",
            LeftView::Search => "search",
            LeftView::Bookmarks => "bookmarks",
            LeftView::Assets => "assets",
        }
    }
    fn from_str(s: &str) -> LeftView {
        match s {
            "search" => LeftView::Search,
            "bookmarks" => LeftView::Bookmarks,
            "assets" => LeftView::Assets,
            _ => LeftView::Files,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum RightView {
    Outline,
    Links,
    Tags,
    Ai,
    Review,
}

impl RightView {
    fn as_str(&self) -> &'static str {
        match self {
            RightView::Outline => "outline",
            RightView::Links => "links",
            RightView::Tags => "tags",
            RightView::Ai => "ai",
            RightView::Review => "review",
        }
    }
    fn from_str(s: &str) -> RightView {
        match s {
            "links" => RightView::Links,
            "tags" => RightView::Tags,
            "ai" => RightView::Ai,
            "review" => RightView::Review,
            _ => RightView::Outline,
        }
    }
}

/// Editor snippet completion popup (contributes.snippets): items
/// whose trigger starts with the typed prefix, the byte range the
/// prefix occupies (replaced on accept), and the selection.
#[derive(Clone)]
struct SnippetPopup {
    items: Vec<plugin::SnippetDef>,
    selected: usize,
    range: Range<usize>,
    typed: String,
}

#[derive(Clone, Copy, PartialEq)]
enum PaletteMode {
    Commands,
    Notes,
    Rename,
    Merge,
    Templates,
}

#[derive(Clone, Copy, PartialEq)]
enum SettingsPage {
    Editor,
    FilesLinks,
    Appearance,
    Hotkeys,
    CorePlugins,
    CommunityPlugins,
    Ai,
    Mcp,
    About,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum TextField {
    NewNoteFolder,
    AttachmentFolder,
    HotkeySearch,
    TemplateFolder,
    DefaultTemplate,
    AiBaseUrl,
    AiModel,
    AiApiKey,
    AiEmbedding,
    AiTemperature,
    AiMaxTokens,
    AiAgentSteps,
    McpClientName,
    McpClientCommand,
    McpClientArgs,
    McpClientUrl,
    McpClientToken,
    MarketSearch,
    RegistryUrl,
    GithubRepo,
    GithubTag,
    ThemeImportPath,
    WelcomeNewPath,
    WelcomeOpenPath,
    VaultNewName,
    VaultNewParent,
    VaultOpenPath,
}

/// An in-progress mouse drag: sidebar resize, split divider, or a
/// settings slider. Geometry is captured at drag start so move events
/// only need the pointer position.
#[derive(Clone, Copy)]
enum Drag {
    LeftSidebar {
        start_x: f32,
        start_w: f32,
    },
    RightSidebar {
        start_x: f32,
        start_w: f32,
    },
    Split {
        id: u64,
        dir: SplitDir,
        origin: f32,
        extent: f32,
    },
    Slider {
        kind: SliderKind,
        x0: f32,
        width: f32,
    },
    /// Drag-resizing a modal from its bottom-right handle: the
    /// top-left stays put, size follows the pointer 1:1.
    ModalResize {
        kind: ModalKind,
        start_x: f32,
        start_y: f32,
        start_w: f32,
        start_h: f32,
    },
    /// Drag-moving a modal by its title zone. Position is clamped
    /// inside the window (captured at drag start) and persisted.
    ModalMove {
        kind: ModalKind,
        start_x: f32,
        start_y: f32,
        start_pos: (f32, f32),
        modal_w: f32,
        modal_h: f32,
        win_w: f32,
        win_h: f32,
    },
}

#[derive(Clone, Copy, PartialEq)]
enum ModalKind {
    Settings,
    Market,
}

#[derive(Clone, Copy, PartialEq)]
enum CopyKind {
    Relative,
    Absolute,
    Wikilink,
}

/// Every context-menu entry maps to one of these; the menu model in
/// menu.rs stays UI-only (ids), actions live here.
#[derive(Clone)]
enum MenuAction {
    TabClose {
        leaf: u64,
        idx: usize,
    },
    TabCloseOthers {
        leaf: u64,
        idx: usize,
    },
    TabCloseRight {
        leaf: u64,
        idx: usize,
    },
    TabCloseAll {
        leaf: u64,
    },
    TabPin {
        leaf: u64,
        idx: usize,
    },
    TabMode {
        leaf: u64,
        idx: usize,
        mode: EditorMode,
    },
    TabFind {
        leaf: u64,
    },
    TabSplit {
        leaf: u64,
        idx: usize,
        dir: SplitDir,
    },
    TabRename {
        leaf: u64,
        idx: usize,
    },
    TabBookmark {
        idx_rel: String,
    },
    TabMerge {
        source: String,
    },
    TabAddProperty {
        leaf: u64,
        idx: usize,
    },
    CopyPath {
        rel: String,
        kind: CopyKind,
    },
    RevealInTree {
        rel: String,
    },
    OpenRightView {
        view: RightView,
    },
    OpenDefault {
        rel: String,
    },
    RevealOs {
        rel: String,
    },
    DeleteNote {
        rel: String,
    },
    FileOpen {
        rel: String,
    },
    FileOpenNewTab {
        rel: String,
    },
    FileSplit {
        rel: String,
        dir: SplitDir,
    },
    FileRename {
        rel: String,
    },
    FolderNewNote {
        dir: String,
    },
    FolderNewFolder {
        dir: String,
    },
    EditorCut,
    EditorCopy,
    EditorPaste,
    EditorSelectAll,
    EditorBold,
    EditorItalic,
    EditorInsertLink,
    TabListPick {
        leaf: u64,
        idx: usize,
    },
    MoreMode {
        leaf: u64,
        mode: EditorMode,
    },
    MoreSplit {
        leaf: u64,
        dir: SplitDir,
    },
    MoreCloseSplit {
        leaf: u64,
    },
    MoreCloseTab {
        leaf: u64,
    },
    MoreRename {
        leaf: u64,
    },
    MoreSettings,
    FolderRename {
        rel: String,
    },
    FolderDelete {
        rel: String,
    },
    TreeNewNote,
    TreeNewFolder,
    TreeNewQBase,
    FolderNewQBase {
        dir: String,
    },
    TreeNewQDoc,
    FolderNewQDoc {
        dir: String,
    },
    QBaseSelect {
        rel: String,
        rec: u64,
        fid: u64,
        opt: Option<u64>,
    },
    QBaseSelectNew {
        rel: String,
        rec: u64,
        fid: u64,
    },
    QBaseDeleteField {
        rel: String,
        fid: u64,
    },
    QBaseDeleteRow {
        rel: String,
        rec: u64,
    },
    QBaseAddView {
        rel: String,
        kind: qbase::table_model::ViewKind,
    },
    QBaseRenameView {
        rel: String,
        vid: u64,
    },
    QBaseDuplicateView {
        rel: String,
        vid: u64,
    },
    QBaseDeleteView {
        rel: String,
        vid: u64,
    },
    /// 看板分组字段 / 日历日期字段选择（fid None = 清除结束字段）。
    QBaseViewField {
        rel: String,
        vid: u64,
        slot: &'static str,
        fid: Option<u64>,
    },
    QBaseFieldRename {
        rel: String,
        fid: u64,
    },
    /// 打开飞书式字段编辑面板（锚点为菜单位置）。
    QBaseFieldEdit {
        rel: String,
        fid: u64,
        x: f32,
        y: f32,
    },
    QBaseFieldType {
        rel: String,
        fid: u64,
        ty: qbase::table_model::FieldType,
    },
    QBaseFieldHide {
        rel: String,
        vid: u64,
        fid: u64,
    },
    QBaseFieldInsert {
        rel: String,
        at: usize,
        ty: qbase::table_model::FieldType,
    },
    QBaseDeleteSelected {
        rel: String,
    },
    TabLinkTo {
        leaf: u64,
        target: Option<u64>,
    },
    ReadingCopy,
    ReadingSelectAll,
    /// Move the current tree selection into `target` folder
    /// ("" = vault root); sources come from the selection, which
    /// right-click has already normalized to the clicked item(s).
    MoveTreeItems {
        target: String,
    },
    DeleteTreeSelection,
    PropSetType {
        key: String,
        ty: properties::PropType,
    },
    PropDelete {
        rel: String,
        key: String,
    },
    AiInline {
        action: String,
    },
    GraphLocal {
        rel: String,
    },
    GraphResetView,
    GraphToggleLocal,
    CanvasAddText,
    CanvasAddFile,
    CanvasAddLink,
    CanvasAddGroup,
    CanvasDuplicate,
    CanvasDelete,
    CanvasColor {
        color: Option<String>,
    },
    CanvasBringFront,
    CanvasSendBack,
    CanvasZoomFit,
    CanvasZoomReset,
    PluginMenu {
        plugin_id: String,
        command_id: String,
        context: serde_json::Value,
    },
    /// Schema `menu` node item chosen: fire the node's event back
    /// into the owning plugin view with `{id, payload}`.
    PluginSchema {
        plugin_id: String,
        view_id: String,
        event: String,
        payload: serde_json::Value,
    },
}

/// Open plugin date-picker popover (schema `date-picker` node).
/// The panel is a root overlay (render_plugin_popover); choosing
/// a day fires `event` into the owning plugin view.
struct PluginPopover {
    plugin_id: String,
    view_id: String,
    event: String,
    x: f32,
    y: f32,
    state: schema_popover::DatePickerState,
    allow_clear: bool,
    clear_label: String,
    today_label: String,
}

struct OpenMenu {
    x: f32,
    y: f32,
    items: Vec<menu::MenuItem>,
    actions: HashMap<String, MenuAction>,
    selected: Option<usize>,
    submenu: Option<usize>,
    sub_selected: Option<usize>,
}

#[derive(Clone)]
enum ConfirmAction {
    DeleteNote(String),
    DeleteFolder(String),
    /// Batch delete from the tree: (rel, is_dir) items.
    DeleteTreeItems(Vec<(String, bool)>),
    DeleteAsset(String),
    Merge {
        source: String,
        target: String,
    },
    /// Canvas link card: open this (already scheme-validated) URL in
    /// the system browser after confirmation.
    OpenExternalUrl(String),
}

struct ConfirmState {
    title: String,
    body: String,
    confirm_label: String,
    action: ConfirmAction,
}

struct FindState {
    leaf: u64,
    query: String,
    current: usize,
    /// Keyboard owner while true; clicking elsewhere blurs the bar
    /// (it stays open, Obsidian-style) instead of hijacking typing.
    focused: bool,
    /// Replace row (Ctrl/Cmd+H): replacement text, which field owns
    /// typing (Tab switches), and the Aa / .* toggles.
    replacement: String,
    replace_open: bool,
    focus_replace: bool,
    case_sensitive: bool,
    use_regex: bool,
    /// Transient result message ("已替换 N 处" / "无匹配").
    message: Option<String>,
}

impl FindState {
    fn options(&self) -> find_replace::FindOptions {
        find_replace::FindOptions {
            case_sensitive: self.case_sensitive,
            regex: self.use_regex,
        }
    }
}

/// In-progress scrollbar thumb drag (overlay scrollbar, L2).
struct ScrollbarDrag {
    id: String,
    handle: ScrollHandle,
    /// Pointer offset inside the thumb at grab time.
    grab_dy: f32,
}

/// The single keyboard owner among inline text inputs. Exactly one
/// input owns plain typing at a time; `set_active_input` blurs (and
/// where Obsidian commits, commits) the previous owner, and clicking
/// anywhere that is not an input clears it. Esc unwinds one layer:
/// menu > confirm > modal > palette > settings > active input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveInput {
    None,
    Search,
    Find,
    Ai,
    Prop,
    Plugin,
    SettingsField,
    Palette,
    TreeRename,
    BaseCell,
    AssetRename,
}

/// Reading-mode text selection (L3 cross-block): anchor/head are
/// (block index, byte offset into the block's plain text) points;
/// block indices are markdown::parse indices. Select-all is just
/// anchor=(0,0), head=(last block, end).
#[derive(Clone)]
struct ReadingSel {
    leaf: u64,
    rel: String,
    anchor: reading::SelPoint,
    head: reading::SelPoint,
}

/// In-progress sidebar slide (L3): displayed width interpolates
/// from `from` to `to` over anim::SIDEBAR_MS; content renders at
/// its final width inside a clipped container (no reflow jitter).
#[derive(Clone, Copy)]
struct SidebarAnim {
    from: f32,
    to: f32,
    start: Instant,
}

enum EditorHit {
    Task {
        rel: String,
        line: usize,
    },
    Link {
        target: String,
        external: bool,
        range: Range<usize>,
        line: usize,
    },
    Tag {
        tag: String,
        line: usize,
    },
}

/// Inline rename in the file tree (new note/folder, F2-style rename).
struct TreeRename {
    rel: String,
    buffer: String,
    is_dir: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum TabDrop {
    Reorder {
        leaf: u64,
        insert: usize,
    },
    Split {
        leaf: u64,
        dir: SplitDir,
        before: bool,
    },
}

/// In-progress file-tree drag (move selected items to a folder).
/// `target` is the hovered destination folder ("" = vault root);
/// validity is judged by tree_select::plan_move at render/drop.
struct TreeDrag {
    sources: Vec<String>,
    start_x: f32,
    start_y: f32,
    x: f32,
    y: f32,
    active: bool,
    target: Option<String>,
    /// Pointer position of the last row hover, so the tree
    /// container's own mouse-move (blank area = root) can tell
    /// whether a row already claimed this move event.
    hover_pos: Option<(f32, f32)>,
}

struct TabDrag {
    leaf: u64,
    idx: usize,
    rel: String,
    title: String,
    start_x: f32,
    start_y: f32,
    x: f32,
    y: f32,
    active: bool,
    target: Option<TabDrop>,
}

/// Case-insensitive substring matches (byte ranges), non-overlapping.
fn find_matches(text: &str, query: &str) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    let hay = text.to_lowercase();
    let needle = query.to_lowercase();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(pos) = hay[from..].find(&needle) {
        let start = from + pos;
        // Lowercasing can change byte lengths for a few chars; only
        // accept matches that land on char boundaries of the original.
        if text.is_char_boundary(start) && text.is_char_boundary(start + needle.len()) {
            out.push(start..start + needle.len());
        }
        from = start + needle.len().max(1);
        if from >= hay.len() {
            break;
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum SliderKind {
    EditorFontSize,
    LineWidth,
    UiFontSize,
}

/// Shaped-line cache for one leaf's editor, rebuilt each render and used
/// for mouse hit-testing and IME candidate-window bounds.
#[derive(Clone)]
struct LineLayoutInfo {
    /// Source line index (hidden folded lines have no info entry).
    line_idx: usize,
    src_start: usize,
    src_end: usize,
    map: Arc<[usize]>,
    wrapped: Arc<WrappedLine>,
    y: f32,
    rows: usize,
    lh: f32,
    /// True once the line has been shaped exactly (visible or
    /// caret line). Offscreen lines carry estimated rows and an
    /// empty map/wrapped until they enter the window.
    exact: bool,
}

struct EditorLayout {
    content_x: f32,
    content_y: f32,
    lines: Rc<RefCell<Vec<LineLayoutInfo>>>,
}

/// Cached editor geometry for one leaf (P0 virtualization): line
/// positions/heights for the whole document, rebuilt only when the
/// key (text hash + width + font + mode + caret lines + folds)
/// changes. Scroll/blink frames reuse it and build elements only
/// for the visible window (see docs/rendering.md).
struct EditorGeom {
    key: u64,
    infos: Rc<RefCell<Vec<LineLayoutInfo>>>,
    /// (y, height) per info entry, for visible_range binary search.
    items: Rc<RefCell<Vec<(f32, f32)>>>,
    total_h: f32,
    /// Active LP widgets by start line (caret outside them).
    widgets: HashMap<usize, markdown::LpWidget>,
    fold_ranges: Vec<fold::FoldRange>,
    folded: HashSet<usize>,
}

/// Cached reading-mode geometry: parsed blocks with estimated
/// heights (estimates documented in docs/rendering.md), so only
/// visible blocks build elements.
struct ReadingGeom {
    key: u64,
    /// (item, estimated height) in render order.
    blocks: Vec<(ReadingItem, f32)>,
    items: Vec<(f32, f32)>,
    total_h: f32,
    is_empty: bool,
}

enum ReadingItem {
    /// Properties panel (frontmatter or add-property entry).
    Panel,
    /// (original block index, block, fold_info)
    Block(usize, Block, Option<(bool, usize)>),
}

/// Per-line layout cache entry: shaping result for one source line
/// at one width/font/hide state, so geometry rebuilds after an
/// edit are hash+lookup per unchanged line.
#[derive(Clone)]
struct LineLayoutCacheEntry {
    fs_line: f32,
    rows: usize,
    map: Arc<[usize]>,
    wrapped: Arc<WrappedLine>,
}

/// Caret layer state shared between AppView (writes positions each
/// editor render) and the isolated CaretLayer entity (blink
/// repaints only this entity, never the whole window).
#[derive(Default)]
struct CaretState {
    on: bool,
    /// (x, y, height) relative to the editor content container.
    rects: Vec<(f32, f32, f32)>,
    color: u32,
}

struct CaretLayer {
    state: Rc<RefCell<CaretState>>,
}

impl Render for CaretLayer {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.borrow();
        let mut layer = div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .right(px(0.))
            .bottom(px(0.));
        if state.on {
            for (x, y, h) in &state.rects {
                layer = layer.child(
                    div()
                        .absolute()
                        .left(px(*x))
                        .top(px(*y))
                        .w(px(1.5))
                        .h(px(*h))
                        .bg(c(state.color)),
                );
            }
        }
        layer
    }
}

struct AppView {
    index: VaultIndex,
    registry: Registry,
    settings: Settings,
    layout: Node,
    focused_leaf: u64,
    next_id: u64,
    left_width: f32,
    right_width: f32,
    collapsed_dirs: HashSet<String>,
    left_visible: bool,
    right_visible: bool,
    left_view: LeftView,
    right_view: RightView,
    sort_by_mtime: bool,
    context_menu: Option<OpenMenu>,
    confirm: Option<ConfirmState>,
    find: Option<FindState>,
    bookmarks: Vec<String>,
    merge_source: Option<String>,
    tab_drag: Option<TabDrag>,
    suppress_tab_click: bool,
    /// leaf id -> window rect, refreshed each render (tab drop zones).
    leaf_rects: RefCell<HashMap<u64, (f32, f32, f32, f32)>>,
    /// leaf id -> measured bottom y of the LP properties panel
    /// wrapper (canvas paint callback). content_y must include the
    /// panel or caret_point/offset_for_point (click mapping, IME
    /// candidate anchor, snippet popup) drift by the panel height.
    props_panel_bottom: Rc<RefCell<HashMap<u64, f32>>>,
    /// leaf id -> (x, y, width, tab width) of its tab bar.
    tab_bar_rects: RefCell<HashMap<u64, (f32, f32, f32, f32)>>,
    search_query: String,
    /// File-tree scroll + one-shot "reveal active file" request.
    tree_scroll: ScrollHandle,
    tree_locate: RefCell<bool>,
    tree_locate_rel: RefCell<Option<String>>,
    /// Global search input owns plain typing while focused.
    search_focused: bool,
    /// Unified keyboard-owner model (see ActiveInput).
    active_input: ActiveInput,
    /// When the active input was set; the root click-outside
    /// handler ignores the same click that focused an input.
    active_input_at: Instant,
    /// Per-leaf back/forward navigation history.
    histories: HashMap<u64, NavHistory>,
    nav_suppress: bool,
    /// Recently opened notes, most recent first (quick switcher).
    recent_notes: Vec<String>,
    /// Global-search keyboard selection + scroll.
    search_index: usize,
    search_scroll: ScrollHandle,
    /// Reading-mode scroll handles per leaf (outline jump).
    reading_scrolls: HashMap<u64, ScrollHandle>,
    reading_sel: Option<ReadingSel>,
    /// Hovered link in reading view: (leaf, block, plain-text range).
    reading_hover_link: Option<(u64, usize, Range<usize>)>,
    /// Hovered link in the editor: (leaf, line, source range).
    editor_hover_link: Option<(u64, usize, Range<usize>)>,
    /// Button/modifier captured on mouse-down over a reading link,
    /// consumed by InteractiveText's click (which lacks modifiers).
    pending_link_new_tab: bool,
    tree_rename: Option<TreeRename>,
    /// File-tree selection model (multi-select / anchor / cursor).
    tree_sel: tree_select::TreeSelection,
    /// Tree owns arrow/Enter/F2/Delete keys while true (set by
    /// folder/multi clicks and keyboard nav; plain file click opens
    /// and hands the keyboard to the editor, Obsidian-style).
    tree_focused: bool,
    tree_focused_at: Instant,
    tree_drag: Option<TreeDrag>,
    suppress_tree_click: bool,
    /// OBNOTE_DEMO=tooltip screenshot state.
    demo_tooltip: bool,
    /// Leaves whose caret must be scrolled into view on next render
    /// (set on caret move/edit only, never by blink/scroll).
    caret_follow: HashSet<u64>,
    /// Palette list scroll (selected item kept visible).
    palette_scroll: ScrollHandle,
    palette_scroll_to: RefCell<Option<usize>>,
    /// Window-activation observer (transient overlays close on blur).
    activation_sub: Option<gpui::Subscription>,
    /// (query, index generation, hits) — search runs once per change,
    /// not per render frame.
    search_cache: RefCell<Option<(String, u64, Vec<index::SearchHit>)>>,
    palette_open: bool,
    /// Snippet completion popup while typing a trigger.
    snippet_popup: Option<SnippetPopup>,
    /// Trigger text the user Esc-dismissed; popup stays closed
    /// until the typed prefix changes.
    snippet_dismissed: Option<String>,
    palette_mode: PaletteMode,
    palette_query: String,
    palette_index: usize,
    settings_open: bool,
    settings_page: SettingsPage,
    /// Drag-resized modal sizes, persisted in workspace.json.
    settings_modal_w: f32,
    settings_modal_h: f32,
    market_modal_w: f32,
    market_modal_h: f32,
    /// Dragged modal positions (None = centered), persisted.
    settings_modal_pos: Option<(f32, f32)>,
    market_modal_pos: Option<(f32, f32)>,
    /// Last rendered window size; drag geometry (sidebar maximum)
    /// is computed from it outside render.
    win_w: f32,
    win_h: f32,
    hotkey_query: String,
    /// Rebindable hotkeys (overrides over defaults, hotkeys.rs).
    hotkeys: hotkeys::Hotkeys,
    /// Command id currently recording a new combination.
    hotkey_recording: Option<String>,
    /// Pending steal: (command id, binding, current owner title).
    hotkey_conflict: Option<(String, hotkeys::Binding, String)>,
    /// Inline error on the hotkeys page (fixed-key refusal).
    hotkey_error: Option<String>,
    settings_scroll: ScrollHandle,
    plugin_scroll: ScrollHandle,
    /// Sidebar slide state + last rendered widths (anim.rs).
    left_anim: Option<SidebarAnim>,
    right_anim: Option<SidebarAnim>,
    left_shown_w: f32,
    right_shown_w: f32,
    anim_ticking: bool,
    /// Freshly opened tab fade-in: (leaf, rel, opened at).
    tab_fade: Option<(u64, String, Instant)>,
    /// When the background index build started (spinner phase).
    index_spin_start: Option<Instant>,
    editing_field: Option<TextField>,
    drag: Option<Drag>,
    /// Per-(leaf, note) editor state: independent caret/selection per
    /// leaf, text synced across leaves showing the same note.
    editors: HashMap<(u64, String), EditorState>,
    editor_scrolls: HashMap<u64, ScrollHandle>,
    editor_layouts: RefCell<HashMap<u64, EditorLayout>>,
    editor_geom_cache: RefCell<HashMap<u64, EditorGeom>>,
    editor_line_cache: RefCell<HashMap<u64, LineLayoutCacheEntry>>,
    /// Reading-mode parsed blocks + height estimates, keyed by
    /// leaf with a content/width/fold hash inside.
    reading_cache: RefCell<HashMap<u64, ReadingGeom>>,
    caret_state: Rc<RefCell<CaretState>>,
    caret_layer: Entity<CaretLayer>,
    editor_drag: Option<u64>,
    /// Per-note folded header lines (heading/list folding, L2),
    /// persisted to `.obnote/folds.json` — never into note text.
    folds: HashMap<String, HashSet<usize>>,
    /// OBNOTE_DEMO=folding: force fold arrows visible for the shot.
    demo_fold_arrows: bool,
    /// OBNOTE_DEMO=divider*: dividers forced accent (hover look)
    /// for the full-height screenshot.
    demo_divider: bool,
    scrollbar_drag: Option<ScrollbarDrag>,
    right_scroll: ScrollHandle,
    bookmarks_scroll: ScrollHandle,
    /// (leaf, rel, query, case, regex, text hash) -> matches/error,
    /// so regex compile + scan run once per change, not per frame.
    find_cache: RefCell<Option<FindCacheEntry>>,
    /// (rel, text hash) last filled into the code-block schema cache.
    code_block_fill: RefCell<Option<(String, u64)>>,
    save_gen: u64,
    goal_x: Option<f32>,
    status_msg: String,
    /// Background index build result + filesystem watcher batches,
    /// polled on a timer (GPUI entities are single-threaded).
    index_rx: Option<Receiver<VaultIndex>>,
    watcher: Option<watcher::WatcherHandle>,
    /// rel -> (content hash, when) for writes we performed; watcher
    /// echoes matching these are suppressed in reconcile.
    self_writes: HashMap<String, (u64, Instant)>,
    /// rel -> external content that conflicts with unsaved edits.
    conflicts: HashMap<String, String>,
    /// Open notes whose file was deleted externally (content retained).
    deleted_open: HashSet<String>,
    /// Note being renamed via the palette input.
    rename_target: Option<String>,
    // --- P1 plugin platform state ---
    discovered_plugins: Vec<DiscoveredPlugin>,
    trust_store: TrustStore,
    loaded_plugins: HashMap<String, PluginRuntime>,
    plugin_errors: HashMap<String, String>,
    approval_pending: Option<String>,
    uninstall_pending: Option<String>,
    /// Sidebar plugin view currently shown in the right dock.
    plugin_sidebar: Option<(String, String)>,
    plugin_view_cache: HashMap<(String, String), serde_json::Value>,
    plugin_settings_cache: HashMap<String, serde_json::Value>,
    /// (plugin, language, source hash) -> rendered schema.
    code_block_cache: RefCell<HashMap<(String, String, u64), serde_json::Value>>,
    plugin_input: schema_ui::SchemaInputState,
    /// (plugin, view) owning the focused schema input.
    plugin_input_target: Option<(String, String)>,
    /// Click point of the focused schema input (IME candidate
    /// window anchor approximation).
    plugin_input_rect: (f32, f32),
    /// Open schema date-picker popover, if any.
    plugin_popover: Option<PluginPopover>,
    plugin_status: HashMap<String, String>,
    /// Permission-usage log (net/clipboard/ai/delete/rename calls).
    plugin_usage: plugin_api::UsageLog,
    /// Cached index-search closure for plugin host contexts,
    /// keyed by index generation (snapshot clone is not free).
    plugin_search_cache: Option<(
        u64,
        std::sync::Arc<dyn Fn(&str, usize) -> Vec<plugin_host::SearchHitLite> + Send + Sync>,
    )>,
    /// Dynamic view title/icon overrides via ui.setViewTitle.
    plugin_view_titles: HashMap<(String, String), (String, Option<String>)>,
    /// Queued plugin events (name, payload), drained on the poll
    /// tick with per-plugin throttling/coalescing.
    pending_plugin_events: Vec<(String, serde_json::Value)>,
    event_throttle: plugin_api::EventThrottle,
    /// "plugin:schedule" -> next due unix secs.
    schedule_next: HashMap<String, i64>,
    schedule_last_check: Instant,
    /// Clipboard write queued from a no-cx path, flushed on poll.
    pending_clipboard_write: Option<String>,
    /// Last active note seen by poll (activeNoteChanged source).
    last_active_rel: Option<String>,
    // --- P2 data layer state ---
    prop_types: std::collections::BTreeMap<String, properties::PropType>,
    props_collapsed: HashSet<String>,
    prop_edit: Option<data_ui::PropEdit>,
    base_states: HashMap<String, data_ui::BaseUiState>,
    qbase_states: HashMap<String, qbase_ui::QBaseState>,
    /// (note, index generation, links) cache for the backlink
    /// panel's 多维表 section (render is &self, hence RefCell).
    qbase_backlink_cache: RefCell<Option<(String, u64, Vec<crate::qbase_query::QBaseBacklink>)>>,
    qdoc_states: HashMap<String, qdoc_ui::QDocState>,
    base_col_widths: HashMap<String, std::collections::BTreeMap<String, f64>>,
    asset_filter: Option<assets::AssetKind>,
    asset_selected: Option<String>,
    asset_edit: Option<(String, String)>,
    csv: Option<data_ui::CsvUi>,
    ai: ai_ui::AiState,
    mcp: mcp_ui::McpUiState,
    // --- P5 ecosystem state ---
    market: market_ui::MarketState,
    author_trust: market::AuthorTrustStore,
    plugin_logs: Vec<(String, String)>,
    custom_themes: Vec<theme::ThemePack>,
    custom_snippets: Vec<theme::Snippet>,
    plugin_mtimes: HashMap<String, u64>,
    last_hot_reload_check: Instant,
    // --- P6 release state ---
    /// Graph view state (global/local, filters, physics cache).
    graph_state: graph_ui::GraphState,
    /// Canvas documents by rel path (loaded lazily per tab).
    canvas_states: HashMap<String, canvas_ui::CanvasState>,
    welcome: bool,
    welcome_new_path: String,
    welcome_open_path: String,
    welcome_error: Option<String>,
    update_status: Option<String>,
    update_checking: bool,
    update_rx: Option<Receiver<Result<release::UpdateStatus, String>>>,
    /// Vault switcher popover (bottom-left vault name, Obsidian).
    vault_switcher_open: bool,
    /// Switcher sub-form: "list" | "new" | "open".
    vault_switcher_mode: &'static str,
    vault_new_name: String,
    vault_new_parent: String,
    vault_open_path: String,
    vault_switch_error: Option<String>,
    /// Bottom-right toast (Obsidian notice): mirrors status_msg
    /// changes, auto-expires; status bar no longer carries it inline.
    toast: Option<(String, Instant)>,
    toast_seen: String,
    focus: FocusHandle,
}

/// Empty ("new tab") tabs carry a sentinel rel so the workspace tree
/// stays a plain Vec<String>; each empty tab is unique.
fn empty_tab_id(n: u64) -> String {
    format!("obnote:empty:{n}")
}

fn is_empty_tab(rel: &str) -> bool {
    rel.starts_with("obnote:empty:")
}

/// EditorMode (UI) <-> TabMode (persisted per tab in workspace.json).
fn tab_mode_of(mode: EditorMode) -> TabMode {
    match mode {
        EditorMode::Reading => TabMode::Reading,
        EditorMode::LivePreview => TabMode::LivePreview,
        EditorMode::Source => TabMode::Source,
    }
}

fn editor_mode_of(mode: TabMode) -> EditorMode {
    match mode {
        TabMode::Reading => EditorMode::Reading,
        TabMode::LivePreview => EditorMode::LivePreview,
        TabMode::Source => EditorMode::Source,
    }
}

/// Plain text of one parsed block, in the same offset space the
/// reading view's InteractiveText uses (span text concatenated;
/// callout = title + body lines). Blocks with no selectable text
/// return "".
fn block_plain_text(block: &Block) -> String {
    fn spans_text(spans: &[Span]) -> String {
        spans.iter().map(|s| s.text.as_str()).collect()
    }
    match block {
        Block::Heading { spans, .. } => spans_text(spans),
        Block::Paragraph(spans) | Block::Quote(spans) => spans_text(spans),
        Block::ListItem { spans, .. } => spans_text(spans),
        Block::Callout { title, body, .. } => {
            let mut out = title.clone();
            for line in body {
                out.push('\n');
                out.push_str(&spans_text(line));
            }
            out
        }
        Block::Code { text, .. } => text.clone(),
        Block::Table { headers, rows } => {
            let mut lines = vec![headers.join(" | ")];
            for row in rows {
                lines.push(row.join(" | "));
            }
            lines.join("\n")
        }
        _ => String::new(),
    }
}

/// Apply a selection background over span highlights, splitting
/// ranges at the selection boundaries so StyledText receives
/// disjoint, ordered runs (a partially selected plain span no
/// longer highlights whole).
fn apply_selection_bg(
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    sel: Range<usize>,
    text_len: usize,
    bg: Hsla,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let sel = sel.start.min(text_len)..sel.end.min(text_len);
    if sel.start >= sel.end {
        return highlights;
    }
    let mut bounds: Vec<usize> = vec![0, text_len, sel.start, sel.end];
    for (range, _) in &highlights {
        bounds.push(range.start.min(text_len));
        bounds.push(range.end.min(text_len));
    }
    bounds.sort_unstable();
    bounds.dedup();
    let mut out = Vec::new();
    for pair in bounds.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        if from >= to {
            continue;
        }
        let mut style = highlights
            .iter()
            .find(|(range, _)| range.start <= from && to <= range.end)
            .map(|(_, style)| *style)
            .unwrap_or_default();
        let in_sel = from >= sel.start && to <= sel.end;
        if in_sel {
            style.background_color = Some(bg);
        }
        if style != HighlightStyle::default() {
            out.push((from..to, style));
        }
    }
    out
}

/// Shortcut hint label for the platform modifier (menus/hotkey list).
fn mod_hint(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("⌘{key}")
    } else {
        format!("Ctrl+{key}")
    }
}

/// Hotkey command id for a registry command action, when the
/// command is rebindable (palette shortcut column / settings page).
fn hotkey_id_for_action(action: &CommandAction) -> Option<&'static str> {
    match action {
        CommandAction::NewNote => Some("new-note"),
        CommandAction::ToggleLeftSidebar => Some("toggle-left"),
        CommandAction::ToggleRightSidebar => Some("toggle-right"),
        CommandAction::ToggleEditMode => Some("toggle-edit"),
        CommandAction::OpenQuickSwitcher => Some("quick-switcher"),
        CommandAction::SplitRight => Some("split-right"),
        CommandAction::SplitDown => Some("split-down"),
        CommandAction::CloseSplit => Some("close-split"),
        CommandAction::OpenSettings => Some("settings"),
        CommandAction::OpenGraph => Some("graph"),
        CommandAction::OpenLocalGraph => Some("local-graph"),
        CommandAction::NewCanvas => Some("new-canvas"),
        CommandAction::OpenAi => Some("ai-sidebar"),
        CommandAction::InsertTemplate => Some("insert-template"),
        _ => None,
    }
}

type FindCacheEntry = (
    u64,
    String,
    String,
    bool,
    bool,
    u64,
    Result<Vec<find_replace::Match>, String>,
);

/// Fold state file: rel -> folded header line numbers.
fn load_folds(root: &std::path::Path) -> HashMap<String, HashSet<usize>> {
    std::fs::read_to_string(root.join(".obnote").join("folds.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<HashMap<String, Vec<usize>>>(&s).ok())
        .map(|m| {
            m.into_iter()
                .map(|(rel, lines)| (rel, lines.into_iter().collect()))
                .collect()
        })
        .unwrap_or_default()
}

fn bookmarks_path(root: &std::path::Path) -> PathBuf {
    root.join(".obnote").join("bookmarks.json")
}

fn load_bookmarks(root: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(bookmarks_path(root))
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .unwrap_or_default()
}

fn reveal_os_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "在访达中显示"
    } else if cfg!(target_os = "windows") {
        "在资源管理器中显示"
    } else {
        "在文件管理器中显示"
    }
}

fn open_with_system(path: &std::path::Path, reveal: bool) -> std::io::Result<()> {
    let mut cmd = if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("open");
        if reveal {
            c.arg("-R");
        }
        c
    } else if cfg!(target_os = "windows") {
        let mut c = std::process::Command::new("explorer");
        if reveal {
            c.arg(format!("/select,{}", path.display()));
            return c.spawn().map(|_| ());
        }
        c
    } else {
        let mut c = std::process::Command::new("xdg-open");
        if reveal {
            if let Some(parent) = path.parent() {
                c.arg(parent);
                return c.spawn().map(|_| ());
            }
        }
        c
    };
    cmd.arg(path).spawn().map(|_| ())
}

/// Open an external URL in the system browser.
fn open_with_system_url(url: &str) -> std::io::Result<()> {
    // Windows: `explorer <url>` opens the default browser without a
    // shell. The old `cmd /C start "" <url>` let `&`/`%VAR%` in an
    // untrusted URL (e.g. from someone else's .canvas link card) be
    // parsed by cmd.exe.
    let mut cmd = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else if cfg!(target_os = "windows") {
        std::process::Command::new("explorer")
    } else {
        std::process::Command::new("xdg-open")
    };
    cmd.arg(url).spawn().map(|_| ())
}

/// Minimal percent-decoding for markdown link targets (%20 etc.).
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Fuzzy subsequence score for the quick switcher: None when `query`
/// is not a subsequence of `text` (case-insensitive); higher is
/// better (consecutive + word-start + early matches win).
fn fuzzy_score(query: &str, text: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let q: Vec<char> = query.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let mut score = 0i32;
    let mut qi = 0usize;
    let mut prev_matched = false;
    for (ti, ch) in t.iter().enumerate() {
        if qi < q.len() && *ch == q[qi] {
            score += 10;
            if prev_matched {
                score += 15;
            }
            if ti == 0 || matches!(t[ti - 1], ' ' | '/' | '-' | '_' | '（' | '(') {
                score += 12;
            }
            if ti < 8 {
                score += 4;
            }
            qi += 1;
            prev_matched = true;
        } else {
            prev_matched = false;
            score -= 1;
        }
    }
    if qi == q.len() {
        Some(score)
    } else {
        None
    }
}

/// Insert a new frontmatter property line; returns (text, caret).
/// Creates the frontmatter block when missing. Never rewrites
/// existing properties.
fn insert_property(text: &str) -> (String, usize) {
    if let Some(insert_at) = crate::vault::frontmatter_insert_offset(text) {
        // Keep the note's own line ending (CRLF vaults stay CRLF).
        let eol = if text[..insert_at].contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let mut out = text.to_string();
        out.insert_str(insert_at, &format!("属性: {eol}"));
        return (out, insert_at + "属性: ".len());
    }
    let out = format!("---\n属性: \n---\n\n{text}");
    (out, "---\n属性: ".len())
}

impl AppView {
    fn new(index: VaultIndex, cx: &mut Context<Self>) -> Self {
        let settings = Settings::load(&index.root);
        let ws = WorkspaceState::load(&index.root);
        let registry = plugin::build_registry_with(
            PluginOptions {
                inspiration: settings.inspiration_enabled,
                graph: settings.core_graph_enabled,
                canvas: settings.core_canvas_enabled,
                daily: settings.core_daily_enabled,
                templates: settings.core_templates_enabled,
            },
            &[],
        );

        let mut layout = ws.layout.clone().unwrap_or_else(|| {
            let mut tabs: Vec<String> = Vec::new();
            for candidate in [
                "欢迎使用 obnote.md",
                "项目/GPUI 复刻计划.md",
                "知识库/双链与图谱.md",
            ] {
                if index.contains(candidate) {
                    tabs.push(candidate.to_string());
                }
            }
            if tabs.is_empty() {
                if let Some(first) = index.entries.keys().next() {
                    tabs.push(first.clone());
                }
            }
            Node::Leaf(Leaf::new(1, tabs))
        });
        layout.retain_tabs(&|t| {
            index.contains_file(t) || is_empty_tab(t) || t.starts_with("plugin:")
        });
        let focused_leaf = if layout.leaf(ws.focused_leaf).is_some() {
            ws.focused_leaf
        } else {
            layout.first_leaf_id()
        };
        let next_id = layout.max_id() + 1;

        let demo = std::env::var("OBNOTE_DEMO").unwrap_or_default();
        let ai_state = ai_ui::AiState::new(&index.root);
        let custom_themes = theme::load_custom_themes(&index.root);
        let custom_snippets = theme::load_custom_snippets(&index.root);
        let bookmarks = load_bookmarks(&index.root);
        let hotkeys = hotkeys::Hotkeys::load(&index.root);
        // Restore per-leaf history stacks for leaves that still exist.
        let histories: HashMap<u64, NavHistory> = ws
            .histories
            .iter()
            .filter_map(|(id, hist)| {
                let id: u64 = id.parse().ok()?;
                if layout.leaf(id).is_some() {
                    Some((id, hist.clone()))
                } else {
                    None
                }
            })
            .collect();
        let folds = load_folds(&index.root);
        let vault_root = index.root.clone();
        let caret_state = Rc::new(RefCell::new(CaretState {
            on: true,
            rects: Vec::new(),
            color: 0,
        }));
        let caret_layer = cx.new(|_| CaretLayer {
            state: caret_state.clone(),
        });
        let mut view = AppView {
            index,
            registry,
            settings,
            layout,
            focused_leaf,
            next_id,
            left_width: ws.left_width,
            right_width: ws.right_width,
            settings_modal_w: ws.settings_modal_w,
            settings_modal_h: ws.settings_modal_h,
            market_modal_w: ws.market_modal_w,
            market_modal_h: ws.market_modal_h,
            settings_modal_pos: ws.settings_modal_pos,
            market_modal_pos: ws.market_modal_pos,
            win_w: 1440.,
            win_h: 900.,
            collapsed_dirs: ws.collapsed_dirs.iter().cloned().collect(),
            left_visible: ws.left_visible,
            right_visible: ws.right_visible,
            left_view: LeftView::from_str(&ws.left_view),
            right_view: RightView::from_str(&ws.right_view),
            sort_by_mtime: ws.sort_by_mtime,
            context_menu: None,
            confirm: None,
            find: None,
            bookmarks,
            merge_source: None,
            tab_drag: None,
            suppress_tab_click: false,
            leaf_rects: RefCell::new(HashMap::new()),
            props_panel_bottom: Rc::new(RefCell::new(HashMap::new())),
            tab_bar_rects: RefCell::new(HashMap::new()),
            search_query: String::new(),
            tree_scroll: ScrollHandle::new(),
            tree_locate: RefCell::new(false),
            tree_locate_rel: RefCell::new(None),
            search_focused: false,
            active_input: ActiveInput::None,
            active_input_at: Instant::now(),
            histories,
            nav_suppress: false,
            recent_notes: Vec::new(),
            search_index: 0,
            search_scroll: ScrollHandle::new(),
            reading_scrolls: HashMap::new(),
            reading_sel: None,
            reading_hover_link: None,
            editor_hover_link: None,
            pending_link_new_tab: false,
            tree_rename: None,
            tree_sel: tree_select::TreeSelection::default(),
            tree_focused: false,
            tree_focused_at: Instant::now(),
            tree_drag: None,
            suppress_tree_click: false,
            demo_tooltip: demo == "tooltip",
            caret_follow: HashSet::new(),
            palette_scroll: ScrollHandle::new(),
            palette_scroll_to: RefCell::new(None),
            activation_sub: None,
            search_cache: RefCell::new(None),
            palette_open: demo == "palette",
            snippet_popup: None,
            snippet_dismissed: None,
            palette_mode: PaletteMode::Commands,
            palette_query: String::new(),
            palette_index: 0,
            settings_open: demo.starts_with("settings"),
            settings_page: if demo == "settings-plugins" {
                SettingsPage::CorePlugins
            } else if demo.starts_with("settings-editor") {
                SettingsPage::Editor
            } else if demo.starts_with("settings-hotkeys") {
                SettingsPage::Hotkeys
            } else {
                SettingsPage::Appearance
            },
            hotkey_query: String::new(),
            hotkeys,
            hotkey_recording: None,
            hotkey_conflict: None,
            hotkey_error: None,
            settings_scroll: ScrollHandle::new(),
            plugin_scroll: ScrollHandle::new(),
            left_anim: None,
            right_anim: None,
            left_shown_w: if ws.left_visible { ws.left_width } else { 0. },
            right_shown_w: if ws.right_visible { ws.right_width } else { 0. },
            anim_ticking: false,
            tab_fade: None,
            index_spin_start: None,
            editing_field: None,
            drag: None,
            editors: HashMap::new(),
            editor_scrolls: HashMap::new(),
            editor_layouts: RefCell::new(HashMap::new()),
            editor_geom_cache: RefCell::new(HashMap::new()),
            editor_line_cache: RefCell::new(HashMap::new()),
            reading_cache: RefCell::new(HashMap::new()),
            caret_state,
            caret_layer,
            editor_drag: None,
            folds,
            demo_fold_arrows: demo == "folding",
            demo_divider: demo.starts_with("divider"),
            scrollbar_drag: None,
            right_scroll: ScrollHandle::new(),
            bookmarks_scroll: ScrollHandle::new(),
            find_cache: RefCell::new(None),
            code_block_fill: RefCell::new(None),
            save_gen: 0,
            goal_x: None,
            status_msg: String::new(),
            index_rx: None,
            watcher: None,
            self_writes: HashMap::new(),
            conflicts: HashMap::new(),
            deleted_open: HashSet::new(),
            rename_target: None,
            discovered_plugins: Vec::new(),
            trust_store: TrustStore::load(),
            loaded_plugins: HashMap::new(),
            plugin_errors: HashMap::new(),
            approval_pending: None,
            uninstall_pending: None,
            plugin_sidebar: None,
            plugin_view_cache: HashMap::new(),
            plugin_settings_cache: HashMap::new(),
            code_block_cache: RefCell::new(HashMap::new()),
            plugin_input: schema_ui::SchemaInputState::default(),
            plugin_input_target: None,
            plugin_input_rect: (0., 0.),
            plugin_popover: None,
            plugin_status: HashMap::new(),
            plugin_usage: plugin_api::UsageLog::new(),
            plugin_search_cache: None,
            plugin_view_titles: HashMap::new(),
            pending_plugin_events: Vec::new(),
            event_throttle: plugin_api::EventThrottle::new(),
            schedule_next: HashMap::new(),
            schedule_last_check: Instant::now(),
            pending_clipboard_write: None,
            last_active_rel: None,
            prop_types: std::collections::BTreeMap::new(),
            props_collapsed: HashSet::new(),
            prop_edit: None,
            base_states: HashMap::new(),
            qbase_states: HashMap::new(),
            qbase_backlink_cache: RefCell::new(None),
            qdoc_states: HashMap::new(),
            base_col_widths: HashMap::new(),
            asset_filter: None,
            asset_selected: None,
            asset_edit: None,
            csv: None,
            ai: ai_state,
            mcp: mcp_ui::McpUiState::new(),
            market: market_ui::MarketState::default(),
            author_trust: market::AuthorTrustStore::load(),
            plugin_logs: Vec::new(),
            custom_themes,
            custom_snippets,
            plugin_mtimes: HashMap::new(),
            last_hot_reload_check: Instant::now(),
            graph_state: graph_ui::GraphState::load(&vault_root, &demo),
            canvas_states: HashMap::new(),
            welcome: demo == "welcome" || std::env::var("OBNOTE_WELCOME").is_ok(),
            welcome_new_path: release::default_new_vault_path()
                .to_string_lossy()
                .into_owned(),
            welcome_open_path: String::new(),
            welcome_error: None,
            update_status: None,
            update_checking: false,
            update_rx: None,
            vault_switcher_open: false,
            vault_switcher_mode: "list",
            vault_new_name: String::new(),
            vault_new_parent: release::default_new_vault_path()
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            vault_open_path: String::new(),
            vault_switch_error: None,
            toast: None,
            toast_seen: String::new(),
            focus: cx.focus_handle(),
        };
        view.load_prop_types();
        // Screenshot states for the topbar slice (theme/sidebar overrides
        // are in-memory only, never persisted).
        if demo.contains("light") {
            view.settings.theme = ThemeKind::Light;
        }
        if demo.contains("dark") {
            view.settings.theme = ThemeKind::Dark;
        }
        // Editor-switch screenshot states (in-memory only).
        if demo.starts_with("settings-editor") || demo == "editor-banner" {
            view.settings.default_editor = DefaultEditor::Block;
        }
        if demo == "editor-banner" {
            view.layout = Node::Leaf(Leaf::new(1, vec!["欢迎使用 obnote.md".to_string()]));
            view.focused_leaf = 1;
            view.next_id = 2;
        }
        if demo == "empty-state" || demo == "empty-state-light" {
            view.ensure_sample_qbase();
            view.layout = Node::Leaf(Leaf::new(1, vec!["obnote:empty:1".to_string()]));
            view.focused_leaf = 1;
            view.next_id = 2;
        }
        if demo.starts_with("topbar") {
            view.left_visible = !demo.contains("closed");
            view.right_visible = !demo.contains("closed");
            let mut tabs: Vec<String> = Vec::new();
            for candidate in [
                "欢迎使用 obnote.md",
                "项目/GPUI 复刻计划.md",
                "知识库/双链与图谱.md",
            ] {
                if view.index.entries.contains_key(candidate) {
                    tabs.push(candidate.to_string());
                }
            }
            view.layout = Node::Leaf(Leaf::new(1, tabs));
            view.focused_leaf = 1;
            view.next_id = 2;
        }
        if demo == "split" || demo == "topbar-split" {
            // Screenshot state: a right split showing the second note.
            let tab = view
                .index
                .entries
                .keys()
                .find(|k| k.contains("GPUI"))
                .cloned()
                .or_else(|| view.active_rel());
            view.split_focused(SplitDir::Vertical, tab);
        }
        if demo == "narrow" {
            view.left_width = 196.;
            view.right_width = 224.;
        }
        if demo == "index-search" {
            view.left_visible = true;
            view.left_view = LeftView::Search;
            view.search_query = "插件".to_string();
        }
        if demo == "tree-multiselect" {
            // Screenshot state: file-tree multi-selection highlight
            // (Cmd/Ctrl+click toggles) with keyboard cursor row.
            view.left_visible = true;
            view.right_visible = true;
            view.left_view = LeftView::Files;
            view.collapsed_dirs.clear();
            for rel in [
                "知识库/双链与图谱.md",
                "项目/GPUI 复刻计划.md",
                "项目/插件系统设计.md",
            ] {
                if view.index.contains_file(rel) {
                    view.tree_sel.toggle(rel);
                }
            }
            view.tree_sel.cursor = Some("项目/插件系统设计.md".to_string());
            view.tree_focused = true;
        }
        if demo == "graph" || demo == "graph-local" {
            // Screenshot state: force the graph tab open in the
            // focused leaf (global, or local around the welcome note).
            view.left_visible = true;
            view.right_visible = true;
            if let Some(leaf) = view.layout.leaf_mut(view.focused_leaf) {
                leaf.graph = true;
            }
            if demo == "graph-local" {
                view.graph_state.local = true;
                view.graph_state.center = Some("欢迎使用 obnote.md".to_string());
                view.graph_state.depth = 2;
            }
        }
        if demo == "canvas" {
            view.left_visible = true;
            view.right_visible = true;
            view.layout = Node::Leaf(Leaf::new(1, vec!["项目/ObNote 路线图.canvas".to_string()]));
            view.focused_leaf = 1;
            view.next_id = 2;
        }
        if demo.starts_with("divider") {
            view.left_visible = true;
            view.right_visible = true;
        }
        if demo == "folding" || demo == "replace" {
            // Screenshot state: heading folded (+ list item when the
            // note has nested items), fold arrows forced visible;
            // "replace" additionally opens the replace bar.
            view.left_visible = true;
            view.right_visible = true;
            view.layout = Node::Leaf(Leaf::new(1, vec!["欢迎使用 obnote.md".to_string()]));
            view.focused_leaf = 1;
            view.next_id = 2;
            if let Some(leaf) = view.layout.leaf_mut(1) {
                leaf.set_active_mode(tab_mode_of(EditorMode::LivePreview));
            }
            let rel = "欢迎使用 obnote.md".to_string();
            view.ensure_editor(1, &rel);
            if let Some(ed) = view.editors.get(&(1, rel.clone())) {
                let text = &ed.text;
                let ranges = fold::foldable_ranges(text);
                let mut set = HashSet::new();
                for (i, line) in text.split('\n').enumerate() {
                    let want = line.starts_with("## 本周计划") || line.contains("双向链接");
                    if want && ranges.iter().any(|r| r.header == i) {
                        set.insert(i);
                    }
                }
                view.folds.insert(rel.clone(), set);
                if let Some(ed) = view.editors.get_mut(&(1, rel.clone())) {
                    let at = ed.text.find("核心概念").unwrap_or(0);
                    ed.anchor = at;
                    ed.head = at;
                }
            }
            // Scroll so the folded 本周计划 heading is in frame.
            view.editor_scrolls
                .entry(1)
                .or_insert_with(ScrollHandle::new)
                .set_offset(point(px(0.), px(-330.)));
            if demo == "replace" {
                view.find = Some(FindState {
                    leaf: 1,
                    query: "插件".to_string(),
                    current: 0,
                    focused: true,
                    replacement: "扩展".to_string(),
                    replace_open: true,
                    focus_replace: false,
                    case_sensitive: false,
                    use_regex: false,
                    message: None,
                });
                view.active_input = ActiveInput::Find;
            }
        }
        // Screenshot states for the P1 plugin platform. The demo config
        // dir is isolated via OBNOTE_CONFIG_DIR by the screenshot script,
        // so trust/approval here never touches the user's real store.
        if demo.starts_with("plugin-") {
            view.install_example_plugin();
            view.install_builtin_plugin("daily-quote");
            view.reload_plugins();
            if demo == "plugin-settings" {
                view.settings_open = true;
                view.settings_page = SettingsPage::CommunityPlugins;
            } else if demo == "plugin-approval" {
                view.settings_open = true;
                view.settings_page = SettingsPage::CommunityPlugins;
                view.approval_pending = Some("daily-quote".to_string());
            } else if demo == "plugin-log" {
                let root = view.index.root.clone();
                view.trust_store.set_trusted(&root, true);
                if let Some(manifest) = view
                    .discovered_plugins
                    .iter()
                    .find(|d| d.id() == "daily-quote")
                    .and_then(|d| d.manifest.clone())
                {
                    view.trust_store.approve_manifest(&root, &manifest);
                }
                if !view
                    .settings
                    .enabled_plugins
                    .iter()
                    .any(|id| id == "daily-quote")
                {
                    view.settings
                        .enabled_plugins
                        .push("daily-quote".to_string());
                }
                view.reload_plugins();
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                for (method, ok, detail, ago) in [
                    ("vault.deleteNote", true, "旧草稿.md", 3600),
                    ("ai.complete", true, "完成", 1800),
                    ("clipboard.read", true, "读取 128 字节", 900),
                    (
                        "net.fetch",
                        false,
                        "GET evil.example.com → 拒绝：域名不在已批准白名单",
                        300,
                    ),
                    ("net.fetch", true, "GET v1.hitokoto.cn → 200", 42),
                ] {
                    view.plugin_usage
                        .record("daily-quote", method, ok, detail, now - ago);
                }
                view.settings_open = true;
                view.settings_page = SettingsPage::CommunityPlugins;
                view.settings_scroll.set_offset(point(px(0.), px(-420.)));
            } else if demo == "plugin-permissions" {
                // Screenshot: per-item permission management — one
                // grant revoked, network scope rows, plus a revoked
                // installed plugin warning on word-stats.
                let root = view.index.root.clone();
                view.trust_store.set_trusted(&root, true);
                if let Some(manifest) = view
                    .discovered_plugins
                    .iter()
                    .find(|d| d.id() == "daily-quote")
                    .and_then(|d| d.manifest.clone())
                {
                    view.trust_store.approve_manifest(&root, &manifest);
                }
                view.trust_store.revoke_permission(
                    &root,
                    "daily-quote",
                    plugin::Permission::EditorWrite,
                );
                if !view
                    .settings
                    .enabled_plugins
                    .iter()
                    .any(|id| id == "daily-quote")
                {
                    view.settings
                        .enabled_plugins
                        .push("daily-quote".to_string());
                }
                view.market.revoked = vec![market::RevokedEntry {
                    id: "word-stats".into(),
                    version: None,
                    reason: "示例吊销：旧版存在数据外泄风险".into(),
                }];
                view.market.revocation_known = true;
                view.reload_plugins();
                view.settings_open = true;
                view.settings_page = SettingsPage::CommunityPlugins;
                view.settings_scroll.set_offset(point(px(0.), px(-560.)));
            } else if demo == "plugin-view" {
                let root = view.index.root.clone();
                view.trust_store.set_trusted(&root, true);
                if let Some(manifest) = view
                    .discovered_plugins
                    .iter()
                    .find(|d| d.id() == "word-stats")
                    .and_then(|d| d.manifest.clone())
                {
                    view.trust_store
                        .approve(&root, "word-stats", &manifest.permissions);
                }
                if !view
                    .settings
                    .enabled_plugins
                    .iter()
                    .any(|id| id == "word-stats")
                {
                    view.settings.enabled_plugins.push("word-stats".to_string());
                }
                view.reload_plugins();
                view.open_plugin_view("word-stats", "stats");
            }
        }
        // Screenshot states for the TSX plugin track: task-board
        // sidebar view, and the same view after a hot-reload edit.
        if demo.starts_with("tsx-") {
            view.install_builtin_plugin("task-board");
            let root = view.index.root.clone();
            view.trust_store.set_trusted(&root, true);
            if let Some(manifest) = view
                .discovered_plugins
                .iter()
                .find(|d| d.id() == "task-board")
                .and_then(|d| d.manifest.clone())
            {
                view.trust_store.approve_manifest(&root, &manifest);
            }
            if !view
                .settings
                .enabled_plugins
                .iter()
                .any(|id| id == "task-board")
            {
                view.settings.enabled_plugins.push("task-board".to_string());
            }
            view.reload_plugins();
            view.right_width = 360.;
            view.open_plugin_view("task-board", "main");
            if demo == "tsx-hotreload" {
                // Simulate the dev loop: edit main.tsx on disk, let
                // hot reload pick it up, view re-renders in place.
                view.settings.plugin_dev_hot_reload = true;
                view.snapshot_plugin_mtimes();
                let path = root.join(".obnote/plugins/task-board/main.tsx");
                if let Ok(source) = std::fs::read_to_string(&path) {
                    let edited = source.replace(
                        "<Heading level={2}>任务看板</Heading>",
                        "<Heading level={2}>任务看板 · 热更新</Heading>",
                    );
                    let _ = std::fs::write(&path, edited);
                }
                view.last_hot_reload_check = Instant::now() - std::time::Duration::from_secs(2);
                view.hot_reload_check();
            }
        }
        // Screenshot states for the first-party calendar plugin:
        // calendar-month / calendar-week / calendar-day /
        // calendar-light (month, light theme). The view kind is
        // seeded through the plugin's own storage preference.
        if demo.starts_with("calendar-") {
            view.install_builtin_plugin("calendar");
            let root = view.index.root.clone();
            view.trust_store.set_trusted(&root, true);
            if let Some(manifest) = view
                .discovered_plugins
                .iter()
                .find(|d| d.id() == "calendar")
                .and_then(|d| d.manifest.clone())
            {
                view.trust_store.approve_manifest(&root, &manifest);
            }
            if !view
                .settings
                .enabled_plugins
                .iter()
                .any(|id| id == "calendar")
            {
                view.settings.enabled_plugins.push("calendar".to_string());
            }
            let kind = demo.trim_start_matches("calendar-");
            let pref = match kind {
                "week" | "drag-week" => "week",
                "day" => "day",
                _ => "month",
            };
            let _ = vaultfs::atomic_write(
                &root,
                ".obnote/plugins/calendar/data.json",
                format!("{{\"calendar.view\":\"{pref}\"}}").as_bytes(),
            );
            if kind == "light" {
                view.settings.theme = settings::ThemeKind::Light;
                view.settings.theme_id = "light".to_string();
            }
            view.reload_plugins();
            view.open_plugin_view("calendar", "main");
            if kind == "drag" || kind == "drag-week" {
                // Screenshot: mid-drag state — the cross-day
                // entry is being dragged to 2026-12-28, source
                // dimmed, target cell shows the ghost preview.
                let start = schema_calendar::days_from_civil(2026, 12, 24);
                schema_drag::stage_demo(
                    schema_drag::SchemaDrag {
                        owner: "calendar".to_string(),
                        payload: serde_json::json!({"entryId": "note:项目/日历插件验收.md"}),
                        label: "日历插件验收".to_string(),
                        kind: schema_drag::DragKind::Calendar(schema_drag::CalendarDrag {
                            entry_id: "note:项目/日历插件验收.md".to_string(),
                            title: "日历插件验收".to_string(),
                            start,
                            start_min: None,
                            end: start + 2,
                            end_min: None,
                            all_day: true,
                            had_end: true,
                            color: Some(0x2f9e6e),
                        }),
                    },
                    if kind == "drag-week" {
                        schema_drag::DragHover {
                            key: "demo".to_string(),
                            day: Some(schema_calendar::days_from_civil(2026, 12, 25)),
                            minutes: Some(14 * 60),
                            all_day_zone: false,
                        }
                    } else {
                        schema_drag::DragHover {
                            key: "demo".to_string(),
                            day: Some(schema_calendar::days_from_civil(2026, 12, 28)),
                            minutes: None,
                            all_day_zone: true,
                        }
                    },
                    std::rc::Rc::new(|_, _, _, _| {}),
                );
            }
        }
        // Screenshot states for the first-party tasks plugin:
        // tasks-today / tasks-light (list), tasks-menu (row menu
        // open), tasks-datepicker (month panel open).
        if demo.starts_with("tasks-") {
            view.install_builtin_plugin("tasks");
            let root = view.index.root.clone();
            view.trust_store.set_trusted(&root, true);
            if let Some(manifest) = view
                .discovered_plugins
                .iter()
                .find(|d| d.id() == "tasks")
                .and_then(|d| d.manifest.clone())
            {
                view.trust_store.approve_manifest(&root, &manifest);
            }
            if !view.settings.enabled_plugins.iter().any(|id| id == "tasks") {
                view.settings.enabled_plugins.push("tasks".to_string());
            }
            let kind = demo.trim_start_matches("tasks-");
            if kind == "light" {
                view.settings.theme = settings::ThemeKind::Light;
                view.settings.theme_id = "light".to_string();
            }
            view.reload_plugins();
            view.open_plugin_view("tasks", "main");
            if kind == "menu" {
                // Stage the first row's menu at its anchor (items
                // mirror the plugin's row menu; screenshot only).
                let items = schema_popover::parse_menu_items(&serde_json::json!([
                    {"id": "open", "label": "打开笔记", "icon": "file"},
                    {"separator": true},
                    {"id": "today", "label": "设为今天", "icon": "calendar"},
                    {"id": "tomorrow", "label": "设为明天", "icon": "calendar-days"},
                    {"id": "pick-date", "label": "选择日期…", "icon": "calendar-clock"},
                    {"id": "clear-date", "label": "清除日期", "icon": "x"},
                    {"separator": true},
                    {"id": "priority-high", "label": "优先级：高", "icon": "flame", "checked": true},
                    {"id": "priority-medium", "label": "优先级：中"},
                    {"id": "priority-low", "label": "优先级：低"},
                    {"id": "priority-none", "label": "优先级：无"},
                    {"separator": true},
                    {"id": "delete", "label": "删除任务行", "icon": "trash", "danger": true},
                ]));
                let mut actions: HashMap<String, MenuAction> = HashMap::new();
                let mut host_items = schema_popover::to_host_menu_items(&items);
                for (i, host) in host_items.iter_mut().enumerate() {
                    host.id = format!("schema-menu-{i}");
                    actions.insert(
                        host.id.clone(),
                        MenuAction::PluginSchema {
                            plugin_id: "tasks".to_string(),
                            view_id: "main".to_string(),
                            event: String::new(),
                            payload: serde_json::json!({}),
                        },
                    );
                }
                view.open_menu(1010., 330., host_items, actions);
            }
            if kind == "datepicker" {
                view.plugin_popover = Some(PluginPopover {
                    plugin_id: "tasks".to_string(),
                    view_id: "main".to_string(),
                    event: String::new(),
                    x: 1010.,
                    y: 330.,
                    state: schema_popover::date_picker_state("2026-12-24", "2026-12-24", 1),
                    allow_clear: true,
                    clear_label: "清除".to_string(),
                    today_label: "今天".to_string(),
                });
            }
        }
        // Screenshot states for the first-party ai-chat plugin:
        // ai-chat (dark) / ai-chat-light. Seeds a conversation
        // (Markdown bubbles + citations) plus one queued question,
        // which the plugin sends on load — the Mock provider then
        // streams a real reply into the shot.
        if demo == "ai-chat" || demo == "ai-chat-light" || demo == "ai-chat-long" {
            view.install_builtin_plugin("ai-chat");
            let root = view.index.root.clone();
            view.trust_store.set_trusted(&root, true);
            if let Some(manifest) = view
                .discovered_plugins
                .iter()
                .find(|d| d.id() == "ai-chat")
                .and_then(|d| d.manifest.clone())
            {
                view.trust_store.approve_manifest(&root, &manifest);
            }
            if !view
                .settings
                .enabled_plugins
                .iter()
                .any(|id| id == "ai-chat")
            {
                view.settings.enabled_plugins.push("ai-chat".to_string());
            }
            if demo == "ai-chat-light" {
                view.settings.theme = settings::ThemeKind::Light;
                view.settings.theme_id = "light".to_string();
            }
            // ai-chat-long: 1000-message session for VirtualList
            // screenshots/perf (OBNOTE_DEMO_SCROLL_ITEM parks it
            // mid-list; only visible rows are built).
            let long_messages: Vec<serde_json::Value> = (0..1000)
                .map(|i| {
                    if i % 2 == 0 {
                        serde_json::json!({"id": format!("u{i}"), "role": "user",
                            "status": "done", "text": format!("第 {} 个问题：插件系统如何保证安全？", i / 2)})
                    } else {
                        serde_json::json!({"id": format!("a{i}"), "role": "assistant",
                            "status": "done", "model": "mock · mock-1",
                            "text": format!("## 回答 {}\n\n这是第 {} 条消息。**受限模式**默认不运行第三方代码，权限逐项审批、逐项可撤销。\n\n- 签名与吊销\n- 网络围栏\n- 逐权限撤销\n\n> 插件永远拿不到 API Key。", i / 2, i)})
                    }
                })
                .collect();
            let seed = if demo == "ai-chat-long" {
                serde_json::json!({"chat": {
                    "messages": long_messages,
                    "settings": {"citeVault": true,
                        "systemPrompt": "你是 ObNote 里的 AI 助手。"},
                    "queue": [],
                }})
            } else {
                serde_json::json!({"chat": {
                    "messages": [
                        {"id": "u1", "role": "user", "status": "done",
                         "text": "ObNote 的插件系统是怎么保证安全的？"},
                        {"id": "a1", "role": "assistant", "status": "done",
                         "model": "mock · mock-1",
                         "citations": [
                             {"path": "项目/插件系统设计.md", "title": "插件系统设计"},
                             {"path": "项目/ObNote 路线图.md", "title": "ObNote 路线图"},
                         ],
                         "text": "## 三层防线 [1]\n\n- **受限模式**：新 Vault 默认不运行第三方代码，信任记录存在 Vault 之外\n- **逐项审批**：`ai:invoke`、`vault:write` 等权限逐项批准，可逐项撤销\n- **签名与吊销**：市场包 Ed25519 签名，吊销名单离线也能拦截\n\n> 插件永远拿不到 API Key，调用经宿主转发。\n\n```ts\nconst handle = obnote.ai.complete({ messages, onChunk });\nhandle.cancel(); // 停止生成\n```\n\n| 轨道 | 状态 |\n| --- | --- |\n| TSX | 唯一公开轨道 |\n| WASM | 已移除 |"},
                        {"id": "u2", "role": "user", "status": "done",
                         "text": "那日历和任务也是插件吗？"},
                        {"id": "a2", "role": "assistant", "status": "done",
                         "model": "mock · mock-1",
                         "text": "是的，都是**一方 TSX 插件**，和第三方走同一条边界：日历用宿主 `Calendar` 组件，任务用 `Menu` / `DatePicker` / `Editable`，本对话用 `Markdown` + `Composer`。详见 [[插件系统设计]]。"},
                    ],
                    "settings": {"citeVault": true,
                        "systemPrompt": "你是 ObNote 里的 AI 助手。回答简洁准确，用 Markdown 排版；引用资料时标注 [n]。"},
                    "queue": ["插件系统设计 权限审批"],
                }})
            };
            let _ = vaultfs::atomic_write(
                &root,
                ".obnote/plugins/ai-chat/data.json",
                seed.to_string().as_bytes(),
            );
            view.reload_plugins();
            view.open_plugin_view("ai-chat", "main");
        }
        if demo == "snippets" || demo == "when-palette" {
            // Screenshot: snippet completion popup over the editor
            // (daily-quote contributes ;quote / ;date).
            view.install_builtin_plugin("daily-quote");
            let root = view.index.root.clone();
            view.trust_store.set_trusted(&root, true);
            if let Some(manifest) = view
                .discovered_plugins
                .iter()
                .find(|d| d.id() == "daily-quote")
                .and_then(|d| d.manifest.clone())
            {
                view.trust_store.approve_manifest(&root, &manifest);
            }
            if !view
                .settings
                .enabled_plugins
                .iter()
                .any(|id| id == "daily-quote")
            {
                view.settings
                    .enabled_plugins
                    .push("daily-quote".to_string());
            }
            view.reload_plugins();
            if demo == "when-palette" {
                // Reading mode: insert-quote's when
                // (mode != 'reading') hides it from the palette;
                // the open command and snippets stay listed.
                if let Some(leaf) = view.layout.leaf_mut(view.focused_leaf) {
                    leaf.set_active_mode(tab_mode_of(EditorMode::Reading));
                }
                view.open_palette(PaletteMode::Commands);
                view.palette_query = "每日".to_string();
            }
            if demo == "snippets" {
                if let Some(rel) = view.active_rel() {
                    let leaf = view.focused_leaf;
                    view.ensure_editor(leaf, &rel);
                    if let Some(ed) = view.editors.get_mut(&(leaf, rel)) {
                        // Type the trigger right after the first heading
                        // so the popup anchors on screen.
                        let at = ed
                            .text
                            .find("\n# ")
                            .and_then(|h| ed.text[h + 1..].find('\n').map(|e| h + 1 + e))
                            .unwrap_or(ed.text.len());
                        ed.text.insert_str(at, "\n;quo");
                        ed.set_caret(at + 5, false);
                    }
                    view.refresh_snippet_popup();
                    // Re-render once layout exists so the popup anchors
                    // on the real caret (first frame has no layout).
                    cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(800))
                            .await;
                        let _ = this.update(cx, |_, cx| cx.notify());
                    })
                    .detach();
                }
            }
        }
        if demo == "github-install" || demo == "github-confirm" {
            view.settings_open = true;
            view.settings_page = SettingsPage::CommunityPlugins;
            view.market.github_repo = "acme/task-board".into();
            if demo == "github-confirm" {
                if let Some(files) = market::builtin_package_files("task-board") {
                    if let Ok(package) = market::verify_package(&market::tar_write(&files)) {
                        view.market.pending = Some(market_ui::PendingInstall {
                            package,
                            trust: market::TrustLevel::Unsigned,
                            source: Some(github_install::PluginSource {
                                repo: "acme/task-board".into(),
                                tag: "v1.0.0".into(),
                                version: "1.0.0".into(),
                                asset_sha256: "0123456789abcdef0123456789abcdef".into(),
                                release_url: String::new(),
                            }),
                            show_source: true,
                            warning: None,
                        });
                    }
                }
            }
        }
        if demo == "market-revoked" {
            // Screenshot: revoked market card (red, not installable)
            // next to normal built-in entries.
            view.settings.market_registry_url = String::new();
            view.open_market();
            let mut evil = market::CatalogEntry::default();
            evil.id = "acme.evil".into();
            evil.name = "快速同步助手".into();
            evil.version = "2.3.1".into();
            evil.author = "Acme".into();
            evil.description = "把笔记同步到云端（示例条目）。".into();
            evil.permissions = vec![plugin::Permission::VaultRead, plugin::Permission::Network];
            evil.kind = plugin::PluginKind::Declarative;
            evil.downloads = 4210;
            evil.commit = Some("0123456789abcdef0123456789abcdef01234567".into());
            evil.package_url = Some(
                "https://raw.githubusercontent.com/acme/evil/0123456789abcdef0123456789abcdef01234567/evil.obnote-plugin"
                    .into(),
            );
            view.market.entries.insert(0, evil);
            view.market.revoked = vec![market::RevokedEntry {
                id: "acme.evil".into(),
                version: Some("2.3.1".into()),
                reason: "该版本被发现把笔记内容发送到未声明的服务器".into(),
            }];
            view.market.revocation_known = true;
            view.market.source_note = "远程注册表 + 内置目录 · 吊销 1 条".into();
        }
        // Screenshot states for the editor slice.
        if demo.starts_with("editor-") {
            let mode = if demo == "editor-source" {
                EditorMode::Source
            } else {
                EditorMode::LivePreview
            };
            if let Some(leaf) = view.layout.leaf_mut(view.focused_leaf) {
                leaf.set_active_mode(tab_mode_of(mode));
            }
            if let Some(rel) = view.active_rel() {
                let leaf = view.focused_leaf;
                view.ensure_editor(leaf, &rel);
                if let Some(ed) = view.editors.get_mut(&(leaf, rel)) {
                    if demo == "editor-ime" {
                        let at = ed.text.find("核心概念").unwrap_or(0);
                        ed.anchor = at;
                        ed.head = at;
                        ed.set_marked(None, "shurufa zuzi zhong", None);
                    } else {
                        let at = ed.text.find("纯 Rust").unwrap_or(0);
                        ed.anchor = at;
                        ed.head = at + "纯 Rust + GPUI".len();
                    }
                }
            }
        }
        if demo.starts_with("p2-") {
            // Screenshot states for the P2 data layer.
            view.left_visible = true;
            view.right_visible = true;
            match demo.as_str() {
                "p2-properties" => {
                    view.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/GPUI 复刻计划.md".to_string()]));
                    view.focused_leaf = 1;
                    view.next_id = 2;
                }
                "p2-base-table"
                | "p2-base-board"
                | "p2-base-relation"
                | "p2-base-relation-light"
                | "p2-base-calendar"
                | "p2-base-calendar-week"
                | "p2-base-calendar-light" => {
                    view.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/项目数据库.base".to_string()]));
                    view.focused_leaf = 1;
                    view.next_id = 2;
                    if demo == "p2-base-board" {
                        view.base_states
                            .entry("项目/项目数据库.base".to_string())
                            .or_default()
                            .view_idx = 1;
                    }
                    if demo.starts_with("p2-base-calendar") {
                        let state = view
                            .base_states
                            .entry("项目/项目数据库.base".to_string())
                            .or_default();
                        state.view_idx = 3;
                        state.cal_anchor = Some("2026-12-24".to_string());
                        state.cal_selected = Some("2026-12-24".to_string());
                        state.cal_mode = Some(
                            if demo == "p2-base-calendar-week" {
                                "week"
                            } else {
                                "month"
                            }
                            .to_string(),
                        );
                    }
                    if demo == "p2-base-calendar-light" {
                        view.settings.theme = ThemeKind::Light;
                        view.settings.theme_id = "light".into();
                    }
                    if demo == "p2-base-relation-light" {
                        view.settings.theme = ThemeKind::Light;
                        view.settings.theme_id = "light".into();
                    }
                    if demo.starts_with("p2-base-relation") {
                        // Staged relation editor open (screenshot).
                        view.base_states
                            .entry("项目/项目数据库.base".to_string())
                            .or_default()
                            .relation_edit = Some(crate::data_ui::RelationEdit {
                            note_rel: "项目/GPUI 复刻计划.md".to_string(),
                            column: "任务".to_string(),
                            query: String::new(),
                            selected: vec![
                                "任务/编辑器三模式验收.md".to_string(),
                                "任务/图谱与 Canvas 打磨.md".to_string(),
                                "任务/插件市场签名.md".to_string(),
                            ],
                            index: 0,
                            anchor_x: 760.,
                            anchor_y: 210.,
                        });
                    }
                }
                "p2-qbase" | "p2-qbase-light" => {
                    view.ensure_sample_qbase();
                    view.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/项目管理.sqlite".to_string()]));
                    view.focused_leaf = 1;
                    view.next_id = 2;
                    if demo == "p2-qbase-light" {
                        view.settings.theme = ThemeKind::Light;
                        view.settings.theme_id = "light".into();
                    }
                }
                "p2-qbase-board"
                | "p2-qbase-board-light"
                | "p2-qbase-calendar"
                | "p2-qbase-calendar-light"
                | "p2-qbase-gantt"
                | "p2-qbase-gantt-light"
                | "p2-qbase-form"
                | "p2-qbase-form-light" => {
                    view.ensure_sample_qbase();
                    view.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/项目管理.sqlite".to_string()]));
                    view.focused_leaf = 1;
                    view.next_id = 2;
                    if demo.ends_with("-light") {
                        view.settings.theme = ThemeKind::Light;
                        view.settings.theme_id = "light".into();
                    }
                    view.qbase_demo_view(
                        "项目/项目管理.sqlite",
                        if demo.contains("board") {
                            qbase::table_model::ViewKind::Kanban
                        } else if demo.contains("gantt") {
                            qbase::table_model::ViewKind::Gantt
                        } else if demo.contains("form") {
                            qbase::table_model::ViewKind::Form
                        } else {
                            qbase::table_model::ViewKind::Calendar
                        },
                    );
                }
                "p2-qbase-fill"
                | "p2-qbase-field"
                | "p2-qbase-field-type"
                | "p2-qbase-field-light" => {
                    view.ensure_sample_qbase();
                    view.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/项目管理.sqlite".to_string()]));
                    view.focused_leaf = 1;
                    view.next_id = 2;
                    if demo.ends_with("-light") {
                        view.settings.theme = ThemeKind::Light;
                        view.settings.theme_id = "light".into();
                    }
                    match demo.as_str() {
                        "p2-qbase-fill" => view.qbase_demo_fill("项目/项目管理.sqlite"),
                        "p2-qbase-field-type" => {
                            view.qbase_demo_field("项目/项目管理.sqlite", true)
                        }
                        _ => view.qbase_demo_field("项目/项目管理.sqlite", false),
                    }
                }
                "p2-qbase-toolbar" | "p2-qbase-toolbar-light" | "p2-qbase-filter" => {
                    view.ensure_sample_qbase();
                    view.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/项目管理.sqlite".to_string()]));
                    view.focused_leaf = 1;
                    view.next_id = 2;
                    if demo.ends_with("-light") {
                        view.settings.theme = ThemeKind::Light;
                        view.settings.theme_id = "light".into();
                    }
                    if demo == "p2-qbase-filter" {
                        view.qbase_demo_panel("项目/项目管理.sqlite", "filter", "");
                    } else {
                        view.qbase_demo_panel("项目/项目管理.sqlite", "search", "看板");
                    }
                }
                "p2-qbase-note" | "p2-qbase-note-light" => {
                    view.ensure_sample_qbase();
                    view.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/项目管理.sqlite".to_string()]));
                    view.focused_leaf = 1;
                    view.next_id = 2;
                    if demo.ends_with("-light") {
                        view.settings.theme = ThemeKind::Light;
                        view.settings.theme_id = "light".into();
                    }
                    view.qbase_demo_note("项目/项目管理.sqlite");
                }
                "p2-qbase-backlink" | "p2-qbase-backlink-light" => {
                    view.ensure_sample_qbase();
                    view.right_visible = true;
                    view.right_view = RightView::Links;
                    view.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/GPUI 复刻计划.md".to_string()]));
                    view.focused_leaf = 1;
                    view.next_id = 2;
                    if demo.ends_with("-light") {
                        view.settings.theme = ThemeKind::Light;
                        view.settings.theme_id = "light".into();
                    }
                }
                "p2-qdoc" | "p2-qdoc-light" => {
                    view.layout = Node::Leaf(Leaf::new(1, vec!["项目/富文档演示.xml".to_string()]));
                    view.focused_leaf = 1;
                    view.next_id = 2;
                    if demo == "p2-qdoc-light" {
                        view.settings.theme = ThemeKind::Light;
                        view.settings.theme_id = "light".into();
                    }
                }
                "p2-qdoc-slash"
                | "p2-qdoc-slash-light"
                | "p2-qdoc-drag"
                | "p2-qdoc-drag-light"
                | "p2-qdoc-grid"
                | "p2-qdoc-grid-light"
                | "p2-qdoc-selection"
                | "p2-qdoc-selection-light" => {
                    view.layout = Node::Leaf(Leaf::new(1, vec!["项目/富文档演示.xml".to_string()]));
                    view.focused_leaf = 1;
                    view.next_id = 2;
                    if demo.ends_with("-light") {
                        view.settings.theme = ThemeKind::Light;
                        view.settings.theme_id = "light".into();
                    }
                    let stage = if demo.contains("selection") {
                        "selection"
                    } else if demo.contains("slash") {
                        "slash"
                    } else if demo.contains("grid") {
                        "grid"
                    } else {
                        "drag"
                    };
                    view.qdoc_demo_stage("项目/富文档演示.xml", stage);
                }
                "p2-qdoc-datatable" | "p2-qdoc-datatable-light" => {
                    view.ensure_sample_qbase();
                    view.layout = Node::Leaf(Leaf::new(1, vec!["项目/富文档演示.xml".to_string()]));
                    view.focused_leaf = 1;
                    view.next_id = 2;
                    if demo.ends_with("-light") {
                        view.settings.theme = ThemeKind::Light;
                        view.settings.theme_id = "light".into();
                    }
                    view.qdoc_demo_stage("项目/富文档演示.xml", "datatable");
                }
                "p2-qdoc-index" | "p2-qdoc-index-light" => {
                    // 搜索命中 .xml + 反链面板 + Properties 面板同框。
                    view.left_visible = true;
                    view.right_visible = true;
                    view.left_view = LeftView::Search;
                    view.search_query = "块编辑器".to_string();
                    view.right_view = RightView::Links;
                    view.layout = Node::Leaf(Leaf::new(1, vec!["项目/富文档演示.xml".to_string()]));
                    view.focused_leaf = 1;
                    view.next_id = 2;
                    if demo.ends_with("-light") {
                        view.settings.theme = ThemeKind::Light;
                        view.settings.theme_id = "light".into();
                    }
                }
                "p2-assets" => {
                    view.left_view = LeftView::Assets;
                    view.asset_selected = Some("附件/架构图.svg".to_string());
                    view.layout = Node::Leaf(Leaf::new(1, vec!["项目/数据层设计.md".to_string()]));
                    view.focused_leaf = 1;
                    view.next_id = 2;
                }
                _ => {}
            }
        }
        if demo.starts_with("tab-") {
            // Screenshot states for the tab 1:1 slice.
            view.settings.theme = ThemeKind::Light;
            view.left_visible = true;
            view.right_visible = true;
            let mut tabs: Vec<String> = Vec::new();
            for candidate in [
                "欢迎使用 obnote.md",
                "项目/GPUI 复刻计划.md",
                "知识库/双链与图谱.md",
                "项目/插件系统设计.md",
            ] {
                if view.index.entries.contains_key(candidate) {
                    tabs.push(candidate.to_string());
                }
            }
            view.layout = Node::Leaf(Leaf::new(1, tabs));
            view.focused_leaf = 1;
            view.next_id = 2;
            if demo == "tab-menu" {
                view.tab_context_menu(1, 0, 760., 36.);
            } else if demo == "tab-drag" {
                view.split_focused(SplitDir::Vertical, None);
                let rel = view.active_rel().unwrap_or_default();
                view.tab_drag = Some(TabDrag {
                    leaf: 1,
                    idx: 0,
                    rel: rel.clone(),
                    title: index::title_of(&rel),
                    start_x: 560.,
                    start_y: 16.,
                    x: 980.,
                    y: 300.,
                    active: true,
                    target: Some(TabDrop::Split {
                        leaf: view.focused_leaf,
                        dir: SplitDir::Vertical,
                        before: false,
                    }),
                });
            }
        }
        if !demo.starts_with("plugin-") && !demo.starts_with("tsx-") {
            view.reload_plugins();
        }
        if demo.starts_with("p3-") {
            // Screenshot states for the P3 AI sidebar (Mock provider,
            // isolated config dir via OBNOTE_CONFIG_DIR).
            view.right_visible = true;
            view.right_width = 380.;
            view.ai.config = ai::AiConfig::default();
            match demo.as_str() {
                "p3-ai-settings" => {
                    view.settings_open = true;
                    view.settings_page = SettingsPage::Ai;
                }
                "p3-ai-edit" => {
                    view.layout =
                        Node::Leaf(Leaf::new(1, vec!["项目/插件系统设计.md".to_string()]));
                    view.focused_leaf = 1;
                    view.next_id = 2;
                    view.open_ai_sidebar(Some(ai::AiMode::Edit));
                    // Demo selection: first paragraph of the note.
                    view.ensure_editor(1, "项目/插件系统设计.md");
                    if let Some(ed) = view
                        .editors
                        .get_mut(&(1, "项目/插件系统设计.md".to_string()))
                    {
                        if let (Some(a), Some(b)) = (
                            ed.text.find("插件通过注册表"),
                            ed.text.find("吃自己的狗粮。"),
                        ) {
                            ed.anchor = a;
                            ed.head = b + "吃自己的狗粮。".len();
                        }
                    }
                    view.ai.demo_pending = Some("总结以下文本为简洁要点".to_string());
                }
                _ => {
                    view.open_ai_sidebar(Some(ai::AiMode::Ask));
                    view.ai.demo_pending = Some("插件系统如何做沙箱隔离和权限审批？".to_string());
                }
            }
        }
        if demo.starts_with("p4-") {
            // Screenshot states for P4 (isolated config/vault copies).
            view.right_visible = true;
            match demo.as_str() {
                "p4-mcp-settings" => {
                    view.settings_open = true;
                    view.settings_page = SettingsPage::Mcp;
                    view.mcp.server.enabled = true;
                    view.mcp.server.ensure_token();
                    view.mcp
                        .clients_file
                        .servers
                        .push(mcp_client::McpClientConfig {
                            name: "weather".into(),
                            transport: mcp_client::McpTransport::Stdio,
                            command: "npx".into(),
                            args: vec!["-y".into(), "weather-mcp".into()],
                            ..Default::default()
                        });
                }
                "p4-review" => {
                    view.right_width = 400.;
                    let root = view.index.root.clone();
                    let before = std::fs::read_to_string(root.join("项目/插件系统设计.md"))
                        .unwrap_or_default();
                    let after = before.replace(
                        "吃自己的狗粮。",
                        "吃自己的狗粮。TSX 插件与核心功能走同一注册表。",
                    );
                    let _ = changeset_store::submit(
                        &root,
                        "mcp",
                        "MCP 修改 项目/插件系统设计.md",
                        ai::ChangeSet::single("项目/插件系统设计.md", "MCP 修改", &before, &after),
                    );
                    let _ = changeset_store::submit(
                        &root,
                        "agent",
                        "Agent 新建 周回顾.md",
                        ai::ChangeSet::single(
                            "周回顾.md",
                            "新建",
                            "",
                            "# 周回顾\n\n- P4 MCP 双向完成\n",
                        ),
                    );
                    view.open_review_center();
                    if let Some(first) = view.mcp.review_items.first() {
                        view.mcp.review_expanded = Some(first.id.clone());
                    }
                }
                _ => {
                    // p4-ai-base (AI .base view generation demo)
                    view.right_width = 400.;
                    view.ai.config = ai::AiConfig::default();
                    view.open_generate();
                    view.mcp.demo_generate = Some("项目看板，按状态分组".into());
                }
            }
        }
        if demo.starts_with("p5-") {
            // Screenshot states for P5 ecosystem.
            match demo.as_str() {
                "p5-theme" => {
                    view.settings_open = true;
                    view.settings_page = SettingsPage::Appearance;
                    if let Some(pack) = view.all_themes().into_iter().find(|t| t.id == "warm-paper")
                    {
                        view.select_theme(&pack);
                    }
                }
                "p5-plugin-detail" => {
                    view.settings_open = true;
                    view.settings_page = SettingsPage::CommunityPlugins;
                    view.open_market();
                    view.market.busy = false;
                    view.market.detail_id = Some("daily-review".into());
                }
                _ => {
                    // p5-market
                    view.settings_open = true;
                    view.settings_page = SettingsPage::CommunityPlugins;
                    view.open_market();
                    view.market.busy = false;
                }
            }
        }
        if demo.starts_with("fix2-") {
            // Screenshot states: modal corners / resize / market
            // browse, light theme like zhao's Mac shot.
            if !demo.contains("dark") {
                view.settings.theme = ThemeKind::Light;
                view.settings.theme_id = "light".into();
            }
            view.settings_open = true;
            view.settings_page = SettingsPage::CommunityPlugins;
            if demo == "fix2-resize" {
                view.settings_modal_w = 1120.;
                view.settings_modal_h = 760.;
            }
            if demo == "fix2-market" {
                view.open_market();
                view.market.busy = false;
            }
        }
        if demo.starts_with("fix3-") {
            view.settings.theme = ThemeKind::Light;
            view.settings.theme_id = "light".into();
            if demo == "fix3-vault-switcher" {
                view.vault_switcher_open = true;
            }
            if demo == "fix3-drag-collapse" {
                // Mid-drag below the collapse threshold: left sidebar
                // dragged shut, right kept narrow (120px, no floor).
                view.drag = Some(Drag::LeftSidebar {
                    start_x: 304.,
                    start_w: 260.,
                });
                view.left_width = 40.;
                view.left_shown_w = 0.;
                view.right_width = 120.;
                view.right_shown_w = 120.;
                view.status_msg = "插件已更新 欢迎使用 obnote.md".into();
            }
        }
        if demo.starts_with("fix4-") {
            view.settings.theme = ThemeKind::Light;
            view.settings.theme_id = "light".into();
            if demo == "fix4-modal-drag" {
                // Settings modal dragged off-center (persisted pos).
                view.settings_open = true;
                view.settings_page = SettingsPage::CommunityPlugins;
                view.settings_modal_pos = Some((36., 28.));
            }
            if demo == "fix4-left-max" {
                // Left sidebar dragged to the right sidebar's edge:
                // center squeezed away (1440 window assumed; the
                // display fit clamps to the real window).
                view.left_width = 1440. - 44. - view.right_width;
            }
            if demo == "fix4-right-max" {
                view.right_width = 1440. - 44. - view.left_width;
            }
        }
        if demo == "settings-hotkeys" {
            // Screenshot state: recording the palette binding while a
            // steal-conflict prompt is open for the graph command.
            view.hotkey_recording = Some("palette".to_string());
            view.hotkey_conflict = Some((
                "graph".to_string(),
                hotkeys::parse_binding("mod+p").unwrap(),
                "打开命令面板".to_string(),
            ));
            view.hotkey_error = Some("Ctrl+C 是固定快捷键（复制），不能绑定。".to_string());
        }
        if !demo.is_empty() {
            view.left_shown_w = if view.left_visible {
                view.left_width
            } else {
                0.
            };
            view.right_shown_w = if view.right_visible {
                view.right_width
            } else {
                0.
            };
            view.left_anim = None;
            view.right_anim = None;
        }
        view.snapshot_plugin_mtimes();
        // Poll + blink loops are entity-level, not vault-level: on an
        // in-place vault switch AppView::new runs again for the new
        // vault, but the loops from the first construction keep
        // ticking against the swapped state — never spawn duplicates
        // (plugin schedules would double-fire).
        static LOOPS_STARTED: std::sync::atomic::AtomicBool =
            std::sync::atomic::AtomicBool::new(false);
        let first = !LOOPS_STARTED.swap(true, std::sync::atomic::Ordering::SeqCst);
        view.start_index_and_watcher(cx, first);
        if !first {
            return view;
        }
        // Caret blink loop: toggles the shared caret state and
        // notifies ONLY the isolated CaretLayer entity — the
        // AppView element tree (editor included) is not rebuilt
        // on blink (P0 渲染三件套, docs/rendering.md).
        let caret_layer = view.caret_layer.clone();
        let caret_state = view.caret_state.clone();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(530))
                .await;
            let editing = this
                .update(cx, |this, _cx| {
                    this.mode_of(this.focused_leaf) != EditorMode::Reading
                        && !this.graph_open()
                        && !this.palette_open
                        && !this.settings_open
                        && this.context_menu.is_none()
                        && this.confirm.is_none()
                })
                .unwrap_or(false);
            if editing {
                let on = !caret_state.borrow().on;
                caret_state.borrow_mut().on = on;
                caret_layer.update(cx, |_, cx| cx.notify());
            }
        })
        .detach();
        view
    }

    /// Caret visible again after edit/click; the CaretLayer picks
    /// it up on its next notify (blink tick or editor render).
    fn reset_blink(&self) {
        self.caret_state.borrow_mut().on = true;
    }

    fn theme(&self) -> Theme {
        // P5: theme pack tokens > base; user accent override beats
        // the pack; snippets beat both (see theme.rs precedence).
        let pack = self.active_theme_pack();
        let mut snippets = theme::builtin_snippets();
        for custom in &self.custom_snippets {
            if !snippets.iter().any(|s| s.id == custom.id) {
                snippets.push(custom.clone());
            }
        }
        let enabled: Vec<theme::Snippet> = snippets
            .into_iter()
            .filter(|s| self.settings.enabled_snippets.contains(&s.id))
            .collect();
        Theme::from_resolved(theme::resolve(
            &pack,
            if self.settings.accent_override {
                Some(self.settings.accent)
            } else {
                None
            },
            &enabled,
        ))
    }

    fn persist_settings(&self) {
        self.settings.save(&self.index.root);
    }

    /// Displayed sidebar widths for this frame (L3 animation).
    /// Visibility/width changes start a ~150ms slide from the last
    /// rendered width — centrally, so every toggle path (topbar,
    /// hotkey, command, search-for-tag) animates the same way.
    /// Divider drags snap (the pointer owns the width).
    fn sidebar_widths(&mut self, win_w: f32, cx: &mut Context<Self>) -> (f32, f32) {
        fn step(
            shown: &mut f32,
            anim: &mut Option<SidebarAnim>,
            target: f32,
            dragging: bool,
        ) -> f32 {
            if dragging {
                *anim = None;
                *shown = target;
                return target;
            }
            if let Some(a) = *anim {
                if a.to != target {
                    // Retarget mid-flight from the current width.
                    *anim = Some(SidebarAnim {
                        from: *shown,
                        to: target,
                        start: Instant::now(),
                    });
                } else if anim::finished(a.start.elapsed().as_millis(), anim::SIDEBAR_MS) {
                    *anim = None;
                    *shown = target;
                    return target;
                }
            } else if (*shown - target).abs() > 0.5 {
                *anim = Some(SidebarAnim {
                    from: *shown,
                    to: target,
                    start: Instant::now(),
                });
            }
            if let Some(a) = *anim {
                *shown = anim::width_at(
                    a.from,
                    a.to,
                    a.start.elapsed().as_millis(),
                    anim::SIDEBAR_MS,
                );
            }
            *shown
        }
        // While dragging, the live width may go below the collapse
        // threshold: shown width snaps to 0 (dragged shut) and comes
        // back if the pointer returns before release (Obsidian).
        let left_target = if !self.left_visible
            || (matches!(self.drag, Some(Drag::LeftSidebar { .. }))
                && settings::sidebar_collapses_at(self.left_width))
        {
            0.
        } else {
            self.left_width
        };
        let right_target = if !self.right_visible
            || (matches!(self.drag, Some(Drag::RightSidebar { .. }))
                && settings::sidebar_collapses_at(self.right_width))
        {
            0.
        } else {
            self.right_width
        };
        let left = step(
            &mut self.left_shown_w,
            &mut self.left_anim,
            left_target,
            matches!(self.drag, Some(Drag::LeftSidebar { .. })),
        );
        let right = step(
            &mut self.right_shown_w,
            &mut self.right_anim,
            right_target,
            matches!(self.drag, Some(Drag::RightSidebar { .. })),
        );
        self.ensure_anim_ticker(cx);
        // A dragged-to-max sidebar plus a shrunken window must not
        // overflow: shrink proportionally for display only (the
        // stored widths return when the window grows back).
        let ribbon_w = if self.settings.show_ribbon { 44. } else { 0. };
        settings::fit_sidebar_widths(left, right, win_w, ribbon_w)
    }

    fn anim_active(&self) -> bool {
        self.left_anim.is_some()
            || self.right_anim.is_some()
            || self
                .tab_fade
                .as_ref()
                .map(|(_, _, at)| !anim::finished(at.elapsed().as_millis(), anim::TAB_FADE_MS))
                .unwrap_or(false)
    }

    /// 16ms GPUI-executor tick while a sidebar slide or tab fade
    /// runs; stops itself when nothing is animating.
    fn ensure_anim_ticker(&mut self, cx: &mut Context<Self>) {
        if self.anim_ticking || !self.anim_active() {
            return;
        }
        self.anim_ticking = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(anim::TICK_MS))
                .await;
            let keep = this
                .update(cx, |this, cx| {
                    if this.anim_active() {
                        cx.notify();
                        true
                    } else {
                        this.anim_ticking = false;
                        cx.notify();
                        false
                    }
                })
                .unwrap_or(false);
            if !keep {
                break;
            }
        })
        .detach();
    }

    /// Current binding label for a rebindable command ("" unbound);
    /// menus/tooltips/palette all read through here so hints follow
    /// rebinding immediately.
    fn hotkey_label(&self, id: &str) -> String {
        self.hotkeys.label(id, cfg!(target_os = "macos"))
    }

    /// " Ctrl+P"-style suffix, empty when unbound.
    fn hotkey_suffix(&self, id: &str) -> String {
        let label = self.hotkey_label(id);
        if label.is_empty() {
            String::new()
        } else {
            format!(" {label}")
        }
    }

    fn apply_hotkey(&mut self, id: &str, binding: Option<hotkeys::Binding>) {
        self.hotkeys.set(id, binding);
        self.hotkeys.save(&self.index.root);
    }

    /// Interface font size (外观 → 界面字号 slider, truly wired:
    /// chrome text sized 13px at the default scales with this).
    pub(crate) fn ui_fs(&self) -> f32 {
        self.settings.ui_font_size
    }

    fn persist_workspace(&self) {
        // Per-tab modes ride inside the layout leaves; prune stale
        // keys first so direct tabs.retain sites cannot leak them.
        let mut layout = self.layout.clone();
        layout.prune_tab_modes();
        let mut collapsed_dirs: Vec<String> = self.collapsed_dirs.iter().cloned().collect();
        collapsed_dirs.sort();
        let histories = self
            .histories
            .iter()
            .filter(|(id, h)| layout.leaf(**id).is_some() && (h.can_back() || h.can_forward()))
            .map(|(id, h)| {
                let mut hist = h.clone();
                hist.truncate();
                (id.to_string(), hist)
            })
            .collect();
        WorkspaceState {
            left_width: self.left_width,
            right_width: self.right_width,
            left_visible: self.left_visible,
            right_visible: self.right_visible,
            layout: Some(layout),
            focused_leaf: self.focused_leaf,
            left_view: self.left_view.as_str().to_string(),
            right_view: self.right_view.as_str().to_string(),
            collapsed_dirs,
            sort_by_mtime: self.sort_by_mtime,
            histories,
            settings_modal_w: self.settings_modal_w,
            settings_modal_h: self.settings_modal_h,
            market_modal_w: self.market_modal_w,
            market_modal_h: self.market_modal_h,
            settings_modal_pos: self.settings_modal_pos,
            market_modal_pos: self.market_modal_pos,
        }
        .save(&self.index.root);
    }

    /// Kick off the background index build + filesystem watcher, and a
    /// poll loop that drains both on the UI thread. The window renders
    /// immediately from the path-only stub index.
    fn start_index_and_watcher(&mut self, cx: &mut Context<Self>, spawn_poll: bool) {
        let root = self.index.root.clone();
        let (tx, rx) = std::sync::mpsc::channel::<VaultIndex>();
        self.index_rx = Some(rx);
        self.index_spin_start = Some(Instant::now());
        let build_root = root.clone();
        std::thread::Builder::new()
            .name("obnote-index-build".into())
            .spawn(move || {
                let built = VaultIndex::build(&build_root);
                let _ = tx.send(built);
            })
            .ok();
        let watcher = watcher::start(&root);
        eprintln!("obnote: file watcher mode = {:?}", watcher.mode);
        self.watcher = Some(watcher);
        if !spawn_poll {
            return;
        }
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(120))
                .await;
            if this
                .update(cx, |this, cx| {
                    if this.poll_external(cx) {
                        cx.notify();
                    }
                })
                .is_err()
            {
                break;
            }
        })
        .detach();
    }

    fn record_self_write(&mut self, rel: &str, content: &str) {
        self.self_writes.insert(
            rel.to_string(),
            (vaultfs::content_hash(content.as_bytes()), Instant::now()),
        );
    }

    /// Drain background build + watcher batches. Returns true if the UI
    /// should repaint.

    /// Plugin runtime tick (on the 120ms poll): flush queued
    /// clipboard writes, detect active-note changes, deliver
    /// throttled/coalesced events, run due schedules (app-runtime
    /// only; missed runs while closed never catch up).
    fn plugin_tick(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        // TSX plugins: resolve async host calls, run timers, and
        // re-render views whose hook state changed. Other tracks
        // are synchronous and poll to None.
        let tsx_ids: Vec<String> = self.loaded_plugins.keys().cloned().collect();
        for pid in tsx_ids {
            let Some(mut plugin) = self.loaded_plugins.remove(&pid) else {
                continue;
            };
            let Some(poll) = plugin.poll_tsx() else {
                self.loaded_plugins.insert(pid, plugin);
                continue;
            };
            self.merge_plugin_usage(&mut plugin);
            if let Some(fatal) = poll.fatal {
                self.plugin_errors.insert(pid.clone(), fatal.clone());
                self.status_msg = format!("插件 {pid} 出错已停用：{fatal}");
                self.code_block_cache.borrow_mut().clear();
                self.rebuild_registry();
                changed = true;
                continue;
            }
            self.loaded_plugins.insert(pid.clone(), plugin);
            if !poll.effects.is_empty() {
                self.apply_plugin_effects(&pid, poll.effects, cx);
                changed = true;
            }
            // Agent-started async work: writes become review
            // proposals, destructive/editor/clipboard effects drop.
            for effect in poll.quarantined_effects {
                changed = true;
                match effect {
                    Effect::CreateNote { path, content } | Effect::UpdateNote { path, content } => {
                        let before = self
                            .index
                            .note(&path)
                            .and_then(|n| n.content.clone())
                            .unwrap_or_default();
                        let _ = changeset_store::submit(
                            &self.index.root,
                            &format!("plugin:{pid}"),
                            &format!("Agent 经插件 {pid} 修改 {path}"),
                            ai::ChangeSet::single(&path, "插件修改", &before, &content),
                        );
                        self.status_msg = format!("插件 {pid} 的修改已进入审核中心：{path}");
                    }
                    Effect::BlockWrite {
                        path,
                        xml,
                        op,
                        summary,
                        ..
                    } => {
                        // Agent block writes review as a block
                        // ChangeSet: projection diff preview + op
                        // re-applied on approval.
                        let before_xml = std::fs::read_to_string(self.index.root.join(&path))
                            .unwrap_or_default();
                        let before = crate::qdoc_index::extract(&before_xml)
                            .map(|ex| ex.projection)
                            .unwrap_or_default();
                        let after = crate::qdoc_index::extract(&xml)
                            .map(|ex| ex.projection)
                            .unwrap_or_default();
                        let _ = changeset_store::submit(
                            &self.index.root,
                            &format!("plugin:{pid}"),
                            &format!("Agent 经插件 {pid} 块操作 {path}：{summary}"),
                            ai::block_changeset(&path, &summary, &before, &after, op, &summary),
                        );
                        self.status_msg = format!("插件 {pid} 的块操作已进入审核中心：{path}");
                    }
                    Effect::Notice(message) => self.status_msg = message,
                    Effect::Log(message) => self.push_plugin_log(&pid, &message),
                    Effect::SetStatus(text) => {
                        self.plugin_status.insert(pid.clone(), text);
                    }
                    _ => self.push_plugin_log(
                        &pid,
                        "Agent 调用产生的删除/重命名/编辑器/剪贴板请求已忽略",
                    ),
                }
            }
            for result in poll.command_results {
                if let Some(view_id) = result.get("openView").and_then(|v| v.as_str()) {
                    let view_id = view_id.to_string();
                    self.open_plugin_view(&pid, &view_id);
                    changed = true;
                }
            }
            for view_id in poll.dirty_views {
                if view_id == "__settings" {
                    if self.plugin_settings_cache.contains_key(&pid) {
                        self.refresh_plugin_settings(&pid);
                        changed = true;
                    }
                } else if self
                    .plugin_view_cache
                    .contains_key(&(pid.clone(), view_id.clone()))
                {
                    self.refresh_plugin_view(&pid, &view_id);
                    changed = true;
                }
            }
        }
        if let Some(text) = self.pending_clipboard_write.take() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
        let active = self.active_rel().filter(|rel| !rel.starts_with("plugin:"));
        if active != self.last_active_rel {
            let first = self.last_active_rel.is_none() && active.is_some();
            self.last_active_rel = active.clone();
            if !first {
                if let Some(rel) = active {
                    self.emit_plugin_event("activeNoteChanged", serde_json::json!({"path": rel}));
                }
            }
        }
        // Events: deliver to subscribers, 500ms per plugin+event;
        // throttled ones stay queued and coalesce by count.
        if !self.pending_plugin_events.is_empty() && !self.loaded_plugins.is_empty() {
            let now = Instant::now();
            let queued = std::mem::take(&mut self.pending_plugin_events);
            let mut deferred: Vec<(String, serde_json::Value)> = Vec::new();
            for (name, payload) in queued {
                let subscribers: Vec<String> = self
                    .loaded_plugins
                    .iter()
                    .filter(|(_, p)| p.manifest().contributes.events.iter().any(|e| e == &name))
                    .map(|(pid, _)| pid.clone())
                    .collect();
                let mut delivered_any = false;
                for pid in subscribers {
                    let key = plugin_api::event_key(&pid, &name);
                    if self.event_throttle.should_deliver(&key, now) {
                        let coalesced = self.event_throttle.take_coalesced(&key);
                        let mut body = payload.clone();
                        if coalesced > 0 {
                            if let Some(obj) = body.as_object_mut() {
                                obj.insert("coalesced".into(), serde_json::json!(coalesced));
                            }
                        }
                        self.call_plugin(
                            &pid,
                            "obnote_on_event",
                            serde_json::json!({
                                "viewId": "__event",
                                "eventId": name,
                                "payload": body,
                            }),
                            cx,
                        );
                        delivered_any = true;
                        changed = true;
                    }
                }
                if !delivered_any {
                    deferred.push((name, payload));
                }
            }
            // Keep deferred (throttled) events for the next tick,
            // capped so a storm cannot grow unboundedly.
            deferred.truncate(64);
            self.pending_plugin_events = deferred;
            self.event_throttle.prune(now);
        } else if self.loaded_plugins.is_empty() {
            self.pending_plugin_events.clear();
        }
        // Schedules: check ~1/s.
        if self.schedule_last_check.elapsed() >= std::time::Duration::from_secs(1) {
            self.schedule_last_check = Instant::now();
            let now_unix = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let tz_offset = local_tz_offset_secs(now_unix);
            let mut due: Vec<(String, String)> = Vec::new();
            let schedules = self.registry.schedules.clone();
            for sched in &schedules {
                let key = format!("{}:{}", sched.plugin_id, sched.id);
                if self.settings.paused_schedules.contains(&key) {
                    continue;
                }
                let Ok(spec) = plugin_api::parse_schedule(&sched.spec) else {
                    continue;
                };
                let next = *self
                    .schedule_next
                    .entry(key.clone())
                    .or_insert_with(|| spec.next_due(now_unix, tz_offset).unwrap_or(i64::MAX));
                if now_unix >= next {
                    if let CommandAction::PluginCommand { command_id, .. } = &sched.action {
                        due.push((sched.plugin_id.clone(), command_id.clone()));
                    }
                    self.schedule_next
                        .insert(key, spec.next_due(now_unix, tz_offset).unwrap_or(i64::MAX));
                }
            }
            for (pid, command) in due {
                if self.loaded_plugins.contains_key(&pid) {
                    let title = self
                        .registry
                        .schedules
                        .iter()
                        .find(|sc| sc.plugin_id == pid)
                        .map(|sc| sc.title.clone())
                        .unwrap_or_default();
                    self.push_plugin_log(&pid, &format!("定时任务触发：{title}"));
                    self.run_plugin_command(&pid, &command, cx);
                    changed = true;
                }
            }
        }
        changed
    }

    fn poll_external(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        // Plugin drag finished (dropped / Esc / released outside
        // a target / dragged out of the window): fire onDragEnd
        // through the normal plugin-event path. onDrop already
        // fired synchronously on mouse-up, so order is
        // onDrop → onDragEnd.
        if let Some(ended) = schema_drag::take_ended(cx.has_active_drag()) {
            self.plugin_event(
                &ended.owner,
                &ended.view_id,
                &ended.event,
                ended.payload,
                cx,
            );
            changed = true;
        }
        if let Some(rx) = &self.index_rx {
            if let Ok(built) = rx.try_recv() {
                self.index = built;
                self.index_rx = None;
                self.index_spin_start = None;
                // Edits/saves that raced the build win over its snapshot.
                let dirty_rels: Vec<String> = self
                    .editors
                    .iter()
                    .filter(|(_, e)| e.dirty)
                    .map(|((_, r), _)| r.clone())
                    .collect();
                for rel in dirty_rels {
                    if let Some((_, e)) =
                        self.editors.iter().find(|((_, r), e)| *r == rel && e.dirty)
                    {
                        let text = &e.text;
                        self.index.upsert_content(&rel, text);
                    }
                }
                let saved: Vec<String> = self.self_writes.keys().cloned().collect();
                for rel in saved {
                    self.index.upsert_from_disk(&rel);
                }
                eprintln!(
                    "obnote: index ready: {} notes, ~{:.1} MiB resident",
                    self.index.len(),
                    self.index.approx_memory_bytes() as f64 / 1048576.0
                );
                self.status_msg = format!("已索引 {} 篇笔记", self.index.len());
                self.ensure_sample_qbase();
                // Plugin views/code blocks rendered against the stub
                // index need a refresh with real data: notify data
                // plugins (noteChanged = reload) and re-render every
                // open plugin view, center tabs included.
                self.code_block_cache.borrow_mut().clear();
                self.emit_plugin_event("noteChanged", serde_json::json!({"path": ""}));
                for (pid, vid) in self.open_plugin_views() {
                    if self.loaded_plugins.contains_key(&pid) {
                        self.refresh_plugin_view(&pid, &vid);
                    }
                }
                changed = true;
                if let Some(prompt) = self.ai.demo_pending.take() {
                    self.ai_send_prompt(prompt, cx);
                }
                if let Some(desc) = self.mcp.demo_generate.take() {
                    self.ai.input = editor::EditorState::new(desc);
                    self.generate_submit(cx);
                }
            }
        }
        if self.ai_poll(cx) {
            changed = true;
        }
        if self.mcp_poll(cx) {
            changed = true;
        }
        if self.market_poll() {
            changed = true;
        }
        if self.update_poll() {
            changed = true;
        }
        if self.hot_reload_check() {
            changed = true;
        }
        if self.plugin_tick(cx) {
            changed = true;
        }
        let batches: Vec<Vec<PathBuf>> = match &self.watcher {
            Some(w) => {
                let mut out = Vec::new();
                while let Ok(batch) = w.batches.try_recv() {
                    out.push(batch);
                }
                out
            }
            None => Vec::new(),
        };
        for batch in batches {
            if self.reconcile_batch(batch) {
                changed = true;
            }
        }
        if changed {
            // External creates/deletes: prune stale tree selection
            // and collapsed folders that no longer exist.
            let index = &self.index;
            self.tree_sel.retain_existing(&|rel| {
                index.entries.contains_key(rel)
                    || index.dirs.contains(rel)
                    || index.bases.contains(rel)
                    || index.qbases.contains(rel)
                    || index.attachments.iter().any(|a| a.rel_path == rel)
            });
            self.collapsed_dirs.retain(|d| self.index.dirs.contains(d));
        }
        // Toast mirrors status_msg changes (Obsidian bottom-right
        // notice); expiry needs a repaint even when nothing else did.
        if !self.status_msg.is_empty() && self.status_msg != self.toast_seen {
            self.toast_seen = self.status_msg.clone();
            self.toast = Some((self.status_msg.clone(), Instant::now()));
            changed = true;
        }
        if let Some((_, at)) = &self.toast {
            if at.elapsed() > std::time::Duration::from_millis(4500) {
                self.toast = None;
                changed = true;
            }
        }
        // Keep repainting while the index builds so the status-bar
        // spinner animates (120ms poll cadence).
        changed || self.index_rx.is_some()
    }

    fn reconcile_batch(&mut self, batch: Vec<PathBuf>) -> bool {
        // Snapshot open-note contents before reconcile so deletions can
        // retain them in their tabs.
        let mut open_contents: HashMap<String, String> = HashMap::new();
        for rel in self.all_open_rels() {
            if let Some(entry) = self.index.note(&rel) {
                if let Some(content) = &entry.content {
                    open_contents.insert(rel, content.clone());
                }
            }
        }
        self.self_writes
            .retain(|_, (_, at)| at.elapsed() < std::time::Duration::from_secs(15));
        let own: HashMap<String, u64> = self
            .self_writes
            .iter()
            .map(|(k, (h, _))| (k.clone(), *h))
            .collect();
        let report = self.index.reconcile_paths(&batch, &own);
        if report.is_empty() {
            return false;
        }
        // Renames: tabs and editor state follow the file.
        for (old, new) in &report.renamed {
            self.rename_open_refs(old, new);
            self.status_msg = format!("外部重命名：{old} → {new}");
        }
        for rel in report.created.iter().chain(report.modified.iter()) {
            self.deleted_open.remove(rel);
            if self.is_open(rel) && !rel.ends_with(".xml") {
                let external = self
                    .index
                    .note(rel)
                    .and_then(|e| e.content.clone())
                    .unwrap_or_default();
                if self.rel_is_dirty(rel) {
                    // Never silently overwrite unsaved work.
                    self.conflicts.insert(rel.clone(), external);
                    self.status_msg = format!("冲突：{rel} 被外部修改，你的未保存修改已保留");
                } else {
                    self.refresh_editors(rel, &external);
                }
            }
        }
        for rel in &report.deleted {
            if self.is_open(rel) && !rel.ends_with(".xml") {
                // Retain content in every leaf showing it.
                let content = open_contents.get(rel).cloned().unwrap_or_default();
                for leaf_id in self.leaves_showing(rel) {
                    self.editors
                        .entry((leaf_id, rel.clone()))
                        .or_insert_with(|| EditorState::new(content.clone()));
                }
                self.deleted_open.insert(rel.clone());
                self.status_msg = format!("文件已在外部删除：{rel}（内容保留在标签页）");
            }
        }
        let external_count = report.created.len() + report.modified.len() + report.deleted.len();
        if external_count > 0 && self.conflicts.is_empty() && self.deleted_open.is_empty() {
            self.status_msg = format!("外部变更已同步：{external_count} 篇");
        }
        true
    }

    fn all_open_rels(&self) -> Vec<String> {
        let mut rels = Vec::new();
        fn walk(node: &Node, out: &mut Vec<String>) {
            match node {
                Node::Leaf(leaf) => out.extend(leaf.tabs.iter().cloned()),
                Node::Split { a, b, .. } => {
                    walk(a, out);
                    walk(b, out);
                }
            }
        }
        walk(&self.layout, &mut rels);
        rels.sort();
        rels.dedup();
        rels
    }

    fn is_open(&self, rel: &str) -> bool {
        self.all_open_rels().iter().any(|r| r == rel) || self.editors.keys().any(|(_, r)| r == rel)
    }

    fn leaves_showing(&self, rel: &str) -> Vec<u64> {
        let mut out = Vec::new();
        fn walk(node: &Node, rel: &str, out: &mut Vec<u64>) {
            match node {
                Node::Leaf(leaf) => {
                    if leaf.tabs.iter().any(|t| t == rel) {
                        out.push(leaf.id);
                    }
                }
                Node::Split { a, b, .. } => {
                    walk(a, rel, out);
                    walk(b, rel, out);
                }
            }
        }
        walk(&self.layout, rel, &mut out);
        out
    }

    fn rel_is_dirty(&self, rel: &str) -> bool {
        self.editors
            .iter()
            .any(|((_, r), e)| r == rel && (e.dirty || e.is_composing()))
    }

    /// Replace editor buffers for `rel` with external content, keeping
    /// each caret's line/column (clamped to the new text).
    fn refresh_editors(&mut self, rel: &str, external: &str) {
        for ((_, r), ed) in self.editors.iter_mut() {
            if r == rel {
                let (line, col) = line_col_of(&ed.text, ed.head);
                let (aline, acol) = line_col_of(&ed.text, ed.anchor);
                ed.text = external.to_string();
                ed.head = offset_of_line_col(external, line, col);
                ed.anchor = offset_of_line_col(external, aline, acol);
                ed.marked = None;
                ed.dirty = false;
            }
        }
    }

    fn rename_open_refs(&mut self, old: &str, new: &str) {
        // Tabs + pinned + per-tab modes move with the note.
        self.layout.rename_tab(old, new);
        if let Some(state) = self.qdoc_states.remove(old) {
            self.qdoc_states.insert(new.to_string(), state);
        }
        self.tree_sel.remap_prefix(old, new);
        let keys: Vec<(u64, String)> = self
            .editors
            .keys()
            .filter(|(_, r)| r == old)
            .cloned()
            .collect();
        for (leaf, _) in keys {
            if let Some(ed) = self.editors.remove(&(leaf, old.to_string())) {
                self.editors.insert((leaf, new.to_string()), ed);
            }
        }
        if let Some(c) = self.conflicts.remove(old) {
            self.conflicts.insert(new.to_string(), c);
        }
        if self.deleted_open.remove(old) {
            self.deleted_open.insert(new.to_string());
        }
        self.persist_workspace();
    }

    /// Conflict resolution from the banner.
    fn resolve_conflict(&mut self, rel: &str, load_external: bool) {
        let Some(external) = self.conflicts.remove(rel) else {
            return;
        };
        if load_external {
            self.refresh_editors(rel, &external);
            self.index.upsert_content(rel, &external);
            self.status_msg = format!("已载入外部版本：{rel}");
        } else {
            // Keep mine: force-save the buffer over the external version.
            for ((_, r), e) in self.editors.iter_mut() {
                if r == rel {
                    e.dirty = true;
                }
            }
            self.save_rel(rel);
            self.status_msg = format!("已保留我的版本并覆盖：{rel}");
        }
    }

    /// Restore an externally deleted note from its retained tab content.
    fn restore_deleted(&mut self, rel: &str) {
        let root = self.index.root.clone();
        let result = {
            let content = self
                .editors
                .iter()
                .find(|((_, r), _)| r == rel)
                .map(|(_, e)| e.text.as_str())
                .unwrap_or_default();
            let result = vaultfs::atomic_write(&root, rel, content.as_bytes());
            if result.is_ok() {
                self.self_writes.insert(
                    rel.to_string(),
                    (vaultfs::content_hash(content.as_bytes()), Instant::now()),
                );
                self.index.upsert_content(rel, content);
            }
            result
        };
        match result {
            Ok(()) => {
                self.deleted_open.remove(rel);
                for ((_, r), e) in self.editors.iter_mut() {
                    if r == rel {
                        e.dirty = false;
                    }
                }
                self.status_msg = format!("已恢复文件：{rel}");
            }
            Err(err) => self.status_msg = err,
        }
    }

    /// After notes moved on disk (rename / folder rename / tree
    /// drag-move): point tabs, editors, history, bookmarks and
    /// recents at the new rels.
    fn apply_renamed_pairs(&mut self, pairs: &[(String, String)]) {
        for (old, new) in pairs {
            self.rename_open_refs(old, new);
            for hist in self.histories.values_mut() {
                hist.rename(old, new);
            }
            for b in self.bookmarks.iter_mut() {
                if b == old {
                    *b = new.clone();
                }
            }
            for r in self.recent_notes.iter_mut() {
                if r == old {
                    *r = new.clone();
                }
            }
            self.deleted_open.remove(old);
        }
        if !pairs.is_empty() {
            self.save_bookmarks();
        }
    }

    /// Rewrite inbound wikilink/md links for moved notes (the same
    /// pass rename uses). Returns how many notes were rewritten.
    fn rewrite_links_for_pairs(&mut self, pairs: &[(String, String)]) -> usize {
        let mut rewritten = 0usize;
        for (old_rel, new_rel) in pairs {
            // .md 来源：文本重写（投影不参与，.xml 单独处理）。
            let sources: Vec<(String, String)> = self
                .index
                .entries
                .values()
                .filter(|e| e.rel_path.ends_with(".md"))
                .filter_map(|e| e.content.clone().map(|c| (e.rel_path.clone(), c)))
                .collect();
            for (rel, content) in sources {
                if let Some(new_content) =
                    index::rewrite_links_for_rename(&self.index, &rel, &content, old_rel, new_rel)
                {
                    if self.rel_is_dirty(&rel) {
                        // Buffer wins; rewrite it and let autosave persist.
                        for ((_, r), e) in self.editors.iter_mut() {
                            if r == &rel {
                                e.text = new_content.clone();
                            }
                        }
                        self.index.upsert_content(&rel, &new_content);
                    } else if vaultfs::atomic_write(&self.index.root, &rel, new_content.as_bytes())
                        .is_ok()
                    {
                        self.record_self_write(&rel, &new_content);
                        self.index.upsert_content(&rel, &new_content);
                        self.refresh_editors(&rel, &new_content);
                    }
                    rewritten += 1;
                }
            }
            // .xml 来源：链接标记/提及/[[文本]]/属性关系列表在
            // 块树内重写后序列化（未知块原样保留）。
            let xml_rels: Vec<String> = self.index.qdocs.iter().cloned().collect();
            for rel in xml_rels {
                self.qdoc_save(&rel);
                let Ok(xml) = std::fs::read_to_string(self.index.root.join(&rel)) else {
                    continue;
                };
                let index = &self.index;
                let resolve = |t: &str| index.resolve_link(t, Some(&rel));
                if let Some(updated) =
                    crate::qdoc_index::rewrite_links_xml(&xml, &resolve, old_rel, new_rel)
                {
                    if vaultfs::atomic_write(&self.index.root, &rel, updated.as_bytes()).is_ok() {
                        self.record_self_write(&rel, &updated);
                        self.index.upsert_content(&rel, &updated);
                        self.qdoc_reload(&rel);
                        rewritten += 1;
                    }
                }
            }
            // .sqlite 来源：Note 单元格 href 同步（引擎
            // rewrite_notes 只写变化的格）；打开中的表重载。
            let qbase_files: Vec<String> = self.index.qbases.iter().cloned().collect();
            let changed = crate::qbase_query::rewrite_qbase_note_refs(
                &self.index.root,
                &qbase_files,
                old_rel,
                new_rel,
            );
            if changed > 0 {
                rewritten += changed;
                for rel in &qbase_files {
                    if let Some(state) = self.qbase_states.get_mut(rel) {
                        state.stamp = None;
                    }
                    self.qbase_ensure(rel);
                }
            }
        }
        rewritten
    }

    /// In-app rename: move the file, then rewrite every wikilink/md link
    /// in the vault that resolved to it (alias/anchor preserved).
    fn rename_note(&mut self, old_rel: &str, new_title: &str) {
        let ext = if old_rel.ends_with(".xml") {
            ".xml"
        } else {
            ".md"
        };
        let new_title = new_title
            .trim()
            .trim_end_matches(".md")
            .trim_end_matches(".xml");
        if new_title.is_empty() || new_title.contains('/') || new_title.contains('\\') {
            self.status_msg = "名称无效".into();
            return;
        }
        let new_rel = match old_rel.rsplit_once('/') {
            Some((dir, _)) => format!("{dir}/{new_title}{ext}"),
            None => format!("{new_title}{ext}"),
        };
        if new_rel == old_rel {
            return;
        }
        if self.index.contains_file(&new_rel) || self.index.root.join(&new_rel).exists() {
            self.status_msg = format!("已存在同名笔记：{new_rel}");
            return;
        }
        // Flush unsaved edits of the note itself first.
        self.save_rel(old_rel);
        if let Err(err) = vaultfs::rename(&self.index.root, old_rel, &new_rel) {
            self.status_msg = err;
            return;
        }
        self.index.remove(old_rel);
        self.index.upsert_from_disk(&new_rel);
        let pairs = vec![(old_rel.to_string(), new_rel.clone())];
        self.apply_renamed_pairs(&pairs);
        let rewritten = self.rewrite_links_for_pairs(&pairs);
        self.status_msg = format!("已重命名为 {new_title}，更新 {rewritten} 篇笔记中的链接");
    }

    /// Plugin vault.renameNote: full-path move (cross-folder ok)
    /// with the same link rewriting as UI rename.
    fn plugin_rename_note(&mut self, from: &str, to: &str) {
        if !self.index.entries.contains_key(from) {
            self.status_msg = format!("插件重命名失败：{from} 不存在");
            return;
        }
        if self.index.entries.contains_key(to) || self.index.root.join(to).exists() {
            self.status_msg = format!("插件重命名失败：{to} 已存在");
            return;
        }
        self.save_rel(from);
        if let Err(err) = vaultfs::rename(&self.index.root, from, to) {
            self.status_msg = format!("插件重命名失败：{err}");
            return;
        }
        self.index.remove(from);
        self.index.upsert_from_disk(to);
        let pairs = vec![(from.to_string(), to.to_string())];
        self.apply_renamed_pairs(&pairs);
        let rewritten = self.rewrite_links_for_pairs(&pairs);
        self.status_msg = format!("插件已重命名 {from} → {to}，更新 {rewritten} 篇笔记中的链接");
        self.emit_plugin_event(
            "noteChanged",
            serde_json::json!({"path": to, "renamedFrom": from}),
        );
    }

    /// Banner for external-change conflicts / deletions of open notes.
    fn render_conflict_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let rel = self.active_rel()?;
        let t = self.theme();
        let (message, actions): (String, Vec<(&'static str, bool)>) =
            if self.conflicts.contains_key(&rel) {
                (
                    format!(
                        "「{}」被外部修改，你有未保存的修改。",
                        index::title_of(&rel)
                    ),
                    vec![("载入外部版本", true), ("保留我的版本", false)],
                )
            } else if self.deleted_open.contains(&rel) {
                (
                    format!(
                        "「{}」的文件已在外部删除，内容保留在此标签页。",
                        index::title_of(&rel)
                    ),
                    vec![("另存恢复文件", true), ("忽略", false)],
                )
            } else {
                return None;
            };
        let is_conflict = self.conflicts.contains_key(&rel);
        let mut bar = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(14.))
            .py(px(7.))
            .flex_none()
            .bg(rgb(t.accent_deep).opacity(0.18))
            .border_b_1()
            .border_color(c(t.border))
            .text_size(px(13.))
            .text_color(c(t.text))
            .child(div().flex_1().child(message));
        for (label, primary) in actions {
            let rel = rel.clone();
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("banner-{label}")))
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .bg(c(if primary { t.accent_deep } else { t.bg_hover }))
                    .text_color(c(if primary { 0xffffff } else { t.text }))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if is_conflict {
                            this.resolve_conflict(&rel, primary);
                        } else if primary {
                            this.restore_deleted(&rel);
                        } else {
                            this.deleted_open.remove(&rel);
                        }
                        cx.notify();
                    })),
            );
        }
        Some(bar.into_any_element())
    }

    fn focused(&self) -> Option<&Leaf> {
        self.layout.leaf(self.focused_leaf)
    }

    fn active_rel(&self) -> Option<String> {
        self.focused()
            .and_then(|l| l.active_tab().map(|s| s.to_string()))
    }

    fn graph_open(&self) -> bool {
        self.focused().map(|l| l.graph).unwrap_or(false)
    }

    fn active_note(&self) -> Option<&NoteEntry> {
        self.active_rel().and_then(|rel| self.index.note(&rel))
    }

    /// Context snapshot for `when` clauses (when.rs), built fresh
    /// at render/dispatch so contribution visibility tracks the
    /// current note/selection/mode in real time.
    fn when_context(&self) -> when::Context {
        let rel = self.active_rel();
        let view = if self.graph_open() {
            "graph"
        } else {
            match rel.as_deref() {
                None => "empty",
                Some(r) if is_empty_tab(r) => "empty",
                Some(r) if r.starts_with("plugin:") => "plugin",
                Some(r) if r.ends_with(".canvas") => "canvas",
                Some(r) if r.ends_with(".base") => "base",
                Some(r) if r.ends_with(".sqlite") => "qbase",
                Some(r) if r.ends_with(".xml") => "qdoc",
                Some(_) => "markdown",
            }
        };
        let mode = if view == "markdown" {
            match self.mode_of(self.focused_leaf) {
                EditorMode::Reading => "reading",
                EditorMode::LivePreview => "livePreview",
                EditorMode::Source => "source",
            }
        } else {
            ""
        };
        let editor_has_selection = rel
            .as_ref()
            .and_then(|r| self.editors.get(&(self.focused_leaf, r.clone())))
            .map(|ed| {
                let sel = ed.selection();
                sel.start != sel.end
            })
            .unwrap_or(false);
        when::Context {
            note_tags: rel
                .as_deref()
                .and_then(|r| self.index.note(r))
                .map(|n| n.tags.clone())
                .unwrap_or_default(),
            active_note: rel.filter(|r| !is_empty_tab(r) && !r.starts_with("plugin:")),
            view: view.to_string(),
            mode: mode.to_string(),
            editor_has_selection,
            vault_trusted: self.trust_store.trust_for(&self.index.root).trusted,
        }
    }

    fn when_visible(&self, when: Option<&str>, ctx: &when::Context) -> bool {
        when::visible(when, ctx)
    }

    /// Snippets visible in the current context (when-filtered).
    fn visible_snippets(&self, ctx: &when::Context) -> Vec<plugin::SnippetDef> {
        self.registry
            .snippets
            .iter()
            .filter(|s| self.when_visible(s.when.as_deref(), ctx))
            .cloned()
            .collect()
    }

    /// Recompute the snippet completion popup from the text before
    /// the caret. Called after editor text commits and deletions;
    /// never while composing (IME owns the text then).
    fn refresh_snippet_popup(&mut self) {
        self.snippet_popup = None;
        if self.registry.snippets.is_empty()
            || self.palette_open
            || self.settings_open
            || self.mode_of(self.focused_leaf) == EditorMode::Reading
            || self.graph_open()
        {
            return;
        }
        let Some(rel) = self.active_rel() else { return };
        if is_empty_tab(&rel) || rel.starts_with("plugin:") || !rel.ends_with(".md") {
            return;
        }
        let Some(ed) = self.editors.get(&(self.focused_leaf, rel)) else {
            return;
        };
        if ed.is_composing() || !ed.extra.is_empty() {
            return;
        }
        let sel = ed.selection();
        if sel.start != sel.end {
            return;
        }
        let Some((start, typed)) = templates::trigger_prefix(&ed.text, sel.start) else {
            self.snippet_dismissed = None;
            return;
        };
        if self.snippet_dismissed.as_deref() == Some(typed.as_str()) {
            return;
        }
        let ctx = self.when_context();
        let mut items: Vec<plugin::SnippetDef> = self
            .visible_snippets(&ctx)
            .into_iter()
            .filter(|s| s.trigger.starts_with(&typed))
            .collect();
        if items.is_empty() {
            return;
        }
        // Exact trigger first, then shortest trigger, then name.
        items.sort_by(|a, b| {
            (b.trigger == typed)
                .cmp(&(a.trigger == typed))
                .then(a.trigger.len().cmp(&b.trigger.len()))
                .then(a.name.cmp(&b.name))
        });
        items.truncate(8);
        self.snippet_popup = Some(SnippetPopup {
            items,
            selected: 0,
            range: start..sel.start,
            typed,
        });
    }

    /// Insert a snippet: expand template variables + $0, replace
    /// `range` (the typed trigger, or the selection from the
    /// palette) as one undo step, caret at $0.
    fn insert_snippet(
        &mut self,
        snippet: &plugin::SnippetDef,
        range: Option<Range<usize>>,
        cx: &mut Context<Self>,
    ) {
        let Some(rel) = self.active_rel() else {
            self.status_msg = "先打开一篇笔记，再插入片段".into();
            return;
        };
        if is_empty_tab(&rel) || !rel.ends_with(".md") {
            self.status_msg = "先打开一篇笔记，再插入片段".into();
            return;
        }
        if self.mode_of(self.focused_leaf) == EditorMode::Reading {
            self.set_mode(self.focused_leaf, EditorMode::LivePreview);
        }
        let title = index::title_of(&rel);
        let (text, caret) =
            templates::expand_snippet(&snippet.body, &title, &templates::now_parts());
        let leaf = self.focused_leaf;
        self.ensure_editor(leaf, &rel);
        if let Some(ed) = self.editors.get_mut(&(leaf, rel.clone())) {
            let range = range.unwrap_or_else(|| ed.selection());
            let start = range.start.min(ed.text.len());
            ed.replace_range_undo(range, &text);
            ed.set_caret(start + caret, false);
        }
        self.snippet_popup = None;
        self.snippet_dismissed = None;
        self.after_edit(cx);
        self.status_msg = format!("已插入片段「{}」", snippet.name);
    }

    /// Accept the selected snippet-popup item.
    fn accept_snippet_popup(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(popup) = self.snippet_popup.take() else {
            return false;
        };
        let Some(snippet) = popup.items.get(popup.selected).cloned() else {
            return false;
        };
        self.insert_snippet(&snippet, Some(popup.range), cx);
        true
    }

    /// Substitute `{{t.key}}` in a plugin Schema UI tree with the
    /// plugin's localization strings (app language). Declarative
    /// plugins already render {{t.*}} in the interpreter; this
    /// covers TSX/declarative-compat schemas.
    fn localize_schema(&self, plugin_id: &str, schema: &serde_json::Value) -> serde_json::Value {
        let Some((_, tables)) = self
            .registry
            .localizations
            .iter()
            .find(|(pid, _)| pid == plugin_id)
        else {
            return schema.clone();
        };
        fn walk(
            value: &serde_json::Value,
            tables: &plugin::Localizations,
            language: &str,
        ) -> serde_json::Value {
            match value {
                serde_json::Value::String(s) => {
                    let mut out = String::new();
                    let mut rest = s.as_str();
                    while let Some(start) = rest.find("{{t.") {
                        out.push_str(&rest[..start]);
                        let after = &rest[start + 4..];
                        match after.find("}}") {
                            Some(end) => {
                                let key = after[..end].trim();
                                out.push_str(plugin::localize(tables, language, key));
                                rest = &after[end + 2..];
                            }
                            None => {
                                out.push_str("{{t.");
                                rest = after;
                            }
                        }
                    }
                    out.push_str(rest);
                    serde_json::Value::String(out)
                }
                serde_json::Value::Array(items) => serde_json::Value::Array(
                    items.iter().map(|i| walk(i, tables, language)).collect(),
                ),
                serde_json::Value::Object(map) => serde_json::Value::Object(
                    map.iter()
                        .map(|(k, v)| (k.clone(), walk(v, tables, language)))
                        .collect(),
                ),
                other => other.clone(),
            }
        }
        walk(schema, tables, &self.settings.language)
    }

    fn set_focus(&mut self, leaf_id: u64) {
        if self.focused_leaf != leaf_id {
            self.focused_leaf = leaf_id;
        }
    }

    /// Make `input` the single keyboard owner, blurring/committing
    /// the previous one (property/tree/base edits commit on blur,
    /// Obsidian-style; find/search/AI just lose focus).
    fn set_active_input(&mut self, input: ActiveInput) {
        // Re-entering the same inline edit commits the previous one
        // (clicking another property while editing commits first).
        if input == ActiveInput::Prop && self.prop_edit.is_some() {
            self.commit_prop_edit();
            self.prop_edit = None;
        }
        if input == ActiveInput::TreeRename && self.tree_rename.is_some() {
            self.commit_tree_rename();
        }
        if input != ActiveInput::SettingsField {
            self.editing_field = None;
        }
        self.active_input_at = Instant::now();
        if input != ActiveInput::Search {
            self.search_focused = false;
        } else {
            self.search_focused = true;
        }
        if input != ActiveInput::Ai {
            self.ai.input_focused = false;
        } else {
            self.ai.input_focused = true;
        }
        if input != ActiveInput::Find {
            if let Some(find) = &mut self.find {
                find.focused = false;
            }
        } else if let Some(find) = &mut self.find {
            find.focused = true;
        }
        if input != ActiveInput::Prop && self.prop_edit.is_some() {
            self.commit_prop_edit();
            // commit may reopen as value-edit (key phase); blur then
            // cancels that fresh edit rather than trapping typing.
            if self.active_input == ActiveInput::Prop {
                self.prop_edit = None;
            }
        }
        if input != ActiveInput::Plugin {
            self.plugin_input.blur();
            self.plugin_input_target = None;
        }
        // A Markdown-node drag selection must not hijack Cmd/Ctrl+C
        // after keyboard focus moved elsewhere.
        schema_markdown::clear_selection();
        if input != ActiveInput::TreeRename && self.tree_rename.is_some() {
            self.commit_tree_rename();
        }
        if input != ActiveInput::AssetRename {
            if let Some((rel, buffer)) = self.asset_edit.take() {
                self.rename_asset(&rel, &buffer);
            }
        }
        if input != ActiveInput::BaseCell {
            let editing: Vec<String> = self
                .base_states
                .iter()
                .filter(|(_, st)| st.editing.is_some())
                .map(|(rel, _)| rel.clone())
                .collect();
            for rel in editing {
                self.commit_cell_edit(&rel);
            }
            for st in self.base_states.values_mut() {
                st.filter_focused = false;
            }
            let qediting: Vec<String> = self
                .qbase_states
                .iter()
                .filter(|(_, st)| st.editing.is_some())
                .map(|(rel, _)| rel.clone())
                .collect();
            for rel in qediting {
                self.qbase_commit_edit(&rel);
            }
        }
        self.active_input = input;
    }

    fn clear_active_input(&mut self) {
        self.set_active_input(ActiveInput::None);
    }

    fn touch_recent(&mut self, rel: &str) {
        if is_empty_tab(rel) || rel.starts_with("plugin:") {
            return;
        }
        self.recent_notes.retain(|r| r != rel);
        self.recent_notes.insert(0, rel.to_string());
        self.recent_notes.truncate(50);
    }

    fn record_history(&mut self, leaf_id: u64, from: Option<String>, to: &str) {
        if self.nav_suppress {
            return;
        }
        if let Some(from) = from {
            if !is_empty_tab(&from) && !from.starts_with("plugin:") && from != to {
                self.histories.entry(leaf_id).or_default().record(&from, to);
            }
        }
    }

    /// Open a note with Obsidian open policy, identical from every
    /// source (file tree / search / backlinks / outline / quick
    /// switcher / links):
    /// - Current: focus the existing tab if open anywhere; else
    ///   replace the focused leaf's active tab (pinned → new tab).
    /// - NewTab (Ctrl/Cmd+click, middle click): focus if already in
    ///   the focused leaf, else append a new tab there.
    fn open_note_with(&mut self, rel_path: &str, mode: OpenMode) {
        self.clear_active_input();
        self.reading_sel = None;
        if mode == OpenMode::Current {
            // Already open in some leaf: focus that tab.
            let mut ids = Vec::new();
            self.layout.leaf_ids(&mut ids);
            for id in ids {
                if let Some(leaf) = self.layout.leaf(id) {
                    if let Some(pos) = leaf.tabs.iter().position(|t| t == rel_path) {
                        let prev = if id == self.focused_leaf {
                            leaf.active_tab().map(|s| s.to_string())
                        } else {
                            None
                        };
                        self.focused_leaf = id;
                        if let Some(leaf) = self.layout.leaf_mut(id) {
                            leaf.active = pos;
                            leaf.graph = false;
                        }
                        self.record_history(id, prev, rel_path);
                        self.tab_fade = Some((id, rel_path.to_string(), Instant::now()));
                        self.touch_recent(rel_path);
                        self.caret_follow.insert(id);
                        self.persist_workspace();
                        return;
                    }
                }
            }
        }
        let leaf_id = self.focused_leaf;
        let default_mode = self.default_tab_mode();
        let prev = self
            .layout
            .leaf_mut(leaf_id)
            .and_then(|leaf| leaf.open_with(rel_path, mode, default_mode));
        self.record_history(leaf_id, prev, rel_path);
        self.tab_fade = Some((leaf_id, rel_path.to_string(), Instant::now()));
        // Linked tabs (关联标签页): leaves linked to the focused leaf
        // follow it to the same note.
        let mut ids = Vec::new();
        self.layout.leaf_ids(&mut ids);
        for id in ids {
            if id != leaf_id && self.layout.leaf(id).and_then(|l| l.linked) == Some(leaf_id) {
                if let Some(leaf) = self.layout.leaf_mut(id) {
                    leaf.open_with(rel_path, OpenMode::Current, default_mode);
                }
            }
        }
        self.touch_recent(rel_path);
        self.caret_follow.insert(leaf_id);
        // Current file auto-expands its ancestors in the tree.
        self.expand_tree_ancestors(rel_path);
        self.persist_workspace();
    }

    fn open_note(&mut self, rel_path: &str) {
        self.open_note_with(rel_path, OpenMode::Current);
    }

    fn open_note_new_tab(&mut self, rel_path: &str) {
        self.open_note_with(rel_path, OpenMode::NewTab);
    }

    /// Open honoring click modifiers: Ctrl/Cmd or middle = new tab.
    fn open_note_click(&mut self, rel_path: &str, new_tab: bool) {
        self.open_note_with(
            rel_path,
            if new_tab {
                OpenMode::NewTab
            } else {
                OpenMode::Current
            },
        );
    }

    fn expand_tree_ancestors(&mut self, rel: &str) {
        let mut parts: Vec<&str> = rel.split('/').collect();
        parts.pop();
        let mut acc = String::new();
        for part in parts {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(part);
            self.collapsed_dirs.remove(&acc);
        }
    }

    fn can_go_back(&self, leaf_id: u64) -> bool {
        self.histories
            .get(&leaf_id)
            .map(|h| h.can_back())
            .unwrap_or(false)
    }
    fn can_go_forward(&self, leaf_id: u64) -> bool {
        self.histories
            .get(&leaf_id)
            .map(|h| h.can_forward())
            .unwrap_or(false)
    }

    /// Back/forward within a leaf: the target replaces the active
    /// tab (or activates it if it is a tab here), history stacks
    /// move browser-style, and the navigation itself is not
    /// re-recorded.
    fn navigate_history(&mut self, leaf_id: u64, back: bool) {
        let current = self
            .layout
            .leaf(leaf_id)
            .and_then(|l| l.active_tab().map(|s| s.to_string()))
            .unwrap_or_default();
        let target = {
            let Some(hist) = self.histories.get_mut(&leaf_id) else {
                return;
            };
            if back {
                hist.go_back(&current)
            } else {
                hist.go_forward(&current)
            }
        };
        let Some(target) = target else { return };
        if !self.index.contains_file(&target) && !target.starts_with("plugin:") {
            self.status_msg = format!("历史目标已不存在：{target}");
            return;
        }
        self.focused_leaf = leaf_id;
        self.nav_suppress = true;
        if let Some(leaf) = self.layout.leaf_mut(leaf_id) {
            if let Some(pos) = leaf.tabs.iter().position(|t| t == &target) {
                leaf.active = pos;
                leaf.graph = false;
            } else if leaf.tabs.is_empty() {
                leaf.tabs.push(target.clone());
                leaf.active = 0;
                leaf.graph = false;
            } else {
                // Same tab navigating: its mode follows (per-tab).
                let active = leaf.active.min(leaf.tabs.len() - 1);
                let old = std::mem::replace(&mut leaf.tabs[active], target.clone());
                if let Some(m) = leaf.modes.remove(&old) {
                    leaf.modes.insert(target.clone(), m);
                }
                leaf.active = active;
                leaf.graph = false;
            }
        }
        self.nav_suppress = false;
        self.touch_recent(&target);
        self.caret_follow.insert(leaf_id);
        self.expand_tree_ancestors(&target);
        self.persist_workspace();
    }

    /// Follow a wikilink / markdown link / external URL.
    /// Unresolved wikilinks create the note (Obsidian behaviour).
    fn follow_link(&mut self, target: &str, external: bool, new_tab: bool) {
        if external {
            match open_with_system_url(target) {
                Ok(()) => self.status_msg = format!("已在浏览器打开 {target}"),
                Err(e) => self.status_msg = format!("打开链接失败：{e}"),
            }
            return;
        }
        let from = self.active_rel();
        // Strip anchor for resolution; jump after opening.
        let (path_part, anchor) = match target.split_once('#') {
            Some((p, a)) => (p, Some(a.to_string())),
            None => (target, None),
        };
        let decoded = percent_decode(path_part);
        if let Some(rel) = self.index.resolve_link(&decoded, from.as_deref()) {
            self.open_note_click(&rel, new_tab);
            if let Some(anchor) = anchor {
                self.jump_to_heading(&rel, &anchor);
            }
            return;
        }
        // Attachment / non-note file?
        if let Some(rel) = self.index.resolve_asset(&decoded, from.as_deref()) {
            self.open_note_click(&rel, new_tab);
            return;
        }
        // Create the missing note next to the current one.
        let title = decoded.trim().trim_end_matches(".md");
        if title.is_empty() {
            return;
        }
        let rel = match from.as_deref().and_then(|f| f.rsplit_once('/')) {
            Some((dir, _)) if !title.contains('/') => format!("{dir}/{title}.md"),
            _ => format!("{title}.md"),
        };
        match vaultfs::atomic_write(&self.index.root, &rel, b"") {
            Ok(()) => {
                self.record_self_write(&rel, "");
                self.index.upsert_content(&rel, "");
                self.open_note_click(&rel, new_tab);
                self.status_msg = format!("已创建 {rel}");
            }
            Err(e) => self.status_msg = e,
        }
    }

    fn jump_to_heading(&mut self, rel: &str, heading_text: &str) {
        let Some(note) = self.index.note(rel) else {
            return;
        };
        let Some(heading) = note
            .headings
            .iter()
            .find(|h| h.text == heading_text)
            .cloned()
        else {
            return;
        };
        self.jump_to_offset(rel, heading.offset);
    }

    /// Move the focused leaf's caret to `offset` in `rel` and scroll
    /// it into view (editor caret-follow / reading scroll_to_item).
    fn jump_to_offset(&mut self, rel: &str, offset: usize) {
        if rel.ends_with(".xml") {
            // 大纲偏移在投影里；按标题序映射回块。
            let ordinal = self
                .index
                .note(rel)
                .map(|n| {
                    n.headings
                        .iter()
                        .position(|h| h.offset == offset)
                        .unwrap_or(0)
                })
                .unwrap_or(0);
            self.qdoc_jump_heading(rel, ordinal);
            return;
        }
        let leaf_id = self.focused_leaf;
        self.unfold_to_offset(rel, offset);
        self.ensure_editor(leaf_id, rel);
        if let Some(ed) = self.editors.get_mut(&(leaf_id, rel.to_string())) {
            let at = offset.min(ed.text.len());
            ed.set_caret(at, false);
        }
        self.caret_follow.insert(leaf_id);
        self.reset_blink();
        if self.mode_of(leaf_id) == EditorMode::Reading {
            // Reading: scroll to the block containing this offset.
            if let Some(text) = self.index.note(rel).and_then(|n| n.content.as_deref()) {
                let blocks = markdown::parse(text);
                let line = text[..offset.min(text.len())].matches('\n').count();
                let mut block_idx = 0usize;
                for (i, block) in blocks.iter().enumerate() {
                    let bl = match block {
                        Block::Heading { line, .. } => Some(*line),
                        Block::ListItem { line, .. } => Some(*line),
                        _ => None,
                    };
                    if let Some(bl) = bl {
                        if bl <= line {
                            block_idx = i;
                        }
                    }
                }
                // Virtualized reading: scroll by estimated y, not
                // element index (spacers replaced offscreen blocks).
                let inner_w = if self.settings.readable_line_length {
                    self.settings.line_width
                } else {
                    720.
                };
                let mut y = if blocks.iter().any(|b| matches!(b, Block::Properties(_))) {
                    0.
                } else {
                    48.
                };
                for block in blocks.iter().take(block_idx) {
                    y += if matches!(block, Block::Properties(_)) {
                        120.
                    } else {
                        self.estimate_block_height(block, inner_w)
                    };
                }
                if let Some(handle) = self.reading_scrolls.get(&leaf_id) {
                    handle.set_offset(point(px(0.), px(-y)));
                }
            }
        }
    }

    /// Source line the leaf's caret currently sits on, if an editor
    /// exists for its active tab.
    fn caret_line(&self, leaf_id: u64) -> Option<usize> {
        let rel = self.layout.leaf(leaf_id)?.active_tab()?;
        let ed = self.editors.get(&(leaf_id, rel.to_string()))?;
        Some(line_col_of(&ed.text, ed.head).0)
    }

    /// What a click at `offset` in the editor hits: task checkbox,
    /// link, or tag (Live Preview / source hit-testing).
    fn editor_hit(&self, leaf_id: u64, offset: usize) -> Option<EditorHit> {
        let rel = self
            .layout
            .leaf(leaf_id)
            .and_then(|l| l.active_tab().map(|s| s.to_string()))?;
        let text = self
            .editors
            .get(&(leaf_id, rel.clone()))
            .map(|e| e.text.as_str())
            .or_else(|| self.index.note(&rel).and_then(|n| n.content.as_deref()))?;
        let (line_no, _col_chars) = line_col_of(text, offset);
        let line_start = text
            .split('\n')
            .take(line_no)
            .map(|l| l.len() + 1)
            .sum::<usize>();
        let line_text = text[line_start..].split('\n').next().unwrap_or("");
        let col = offset.saturating_sub(line_start).min(line_text.len());
        if let Some(range) = task_checkbox_range(line_text) {
            // The whole marker ("- [ ]") is the click target; in LP
            // it renders as one checkbox glyph.
            let indent = line_text.len() - line_text.trim_start().len();
            if col >= indent && col <= range.end {
                return Some(EditorHit::Task { rel, line: line_no });
            }
        }
        let hit = link_at(line_text, col)?;
        Some(match hit.target {
            InlineTarget::Wiki { target, anchor } => EditorHit::Link {
                target: match anchor {
                    Some(a) => format!("{target}#{a}"),
                    None => target,
                },
                external: false,
                range: (line_start + hit.range.start)..(line_start + hit.range.end),
                line: line_no,
            },
            InlineTarget::Url { url, external } => EditorHit::Link {
                target: url,
                external,
                range: (line_start + hit.range.start)..(line_start + hit.range.end),
                line: line_no,
            },
            InlineTarget::Tag { tag } => EditorHit::Tag { tag, line: line_no },
        })
    }

    /// Toggle a task checkbox by source line and write back to disk.
    fn toggle_task_at_line(&mut self, rel: &str, line: usize, cx: &mut Context<Self>) {
        let leaf_id = self.focused_leaf;
        self.ensure_editor(leaf_id, rel);
        let new_text = {
            let text = self
                .editors
                .get(&(leaf_id, rel.to_string()))
                .map(|e| e.text.as_str())
                .or_else(|| self.index.note(rel).and_then(|n| n.content.as_deref()))
                .unwrap_or_default();
            toggle_task_line(text, line)
        };
        let Some(new_text) = new_text else {
            return;
        };
        for ((_, r), ed) in self.editors.iter_mut() {
            if r == rel {
                let (line, col) = line_col_of(&ed.text, ed.head);
                ed.text = new_text.clone();
                ed.head = offset_of_line_col(&new_text, line, col);
                ed.anchor = ed.head;
                ed.dirty = true;
            }
        }
        self.index.upsert_content(rel, &new_text);
        self.save_rel(rel);
        cx.notify();
    }

    fn reading_selected_text(&self) -> Option<String> {
        let sel = self.reading_sel.as_ref()?;
        if !reading::is_dragged(sel.anchor, sel.head) {
            return None;
        }
        let text = self
            .index
            .note(&sel.rel)
            .and_then(|n| n.content.as_deref())
            .or_else(|| {
                self.editors
                    .get(&(sel.leaf, sel.rel.clone()))
                    .map(|e| e.text.as_str())
            })?;
        let block_texts: Vec<String> = markdown::parse(text).iter().map(block_plain_text).collect();
        let copy = reading::assemble_copy(&block_texts, sel.anchor, sel.head);
        if copy.is_empty() {
            None
        } else {
            Some(copy)
        }
    }

    fn reading_select_all(&mut self) {
        let leaf_id = self.focused_leaf;
        let Some(rel) = self.active_rel() else { return };
        let Some(text) = self.index.note(&rel).and_then(|n| n.content.as_deref()) else {
            return;
        };
        let blocks = markdown::parse(text);
        if blocks.is_empty() {
            return;
        }
        let last = blocks.len() - 1;
        let last_len = block_plain_text(&blocks[last]).len();
        self.reading_sel = Some(ReadingSel {
            leaf: leaf_id,
            rel,
            anchor: reading::SelPoint::new(0, 0),
            head: reading::SelPoint::new(last, last_len),
        });
    }

    /// Open a search hit and jump to the first match in the note.
    fn open_search_hit(&mut self, rel: &str, query: &str, new_tab: bool) {
        self.open_note_click(rel, new_tab);
        let q = query.trim().trim_start_matches('#');
        if q.is_empty() {
            return;
        }
        let first = self
            .index
            .note(rel)
            .and_then(|n| n.content.as_deref())
            .and_then(|text| find_matches(text, q).into_iter().next());
        if let Some(first) = first {
            self.jump_to_offset(rel, first.start);
            // Select the match in the editor for visibility.
            let leaf_id = self.focused_leaf;
            if let Some(ed) = self.editors.get_mut(&(leaf_id, rel.to_string())) {
                ed.anchor = first.start;
                ed.head = first.end;
            }
        }
    }

    /// Tag click → global search filtered by the tag.
    fn search_for_tag(&mut self, tag: &str) {
        self.left_visible = true;
        self.left_view = LeftView::Search;
        self.search_query = format!("#{tag}");
        self.search_index = 0;
        self.set_active_input(ActiveInput::Search);
        self.persist_workspace();
    }

    /// Ctrl/Cmd+T: a fresh empty tab in the focused leaf.
    fn new_empty_tab(&mut self) {
        let id = empty_tab_id(self.next_id);
        self.next_id += 1;
        let default_mode = self.default_tab_mode();
        self.tab_fade = Some((self.focused_leaf, id.clone(), Instant::now()));
        if let Some(leaf) = self.layout.leaf_mut(self.focused_leaf) {
            leaf.modes.insert(id.clone(), default_mode);
            leaf.tabs.push(id);
            leaf.active = leaf.tabs.len() - 1;
            leaf.graph = false;
        }
        self.clear_active_input();
        self.persist_workspace();
    }

    /// Ctrl/Cmd+W: close the focused leaf's active tab (graph first).
    fn close_active_tab(&mut self) {
        let leaf_id = self.focused_leaf;
        if self.graph_open() {
            if let Some(leaf) = self.layout.leaf_mut(leaf_id) {
                leaf.graph = false;
            }
            self.persist_workspace();
            return;
        }
        let idx = self.layout.leaf(leaf_id).map(|l| l.active).unwrap_or(0);
        self.close_tab(leaf_id, idx);
    }

    /// Ctrl/Cmd+Tab / Ctrl/Cmd+Shift+Tab: cycle tabs in focused leaf.
    fn cycle_tab(&mut self, delta: i32) {
        if let Some(leaf) = self.layout.leaf_mut(self.focused_leaf) {
            let n = leaf.tabs.len();
            if n > 1 {
                leaf.active = (leaf.active as i32 + delta).rem_euclid(n as i32) as usize;
                leaf.graph = false;
            }
        }
        self.persist_workspace();
    }

    fn close_tab(&mut self, leaf_id: u64, index: usize) {
        let emptied = match self.layout.leaf_mut(leaf_id) {
            Some(leaf) => {
                leaf.close_tab(index);
                leaf.tabs.is_empty()
            }
            None => false,
        };
        if emptied {
            // Closing the last tab of a split closes the split; the
            // very last leaf stays as an empty state (Obsidian).
            let mut ids = Vec::new();
            self.layout.leaf_ids(&mut ids);
            if ids.len() > 1 && self.layout.close_leaf(leaf_id) {
                if self.focused_leaf == leaf_id {
                    self.focused_leaf = self.layout.first_leaf_id();
                }
            }
        }
        self.persist_workspace();
    }

    fn split_focused(&mut self, dir: SplitDir, tab: Option<String>) {
        let tab = tab.or_else(|| self.active_rel());
        let mode = self.mode_of(self.focused_leaf);
        let mut next = self.next_id;
        if let Some(new_leaf) = self
            .layout
            .split_leaf(self.focused_leaf, dir, tab, &mut next)
        {
            self.next_id = next;
            // Split inherits the source tab's mode, not the default.
            if let Some(leaf) = self.layout.leaf_mut(new_leaf) {
                leaf.set_active_mode(tab_mode_of(mode));
            }
            self.focused_leaf = new_leaf;
            self.persist_workspace();
        }
    }

    fn close_focused_split(&mut self) {
        if self.layout.close_leaf(self.focused_leaf) {
            self.focused_leaf = self.layout.first_leaf_id();
            self.persist_workspace();
        } else {
            self.status_msg = "最后一个分屏不能关闭".into();
        }
    }

    fn run_action(&mut self, action: CommandAction, cx: &mut Context<Self>) {
        match action {
            CommandAction::OpenLocalGraph => {
                self.open_local_graph();
            }
            CommandAction::NewCanvas => {
                self.new_canvas();
            }
            CommandAction::OpenGraph => {
                if let Some(leaf) = self.layout.leaf_mut(self.focused_leaf) {
                    leaf.graph = true;
                }
                self.graph_state.local = false;
                self.graph_state.invalidate();
                self.status_msg = "图谱视图".into();
                self.persist_workspace();
            }
            CommandAction::NewNote => {
                let folder = self
                    .settings
                    .new_note_folder
                    .trim()
                    .trim_matches('/')
                    .to_string();
                // 默认编辑器=块编辑器时新建笔记直接建 .xml 富文档。
                if self.settings.default_editor == DefaultEditor::Block {
                    self.new_qdoc_in(&folder);
                } else {
                    self.create_note_in(&folder);
                }
            }
            CommandAction::OpenInBlockEditor => self.open_active_in_block_editor(),
            CommandAction::OpenDailyNote => {
                if let Some(rel) = self
                    .index
                    .entries
                    .keys()
                    .find(|k| k.starts_with("日记/"))
                    .cloned()
                {
                    self.open_note(&rel);
                } else {
                    self.status_msg = "未找到日记笔记".into();
                }
            }
            CommandAction::ToggleLeftSidebar => {
                self.left_visible = !self.left_visible;
                self.persist_workspace();
            }
            CommandAction::ToggleRightSidebar => {
                self.right_visible = !self.right_visible;
                self.persist_workspace();
            }
            CommandAction::ToggleEditMode => self.toggle_edit(),
            CommandAction::OpenQuickSwitcher => {
                self.open_palette(PaletteMode::Notes);
            }
            CommandAction::SplitRight => self.split_focused(SplitDir::Vertical, None),
            CommandAction::SplitDown => self.split_focused(SplitDir::Horizontal, None),
            CommandAction::CloseSplit => self.close_focused_split(),
            CommandAction::OpenSettings => {
                self.settings_open = true;
                self.editing_field = None;
            }
            CommandAction::InsertTemplate => self.open_template_picker(),
            CommandAction::NewBase => self.new_base(),
            CommandAction::NewQBase => self.new_qbase_in(""),
            CommandAction::NewQDoc => self.new_qdoc_in(""),
            CommandAction::OpenAssets => {
                self.left_visible = true;
                self.left_view = LeftView::Assets;
                self.persist_workspace();
            }
            CommandAction::ImportCsv => self.open_csv_import(cx),
            CommandAction::OpenAi => self.open_ai_sidebar(None),
            CommandAction::OpenReviewCenter => self.open_review_center(),
            CommandAction::OpenMcpSettings => {
                self.settings_open = true;
                self.settings_page = SettingsPage::Mcp;
            }
            CommandAction::InsertInspiration => {
                if let Some(note) = self.active_note() {
                    let rel = note.rel_path.clone();
                    let link = match self.settings.link_format {
                        LinkFormat::Wikilink => "[[欢迎使用 obnote]]".to_string(),
                        LinkFormat::Markdown => {
                            "[欢迎使用 obnote](欢迎使用%20obnote.md)".to_string()
                        }
                    };
                    let addition = format!(
                        "\n> [!quote] 灵感卡片\n> 把想法先写下来，结构会自己浮现。见 {link}。\n"
                    );
                    let leaf = self.focused_leaf;
                    self.ensure_editor(leaf, &rel);
                    if let Some(ed) = self.editors.get_mut(&(leaf, rel.clone())) {
                        ed.text.push_str(&addition);
                        ed.dirty = true;
                    }
                    self.after_edit(cx);
                    self.status_msg = "灵感卡片已插入当前笔记".into();
                }
            }
            CommandAction::PluginCommand {
                plugin_id,
                command_id,
            } => {
                self.run_plugin_command(&plugin_id, &command_id, cx);
            }
            CommandAction::OpenPluginView { plugin_id, view_id } => {
                self.open_plugin_view(&plugin_id, &view_id);
            }
        }
        cx.notify();
    }

    /// 插入模板 command: open the template picker (palette in
    /// Templates mode), or explain why there is nothing to insert.
    fn open_template_picker(&mut self) {
        if !self.settings.core_templates_enabled {
            self.status_msg = "模板核心插件未启用（设置 → 核心插件）".into();
            return;
        }
        if self.active_rel().map(|r| is_empty_tab(&r)).unwrap_or(true) {
            self.status_msg = "先打开一篇笔记，再插入模板".into();
            return;
        }
        if templates::list_templates(&self.index.root, &self.settings.template_folder).is_empty() {
            self.status_msg = format!(
                "模板文件夹「{}」里还没有模板（设置 → 核心插件 → 模板）",
                self.settings.template_folder
            );
            return;
        }
        self.open_palette(PaletteMode::Templates);
    }

    /// Insert template `rel` at the caret as one undo step,
    /// replacing {{title}}/{{date}}/{{time}} variables.
    fn insert_template(&mut self, rel: &str, cx: &mut Context<Self>) {
        let Ok(raw) = std::fs::read_to_string(self.index.root.join(rel)) else {
            self.status_msg = format!("读取模板失败：{rel}");
            return;
        };
        let Some(note_rel) = self.active_rel() else {
            self.status_msg = "先打开一篇笔记，再插入模板".into();
            return;
        };
        if self.mode_of(self.focused_leaf) == EditorMode::Reading {
            self.set_mode(self.focused_leaf, EditorMode::LivePreview);
        }
        let title = index::title_of(&note_rel);
        let rendered = templates::render(&raw, &title, &templates::now_parts());
        let leaf = self.focused_leaf;
        self.ensure_editor(leaf, &note_rel);
        if let Some(ed) = self.editors.get_mut(&(leaf, note_rel.clone())) {
            ed.insert_text(&rendered);
        }
        self.after_edit(cx);
        self.status_msg = format!("已插入模板 {}", index::title_of(rel));
    }

    /// Body for a newly created note: the configured default
    /// template rendered with the new title, or empty.
    fn new_note_content(&self, title: &str) -> String {
        if !self.settings.core_templates_enabled
            || !self.settings.template_on_new_note
            || self.settings.default_template.trim().is_empty()
        {
            return String::new();
        }
        let rel = self.settings.default_template.trim();
        match std::fs::read_to_string(self.index.root.join(rel)) {
            Ok(raw) => templates::render(&raw, title, &templates::now_parts()),
            Err(_) => String::new(),
        }
    }

    /// Settings default as a TabMode (new tabs start here).
    fn default_tab_mode(&self) -> TabMode {
        match self.settings.default_mode {
            DefaultMode::Reading => TabMode::Reading,
            DefaultMode::LivePreview => TabMode::LivePreview,
            DefaultMode::Source => TabMode::Source,
        }
    }

    /// Mode of the leaf's active tab; tabs without a recorded mode
    /// (legacy workspace, restored tabs) use the settings default.
    fn mode_of(&self, leaf_id: u64) -> EditorMode {
        self.layout
            .leaf(leaf_id)
            .and_then(|leaf| leaf.active_mode())
            .map(editor_mode_of)
            .unwrap_or_else(|| editor_mode_of(self.default_tab_mode()))
    }

    /// Set the active tab's mode (per-tab) and persist immediately
    /// so a restart restores exactly this tab's mode.
    fn set_mode(&mut self, leaf_id: u64, mode: EditorMode) {
        if mode == EditorMode::Reading {
            self.save_leaf(leaf_id);
        }
        if let Some(leaf) = self.layout.leaf_mut(leaf_id) {
            leaf.set_active_mode(tab_mode_of(mode));
            if mode != EditorMode::Reading {
                leaf.graph = false;
            }
        }
        self.persist_workspace();
    }

    fn toggle_edit(&mut self) {
        let next = match self.mode_of(self.focused_leaf) {
            EditorMode::Reading => EditorMode::LivePreview,
            _ => EditorMode::Reading,
        };
        self.set_mode(self.focused_leaf, next);
    }

    fn ensure_editor(&mut self, leaf_id: u64, rel: &str) {
        if !rel.ends_with(".md") {
            return; // .xml/.base/.canvas 等有各自的叶，文本编辑器不接
        }
        if !self.editors.contains_key(&(leaf_id, rel.to_string())) {
            let content = self
                .index
                .note(rel)
                .and_then(|n| n.content.clone())
                .or_else(|| {
                    // Stub (index still building) or oversized note:
                    // read the body from disk on open.
                    std::fs::read_to_string(self.index.root.join(rel)).ok()
                })
                .unwrap_or_default();
            // Drop persisted fold headers that no longer name a
            // foldable line in the current text.
            if let Some(set) = self.folds.get_mut(rel) {
                if fold::prune_stale(&content, set) {
                    self.save_folds();
                }
            }
            self.editors
                .insert((leaf_id, rel.to_string()), EditorState::new(content));
        }
    }

    fn focused_editor(&mut self) -> Option<(&mut EditorState, String)> {
        let rel = self.active_rel()?;
        if is_empty_tab(&rel) || rel.starts_with("plugin:") || !rel.ends_with(".md") {
            return None;
        }
        let leaf = self.focused_leaf;
        self.ensure_editor(leaf, &rel);
        let ed = self.editors.get_mut(&(leaf, rel.clone()))?;
        Some((ed, rel))
    }

    /// After a buffer change in the focused leaf: sync other leaves
    /// showing the same note and schedule debounced autosave; the
    /// resident index updates incrementally at save time (not per
    /// keystroke). Composition (marked text) never autosaves.
    fn after_edit(&mut self, cx: &mut Context<Self>) {
        let Some(rel) = self.active_rel() else { return };
        let leaf = self.focused_leaf;
        self.caret_follow.insert(leaf);
        let Some(ed) = self.editors.get(&(leaf, rel.clone())) else {
            return;
        };
        if !self.editors.keys().any(|(l, r)| r == &rel && *l != leaf) {
            return;
        }
        let text = ed.text.clone();
        let composing = ed.is_composing();
        for ((l, r), other) in self.editors.iter_mut() {
            if *r == rel && *l != leaf {
                other.text = text.clone();
                other.clamp_cursors();
            }
        }
        self.reset_blink();
        if !composing {
            self.schedule_autosave(cx);
        }
        cx.notify();
    }

    fn schedule_autosave(&mut self, cx: &mut Context<Self>) {
        self.save_gen += 1;
        let gen = self.save_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(800))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.save_gen == gen {
                    this.save_all_dirty();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn save_leaf(&mut self, leaf_id: u64) {
        let rels: Vec<String> = self
            .editors
            .keys()
            .filter(|(l, _)| *l == leaf_id)
            .map(|(_, r)| r.clone())
            .collect();
        for rel in rels {
            self.save_rel(&rel);
        }
    }

    fn save_all_dirty(&mut self) {
        let rels: Vec<String> = self
            .editors
            .iter()
            .filter(|(_, e)| e.dirty && !e.is_composing())
            .map(|((_, r), _)| r.clone())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        for rel in rels {
            self.save_rel(&rel);
        }
    }

    fn save_rel(&mut self, rel: &str) {
        if is_empty_tab(rel) || rel.starts_with("plugin:") {
            return;
        }
        if rel.ends_with(".xml") {
            self.qdoc_save(rel);
            return;
        }
        // A pending external-change conflict (or external deletion)
        // blocks autosave: the banner choice decides what lands on
        // disk, never a silent overwrite/recreate.
        if self.conflicts.contains_key(rel) || self.deleted_open.contains(rel) {
            return;
        }
        let root = self.index.root.clone();
        let result = {
            let Some(text) = self
                .editors
                .iter()
                .find(|((_, r), e)| r == rel && e.dirty)
                .map(|(_, e)| e.text.as_str())
            else {
                return;
            };
            let result = vaultfs::atomic_write(&root, rel, text.as_bytes());
            if result.is_ok() {
                self.self_writes.insert(
                    rel.to_string(),
                    (vaultfs::content_hash(text.as_bytes()), Instant::now()),
                );
                self.index.upsert_content(rel, text);
            }
            result
        };
        match result {
            Ok(()) => {
                self.deleted_open.remove(rel);
                for ((_, r), e) in self.editors.iter_mut() {
                    if r == rel {
                        e.dirty = false;
                    }
                }
                self.status_msg = format!("已保存 {rel}");
                self.emit_plugin_event("noteChanged", serde_json::json!({"path": rel}));
            }
            Err(err) => {
                self.status_msg = format!("保存失败 {rel}：{err}");
            }
        }
    }

    /// Caret position in window coordinates from the layout cache.
    fn caret_point(&self, leaf_id: u64, offset: usize) -> Option<(f32, f32, f32)> {
        let layouts = self.editor_layouts.borrow();
        let layout = layouts.get(&leaf_id)?;
        let scroll_y = self
            .editor_scrolls
            .get(&leaf_id)
            .map(|h| f32::from(h.offset().y))
            .unwrap_or(0.);
        // Binary search: last line whose src_start <= offset.
        let lines = layout.lines.borrow();
        let idx = lines
            .partition_point(|line| line.src_start <= offset)
            .saturating_sub(1);
        if let Some(line) = lines.get(idx) {
            if offset >= line.src_start && offset <= line.src_end {
                let rel = offset - line.src_start;
                let display = line
                    .map
                    .iter()
                    .position(|&s| s >= rel)
                    .unwrap_or_else(|| line.wrapped.text.len());
                let pos = line.wrapped.position_for_index(display, px(line.lh))?;
                return Some((
                    layout.content_x + f32::from(pos.x),
                    layout.content_y + line.y + f32::from(pos.y) + scroll_y,
                    line.lh,
                ));
            }
        }
        None
    }

    /// Window point -> source offset via the layout cache.
    fn offset_for_point(&self, leaf_id: u64, x: f32, y: f32) -> Option<usize> {
        let layouts = self.editor_layouts.borrow();
        let layout = layouts.get(&leaf_id)?;
        let scroll_y = self
            .editor_scrolls
            .get(&leaf_id)
            .map(|h| f32::from(h.offset().y))
            .unwrap_or(0.);
        let local_y = y - layout.content_y - scroll_y;
        let local_x = x - layout.content_x;
        // Binary search: first line whose bottom is below local_y
        // (bottoms are non-decreasing; widget-covered rows=0 lines
        // share the widget top).
        let lines = layout.lines.borrow();
        let idx = lines.partition_point(|line| line.y + line.rows as f32 * line.lh <= local_y);
        let chosen = lines.get(idx).or_else(|| lines.last())?;
        let within_y = (local_y - chosen.y).max(0.);
        let idx = match chosen
            .wrapped
            .closest_index_for_position(point(px(local_x.max(0.)), px(within_y)), px(chosen.lh))
        {
            Ok(i) | Err(i) => i,
        };
        let rel = chosen
            .map
            .get(idx.min(chosen.map.len().saturating_sub(1)))
            .copied()
            .unwrap_or(0);
        Some(chosen.src_start + rel)
    }

    /// Visual-row caret movement (up/down/page) using shaped layouts.
    fn move_visual(&mut self, rows: i32, extend: bool) {
        let leaf = self.focused_leaf;
        let Some((ed, _)) = self.focused_editor() else {
            return;
        };
        let cursors: Vec<(usize, usize)> = std::iter::once((ed.anchor, ed.head))
            .chain(ed.extra.iter().copied())
            .collect();
        if cursors.len() == 1 {
            let head = ed.head;
            let Some((cx, cy, lh)) = self.caret_point(leaf, head) else {
                return;
            };
            let goal = self.goal_x.unwrap_or(cx);
            self.goal_x = Some(goal);
            let target_y = cy + rows as f32 * lh + lh / 2.;
            if let Some(offset) = self.offset_for_point(leaf, goal, target_y) {
                if let Some((ed, _)) = self.focused_editor() {
                    ed.set_caret(offset, extend);
                }
            }
            return;
        }
        // Multi-cursor: each cursor moves by visual rows from its
        // own column (no shared goal column), then collisions merge.
        // Hidden (folded) lines have no layout info, so movement
        // lands on visible lines only.
        let mut moved: Vec<(usize, usize)> = Vec::new();
        for (anchor, head) in cursors {
            let target = self.caret_point(leaf, head).and_then(|(cx, cy, lh)| {
                self.offset_for_point(leaf, cx, cy + rows as f32 * lh + lh / 2.)
            });
            match target {
                Some(offset) if extend => moved.push((anchor, offset)),
                Some(offset) => moved.push((offset, offset)),
                None => moved.push((anchor, head)),
            }
        }
        if let Some((ed, _)) = self.focused_editor() {
            ed.set_cursors(moved);
        }
    }

    fn rebuild_registry(&mut self) {
        let manifests: Vec<plugin::Manifest> = self
            .loaded_plugins
            .values()
            .map(|p| p.manifest().clone())
            .collect();
        self.registry = plugin::build_registry_with(
            PluginOptions {
                inspiration: self.settings.inspiration_enabled,
                graph: self.settings.core_graph_enabled,
                canvas: self.settings.core_canvas_enabled,
                daily: self.settings.core_daily_enabled,
                templates: self.settings.core_templates_enabled,
            },
            &manifests,
        );
        // Plugin command hotkey suggestions enter the rebind table;
        // suggestions colliding with existing bindings are dropped
        // (a plugin can never steal a key by installing).
        let mut dynamic: Vec<hotkeys::DynamicCommand> = Vec::new();
        for m in &manifests {
            for cmd in &m.contributes.commands {
                dynamic.push(hotkeys::DynamicCommand {
                    id: format!("plugin:{}:{}", m.id, cmd.id),
                    title: format!("{}：{}", m.name, cmd.title),
                    default: cmd.hotkey.as_deref().and_then(hotkeys::parse_binding),
                    when: cmd.when.clone(),
                });
            }
        }
        // contributes.keybindings: extra bindings per command.
        // Ids carry a #n suffix so several bindings for one
        // command coexist in the rebind table; dispatch strips
        // it. Same-key bindings with different `when` clauses
        // share the key (hotkeys.rs), collisions never steal.
        for (n, binding) in self.registry.keybindings.iter().enumerate() {
            let manifest = manifests.iter().find(|m| m.id == binding.plugin_id);
            let title = manifest
                .and_then(|m| {
                    m.contributes
                        .commands
                        .iter()
                        .find(|c| c.id == binding.command_id)
                        .map(|c| format!("{}：{}", m.name, c.title))
                })
                .unwrap_or_else(|| binding.command_id.clone());
            dynamic.push(hotkeys::DynamicCommand {
                id: format!(
                    "plugin:{}:{}#{}",
                    binding.plugin_id,
                    binding.command_id,
                    n + 1
                ),
                title,
                default: hotkeys::parse_binding(&binding.key),
                when: binding.when.clone(),
            });
        }
        self.hotkeys.set_dynamic(dynamic);
    }

    fn settings_type(&mut self, ch: &str) {
        match self.editing_field {
            Some(TextField::NewNoteFolder) => self.settings.new_note_folder.push_str(ch),
            Some(TextField::AttachmentFolder) => self.settings.attachment_folder.push_str(ch),
            Some(TextField::HotkeySearch) => self.hotkey_query.push_str(ch),
            Some(TextField::TemplateFolder) => self.settings.template_folder.push_str(ch),
            Some(TextField::DefaultTemplate) => self.settings.default_template.push_str(ch),
            Some(TextField::AiBaseUrl) => {
                self.ai.config.base_url.push_str(ch);
                self.ai_save_config();
            }
            Some(TextField::AiModel) => {
                self.ai.config.model.push_str(ch);
                self.ai_save_config();
            }
            Some(TextField::AiApiKey) => {
                self.ai.config.api_key.push_str(ch);
                self.ai_save_config();
            }
            Some(TextField::AiEmbedding) => {
                self.ai.config.embedding_model.push_str(ch);
                self.ai_save_config();
            }
            Some(TextField::AiTemperature) => {
                let mut v = format!("{}", self.ai.config.temperature);
                v.push_str(ch);
                if let Ok(parsed) = v.parse::<f32>() {
                    self.ai.config.temperature = parsed.clamp(0., 2.);
                    self.ai_save_config();
                }
            }
            Some(TextField::AiMaxTokens) => {
                let mut v = format!("{}", self.ai.config.max_tokens);
                v.push_str(ch);
                if let Ok(parsed) = v.parse::<u32>() {
                    self.ai.config.max_tokens = parsed.clamp(64, 128000);
                    self.ai_save_config();
                }
            }
            Some(TextField::AiAgentSteps) => {
                let mut v = format!("{}", self.ai.config.agent_max_steps);
                v.push_str(ch);
                if let Ok(parsed) = v.parse::<usize>() {
                    self.ai.config.agent_max_steps = parsed.clamp(1, 30);
                    self.ai_save_config();
                }
            }
            Some(TextField::McpClientName) => self.mcp.draft_name.push_str(ch),
            Some(TextField::McpClientCommand) => self.mcp.draft_command.push_str(ch),
            Some(TextField::McpClientArgs) => self.mcp.draft_args.push_str(ch),
            Some(TextField::McpClientUrl) => self.mcp.draft_url.push_str(ch),
            Some(TextField::McpClientToken) => self.mcp.draft_token.push_str(ch),
            Some(TextField::MarketSearch) => self.market.query.push_str(ch),
            Some(TextField::RegistryUrl) => {
                self.settings.market_registry_url.push_str(ch);
                self.persist_settings();
            }
            Some(TextField::GithubRepo) => self.market.github_repo.push_str(ch),
            Some(TextField::GithubTag) => self.market.github_tag.push_str(ch),
            Some(TextField::ThemeImportPath) => self.market.theme_import_path.push_str(ch),
            Some(TextField::WelcomeNewPath) => self.welcome_new_path.push_str(ch),
            Some(TextField::WelcomeOpenPath) => self.welcome_open_path.push_str(ch),
            Some(TextField::VaultNewName) => self.vault_new_name.push_str(ch),
            Some(TextField::VaultNewParent) => self.vault_new_parent.push_str(ch),
            Some(TextField::VaultOpenPath) => self.vault_open_path.push_str(ch),
            None => {
                if self.settings_page == SettingsPage::Hotkeys {
                    self.hotkey_query.push_str(ch);
                }
            }
        }
    }

    fn settings_backspace(&mut self) {
        match self.editing_field {
            Some(TextField::NewNoteFolder) => {
                self.settings.new_note_folder.pop();
            }
            Some(TextField::AttachmentFolder) => {
                self.settings.attachment_folder.pop();
            }
            Some(TextField::HotkeySearch) => {
                self.hotkey_query.pop();
            }
            Some(TextField::TemplateFolder) => {
                self.settings.template_folder.pop();
            }
            Some(TextField::DefaultTemplate) => {
                self.settings.default_template.pop();
            }
            Some(TextField::AiBaseUrl) => {
                self.ai.config.base_url.pop();
                self.ai_save_config();
            }
            Some(TextField::AiModel) => {
                self.ai.config.model.pop();
                self.ai_save_config();
            }
            Some(TextField::AiApiKey) => {
                self.ai.config.api_key.pop();
                self.ai_save_config();
            }
            Some(TextField::AiEmbedding) => {
                self.ai.config.embedding_model.pop();
                self.ai_save_config();
            }
            Some(TextField::AiTemperature) => {
                self.ai.config.temperature = 0.7;
                self.ai_save_config();
            }
            Some(TextField::AiMaxTokens) => {
                let mut v = format!("{}", self.ai.config.max_tokens);
                v.pop();
                self.ai.config.max_tokens = v.parse().unwrap_or(2048);
                self.ai_save_config();
            }
            Some(TextField::AiAgentSteps) => {
                let mut v = format!("{}", self.ai.config.agent_max_steps);
                v.pop();
                self.ai.config.agent_max_steps = v.parse().unwrap_or(6).clamp(1, 30);
                self.ai_save_config();
            }
            Some(TextField::McpClientName) => {
                self.mcp.draft_name.pop();
            }
            Some(TextField::McpClientCommand) => {
                self.mcp.draft_command.pop();
            }
            Some(TextField::McpClientArgs) => {
                self.mcp.draft_args.pop();
            }
            Some(TextField::McpClientUrl) => {
                self.mcp.draft_url.pop();
            }
            Some(TextField::McpClientToken) => {
                self.mcp.draft_token.pop();
            }
            Some(TextField::MarketSearch) => {
                self.market.query.pop();
            }
            Some(TextField::RegistryUrl) => {
                self.settings.market_registry_url.pop();
                self.persist_settings();
            }
            Some(TextField::GithubRepo) => {
                self.market.github_repo.pop();
            }
            Some(TextField::GithubTag) => {
                self.market.github_tag.pop();
            }
            Some(TextField::ThemeImportPath) => {
                self.market.theme_import_path.pop();
            }
            Some(TextField::WelcomeNewPath) => {
                self.welcome_new_path.pop();
            }
            Some(TextField::WelcomeOpenPath) => {
                self.welcome_open_path.pop();
            }
            Some(TextField::VaultNewName) => {
                self.vault_new_name.pop();
            }
            Some(TextField::VaultNewParent) => {
                self.vault_new_parent.pop();
            }
            Some(TextField::VaultOpenPath) => {
                self.vault_open_path.pop();
            }
            None => {
                if self.settings_page == SettingsPage::Hotkeys {
                    self.hotkey_query.pop();
                }
            }
        }
    }

    fn on_drag_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else { return };
        let x = f32::from(event.position.x);
        let y = f32::from(event.position.y);
        match drag {
            Drag::LeftSidebar { start_x, start_w } => {
                // No fixed cap: drag until the divider meets the
                // right sidebar (or the window edge when it is
                // collapsed), squeezing the center away (Obsidian).
                let ribbon_w = if self.settings.show_ribbon { 44. } else { 0. };
                let other = if self.right_visible {
                    self.right_width
                } else {
                    0.
                };
                let max = settings::sidebar_max_width(self.win_w, ribbon_w, other);
                self.left_width = settings::sidebar_drag_width(start_w, x - start_x, max);
            }
            Drag::RightSidebar { start_x, start_w } => {
                let ribbon_w = if self.settings.show_ribbon { 44. } else { 0. };
                let other = if self.left_visible {
                    self.left_width
                } else {
                    0.
                };
                let max = settings::sidebar_max_width(self.win_w, ribbon_w, other);
                self.right_width = settings::sidebar_drag_width(start_w, start_x - x, max);
            }
            Drag::Split {
                id,
                dir,
                origin,
                extent,
            } => {
                if extent > 0. {
                    let pos = match dir {
                        SplitDir::Vertical => x,
                        SplitDir::Horizontal => y,
                    };
                    let ratio = (pos - origin) / extent;
                    self.layout.set_ratio(id, ratio);
                }
            }
            Drag::Slider { kind, x0, width } => {
                if width > 0. {
                    let frac = ((x - x0) / width).clamp(0., 1.);
                    self.apply_slider(kind, frac);
                }
            }
            Drag::ModalResize {
                kind,
                start_x,
                start_y,
                start_w,
                start_h,
            } => {
                // Top-left anchored (position was pinned explicit
                // at drag start): size follows the pointer 1:1 and
                // the grabbed corner tracks it.
                let w =
                    (start_w + (x - start_x)).clamp(settings::MODAL_MIN_W, settings::MODAL_MAX_W);
                let h =
                    (start_h + (y - start_y)).clamp(settings::MODAL_MIN_H, settings::MODAL_MAX_H);
                match kind {
                    ModalKind::Settings => {
                        self.settings_modal_w = w;
                        self.settings_modal_h = h;
                    }
                    ModalKind::Market => {
                        self.market_modal_w = w;
                        self.market_modal_h = h;
                    }
                }
            }
            Drag::ModalMove {
                kind,
                start_x,
                start_y,
                start_pos,
                modal_w,
                modal_h,
                win_w,
                win_h,
            } => {
                let pos = settings::clamp_modal_pos(
                    start_pos.0 + (x - start_x),
                    start_pos.1 + (y - start_y),
                    modal_w,
                    modal_h,
                    win_w,
                    win_h,
                );
                match kind {
                    ModalKind::Settings => self.settings_modal_pos = Some(pos),
                    ModalKind::Market => self.market_modal_pos = Some(pos),
                }
            }
        }
        cx.notify();
    }

    fn apply_slider(&mut self, kind: SliderKind, frac: f32) {
        match kind {
            SliderKind::EditorFontSize => {
                self.settings.editor_font_size = (13. + frac * 9.).round();
            }
            SliderKind::LineWidth => {
                self.settings.line_width = ((480. + frac * 520.) / 10.).round() * 10.;
            }
            SliderKind::UiFontSize => {
                self.settings.ui_font_size = (12. + frac * 3.).round();
            }
        }
    }

    fn on_drag_end(&mut self, cx: &mut Context<Self>) {
        if let Some(drag) = self.drag.take() {
            match drag {
                Drag::Slider { .. } => self.persist_settings(),
                Drag::LeftSidebar { start_w, .. } => {
                    if settings::sidebar_collapses_at(self.left_width) {
                        // Dragged shut: hide, keep pre-drag width so
                        // the toggle/drag-back restores it (Obsidian).
                        self.left_visible = false;
                        self.left_width = settings::clamp_sidebar(start_w);
                        self.left_shown_w = 0.;
                    }
                    self.persist_workspace();
                }
                Drag::RightSidebar { start_w, .. } => {
                    if settings::sidebar_collapses_at(self.right_width) {
                        self.right_visible = false;
                        self.right_width = settings::clamp_sidebar(start_w);
                        self.right_shown_w = 0.;
                    }
                    self.persist_workspace();
                }
                _ => self.persist_workspace(),
            }
            cx.notify();
        }
    }

    // ---------- context menus (tab / file tree / editor) ----------

    /// Close the palette and clear rename/merge residue so a later
    /// open never inherits a stale target.
    fn close_palette(&mut self) {
        self.palette_open = false;
        self.rename_target = None;
        self.merge_source = None;
        if self.active_input == ActiveInput::Palette {
            self.active_input = ActiveInput::None;
        }
    }

    fn open_palette(&mut self, mode: PaletteMode) {
        self.set_active_input(ActiveInput::Palette);
        self.palette_open = true;
        self.palette_mode = mode;
        self.palette_query.clear();
        self.palette_index = 0;
        *self.palette_scroll_to.borrow_mut() = Some(0);
    }

    /// Window blur: transient overlays (menu/palette) close, modals
    /// (settings/confirm/approval/market/csv) stay.
    fn close_transient_overlays(&mut self) {
        self.context_menu = None;
        self.plugin_popover = None;
        if self.palette_open {
            self.close_palette();
        }
    }

    fn open_menu(
        &mut self,
        x: f32,
        y: f32,
        items: Vec<menu::MenuItem>,
        actions: HashMap<String, MenuAction>,
    ) {
        self.context_menu = Some(OpenMenu {
            x,
            y,
            items,
            actions,
            selected: None,
            submenu: None,
            sub_selected: None,
        });
    }

    fn tab_context_menu(&mut self, leaf_id: u64, idx: usize, x: f32, y: f32) {
        let Some(leaf) = self.layout.leaf(leaf_id).cloned() else {
            return;
        };
        let Some(rel) = leaf.tabs.get(idx).cloned() else {
            return;
        };
        let is_plugin = parse_plugin_tab(&rel).is_some() || is_empty_tab(&rel);
        // .base/.canvas are files but not markdown notes: rename
        // (would force .md), merge and add-property must not run.
        let is_md = rel.ends_with(".md");
        let pinned = leaf.is_pinned(&rel);
        let linked_to = leaf.linked;
        // Checked state = this tab's own mode (per-tab), which may
        // differ from the leaf's active tab.
        let mode = leaf
            .tab_mode(&rel)
            .map(editor_mode_of)
            .unwrap_or_else(|| editor_mode_of(self.default_tab_mode()));
        let bookmarked = self.bookmarks.iter().any(|b| b == &rel);
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        let mut reg = |id: &str, action: MenuAction| {
            a.insert(id.to_string(), action);
        };
        reg("close", MenuAction::TabClose { leaf: leaf_id, idx });
        reg(
            "close-others",
            MenuAction::TabCloseOthers { leaf: leaf_id, idx },
        );
        reg(
            "close-right",
            MenuAction::TabCloseRight { leaf: leaf_id, idx },
        );
        reg("close-all", MenuAction::TabCloseAll { leaf: leaf_id });
        reg("pin", MenuAction::TabPin { leaf: leaf_id, idx });
        reg(
            "reading",
            MenuAction::TabMode {
                leaf: leaf_id,
                idx,
                mode: EditorMode::Reading,
            },
        );
        reg(
            "live",
            MenuAction::TabMode {
                leaf: leaf_id,
                idx,
                mode: EditorMode::LivePreview,
            },
        );
        reg(
            "source",
            MenuAction::TabMode {
                leaf: leaf_id,
                idx,
                mode: EditorMode::Source,
            },
        );
        reg("find", MenuAction::TabFind { leaf: leaf_id });
        reg(
            "split-right",
            MenuAction::TabSplit {
                leaf: leaf_id,
                idx,
                dir: SplitDir::Vertical,
            },
        );
        reg(
            "split-down",
            MenuAction::TabSplit {
                leaf: leaf_id,
                idx,
                dir: SplitDir::Horizontal,
            },
        );
        reg("rename", MenuAction::TabRename { leaf: leaf_id, idx });
        reg(
            "bookmark",
            MenuAction::TabBookmark {
                idx_rel: rel.clone(),
            },
        );
        reg(
            "merge",
            MenuAction::TabMerge {
                source: rel.clone(),
            },
        );
        reg(
            "add-property",
            MenuAction::TabAddProperty { leaf: leaf_id, idx },
        );
        reg(
            "copy-rel",
            MenuAction::CopyPath {
                rel: rel.clone(),
                kind: CopyKind::Relative,
            },
        );
        reg(
            "copy-abs",
            MenuAction::CopyPath {
                rel: rel.clone(),
                kind: CopyKind::Absolute,
            },
        );
        reg(
            "copy-wiki",
            MenuAction::CopyPath {
                rel: rel.clone(),
                kind: CopyKind::Wikilink,
            },
        );
        reg("reveal-tree", MenuAction::RevealInTree { rel: rel.clone() });
        reg(
            "open-outline",
            MenuAction::OpenRightView {
                view: RightView::Outline,
            },
        );
        reg(
            "open-links",
            MenuAction::OpenRightView {
                view: RightView::Links,
            },
        );
        reg(
            "open-tags",
            MenuAction::OpenRightView {
                view: RightView::Tags,
            },
        );
        reg("open-default", MenuAction::OpenDefault { rel: rel.clone() });
        reg("reveal-os", MenuAction::RevealOs { rel: rel.clone() });
        reg("delete", MenuAction::DeleteNote { rel: rel.clone() });
        // Linked-tab selector: one entry per other leaf (named by
        // its active note) plus unlink; checked = current target.
        let mut leaf_ids = Vec::new();
        self.layout.leaf_ids(&mut leaf_ids);
        let mut link_items: Vec<menu::MenuItem> = Vec::new();
        for other in leaf_ids.iter().filter(|id| **id != leaf_id) {
            let title = self
                .layout
                .leaf(*other)
                .and_then(|l| l.active_tab().map(|t| index::title_of(t)))
                .unwrap_or_else(|| "空分屏".to_string());
            let id = format!("link-{other}");
            reg(
                &id,
                MenuAction::TabLinkTo {
                    leaf: leaf_id,
                    target: Some(*other),
                },
            );
            link_items.push(
                menu::MenuItem::new(&id, &format!("关联到分屏：{title}"))
                    .icon("link")
                    .checked(linked_to == Some(*other)),
            );
        }
        if link_items.is_empty() {
            link_items.push(
                menu::MenuItem::new("link-none", "只有一个分屏，先分屏再关联")
                    .icon("link")
                    .disabled(),
            );
        }
        if linked_to.is_some() {
            reg(
                "link-off",
                MenuAction::TabLinkTo {
                    leaf: leaf_id,
                    target: None,
                },
            );
            link_items.push(
                menu::MenuItem::new("link-off", "取消关联标签页")
                    .icon("x")
                    .sep(),
            );
        }
        use menu::MenuItem as M;
        let note_only = |item: M| if is_plugin { item.disabled() } else { item };
        let md_only = |item: M| if is_md { item } else { item.disabled() };
        let items = vec![
            M::new("close", "关闭")
                .icon("x")
                .shortcut(&self.hotkey_label("close-tab")),
            M::new("close-others", "关闭其他标签页").icon("x"),
            M::new("close-right", "关闭右侧所有标签页").icon("x"),
            M::new("close-all", "全部关闭").icon("x"),
            M::new("pin", if pinned { "取消锁定" } else { "锁定" })
                .icon("pin")
                .sep()
                .checked(pinned),
            note_only(
                M::new(
                    "link",
                    if linked_to.is_some() {
                        "关联标签页（已关联）"
                    } else {
                        "关联标签页…"
                    },
                )
                .icon("link")
                .checked(linked_to.is_some())
                .submenu(link_items),
            ),
            md_only(M::new("reading", "阅读").icon("book-open"))
                .checked(mode == EditorMode::Reading),
            md_only(M::new("live", "实时预览").icon("pen").icon("pen"))
                .checked(mode == EditorMode::LivePreview),
            md_only(M::new("source", "源码").icon("terminal")).checked(mode == EditorMode::Source),
            md_only(M::new("find", "在笔记中查找").icon("search"))
                .shortcut(&self.hotkey_label("find")),
            M::new("move-window", "移动至新窗口")
                .icon("external-link")
                .sep()
                .disabled(),
            M::new("split-right", "左右分屏").icon("columns"),
            M::new("split-down", "上下分屏").icon("rows"),
            md_only(M::new("rename", "重命名").icon("pen-line")).sep(),
            note_only(
                M::new("bookmark", if bookmarked { "取消收藏" } else { "收藏" }).icon("bookmark"),
            )
            .checked(bookmarked),
            md_only(M::new("merge", "将该文件合并到…").icon("merge")),
            md_only(M::new("add-property", "增加笔记属性").icon("plus")),
            M::new("export-pdf", "导出为 PDF")
                .icon("file-output")
                .disabled(),
            M::new("history", "打开版本历史")
                .icon("history")
                .sep()
                .disabled(),
            note_only(M::new("copy-path", "复制路径").icon("copy").submenu(vec![
                M::new("copy-rel", "相对路径").icon("copy"),
                M::new("copy-abs", "绝对路径").icon("copy"),
                M::new("copy-wiki", "Wikilink").icon("link"),
            ])),
            note_only(M::new("reveal-tree", "在文件列表中显示当前文件").icon("locate-fixed")),
            note_only(
                M::new("open-views", "打开当前笔记的…")
                    .icon("panel-right")
                    .submenu(vec![
                        M::new("open-outline", "大纲").icon("list"),
                        M::new("open-links", "链接（反链/出链）").icon("link"),
                        M::new("open-tags", "标签").icon("tags"),
                    ]),
            ),
            note_only(M::new("open-default", "使用默认应用打开").icon("external-link")).sep(),
            note_only(M::new("reveal-os", reveal_os_label()).icon("folder-open")),
            note_only(M::new("delete", "删除文件").icon("trash"))
                .sep()
                .danger(),
        ];
        self.open_menu(x, y, items, a);
    }

    /// Append plugin-contributed menu items (editorMenu/fileMenu).
    fn append_plugin_menu_items(
        &self,
        defs: &[plugin::MenuItemDef],
        context: serde_json::Value,
        items: &mut Vec<menu::MenuItem>,
        actions: &mut HashMap<String, MenuAction>,
    ) {
        use menu::MenuItem as M;
        let ctx = self.when_context();
        let defs: Vec<&plugin::MenuItemDef> = defs
            .iter()
            .filter(|def| self.when_visible(def.when.as_deref(), &ctx))
            .collect();
        for (i, def) in defs.iter().enumerate() {
            let key = format!("plugin-menu-{}-{}", def.plugin_id, def.id);
            let command_id = match &def.action {
                CommandAction::PluginCommand { command_id, .. } => command_id.clone(),
                _ => def.id.clone(),
            };
            actions.insert(
                key.clone(),
                MenuAction::PluginMenu {
                    plugin_id: def.plugin_id.clone(),
                    command_id,
                    context: context.clone(),
                },
            );
            let mut item = M::new(&key, &def.title).icon(if def.icon.is_empty() {
                "puzzle"
            } else {
                &def.icon
            });
            if i == 0 {
                item = item.sep();
            }
            items.push(item);
        }
    }

    fn file_context_menu(&mut self, rel: String, is_dir: bool, x: f32, y: f32) {
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        use menu::MenuItem as M;
        let mut items = if is_dir {
            a.insert(
                "new-note".into(),
                MenuAction::FolderNewNote { dir: rel.clone() },
            );
            a.insert(
                "new-qbase".into(),
                MenuAction::FolderNewQBase { dir: rel.clone() },
            );
            a.insert(
                "new-qdoc".into(),
                MenuAction::FolderNewQDoc { dir: rel.clone() },
            );
            a.insert(
                "new-folder".into(),
                MenuAction::FolderNewFolder { dir: rel.clone() },
            );
            a.insert(
                "rename".into(),
                MenuAction::FolderRename { rel: rel.clone() },
            );
            a.insert(
                "copy-rel".into(),
                MenuAction::CopyPath {
                    rel: rel.clone(),
                    kind: CopyKind::Relative,
                },
            );
            a.insert(
                "copy-abs".into(),
                MenuAction::CopyPath {
                    rel: rel.clone(),
                    kind: CopyKind::Absolute,
                },
            );
            a.insert(
                "reveal-os".into(),
                MenuAction::RevealOs { rel: rel.clone() },
            );
            a.insert(
                "delete".into(),
                MenuAction::FolderDelete { rel: rel.clone() },
            );
            let move_items = self.move_to_items(&[rel.clone()], &mut a);
            vec![
                M::new("new-note", "新建笔记").icon("pen-line"),
                M::new("new-folder", "新建文件夹").icon("folder-plus"),
                M::new("new-qbase", "新建多维表").icon("table"),
                M::new("new-qdoc", "新建富文档（块编辑器）").icon("layout-grid"),
                M::new("rename", "重命名").icon("pen-line").sep(),
                M::new("move-to", "移动到…")
                    .icon("folder-open")
                    .submenu(move_items),
                M::new("copy-path", "复制路径").icon("copy").submenu(vec![
                    M::new("copy-rel", "相对路径").icon("copy"),
                    M::new("copy-abs", "绝对路径").icon("copy"),
                ]),
                M::new("reveal-os", reveal_os_label()).icon("folder-open"),
                M::new("delete", "删除文件夹").icon("trash").sep().danger(),
            ]
        } else {
            let is_md = rel.ends_with(".md");
            a.insert("open".into(), MenuAction::FileOpen { rel: rel.clone() });
            a.insert(
                "open-new".into(),
                MenuAction::FileOpenNewTab { rel: rel.clone() },
            );
            a.insert(
                "split-right".into(),
                MenuAction::FileSplit {
                    rel: rel.clone(),
                    dir: SplitDir::Vertical,
                },
            );
            a.insert(
                "split-down".into(),
                MenuAction::FileSplit {
                    rel: rel.clone(),
                    dir: SplitDir::Horizontal,
                },
            );
            a.insert("rename".into(), MenuAction::FileRename { rel: rel.clone() });
            a.insert(
                "bookmark".into(),
                MenuAction::TabBookmark {
                    idx_rel: rel.clone(),
                },
            );
            a.insert(
                "copy-rel".into(),
                MenuAction::CopyPath {
                    rel: rel.clone(),
                    kind: CopyKind::Relative,
                },
            );
            a.insert(
                "copy-abs".into(),
                MenuAction::CopyPath {
                    rel: rel.clone(),
                    kind: CopyKind::Absolute,
                },
            );
            a.insert(
                "copy-wiki".into(),
                MenuAction::CopyPath {
                    rel: rel.clone(),
                    kind: CopyKind::Wikilink,
                },
            );
            a.insert(
                "open-default".into(),
                MenuAction::OpenDefault { rel: rel.clone() },
            );
            a.insert(
                "reveal-os".into(),
                MenuAction::RevealOs { rel: rel.clone() },
            );
            a.insert("delete".into(), MenuAction::DeleteNote { rel: rel.clone() });
            let bookmarked = self.bookmarks.iter().any(|b| b == &rel);
            let rename_item = M::new("rename", "重命名").icon("pen-line").sep();
            let move_items = self.move_to_items(&[rel.clone()], &mut a);
            vec![
                M::new("open", "打开").icon("file"),
                M::new("open-new", "在新标签页打开").icon("file-plus"),
                M::new("split-right", "左右分屏打开").icon("columns").sep(),
                M::new("split-down", "上下分屏打开").icon("rows"),
                if is_md {
                    rename_item
                } else {
                    rename_item.disabled()
                },
                M::new("move-to", "移动到…")
                    .icon("folder-open")
                    .submenu(move_items),
                M::new("bookmark", if bookmarked { "取消收藏" } else { "收藏" })
                    .icon("bookmark")
                    .checked(bookmarked),
                M::new("copy-path", "复制路径").icon("copy").submenu(vec![
                    M::new("copy-rel", "相对路径").icon("copy"),
                    M::new("copy-abs", "绝对路径").icon("copy"),
                    M::new("copy-wiki", "Wikilink").icon("link"),
                ]),
                M::new("open-default", "使用默认应用打开")
                    .icon("external-link")
                    .sep(),
                M::new("reveal-os", reveal_os_label()).icon("folder-open"),
                M::new("delete", "删除").icon("trash").sep().danger(),
            ]
        };
        let defs = self.registry.file_menu.clone();
        self.append_plugin_menu_items(
            &defs,
            serde_json::json!({"path": rel, "isDir": is_dir}),
            &mut items,
            &mut a,
        );
        self.open_menu(x, y, items, a);
    }

    /// Visible tree rows in render order (selection/keyboard model).
    fn visible_tree_rows(&self) -> Vec<tree_select::TreeRow> {
        let sorted = sort_tree(&self.index.tree, self.sort_by_mtime, &self.index);
        tree_select::flatten_visible(
            &sorted,
            &self.collapsed_dirs,
            self.settings.show_attachments,
        )
    }

    fn focus_tree(&mut self) {
        self.tree_focused = true;
        self.tree_focused_at = Instant::now();
    }

    /// File-tree click semantics (Obsidian): plain click selects one
    /// item and opens files / toggles folders; Cmd/Ctrl+click
    /// toggles multi-selection without opening; Shift+click selects
    /// the visible range from the anchor. (Ctrl/Cmd+click no longer
    /// opens a new tab from the tree — middle click still does.)
    fn tree_click(&mut self, rel: &str, is_dir: bool, secondary: bool, shift: bool) {
        if self.suppress_tree_click {
            self.suppress_tree_click = false;
            return;
        }
        if self
            .tree_rename
            .as_ref()
            .map(|r| r.rel == rel)
            .unwrap_or(false)
        {
            return;
        }
        self.clear_active_input();
        if shift {
            let rows = self.visible_tree_rows();
            self.tree_sel.select_range(&rows, rel);
            self.focus_tree();
        } else if secondary {
            self.tree_sel.toggle(rel);
            self.focus_tree();
        } else if is_dir {
            self.tree_sel.select_single(rel);
            if !self.collapsed_dirs.remove(rel) {
                self.collapsed_dirs.insert(rel.to_string());
            }
            self.focus_tree();
            self.persist_workspace();
        } else {
            self.tree_sel.select_single(rel);
            // Opening hands the keyboard to the editor (Obsidian);
            // selection/anchor stay for a later Shift+click.
            self.tree_focused = false;
            self.open_note(rel);
        }
    }

    /// Right-click: an unselected item becomes the single selection
    /// first (Obsidian); a multi-selection gets the batch menu.
    fn tree_right_click(&mut self, rel: String, is_dir: bool, x: f32, y: f32) {
        if !self.tree_sel.is_selected(&rel) {
            self.tree_sel.select_single(&rel);
        }
        self.focus_tree();
        if self.tree_sel.len() > 1 {
            self.tree_selection_menu(x, y);
        } else {
            self.file_context_menu(rel, is_dir, x, y);
        }
    }

    /// "移动到…" submenu: vault root + every folder, illegal
    /// destinations disabled (itself/subtree/already there).
    fn move_to_items(
        &self,
        sources: &[String],
        actions: &mut HashMap<String, MenuAction>,
    ) -> Vec<menu::MenuItem> {
        use menu::MenuItem as M;
        let mut dirs = Vec::new();
        collect_dirs(&self.index.tree, &mut dirs);
        dirs.sort();
        let mut targets: Vec<(String, String)> = vec![(String::new(), "Vault 根目录".to_string())];
        for dir in dirs.iter().take(24) {
            targets.push((dir.clone(), dir.clone()));
        }
        let mut items = Vec::new();
        for (i, (target, label)) in targets.into_iter().enumerate() {
            let id = format!("move-to-{i}");
            let legal = tree_select::plan_move(sources, &target).is_ok();
            actions.insert(id.clone(), MenuAction::MoveTreeItems { target });
            let item = M::new(&id, &label).icon("folder");
            items.push(if legal { item } else { item.disabled() });
        }
        if dirs.len() > 24 {
            items.push(
                M::new(
                    "move-to-more",
                    &format!("…共 {} 个文件夹（拖拽移动其余）", dirs.len()),
                )
                .icon("folder")
                .disabled(),
            );
        }
        items
    }

    /// Batch menu for a multi-selection.
    fn tree_selection_menu(&mut self, x: f32, y: f32) {
        use menu::MenuItem as M;
        let rows = self.visible_tree_rows();
        let sources = self.tree_sel.ordered(&rows);
        let n = sources.len();
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        let move_items = self.move_to_items(&sources, &mut a);
        a.insert("delete-sel".into(), MenuAction::DeleteTreeSelection);
        let items = vec![
            M::new("sel-count", &format!("已选 {n} 项"))
                .icon("list-checks")
                .disabled(),
            M::new("move-to", "移动到…")
                .icon("folder-open")
                .submenu(move_items),
            M::new("delete-sel", &format!("删除 {n} 项"))
                .icon("trash")
                .sep()
                .danger()
                .shortcut("Delete"),
        ];
        self.open_menu(x, y, items, a);
    }

    /// Confirm + batch-delete the current selection (or cursor).
    fn confirm_delete_tree_selection(&mut self) {
        let rows = self.visible_tree_rows();
        let mut sources = self.tree_sel.ordered(&rows);
        if sources.is_empty() {
            if let Some(cursor) = self.tree_sel.cursor.clone() {
                sources.push(cursor);
            }
        }
        if sources.is_empty() {
            return;
        }
        let items: Vec<(String, bool)> = tree_select::normalize_sources(&sources)
            .into_iter()
            .map(|rel| {
                let is_dir = self.index.dirs.contains(&rel);
                (rel, is_dir)
            })
            .collect();
        let notes: usize = items
            .iter()
            .map(|(rel, is_dir)| {
                if *is_dir {
                    self.index
                        .entries
                        .keys()
                        .filter(|k| k.starts_with(&format!("{rel}/")))
                        .count()
                } else if rel.ends_with(".md") {
                    1
                } else {
                    0
                }
            })
            .sum();
        let names: Vec<String> = items
            .iter()
            .take(3)
            .map(|(rel, _)| tree_select::base_name(rel).to_string())
            .collect();
        let mut body = format!(
            "{} 项（{}）将移入 Vault 的 .trash，可手动恢复。",
            items.len(),
            names.join("、")
        );
        if items.len() > 3 {
            body = format!(
                "{} 项（{} 等）将移入 Vault 的 .trash，可手动恢复。",
                items.len(),
                names.join("、")
            );
        }
        if notes > 0 {
            body.push_str(&format!("其中包含 {notes} 篇笔记。"));
        }
        self.confirm = Some(ConfirmState {
            title: "删除所选项？".into(),
            body,
            confirm_label: "移入 .trash".into(),
            action: ConfirmAction::DeleteTreeItems(items),
        });
    }

    fn delete_tree_items(&mut self, items: Vec<(String, bool)>) {
        let n = items.len();
        for (rel, is_dir) in &items {
            if *is_dir {
                self.delete_folder(rel);
            } else {
                self.delete_note(rel);
            }
        }
        self.tree_sel.clear();
        self.status_msg = format!("已将 {n} 项移入 .trash");
        self.persist_workspace();
    }

    /// Move tree items into `target_dir` (drag-drop / 移动到…).
    /// Reuses the rename machinery: index prefix remap, tab/editor/
    /// history/bookmark refs, and inbound-link rewriting.
    fn move_tree_items(&mut self, sources: &[String], target_dir: &str) {
        let moves = match tree_select::plan_move(sources, target_dir) {
            Ok(moves) => moves,
            Err(tree_select::DropReject::IntoOwnSubtree) => {
                self.status_msg = "不能移动到自身或其子文件夹".into();
                return;
            }
            Err(tree_select::DropReject::AlreadyThere) => {
                self.status_msg = "已在该文件夹中".into();
                return;
            }
            Err(tree_select::DropReject::NameClash) => {
                self.status_msg = "所选项中有同名文件，不能一起移动".into();
                return;
            }
        };
        let mut pairs: Vec<(String, String)> = Vec::new();
        let mut moved = 0usize;
        let mut failures: Vec<String> = Vec::new();
        for (src, dst) in &moves {
            if self.index.root.join(dst).exists() {
                failures.push(format!("已存在 {dst}"));
                continue;
            }
            let is_dir = self.index.dirs.contains(src);
            // Flush unsaved edits of everything being moved.
            if is_dir {
                let inside: Vec<String> = self
                    .index
                    .entries
                    .keys()
                    .filter(|k| k.starts_with(&format!("{src}/")))
                    .cloned()
                    .collect();
                for rel in &inside {
                    self.save_rel(rel);
                }
            } else {
                self.save_rel(src);
            }
            if let Err(err) = vaultfs::rename(&self.index.root, src, dst) {
                failures.push(err);
                continue;
            }
            if is_dir {
                pairs.extend(self.index.rename_prefix(src, dst));
                self.collapsed_dirs = self
                    .collapsed_dirs
                    .iter()
                    .map(|d| {
                        if d == src {
                            dst.clone()
                        } else if let Some(rest) = d.strip_prefix(&format!("{src}/")) {
                            format!("{dst}/{rest}")
                        } else {
                            d.clone()
                        }
                    })
                    .collect();
            } else if self.index.entries.contains_key(src) {
                self.index.remove(src);
                self.index.upsert_from_disk(dst);
                pairs.push((src.clone(), dst.clone()));
            } else {
                // Attachment / .base: remap the index lists.
                self.index.rename_prefix(src, dst);
            }
            self.tree_sel.remap_prefix(src, dst);
            moved += 1;
        }
        if moved == 0 {
            self.status_msg = failures
                .first()
                .cloned()
                .unwrap_or_else(|| "移动失败".into());
            return;
        }
        self.apply_renamed_pairs(&pairs);
        let rewritten = self.rewrite_links_for_pairs(&pairs);
        // Reveal the destination folder.
        if !target_dir.is_empty() {
            self.collapsed_dirs.remove(target_dir);
            self.expand_tree_ancestors(&format!("{target_dir}/x"));
        }
        self.focus_tree();
        self.status_msg = if failures.is_empty() {
            if rewritten > 0 {
                format!("已移动 {moved} 项，更新 {rewritten} 篇笔记中的链接")
            } else {
                format!("已移动 {moved} 项")
            }
        } else {
            format!(
                "已移动 {moved} 项，{} 项失败：{}",
                failures.len(),
                failures[0]
            )
        };
        self.persist_workspace();
    }

    /// Keyboard model while the tree is focused: arrows move the
    /// cursor (Shift extends), Left/Right collapse/expand or jump
    /// to parent/child, Enter opens (Cmd/Ctrl+Enter new tab), F2
    /// renames, Delete batch-deletes with confirmation, Esc hands
    /// the keyboard back to the editor.
    fn tree_key(&mut self, key: &str, secondary: bool, shift: bool, alt: bool) -> bool {
        let rows = self.visible_tree_rows();
        match key {
            "up" | "down" if !secondary && !alt => {
                let delta = if key == "down" { 1 } else { -1 };
                if let Some(idx) = self.tree_sel.move_cursor(&rows, delta, shift) {
                    self.tree_scroll.scroll_to_item(idx);
                }
                true
            }
            "home" | "end" if !secondary && !alt => {
                if let Some(row) = if key == "home" {
                    rows.first()
                } else {
                    rows.last()
                } {
                    let rel = row.rel.clone();
                    if shift {
                        self.tree_sel.select_range(&rows, &rel);
                    } else {
                        self.tree_sel.select_single(&rel);
                    }
                    let idx = rows.iter().position(|r| r.rel == rel).unwrap_or(0);
                    self.tree_scroll.scroll_to_item(idx);
                }
                true
            }
            "left" | "right" if !secondary && !alt && !shift => {
                let Some(cursor) = self.tree_sel.cursor.clone() else {
                    return true;
                };
                let Some(row) = rows.iter().find(|r| r.rel == cursor).cloned() else {
                    return true;
                };
                if key == "right" {
                    if row.is_dir && self.collapsed_dirs.contains(&cursor) {
                        self.collapsed_dirs.remove(&cursor);
                        self.persist_workspace();
                    } else if row.is_dir {
                        // Already expanded: step into first child.
                        if let Some(idx) = self.tree_sel.move_cursor(&rows, 1, false) {
                            self.tree_scroll.scroll_to_item(idx);
                        }
                    }
                } else if row.is_dir && !self.collapsed_dirs.contains(&cursor) {
                    self.collapsed_dirs.insert(cursor);
                    self.persist_workspace();
                } else {
                    // Jump to the parent folder row.
                    let parent = tree_select::parent_dir(&cursor).to_string();
                    if !parent.is_empty() {
                        self.tree_sel.select_single(&parent);
                        if let Some(idx) = rows.iter().position(|r| r.rel == parent) {
                            self.tree_scroll.scroll_to_item(idx);
                        }
                    }
                }
                true
            }
            "enter" if !alt => {
                let Some(cursor) = self.tree_sel.cursor.clone() else {
                    return true;
                };
                let is_dir = self.index.dirs.contains(&cursor);
                if is_dir {
                    if !self.collapsed_dirs.remove(&cursor) {
                        self.collapsed_dirs.insert(cursor);
                    }
                    self.persist_workspace();
                } else if secondary {
                    self.open_note_new_tab(&cursor);
                } else {
                    // Keep tree focus so navigation can continue;
                    // Esc or clicking the editor hands keys back.
                    self.open_note(&cursor);
                    self.focus_tree();
                }
                true
            }
            "f2" if !secondary && !alt => {
                if let Some(cursor) = self.tree_sel.cursor.clone() {
                    let is_dir = self.index.dirs.contains(&cursor);
                    if is_dir || cursor.ends_with(".md") {
                        self.start_tree_rename(cursor, is_dir);
                    } else {
                        self.status_msg = "该文件类型不支持行内重命名".into();
                    }
                }
                true
            }
            "delete" if !alt => {
                self.confirm_delete_tree_selection();
                true
            }
            "backspace" if secondary => {
                self.confirm_delete_tree_selection();
                true
            }
            "escape" => {
                self.tree_focused = false;
                true
            }
            _ => false,
        }
    }

    /// Right-click on blank file-tree area.
    fn tree_blank_menu(&mut self, x: f32, y: f32) {
        use menu::MenuItem as M;
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        a.insert("new-note".into(), MenuAction::TreeNewNote);
        a.insert("new-folder".into(), MenuAction::TreeNewFolder);
        a.insert("new-qbase".into(), MenuAction::TreeNewQBase);
        a.insert("new-qdoc".into(), MenuAction::TreeNewQDoc);
        let items = vec![
            M::new("new-note", "新建笔记").icon("pen-line"),
            M::new("new-folder", "新建文件夹").icon("folder-plus"),
            M::new("new-qbase", "新建多维表").icon("table"),
            M::new("new-qdoc", "新建富文档（块编辑器）").icon("layout-grid"),
        ];
        self.open_menu(x, y, items, a);
    }

    /// Reading-mode right-click: copy / select all (basic selection).
    fn reading_context_menu(&mut self, x: f32, y: f32) {
        use menu::MenuItem as M;
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        a.insert("copy".into(), MenuAction::ReadingCopy);
        a.insert("select-all".into(), MenuAction::ReadingSelectAll);
        let has_sel = self
            .reading_sel
            .as_ref()
            .map(|sel| reading::is_dragged(sel.anchor, sel.head))
            .unwrap_or(false);
        let copy = M::new("copy", "复制")
            .icon("copy")
            .icon("copy")
            .shortcut(&mod_hint("C"));
        let items = vec![
            if has_sel { copy } else { copy.disabled() },
            M::new("select-all", "全选")
                .icon("list-checks")
                .icon("list-checks")
                .shortcut(&mod_hint("A")),
        ];
        self.open_menu(x, y, items, a);
    }

    fn editor_context_menu(&mut self, x: f32, y: f32) {
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        use menu::MenuItem as M;
        for (id, action) in [
            ("cut", MenuAction::EditorCut),
            ("copy", MenuAction::EditorCopy),
            ("paste", MenuAction::EditorPaste),
            ("select-all", MenuAction::EditorSelectAll),
            ("bold", MenuAction::EditorBold),
            ("italic", MenuAction::EditorItalic),
            ("insert-link", MenuAction::EditorInsertLink),
            (
                "ai-rewrite",
                MenuAction::AiInline {
                    action: "rewrite".into(),
                },
            ),
            (
                "ai-continue",
                MenuAction::AiInline {
                    action: "continue".into(),
                },
            ),
            (
                "ai-summarize",
                MenuAction::AiInline {
                    action: "summarize".into(),
                },
            ),
            (
                "ai-translate",
                MenuAction::AiInline {
                    action: "translate".into(),
                },
            ),
        ] {
            a.insert(id.to_string(), action);
        }
        let mut items = vec![
            M::new("cut", "剪切")
                .icon("scissors")
                .shortcut(&mod_hint("X")),
            M::new("copy", "复制").icon("copy").shortcut(&mod_hint("C")),
            M::new("paste", "粘贴")
                .icon("clipboard-paste")
                .shortcut(&mod_hint("V")),
            M::new("select-all", "全选")
                .icon("list-checks")
                .sep()
                .shortcut(&mod_hint("A")),
            M::new("bold", "粗体")
                .icon("bold")
                .sep()
                .shortcut(&mod_hint("B")),
            M::new("italic", "斜体")
                .icon("italic")
                .shortcut(&mod_hint("I")),
            M::new("insert-link", "插入链接")
                .icon("link")
                .shortcut(&self.hotkey_label("insert-link")),
            M::new("ai", "AI").icon("sparkles").sep().submenu(vec![
                M::new("ai-rewrite", "AI 改写").icon("pen-line"),
                M::new("ai-continue", "AI 续写").icon("pen"),
                M::new("ai-summarize", "AI 总结").icon("list"),
                M::new("ai-translate", "AI 翻译").icon("type"),
            ]),
        ];
        let defs = self.registry.editor_menu.clone();
        let (path, selection) = match self.active_rel() {
            Some(rel) => {
                let leaf = self.focused_leaf;
                let selection = self
                    .editors
                    .get(&(leaf, rel.clone()))
                    .map(|ed| ed.selected_text().to_string())
                    .unwrap_or_default();
                (rel, selection)
            }
            None => (String::new(), String::new()),
        };
        self.append_plugin_menu_items(
            &defs,
            serde_json::json!({"path": path, "selection": selection}),
            &mut items,
            &mut a,
        );
        self.open_menu(x, y, items, a);
    }

    fn save_bookmarks(&self) {
        if let Ok(json) = serde_json::to_string_pretty(&self.bookmarks) {
            let _ =
                vaultfs::atomic_write(&self.index.root, ".obnote/bookmarks.json", json.as_bytes());
        }
    }

    fn after_tabs_changed(&mut self, leaf_id: u64) {
        // Leaf emptied by a bulk close: collapse the split if possible.
        let empty = self
            .layout
            .leaf(leaf_id)
            .map(|l| l.tabs.is_empty())
            .unwrap_or(false);
        if empty {
            let mut ids = Vec::new();
            self.layout.leaf_ids(&mut ids);
            if ids.len() > 1 && self.layout.close_leaf(leaf_id) {
                if self.focused_leaf == leaf_id {
                    self.focused_leaf = self.layout.first_leaf_id();
                }
            }
        }
        self.persist_workspace();
    }

    /// Move a tab into a fresh split of its own leaf (Obsidian
    /// 左右/上下分屏 tab-menu semantics). A lone tab duplicates.
    fn split_tab(&mut self, leaf_id: u64, idx: usize, dir: SplitDir) {
        let Some(leaf) = self.layout.leaf(leaf_id).cloned() else {
            return;
        };
        let Some(rel) = leaf.tabs.get(idx).cloned() else {
            return;
        };
        if leaf.tabs.len() <= 1 {
            self.set_focus(leaf_id);
            self.split_focused(dir, Some(rel));
            return;
        }
        let mut next = self.next_id;
        let Some(new_leaf) = self
            .layout
            .split_leaf(leaf_id, dir, Some(rel.clone()), &mut next)
        else {
            return;
        };
        self.next_id = next;
        if let Some(old) = self.layout.leaf_mut(leaf_id) {
            old.tabs.retain(|t| t != &rel);
            if old.active >= old.tabs.len() {
                old.active = old.tabs.len().saturating_sub(1);
            }
        }
        if let Some(ed) = self.editors.remove(&(leaf_id, rel.clone())) {
            self.editors.insert((new_leaf, rel.clone()), ed);
        }
        // The moved tab keeps its own mode in the new split.
        let mode = leaf
            .tab_mode(&rel)
            .unwrap_or_else(|| self.default_tab_mode());
        if let Some(l) = self.layout.leaf_mut(new_leaf) {
            l.set_active_mode(mode);
        }
        self.focused_leaf = new_leaf;
        self.persist_workspace();
    }

    fn delete_note(&mut self, rel: &str) {
        self.save_rel(rel);
        // Move to vault .trash (recoverable, never a hard delete).
        let trash_rel = format!(".trash/{}", rel.rsplit('/').next().unwrap_or(rel));
        let mut target = trash_rel.clone();
        let mut n = 1;
        while self.index.root.join(&target).exists() {
            n += 1;
            target = format!("{trash_rel}.{n}");
        }
        match vaultfs::rename(&self.index.root, rel, &target) {
            Ok(()) => {
                self.index.remove(rel);
                self.index.remove_other_file(rel);
                self.tree_sel.selected.remove(rel);
                if self.tree_sel.cursor.as_deref() == Some(rel) {
                    self.tree_sel.cursor = None;
                }
                if self.tree_sel.anchor.as_deref() == Some(rel) {
                    self.tree_sel.anchor = None;
                }
                for hist in self.histories.values_mut() {
                    hist.remove(rel);
                }
                self.recent_notes.retain(|r| r != rel);
                self.bookmarks.retain(|b| b != rel);
                self.save_bookmarks();
                fn strip(node: &mut Node, rel: &str) {
                    match node {
                        Node::Leaf(l) => {
                            l.tabs.retain(|t| t != rel);
                            l.pinned.retain(|t| t != rel);
                            if l.active >= l.tabs.len() {
                                l.active = l.tabs.len().saturating_sub(1);
                            }
                        }
                        Node::Split { a, b, .. } => {
                            strip(a, rel);
                            strip(b, rel);
                        }
                    }
                }
                strip(&mut self.layout, rel);
                self.editors.retain(|(_, r), _| r != rel);
                self.qdoc_states.remove(rel);
                self.deleted_open.remove(rel);
                self.conflicts.remove(rel);
                self.status_msg = format!("已移入 .trash：{rel}");
                self.persist_workspace();
                self.emit_plugin_event("noteDeleted", serde_json::json!({"path": rel}));
            }
            Err(err) => self.status_msg = err,
        }
    }

    fn merge_notes(&mut self, source: &str, target: &str) {
        if source == target {
            return;
        }
        if !source.ends_with(".md") || !target.ends_with(".md") {
            self.status_msg = "合并文件只支持 .md 笔记".into();
            return;
        }
        self.save_rel(source);
        self.save_rel(target);
        let src_text = self
            .index
            .note(source)
            .and_then(|e| e.content.as_deref())
            .unwrap_or_default();
        let tgt_text = self
            .index
            .note(target)
            .and_then(|e| e.content.as_deref())
            .unwrap_or_default();
        let merged = format!("{}\n\n{}", tgt_text.trim_end(), src_text.trim_start());
        match vaultfs::atomic_write(&self.index.root, target, merged.as_bytes()) {
            Ok(()) => {
                self.record_self_write(target, &merged);
                self.index.upsert_content(target, &merged);
                self.refresh_editors(target, &merged);
                self.delete_note(source);
                self.open_note(target);
                self.status_msg = format!("已将 {source} 合并到 {target}（源文件在 .trash）");
            }
            Err(err) => self.status_msg = err,
        }
    }

    fn add_property(&mut self, leaf_id: u64, idx: usize) {
        let Some(rel) = self
            .layout
            .leaf(leaf_id)
            .and_then(|l| l.tabs.get(idx).cloned())
        else {
            return;
        };
        self.set_focus(leaf_id);
        if let Some(l) = self.layout.leaf_mut(leaf_id) {
            l.active = idx;
            l.graph = false;
        }
        if self.mode_of(leaf_id) == EditorMode::Reading {
            self.set_mode(leaf_id, EditorMode::LivePreview);
        }
        self.ensure_editor(leaf_id, &rel);
        let computed = self
            .editors
            .get(&(leaf_id, rel.clone()))
            .map(|ed| insert_property(&ed.text));
        if let (Some((new_text, caret)), Some(ed)) =
            (computed, self.editors.get_mut(&(leaf_id, rel.clone())))
        {
            ed.text = new_text;
            ed.anchor = caret;
            ed.head = caret;
            ed.dirty = true;
        }
        self.status_msg = "已增加属性，输入属性名与值".into();
    }

    fn run_menu_action(&mut self, action: MenuAction, cx: &mut Context<Self>) {
        if self.qbase_menu_action(&action) {
            return;
        }
        match action {
            MenuAction::GraphLocal { rel } => {
                self.graph_state.local = true;
                self.graph_state.center = Some(rel);
                if let Some(leaf) = self.layout.leaf_mut(self.focused_leaf) {
                    leaf.graph = true;
                }
                self.graph_state.invalidate();
            }
            MenuAction::GraphResetView => self.graph_state.reset_view(),
            MenuAction::GraphToggleLocal => {
                self.graph_state.local = !self.graph_state.local;
                if self.graph_state.local && self.graph_state.center.is_none() {
                    self.graph_state.center = self.active_rel();
                }
                self.graph_state.invalidate();
            }
            MenuAction::CanvasAddText => self.canvas_add_node("text", cx),
            MenuAction::CanvasAddFile => self.canvas_add_node("file", cx),
            MenuAction::CanvasAddLink => self.canvas_add_node("link", cx),
            MenuAction::CanvasAddGroup => self.canvas_add_node("group", cx),
            MenuAction::CanvasDuplicate => self.canvas_duplicate_selection(cx),
            MenuAction::CanvasDelete => self.canvas_delete_selection(cx),
            MenuAction::CanvasColor { color } => self.canvas_set_color(color, cx),
            MenuAction::CanvasBringFront => self.canvas_reorder(true, cx),
            MenuAction::CanvasSendBack => self.canvas_reorder(false, cx),
            MenuAction::CanvasZoomFit => self.canvas_zoom_fit(),
            MenuAction::CanvasZoomReset => self.canvas_zoom_reset(),
            MenuAction::PluginMenu {
                plugin_id,
                command_id,
                context,
            } => {
                self.run_plugin_command_payload(
                    &plugin_id,
                    &command_id,
                    serde_json::json!({
                        "commandId": command_id,
                        "context": context,
                    }),
                    cx,
                );
            }
            MenuAction::PluginSchema {
                plugin_id,
                view_id,
                event,
                payload,
            } => {
                self.plugin_event(&plugin_id, &view_id, &event, payload, cx);
            }
            MenuAction::TabClose { leaf, idx } => {
                self.set_focus(leaf);
                self.close_tab(leaf, idx);
            }
            MenuAction::TabCloseOthers { leaf, idx } => {
                if let Some(l) = self.layout.leaf_mut(leaf) {
                    l.close_others(idx);
                }
                self.after_tabs_changed(leaf);
            }
            MenuAction::TabCloseRight { leaf, idx } => {
                if let Some(l) = self.layout.leaf_mut(leaf) {
                    l.close_right(idx);
                }
                self.after_tabs_changed(leaf);
            }
            MenuAction::TabCloseAll { leaf } => {
                if let Some(l) = self.layout.leaf_mut(leaf) {
                    l.close_all();
                }
                self.after_tabs_changed(leaf);
            }
            MenuAction::TabPin { leaf, idx } => {
                if let Some(l) = self.layout.leaf_mut(leaf) {
                    if let Some(rel) = l.tabs.get(idx).cloned() {
                        let pinned = l.toggle_pin(&rel);
                        self.status_msg = if pinned {
                            format!("已锁定标签页：{}", index::title_of(&rel))
                        } else {
                            format!("已取消锁定：{}", index::title_of(&rel))
                        };
                    }
                }
                self.persist_workspace();
            }
            MenuAction::TabLinkTo { leaf, target } => {
                if let Some(l) = self.layout.leaf_mut(leaf) {
                    l.linked = target;
                }
                self.status_msg = match target {
                    Some(_) => "已关联标签页：在目标分屏打开的笔记会同步到此分屏".into(),
                    None => "已取消关联标签页".into(),
                };
                self.persist_workspace();
            }
            MenuAction::TabMode { leaf, idx, mode } => {
                // Apply to the clicked tab itself (per-tab), without
                // switching the leaf's active tab.
                self.set_focus(leaf);
                if mode == EditorMode::Reading {
                    self.save_leaf(leaf);
                }
                if let Some(l) = self.layout.leaf_mut(leaf) {
                    if let Some(rel) = l.tabs.get(idx).cloned() {
                        l.set_tab_mode(&rel, tab_mode_of(mode));
                    }
                    if mode != EditorMode::Reading && idx == l.active {
                        l.graph = false;
                    }
                }
                self.persist_workspace();
            }
            MenuAction::TabFind { leaf } => {
                self.set_focus(leaf);
                if self.mode_of(leaf) == EditorMode::Reading {
                    self.set_mode(leaf, EditorMode::LivePreview);
                }
                self.open_find(leaf, false);
            }
            MenuAction::TabSplit { leaf, idx, dir } => self.split_tab(leaf, idx, dir),
            MenuAction::TabRename { leaf, idx } => {
                if let Some(rel) = self
                    .layout
                    .leaf(leaf)
                    .and_then(|l| l.tabs.get(idx).cloned())
                {
                    self.set_focus(leaf);
                    self.rename_target = Some(rel.clone());
                    self.palette_mode = PaletteMode::Rename;
                    self.palette_query = index::title_of(&rel);
                    self.palette_index = 0;
                    self.palette_open = true;
                }
            }
            MenuAction::TabBookmark { idx_rel } => {
                if let Some(pos) = self.bookmarks.iter().position(|b| b == &idx_rel) {
                    self.bookmarks.remove(pos);
                    self.status_msg = "已取消收藏".into();
                } else {
                    self.bookmarks.push(idx_rel);
                    self.status_msg = "已收藏（左栏书签视图）".into();
                }
                self.save_bookmarks();
            }
            MenuAction::TabMerge { source } => {
                self.merge_source = Some(source);
                self.palette_mode = PaletteMode::Merge;
                self.palette_query.clear();
                self.palette_index = 0;
                self.palette_open = true;
            }
            MenuAction::TabAddProperty { leaf, idx } => {
                self.add_property(leaf, idx);
                self.schedule_autosave(cx);
            }
            MenuAction::CopyPath { rel, kind } => {
                let text = match kind {
                    CopyKind::Relative => rel.clone(),
                    CopyKind::Absolute => self.index.root.join(&rel).display().to_string(),
                    CopyKind::Wikilink => format!("[[{}]]", index::title_of(&rel)),
                };
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.status_msg = "已复制到剪贴板".into();
            }
            MenuAction::RevealInTree { rel } => {
                // Reveal only: never switch/open a tab (Obsidian).
                self.left_visible = true;
                self.left_view = LeftView::Files;
                self.expand_tree_ancestors(&rel);
                *self.tree_locate.borrow_mut() = true;
                *self.tree_locate_rel.borrow_mut() = Some(rel);
                self.persist_workspace();
            }
            MenuAction::OpenRightView { view } => {
                self.right_visible = true;
                self.right_view = view;
                self.plugin_sidebar = None;
                self.persist_workspace();
            }
            MenuAction::OpenDefault { rel } => {
                let path = self.index.root.join(&rel);
                match open_with_system(&path, false) {
                    Ok(()) => self.status_msg = format!("已用默认应用打开 {rel}"),
                    Err(e) => self.status_msg = format!("用默认应用打开 {rel} 失败：{e}"),
                }
            }
            MenuAction::RevealOs { rel } => {
                let path = self.index.root.join(&rel);
                if let Err(e) = open_with_system(&path, true) {
                    self.status_msg = format!("在文件管理器中显示 {rel} 失败：{e}");
                }
            }
            MenuAction::DeleteNote { rel } => {
                self.confirm = Some(ConfirmState {
                    title: "删除文件？".into(),
                    body: format!(
                        "「{}」将移入 Vault 的 .trash 文件夹，可手动恢复。",
                        index::title_of(&rel)
                    ),
                    confirm_label: "移入 .trash".into(),
                    action: ConfirmAction::DeleteNote(rel),
                });
            }
            MenuAction::FileOpen { rel } => self.open_note(&rel),
            MenuAction::FileOpenNewTab { rel } => self.open_note_new_tab(&rel),
            MenuAction::FileSplit { rel, dir } => {
                self.split_focused(dir, Some(rel));
            }
            MenuAction::FileRename { rel } => self.start_tree_rename(rel, false),
            MenuAction::FolderNewNote { dir } => self.create_note_in(&dir),
            MenuAction::FolderNewFolder { dir } => self.create_folder_in(&dir),
            MenuAction::TreeNewNote => {
                let folder = self
                    .settings
                    .new_note_folder
                    .trim()
                    .trim_matches('/')
                    .to_string();
                self.create_note_in(&folder);
            }
            MenuAction::TreeNewFolder => self.create_folder_in(""),
            // QBase* handled by qbase_menu_action above.
            MenuAction::QBaseSelect { .. }
            | MenuAction::QBaseSelectNew { .. }
            | MenuAction::QBaseDeleteField { .. }
            | MenuAction::QBaseDeleteRow { .. }
            | MenuAction::QBaseAddView { .. }
            | MenuAction::QBaseRenameView { .. }
            | MenuAction::QBaseDuplicateView { .. }
            | MenuAction::QBaseDeleteView { .. }
            | MenuAction::QBaseViewField { .. }
            | MenuAction::QBaseFieldRename { .. }
            | MenuAction::QBaseFieldEdit { .. }
            | MenuAction::QBaseFieldType { .. }
            | MenuAction::QBaseFieldHide { .. }
            | MenuAction::QBaseFieldInsert { .. }
            | MenuAction::QBaseDeleteSelected { .. } => {}
            MenuAction::TreeNewQBase => self.new_qbase_in(""),
            MenuAction::FolderNewQBase { dir } => self.new_qbase_in(&dir),
            MenuAction::TreeNewQDoc => self.new_qdoc_in(""),
            MenuAction::FolderNewQDoc { dir } => self.new_qdoc_in(&dir),
            MenuAction::FolderRename { rel } => self.start_tree_rename(rel, true),
            MenuAction::FolderDelete { rel } => {
                let count = self
                    .index
                    .entries
                    .keys()
                    .filter(|k| k.starts_with(&format!("{rel}/")))
                    .count();
                self.confirm = Some(ConfirmState {
                    title: "删除文件夹？".into(),
                    body: format!(
                        "文件夹「{rel}」及其中 {count} 篇笔记将移入 Vault 的 .trash，可手动恢复。"
                    ),
                    confirm_label: "移入 .trash".into(),
                    action: ConfirmAction::DeleteFolder(rel),
                });
            }
            MenuAction::MoveTreeItems { target } => {
                let rows = self.visible_tree_rows();
                let sources = self.tree_sel.ordered(&rows);
                if !sources.is_empty() {
                    self.move_tree_items(&sources, &target);
                }
            }
            MenuAction::DeleteTreeSelection => {
                self.confirm_delete_tree_selection();
            }
            MenuAction::ReadingCopy => {
                if let Some(text) = self.reading_selected_text() {
                    if !text.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        self.status_msg = "已复制".into();
                    }
                }
            }
            MenuAction::ReadingSelectAll => self.reading_select_all(),
            MenuAction::EditorCut => {
                if let Some((ed, _)) = self.focused_editor() {
                    let text = ed.selected_text().to_string();
                    if !text.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        ed.insert_text("");
                    }
                }
                self.after_edit(cx);
            }
            MenuAction::EditorCopy => {
                if let Some((ed, _)) = self.focused_editor() {
                    let text = ed.selected_text().to_string();
                    if !text.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                }
            }
            MenuAction::EditorPaste => {
                if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.insert_text(&text);
                    }
                }
                self.after_edit(cx);
            }
            MenuAction::EditorSelectAll => {
                if let Some((ed, _)) = self.focused_editor() {
                    ed.select_all();
                }
            }
            MenuAction::EditorBold => {
                if let Some((ed, _)) = self.focused_editor() {
                    ed.wrap_selection("**");
                }
                self.after_edit(cx);
            }
            MenuAction::EditorItalic => {
                if let Some((ed, _)) = self.focused_editor() {
                    ed.wrap_selection("*");
                }
                self.after_edit(cx);
            }
            MenuAction::EditorInsertLink => {
                if let Some((ed, _)) = self.focused_editor() {
                    let sel = ed.selected_text().to_string();
                    if sel.is_empty() {
                        ed.insert_text("[[]]");
                        ed.anchor = ed.head.saturating_sub(2);
                        ed.head = ed.anchor;
                    } else {
                        ed.insert_text(&format!("[[{sel}]]"));
                    }
                }
                self.after_edit(cx);
            }
            MenuAction::TabListPick { leaf, idx } => {
                self.set_focus(leaf);
                if let Some(l) = self.layout.leaf_mut(leaf) {
                    l.active = idx;
                    l.graph = false;
                }
                self.persist_workspace();
            }
            MenuAction::MoreMode { leaf, mode } => {
                self.set_focus(leaf);
                self.set_mode(leaf, mode);
            }
            MenuAction::MoreSplit { leaf, dir } => {
                self.set_focus(leaf);
                self.split_focused(dir, None);
            }
            MenuAction::MoreCloseSplit { leaf } => {
                self.set_focus(leaf);
                self.close_focused_split();
            }
            MenuAction::MoreCloseTab { leaf } => {
                self.set_focus(leaf);
                let idx = self.layout.leaf(leaf).map(|l| l.active).unwrap_or(0);
                self.close_tab(leaf, idx);
            }
            MenuAction::MoreRename { leaf } => {
                let idx = self.layout.leaf(leaf).map(|l| l.active).unwrap_or(0);
                self.run_menu_action(MenuAction::TabRename { leaf, idx }, cx);
            }
            MenuAction::MoreSettings => {
                self.settings_open = true;
                self.editing_field = None;
            }
            MenuAction::PropSetType { key, ty } => {
                self.prop_types.insert(key.clone(), ty);
                self.save_prop_types();
                self.status_msg = format!("属性 {key} 类型设为{}", ty.label_cn());
            }
            MenuAction::AiInline { action } => {
                self.ai_inline(&action, cx);
            }
            MenuAction::PropDelete { rel, key } => match self.delete_property(&rel, &key) {
                Ok(()) => self.status_msg = format!("已删除属性 {key}"),
                Err(e) => self.status_msg = e,
            },
        }
        cx.notify();
    }

    fn run_confirm(&mut self, cx: &mut Context<Self>) {
        if let Some(confirm) = self.confirm.take() {
            match confirm.action {
                ConfirmAction::DeleteNote(rel) => self.delete_note(&rel),
                ConfirmAction::DeleteFolder(rel) => self.delete_folder(&rel),
                ConfirmAction::DeleteTreeItems(items) => self.delete_tree_items(items),
                ConfirmAction::DeleteAsset(rel) => self.delete_asset(&rel),
                ConfirmAction::Merge { source, target } => self.merge_notes(&source, &target),
                ConfirmAction::OpenExternalUrl(url) => {
                    // Re-validate at the point of use, not only when
                    // the confirmation was raised.
                    if !canvas::is_openable_link_url(&url) {
                        self.status_msg =
                            format!("链接卡 URL 不可打开（仅支持 http/https）：{url}");
                    } else {
                        match open_with_system_url(&url) {
                            Ok(()) => self.status_msg = format!("已在浏览器打开 {url}"),
                            Err(e) => self.status_msg = format!("打开链接失败：{e}"),
                        }
                    }
                }
            }
        }
        cx.notify();
    }

    /// Jump to find match `dir` (+1/-1) in the find leaf's editor.
    fn find_jump(&mut self, dir: i32) {
        let Some(find) = &self.find else { return };
        let (leaf, query, current) = (find.leaf, find.query.clone(), find.current);
        let Some(rel) = self
            .layout
            .leaf(leaf)
            .and_then(|l| l.active_tab().map(|s| s.to_string()))
        else {
            return;
        };
        let _ = query;
        self.ensure_editor(leaf, &rel);
        let matches = {
            let text = self
                .editors
                .get(&(leaf, rel.clone()))
                .map(|ed| ed.text.as_str())
                .unwrap_or_default();
            self.find_matches_cached(leaf, &rel, text)
                .unwrap_or_default()
        };
        if matches.is_empty() {
            return;
        }
        let next = (current as i32 + dir).rem_euclid(matches.len() as i32) as usize;
        if let Some(find) = &mut self.find {
            find.current = next;
        }
        let range = matches[next].range.clone();
        self.unfold_to_offset(&rel, range.start);
        if let Some(ed) = self.editors.get_mut(&(leaf, rel)) {
            ed.anchor = range.start;
            ed.head = range.end;
        }
        self.caret_follow.insert(leaf);
        self.reset_blink();
    }

    // ---- folding (L2) ---------------------------------------------------

    fn save_folds(&self) {
        let map: std::collections::BTreeMap<&String, Vec<usize>> = self
            .folds
            .iter()
            .filter(|(_, set)| !set.is_empty())
            .map(|(rel, set)| {
                let mut lines: Vec<usize> = set.iter().copied().collect();
                lines.sort_unstable();
                (rel, lines)
            })
            .collect();
        if let Ok(json) = serde_json::to_string_pretty(&map) {
            let _ = vaultfs::atomic_write(&self.index.root, ".obnote/folds.json", json.as_bytes());
        }
    }

    /// Toggle the fold at header `line` of `rel`. When folding hides
    /// the caret, the caret moves to the end of the header line.
    fn toggle_fold(&mut self, rel: &str, line: usize) {
        if self
            .reading_sel
            .as_ref()
            .map(|sel| sel.rel == rel)
            .unwrap_or(false)
        {
            self.reading_sel = None;
        }
        let set = self.folds.entry(rel.to_string()).or_default();
        let now_folded = if set.contains(&line) {
            set.remove(&line);
            false
        } else {
            set.insert(line);
            true
        };
        if now_folded {
            // Move any caret that just got hidden to the header end.
            let keys: Vec<(u64, String)> = self
                .editors
                .keys()
                .filter(|(_, r)| r == rel)
                .cloned()
                .collect();
            for key in keys {
                let folded = self.folds.get(rel).cloned().unwrap_or_default();
                let hidden = match self.editors.get(&key) {
                    Some(ed) => fold::hidden_lines(&ed.text, &folded),
                    None => continue,
                };
                if let Some(ed) = self.editors.get_mut(&key) {
                    let head_line = ed.text[..ed.head.min(ed.text.len())].matches('\n').count();
                    if hidden.contains(&head_line) {
                        let header_end = ed
                            .text
                            .split('\n')
                            .take(line + 1)
                            .map(|l| l.len() + 1)
                            .sum::<usize>()
                            .saturating_sub(1);
                        ed.set_caret(header_end, false);
                    }
                }
            }
        }
        self.save_folds();
    }

    /// Unfold whatever hides byte `offset` in `rel` (find jump /
    /// outline jump / search hit), so the target is visible.
    fn unfold_to_offset(&mut self, rel: &str, offset: usize) {
        let Some(set) = self.folds.get(rel).cloned() else {
            return;
        };
        if set.is_empty() {
            return;
        }
        let hiding = {
            let text = self
                .editors
                .iter()
                .find(|((_, r), _)| r == rel)
                .map(|(_, e)| e.text.as_str())
                .or_else(|| self.index.note(rel).and_then(|n| n.content.as_deref()))
                .unwrap_or_default();
            let line = text[..offset.min(text.len())].matches('\n').count();
            fold::folds_hiding(text, &set, line)
        };
        if !hiding.is_empty() {
            if let Some(set) = self.folds.get_mut(rel) {
                for h in hiding {
                    set.remove(&h);
                }
            }
            self.save_folds();
        }
    }

    // ---- find & replace (L2) --------------------------------------------

    /// Cached matches for the find bar / editor highlights.
    fn find_matches_cached(
        &self,
        leaf: u64,
        rel: &str,
        text: &str,
    ) -> Result<Vec<find_replace::Match>, String> {
        let Some(find) = &self.find else {
            return Ok(Vec::new());
        };
        if find.query.is_empty() {
            return Ok(Vec::new());
        }
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hasher::write(&mut hasher, text.as_bytes());
        std::hash::Hasher::write(&mut hasher, find.replacement.as_bytes());
        let hash = std::hash::Hasher::finish(&hasher);
        {
            let cache = self.find_cache.borrow();
            if let Some((l, r, q, cs, rx, h, result)) = &*cache {
                if *l == leaf
                    && r == rel
                    && q == &find.query
                    && *cs == find.case_sensitive
                    && *rx == find.use_regex
                    && *h == hash
                {
                    return result.clone();
                }
            }
        }
        let result = find_replace::find_all(text, &find.query, &find.replacement, find.options());
        *self.find_cache.borrow_mut() = Some((
            leaf,
            rel.to_string(),
            find.query.clone(),
            find.case_sensitive,
            find.use_regex,
            hash,
            result.clone(),
        ));
        result
    }

    /// Open the find bar (replace row when `replace`), focusing the
    /// find field, or the replace field when a query already exists.
    fn open_find(&mut self, leaf: u64, replace: bool) {
        match &mut self.find {
            Some(find) if find.leaf == leaf => {
                find.focused = true;
                if replace {
                    find.replace_open = true;
                    find.focus_replace = !find.query.is_empty();
                } else {
                    find.focus_replace = false;
                }
            }
            _ => {
                self.find = Some(FindState {
                    leaf,
                    query: String::new(),
                    current: 0,
                    focused: true,
                    replacement: String::new(),
                    replace_open: replace,
                    focus_replace: false,
                    case_sensitive: false,
                    use_regex: false,
                    message: None,
                });
            }
        }
        self.set_active_input(ActiveInput::Find);
    }

    /// Replace the current match and advance to the next one.
    fn replace_current(&mut self, cx: &mut Context<Self>) {
        let Some(find) = &self.find else { return };
        let (leaf, current) = (find.leaf, find.current);
        let Some(rel) = self
            .layout
            .leaf(leaf)
            .and_then(|l| l.active_tab().map(|s| s.to_string()))
        else {
            return;
        };
        if self.mode_of(leaf) == EditorMode::Reading {
            self.set_mode(leaf, EditorMode::LivePreview);
        }
        self.set_focus(leaf);
        self.ensure_editor(leaf, &rel);
        let matches = match {
            let text = self
                .editors
                .get(&(leaf, rel.clone()))
                .map(|e| e.text.as_str())
                .unwrap_or_default();
            self.find_matches_cached(leaf, &rel, text)
        } {
            Ok(m) => m,
            Err(e) => {
                if let Some(find) = &mut self.find {
                    find.message = Some(e);
                }
                return;
            }
        };
        if matches.is_empty() {
            if let Some(find) = &mut self.find {
                find.message = Some("无匹配，未替换".to_string());
            }
            return;
        }
        let idx = current.min(matches.len() - 1);
        let m = matches[idx].clone();
        self.unfold_to_offset(&rel, m.range.start);
        if let Some(ed) = self.editors.get_mut(&(leaf, rel.clone())) {
            ed.replace_range_undo(m.range, &m.replacement);
        }
        if let Some(find) = &mut self.find {
            // The next match slides into this index.
            find.current = idx;
            find.message = None;
        }
        self.after_edit(cx);
        self.find_jump(0);
    }

    /// Replace every match as one undo step.
    fn replace_all(&mut self, cx: &mut Context<Self>) {
        let Some(find) = &self.find else { return };
        let leaf = find.leaf;
        let Some(rel) = self
            .layout
            .leaf(leaf)
            .and_then(|l| l.active_tab().map(|s| s.to_string()))
        else {
            return;
        };
        if self.mode_of(leaf) == EditorMode::Reading {
            self.set_mode(leaf, EditorMode::LivePreview);
        }
        self.set_focus(leaf);
        self.ensure_editor(leaf, &rel);
        let matches = match {
            let text = self
                .editors
                .get(&(leaf, rel.clone()))
                .map(|e| e.text.as_str())
                .unwrap_or_default();
            self.find_matches_cached(leaf, &rel, text)
        } {
            Ok(m) => m,
            Err(e) => {
                if let Some(find) = &mut self.find {
                    find.message = Some(e);
                }
                return;
            }
        };
        if matches.is_empty() {
            if let Some(find) = &mut self.find {
                find.message = Some("无匹配，未替换".to_string());
            }
            return;
        }
        let pairs: Vec<(Range<usize>, String)> = matches
            .into_iter()
            .map(|m| (m.range, m.replacement))
            .collect();
        let count = self
            .editors
            .get_mut(&(leaf, rel.clone()))
            .map(|ed| ed.replace_all_undo(pairs))
            .unwrap_or(0);
        if let Some(find) = &mut self.find {
            find.current = 0;
            find.message = Some(format!("已替换 {count} 处（一次撤销可还原）"));
        }
        self.caret_follow.insert(leaf);
        self.after_edit(cx);
    }

    // ---- overlay scrollbar (L2) ------------------------------------------
    //
    // Thin translucent thumb on a 12px hover track at the right edge
    // of a scroll container. The caller wraps the container in a
    // `relative` div with `.group(group_name)`; the thumb shows on
    // group hover or while dragging. Drag the thumb to scroll, click
    // the track to page. Geometry lives in `scrollbar.rs`.

    fn render_scrollbar(
        &self,
        id: &str,
        group: &str,
        handle: &ScrollHandle,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let bounds = handle.bounds();
        let viewport_h = f32::from(bounds.size.height);
        let max_scroll = f32::from(handle.max_offset().y);
        let scroll_top = -f32::from(handle.offset().y);
        let content_h = viewport_h + max_scroll;
        let thumb = scrollbar::thumb_geometry(viewport_h, content_h, scroll_top, viewport_h)?;
        let t = self.theme();
        let dragging = self
            .scrollbar_drag
            .as_ref()
            .map(|d| d.id == id)
            .unwrap_or(false);
        let handle_down = handle.clone();
        let id_owned = id.to_string();
        Some(
            div()
                .id(SharedString::from(format!("scrollbar-{id}")))
                .absolute()
                .right(px(0.))
                .top(px(0.))
                .bottom(px(0.))
                .w(px(12.))
                .cursor(CursorStyle::Arrow)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let bounds = handle_down.bounds();
                        let viewport_h = f32::from(bounds.size.height);
                        let content_h = viewport_h + f32::from(handle_down.max_offset().y);
                        let scroll_top = -f32::from(handle_down.offset().y);
                        let click_y = f32::from(event.position.y) - f32::from(bounds.origin.y);
                        match scrollbar::page_scroll_top(
                            viewport_h, content_h, scroll_top, viewport_h, click_y,
                        ) {
                            Some(target) => {
                                handle_down.set_offset(point(px(0.), px(-target)));
                            }
                            None => {
                                if let Some(thumb) = scrollbar::thumb_geometry(
                                    viewport_h, content_h, scroll_top, viewport_h,
                                ) {
                                    this.scrollbar_drag = Some(ScrollbarDrag {
                                        id: id_owned.clone(),
                                        handle: handle_down.clone(),
                                        grab_dy: click_y - thumb.y,
                                    });
                                }
                            }
                        }
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .absolute()
                        .right(px(3.))
                        .top(px(thumb.y))
                        .w(px(6.))
                        .h(px(thumb.height))
                        .rounded_full()
                        .bg(rgb(t.text_faint).opacity(if dragging { 0.55 } else { 0.35 }))
                        .opacity(if dragging { 1. } else { 0. })
                        .group_hover(group.to_string(), |s| s.opacity(1.)),
                )
                .into_any_element(),
        )
    }

    /// Wrap a scroll container with its overlay scrollbar.
    fn scroll_wrap(
        &self,
        id: &str,
        handle: &ScrollHandle,
        el: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group = format!("{id}-scroll-group");
        div()
            .relative()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .group(group.clone())
            .child(el)
            .children(self.render_scrollbar(id, &group, handle, cx))
            .into_any_element()
    }

    /// Fold arrow for reading mode (hover reveals, folded stays).
    fn fold_arrow(
        &self,
        rel: &str,
        line: usize,
        folded: bool,
        left: f32,
        top: f32,
        group: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme();
        let rel = rel.to_string();
        div()
            .id(SharedString::from(format!("fold-arrow-reading-{line}")))
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(18.))
            .h(px(18.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .hover(|s| s.bg(c(t.bg_hover)))
            .opacity(if folded || self.demo_fold_arrows {
                1.
            } else {
                0.
            })
            .group_hover(group.to_string(), |s| s.opacity(1.))
            .child(icon(
                if folded {
                    "chevron-right"
                } else {
                    "chevron-down"
                },
                14.,
                c(t.text_faint),
            ))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.toggle_fold(&rel, line);
                    cx.notify();
                }),
            )
    }

    /// Root mouse-move hook for scrollbar dragging.
    fn scrollbar_drag_move(&mut self, y: f32) -> bool {
        let Some(drag) = &self.scrollbar_drag else {
            return false;
        };
        let bounds = drag.handle.bounds();
        let viewport_h = f32::from(bounds.size.height);
        let content_h = viewport_h + f32::from(drag.handle.max_offset().y);
        let thumb_y = y - f32::from(bounds.origin.y) - drag.grab_dy;
        let target = scrollbar::scroll_top_for_thumb_y(viewport_h, content_h, thumb_y, viewport_h);
        drag.handle.set_offset(point(px(0.), px(-target)));
        true
    }

    fn menu_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(menu) = &mut self.context_menu else {
            return;
        };
        match key {
            "escape" => {
                if menu.submenu.take().is_some() {
                    menu.sub_selected = None;
                } else {
                    self.context_menu = None;
                }
            }
            "down" | "up" => {
                let delta = if key == "down" { 1 } else { -1 };
                if let Some(sub) = menu.submenu {
                    if let Some(parent) = menu.items.get(sub) {
                        menu.sub_selected =
                            menu::move_selection(&parent.submenu, menu.sub_selected, delta);
                    }
                } else {
                    menu.selected = menu::move_selection(&menu.items, menu.selected, delta);
                }
            }
            "right" => {
                if let Some(sel) = menu.selected {
                    if menu
                        .items
                        .get(sel)
                        .map(|i| !i.submenu.is_empty())
                        .unwrap_or(false)
                    {
                        menu.submenu = Some(sel);
                        menu.sub_selected = menu::move_selection(&menu.items[sel].submenu, None, 1);
                    }
                }
            }
            "left" => {
                menu.submenu = None;
                menu.sub_selected = None;
            }
            "enter" => {
                let item_id = if let Some(sub) = menu.submenu {
                    menu.sub_selected
                        .and_then(|i| menu.items.get(sub).and_then(|p| p.submenu.get(i)))
                        .filter(|i| i.is_actionable())
                        .map(|i| i.id.clone())
                } else {
                    menu.selected
                        .and_then(|i| menu.items.get(i))
                        .filter(|i| i.is_actionable())
                        .map(|i| i.id.clone())
                };
                // Enter on a submenu parent opens it.
                if item_id.is_none() {
                    if let Some(sel) = menu.selected {
                        if menu
                            .items
                            .get(sel)
                            .map(|i| !i.submenu.is_empty())
                            .unwrap_or(false)
                        {
                            menu.submenu = Some(sel);
                            cx.notify();
                            return;
                        }
                    }
                }
                let action = item_id.and_then(|id| {
                    self.context_menu
                        .as_ref()
                        .and_then(|m| m.actions.get(&id).cloned())
                });
                self.context_menu = None;
                if let Some(action) = action {
                    self.run_menu_action(action, cx);
                    return;
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// Where would a tab dropped at (x, y) land? Tab bars win
    /// (reorder / move across leaves); leaf edges mean split-open.
    fn compute_tab_drop(&self, x: f32, y: f32) -> Option<TabDrop> {
        for (leaf_id, (bx, by, bw, tab_w)) in self.tab_bar_rects.borrow().iter() {
            if x >= *bx && x <= bx + bw && y >= *by && y <= by + 32. {
                let n = self
                    .layout
                    .leaf(*leaf_id)
                    .map(|l| l.tabs.len())
                    .unwrap_or(0);
                let rel_x = x - bx - 6.;
                let insert = ((rel_x / (tab_w + 2.)).round() as i32).clamp(0, n as i32) as usize;
                return Some(TabDrop::Reorder {
                    leaf: *leaf_id,
                    insert,
                });
            }
        }
        for (leaf_id, (lx, ly, lw, lh)) in self.leaf_rects.borrow().iter() {
            if x >= *lx && x <= lx + lw && y >= *ly && y <= ly + lh {
                let fx = (x - lx) / lw.max(1.);
                let fy = (y - ly) / lh.max(1.);
                // Nearest edge within the outer quarter splits.
                let edges = [
                    (fx, SplitDir::Vertical, true),
                    (1. - fx, SplitDir::Vertical, false),
                    (fy, SplitDir::Horizontal, true),
                    (1. - fy, SplitDir::Horizontal, false),
                ];
                let (dist, dir, before) = edges
                    .into_iter()
                    .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
                    .unwrap();
                if dist < 0.25 {
                    return Some(TabDrop::Split {
                        leaf: *leaf_id,
                        dir,
                        before,
                    });
                }
                // Centre of a leaf: move the tab into it (append).
                let n = self
                    .layout
                    .leaf(*leaf_id)
                    .map(|l| l.tabs.len())
                    .unwrap_or(0);
                return Some(TabDrop::Reorder {
                    leaf: *leaf_id,
                    insert: n,
                });
            }
        }
        None
    }

    fn on_tab_drag_move(&mut self, x: f32, y: f32) -> bool {
        let Some(drag) = &mut self.tab_drag else {
            return false;
        };
        drag.x = x;
        drag.y = y;
        if !drag.active && ((x - drag.start_x).abs() > 5. || (y - drag.start_y).abs() > 5.) {
            drag.active = true;
        }
        if drag.active {
            let target = self.compute_tab_drop(x, y);
            if let Some(drag) = &mut self.tab_drag {
                drag.target = target;
            }
            return true;
        }
        false
    }

    fn on_tab_drag_end(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.tab_drag.take() else {
            return;
        };
        if !drag.active {
            return;
        }
        self.suppress_tab_click = true;
        let Some(target) = drag.target else {
            cx.notify();
            return;
        };
        match target {
            TabDrop::Reorder {
                leaf: target_leaf,
                insert,
            } => {
                if target_leaf == drag.leaf {
                    let to = if insert > drag.idx {
                        insert - 1
                    } else {
                        insert
                    };
                    if let Some(l) = self.layout.leaf_mut(drag.leaf) {
                        l.move_tab(drag.idx, to.min(l.tabs.len().saturating_sub(1)));
                    }
                } else {
                    // Move across leaves (mode travels with the tab).
                    let drag_mode = self
                        .layout
                        .leaf(drag.leaf)
                        .and_then(|l| l.tab_mode(&drag.rel));
                    if let Some(l) = self.layout.leaf_mut(drag.leaf) {
                        l.tabs.retain(|t| t != &drag.rel);
                        l.modes.remove(&drag.rel);
                        if l.active >= l.tabs.len() {
                            l.active = l.tabs.len().saturating_sub(1);
                        }
                    }
                    if let Some(ed) = self.editors.remove(&(drag.leaf, drag.rel.clone())) {
                        self.editors.insert((target_leaf, drag.rel.clone()), ed);
                    }
                    if let Some(l) = self.layout.leaf_mut(target_leaf) {
                        let at = insert.min(l.tabs.len());
                        if !l.tabs.contains(&drag.rel) {
                            l.tabs.insert(at, drag.rel.clone());
                        }
                        if let Some(m) = drag_mode {
                            l.modes.insert(drag.rel.clone(), m);
                        }
                        l.active = l.tabs.iter().position(|t| t == &drag.rel).unwrap_or(0);
                        l.graph = false;
                    }
                    self.focused_leaf = target_leaf;
                    self.after_tabs_changed(drag.leaf);
                }
            }
            TabDrop::Split {
                leaf: target_leaf,
                dir,
                before,
            } => {
                let same_leaf = target_leaf == drag.leaf;
                let lone = self
                    .layout
                    .leaf(drag.leaf)
                    .map(|l| l.tabs.len() <= 1)
                    .unwrap_or(true);
                let mut next = self.next_id;
                if let Some(new_leaf) = self.layout.split_leaf_side(
                    target_leaf,
                    dir,
                    Some(drag.rel.clone()),
                    before,
                    &mut next,
                ) {
                    self.next_id = next;
                    if !(same_leaf && lone) {
                        if let Some(l) = self.layout.leaf_mut(drag.leaf) {
                            l.tabs.retain(|t| t != &drag.rel);
                            if l.active >= l.tabs.len() {
                                l.active = l.tabs.len().saturating_sub(1);
                            }
                        }
                        if let Some(ed) = self.editors.remove(&(drag.leaf, drag.rel.clone())) {
                            self.editors.insert((new_leaf, drag.rel.clone()), ed);
                        }
                        self.after_tabs_changed(drag.leaf);
                    }
                    let mode = self
                        .layout
                        .leaf(drag.leaf)
                        .and_then(|l| l.tab_mode(&drag.rel))
                        .unwrap_or_else(|| tab_mode_of(self.mode_of(drag.leaf)));
                    if let Some(l) = self.layout.leaf_mut(new_leaf) {
                        l.set_active_mode(mode);
                    }
                    self.focused_leaf = new_leaf;
                }
            }
        }
        self.persist_workspace();
        cx.notify();
    }

    /// Mouse-down on a tree row: arm a potential drag. Sources are
    /// the whole selection when the row is part of it, else just
    /// the row (selection itself changes on click, not press).
    fn tree_drag_start(&mut self, rel: &str, x: f32, y: f32) {
        self.suppress_tree_click = false;
        if self
            .tree_rename
            .as_ref()
            .map(|r| r.rel == rel)
            .unwrap_or(false)
        {
            self.tree_drag = None;
            return;
        }
        let sources = if self.tree_sel.is_selected(rel) && self.tree_sel.len() > 1 {
            let rows = self.visible_tree_rows();
            self.tree_sel.ordered(&rows)
        } else {
            vec![rel.to_string()]
        };
        self.tree_drag = Some(TreeDrag {
            sources,
            start_x: x,
            start_y: y,
            x,
            y,
            active: false,
            target: None,
            hover_pos: None,
        });
    }

    /// Pointer over a row (folder itself, or a file's parent):
    /// claim the drop target. Returns true when the target changed.
    fn tree_drag_hover(&mut self, target: String, x: f32, y: f32) -> bool {
        let Some(drag) = &mut self.tree_drag else {
            return false;
        };
        if !drag.active {
            return false;
        }
        drag.hover_pos = Some((x, y));
        if drag.target.as_deref() != Some(target.as_str()) {
            drag.target = Some(target);
            return true;
        }
        false
    }

    /// Pointer over blank tree area: drop target is the vault root,
    /// unless a row already claimed this exact move event.
    fn tree_drag_hover_root(&mut self, x: f32, y: f32) -> bool {
        let Some(drag) = &mut self.tree_drag else {
            return false;
        };
        if !drag.active || drag.hover_pos == Some((x, y)) {
            return false;
        }
        if drag.target.as_deref() != Some("") {
            drag.target = Some(String::new());
            return true;
        }
        false
    }

    /// Root mouse-move: activate the drag past a threshold, track
    /// the ghost, and clear the target outside the left dock.
    fn tree_drag_move(&mut self, x: f32, y: f32, dock: (f32, f32)) -> bool {
        let Some(drag) = &mut self.tree_drag else {
            return false;
        };
        drag.x = x;
        drag.y = y;
        if !drag.active && ((x - drag.start_x).abs() > 5. || (y - drag.start_y).abs() > 5.) {
            drag.active = true;
        }
        if !drag.active {
            return false;
        }
        if x < dock.0 || x > dock.1 || y < 64. {
            // Outside the left dock / above the tree (topbar+tools).
            drag.target = None;
        }
        true
    }

    fn tree_drag_end(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.tree_drag.take() else {
            return;
        };
        if !drag.active {
            return;
        }
        // The release click must not also open/toggle the source row.
        self.suppress_tree_click = true;
        if let Some(target) = drag.target {
            self.move_tree_items(&drag.sources, &target);
        }
        cx.notify();
    }

    fn render_tree_drag_ghost(&self) -> Option<AnyElement> {
        let drag = self.tree_drag.as_ref()?;
        if !drag.active {
            return None;
        }
        let t = self.theme();
        let label = if drag.sources.len() > 1 {
            format!("移动 {} 项", drag.sources.len())
        } else {
            tree_select::base_name(&drag.sources[0]).to_string()
        };
        let (hint, hint_color) = match &drag.target {
            None => ("拖到文件夹上移动".to_string(), t.text_faint),
            Some(target) => {
                if tree_select::plan_move(&drag.sources, target).is_ok() {
                    (
                        if target.is_empty() {
                            "→ Vault 根目录".to_string()
                        } else {
                            format!("→ {target}")
                        },
                        t.accent,
                    )
                } else {
                    ("不能移动到此处".to_string(), 0xe5534b)
                }
            }
        };
        Some(
            div()
                .absolute()
                .left(px(drag.x + 14.))
                .top(px(drag.y + 14.))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(8.))
                .bg(c(t.modal_bg))
                .border_1()
                .border_color(c(t.modal_border))
                .shadow_lg()
                .opacity(0.95)
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(div().text_size(px(13.)).text_color(c(t.text)).child(label))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(c(hint_color))
                        .child(hint),
                )
                .into_any_element(),
        )
    }

    fn render_tab_drag_ghost(&self) -> Option<AnyElement> {
        let drag = self.tab_drag.as_ref()?;
        if !drag.active {
            return None;
        }
        let t = self.theme();
        let mut root = div().absolute().inset_0();
        // Split drop zone highlight.
        if let Some(TabDrop::Split { leaf, dir, before }) = drag.target {
            if let Some((lx, ly, lw, lh)) = self.leaf_rects.borrow().get(&leaf).copied() {
                let (zx, zy, zw, zh) = match (dir, before) {
                    (SplitDir::Vertical, true) => (lx, ly, lw / 2., lh),
                    (SplitDir::Vertical, false) => (lx + lw / 2., ly, lw / 2., lh),
                    (SplitDir::Horizontal, true) => (lx, ly, lw, lh / 2.),
                    (SplitDir::Horizontal, false) => (lx, ly + lh / 2., lw, lh / 2.),
                };
                root = root.child(
                    div()
                        .absolute()
                        .left(px(zx))
                        .top(px(zy))
                        .w(px(zw))
                        .h(px(zh))
                        .bg(rgb(t.accent_deep).opacity(0.16))
                        .border_1()
                        .border_color(c(t.accent)),
                );
            }
        }
        Some(
            root.child(
                div()
                    .absolute()
                    .left(px(drag.x - 40.))
                    .top(px(drag.y - 14.))
                    .w(px(120.))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .px(px(9.))
                    .rounded(px(7.))
                    .bg(c(t.bg_primary))
                    .border_1()
                    .border_color(c(t.border))
                    .shadow_lg()
                    .opacity(0.92)
                    .child(icon("file", 14., c(t.accent)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(12.))
                            .text_color(c(t.text))
                            .child(drag.title.clone()),
                    ),
            )
            .into_any_element(),
        )
    }

    fn render_find_bar(&self, leaf_id: u64, cx: &mut Context<Self>) -> Option<AnyElement> {
        let find = self.find.as_ref()?;
        if find.leaf != leaf_id {
            return None;
        }
        let t = self.theme();
        let rel = self
            .layout
            .leaf(leaf_id)
            .and_then(|l| l.active_tab().map(|s| s.to_string()))?;
        let (total, error) = match {
            let text = self
                .editors
                .get(&(leaf_id, rel.clone()))
                .map(|e| e.text.as_str())
                .or_else(|| self.index.note(&rel).and_then(|e| e.content.as_deref()))
                .unwrap_or_default();
            self.find_matches_cached(leaf_id, &rel, text)
        } {
            Ok(m) => (m.len(), None),
            Err(e) => (0, Some(e)),
        };
        let label = if let Some(err) = &error {
            err.clone()
        } else if let Some(msg) = &find.message {
            msg.clone()
        } else if find.query.is_empty() {
            String::new()
        } else if total == 0 {
            "无结果".to_string()
        } else {
            format!("{} / {}", find.current.min(total - 1) + 1, total)
        };
        let label_color = if error.is_some() {
            0xe5534b
        } else {
            t.text_muted
        };
        let find_focused = find.focused;
        let focus_replace = find.replace_open && find.focus_replace;
        let (query, replacement) = (find.query.clone(), find.replacement.clone());
        let (case_sensitive, use_regex, replace_open) =
            (find.case_sensitive, find.use_regex, find.replace_open);

        // One text field (find or replace) with its own focus ring;
        // clicking focuses that field, Tab switches between them.
        let field = |id: &'static str,
                     value: &str,
                     placeholder: &'static str,
                     active: bool,
                     to_replace: bool,
                     cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex_1()
                .min_w(px(0.))
                .px(px(8.))
                .py(px(4.))
                .rounded(px(6.))
                .bg(c(t.bg_primary))
                .border_1()
                .border_color(c(if active { t.accent } else { t.border }))
                .cursor(CursorStyle::IBeam)
                .text_size(px(13.))
                .text_color(c(if value.is_empty() {
                    t.text_faint
                } else {
                    t.text
                }))
                .child(if value.is_empty() {
                    placeholder.to_string()
                } else if active {
                    format!("{value}\u{258f}")
                } else {
                    value.to_string()
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.set_active_input(ActiveInput::Find);
                        if let Some(find) = &mut this.find {
                            find.focused = true;
                            if to_replace {
                                find.replace_open = true;
                            }
                            find.focus_replace = to_replace;
                        }
                        cx.notify();
                    }),
                )
        };
        // Small toggle pill (Aa / .*), accent when on.
        let toggle = |id: &'static str,
                      label: &'static str,
                      on: bool,
                      tip: &'static str,
                      cx: &mut Context<Self>,
                      f: fn(&mut FindState)| {
            with_tooltip(
                div()
                    .id(id)
                    .flex_none()
                    .px(px(7.))
                    .py(px(3.))
                    .rounded(px(5.))
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(on, |d| d.bg(rgb(t.accent).opacity(0.22)))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .text_color(c(if on { t.accent } else { t.text_muted }))
                    .child(label),
                &t,
                tip.to_string(),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(find) = &mut this.find {
                    f(find);
                    find.current = 0;
                    find.message = None;
                }
                this.find_jump(0);
                cx.notify();
            }))
        };
        let text_button = |id: &'static str,
                           label: &'static str,
                           tip: &'static str,
                           cx: &mut Context<Self>,
                           f: fn(&mut Self, &mut Context<Self>)| {
            with_tooltip(
                div()
                    .id(id)
                    .flex_none()
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(c(t.border))
                    .bg(c(t.bg_primary))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .text_size(px(12.))
                    .text_color(c(t.text))
                    .child(label),
                &t,
                tip.to_string(),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                f(this, cx);
                cx.notify();
            }))
        };

        let mut bar = div()
            .id(SharedString::from(format!("find-bar-{leaf_id}")))
            .flex()
            .flex_col()
            .gap(px(6.))
            .px(px(12.))
            .py(px(6.))
            .flex_none()
            .bg(c(t.bg_secondary))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.set_active_input(ActiveInput::Find);
                    if let Some(find) = &mut this.find {
                        find.focused = true;
                    }
                    cx.notify();
                }),
            )
            .border_b_1()
            .border_color(c(t.border))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon("search", 14., c(t.text_faint)))
                    .child(field(
                        "find-query",
                        &query,
                        "在笔记中查找…",
                        find_focused && !focus_replace,
                        false,
                        cx,
                    ))
                    .child(toggle(
                        "find-case",
                        "Aa",
                        case_sensitive,
                        "区分大小写",
                        cx,
                        |f| f.case_sensitive = !f.case_sensitive,
                    ))
                    .child(toggle(
                        "find-regex",
                        ".*",
                        use_regex,
                        "正则表达式（替换可用 $1 引用分组）",
                        cx,
                        |f| f.use_regex = !f.use_regex,
                    ))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(c(label_color))
                            .child(label),
                    )
                    .child(
                        icon_button(
                            &t,
                            "find-prev",
                            "chevron-up",
                            false,
                            "上一个匹配 (Shift+Enter)",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.find_jump(-1);
                            cx.notify();
                        })),
                    )
                    .child(
                        icon_button(&t, "find-next", "chevron-down", false, "下一个匹配 (Enter)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.find_jump(1);
                                cx.notify();
                            })),
                    )
                    .child(
                        icon_button(
                            &t,
                            "find-replace-toggle",
                            "replace",
                            replace_open,
                            &format!("替换{}", self.hotkey_suffix("replace")),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(find) = &mut this.find {
                                find.replace_open = !find.replace_open;
                                find.focus_replace = find.replace_open;
                                find.focused = true;
                            }
                            this.set_active_input(ActiveInput::Find);
                            cx.notify();
                        })),
                    )
                    .child(
                        icon_button(&t, "find-close", "x", false, "关闭查找 (Esc)").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.find = None;
                                this.clear_active_input();
                                cx.notify();
                            }),
                        ),
                    ),
            );
        if replace_open {
            bar = bar.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon("replace", 14., c(t.text_faint)))
                    .child(field(
                        "find-replacement",
                        &replacement,
                        "替换为…（Enter 替换当前）",
                        find_focused && focus_replace,
                        true,
                        cx,
                    ))
                    .child(text_button(
                        "replace-one",
                        "替换",
                        "替换当前匹配并跳到下一个 (Enter)",
                        cx,
                        |this, cx| this.replace_current(cx),
                    ))
                    .child(text_button(
                        "replace-all",
                        "全部替换",
                        "替换全部匹配（一次撤销可还原）",
                        cx,
                        |this, cx| this.replace_all(cx),
                    )),
            );
        }
        Some(bar.into_any_element())
    }

    /// (title, hint, shortcut label, pick); shortcut is the
    /// command's current binding, right-aligned muted in the list.
    fn palette_items(&self) -> Vec<(String, String, String, PalettePick)> {
        let q = self.palette_query.trim().to_lowercase();
        match self.palette_mode {
            PaletteMode::Commands => {
                let ctx = self.when_context();
                let mut scored: Vec<(i32, String, String, String, PalettePick)> = self
                    .registry
                    .commands
                    .iter()
                    .filter(|c| self.when_visible(c.when.as_deref(), &ctx))
                    .filter_map(|c| {
                        fuzzy_score(&q, &c.title).map(|score| {
                            (
                                score,
                                c.title.clone(),
                                c.hint.clone(),
                                match &c.action {
                                    CommandAction::PluginCommand {
                                        plugin_id,
                                        command_id,
                                    } => self
                                        .hotkey_label(&format!("plugin:{plugin_id}:{command_id}")),
                                    action => hotkey_id_for_action(action)
                                        .map(|id| self.hotkey_label(id))
                                        .unwrap_or_default(),
                                },
                                PalettePick::Action(c.action.clone()),
                            )
                        })
                    })
                    .collect();
                // Plugin snippets are insertable from the palette
                // too (trigger shown as the shortcut column).
                for snippet in self.visible_snippets(&ctx) {
                    let title = format!("插入片段：{}", snippet.name);
                    if let Some(score) =
                        fuzzy_score(&q, &title).or_else(|| fuzzy_score(&q, &snippet.trigger))
                    {
                        scored.push((
                            score,
                            title,
                            snippet.plugin_name.clone(),
                            snippet.trigger.clone(),
                            PalettePick::Snippet(snippet),
                        ));
                    }
                }
                if !q.is_empty() {
                    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
                }
                scored
                    .into_iter()
                    .map(|(_, title, hint, shortcut, pick)| (title, hint, shortcut, pick))
                    .collect()
            }
            PaletteMode::Rename => Vec::new(),
            PaletteMode::Merge => self
                .index
                .entries
                .values()
                .filter(|n| Some(&n.rel_path) != self.merge_source.as_ref())
                .filter(|n| q.is_empty() || n.title.to_lowercase().contains(&q))
                .map(|n| {
                    (
                        n.title.clone(),
                        format!("合并到 {}", n.rel_path),
                        String::new(),
                        PalettePick::MergeTarget(n.rel_path.clone()),
                    )
                })
                .collect(),
            PaletteMode::Templates => {
                let mut scored: Vec<(i32, String, String, String, PalettePick)> =
                    templates::list_templates(&self.index.root, &self.settings.template_folder)
                        .into_iter()
                        .filter_map(|tpl| {
                            fuzzy_score(&q, &tpl.name).map(|score| {
                                (
                                    score,
                                    tpl.name.clone(),
                                    tpl.rel.clone(),
                                    String::new(),
                                    PalettePick::Template(tpl.rel),
                                )
                            })
                        })
                        .collect();
                if !q.is_empty() {
                    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
                }
                scored
                    .into_iter()
                    .map(|(_, title, hint, shortcut, pick)| (title, hint, shortcut, pick))
                    .collect()
            }
            PaletteMode::Notes => {
                // Fuzzy match over title / aliases / path; empty
                // query lists recently opened notes first, then the
                // rest by modification time (Obsidian quick switcher).
                let recent_rank = |rel: &str| {
                    self.recent_notes
                        .iter()
                        .position(|r| r == rel)
                        .map(|i| i as i32)
                };
                let mut scored: Vec<(i32, i64, String, String, PalettePick)> = Vec::new();
                for note in self.index.entries.values() {
                    let alias_hit = note.aliases.iter().filter_map(|a| fuzzy_score(&q, a)).max();
                    let score = [
                        fuzzy_score(&q, &note.title),
                        alias_hit,
                        fuzzy_score(&q, &note.rel_path).map(|v| v - 20),
                    ]
                    .into_iter()
                    .flatten()
                    .max();
                    let Some(mut score) = score else { continue };
                    if q.is_empty() {
                        score = match recent_rank(&note.rel_path) {
                            Some(rank) => 10_000 - rank * 10,
                            None => 0,
                        };
                    } else if recent_rank(&note.rel_path).is_some() {
                        score += 5;
                    }
                    let mtime = note
                        .mtime
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs() as i64)
                        .unwrap_or(0);
                    let hint = if !note.aliases.is_empty() {
                        format!("{} · 别名 {}", note.rel_path, note.aliases.join("、"))
                    } else {
                        note.rel_path.clone()
                    };
                    scored.push((
                        score,
                        mtime,
                        note.title.clone(),
                        hint,
                        PalettePick::Note(note.rel_path.clone()),
                    ));
                }
                for rel in self.index.canvases.iter().chain(self.index.bases.iter()) {
                    let title = index::title_of(rel);
                    let score = [
                        fuzzy_score(&q, &title),
                        fuzzy_score(&q, rel).map(|v| v - 20),
                    ]
                    .into_iter()
                    .flatten()
                    .max();
                    let Some(score) = score else { continue };
                    let score = if q.is_empty() {
                        match recent_rank(rel) {
                            Some(rank) => 10_000 - rank * 10,
                            None => 0,
                        }
                    } else {
                        score
                    };
                    scored.push((score, 0, title, rel.clone(), PalettePick::Note(rel.clone())));
                }
                scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
                let mut items: Vec<(String, String, String, PalettePick)> = scored
                    .into_iter()
                    .take(100)
                    .map(|(_, _, title, hint, pick)| (title, hint, String::new(), pick))
                    .collect();
                // No exact title match: offer creating the note.
                let query_title = self.palette_query.trim();
                if !query_title.is_empty()
                    && !self
                        .index
                        .entries
                        .values()
                        .any(|n| n.title.eq_ignore_ascii_case(query_title))
                {
                    items.push((
                        format!("创建新笔记「{query_title}」"),
                        "Enter 创建并打开".to_string(),
                        String::new(),
                        PalettePick::CreateNote(query_title.to_string()),
                    ));
                }
                items
            }
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        // Platform modifier: Cmd on macOS, Ctrl elsewhere (Obsidian).
        // The other modifier must not trigger app shortcuts.
        let secondary = if cfg!(target_os = "macos") {
            ks.modifiers.platform
        } else {
            ks.modifiers.control
        };
        let shift = ks.modifiers.shift;
        let alt = ks.modifiers.alt;
        let modal_open = self.settings_open
            || self.confirm.is_some()
            || self.approval_pending.is_some()
            || self.market.open
            || self.market.pending.is_some()
            || self.csv.is_some();

        // VirtualList paging keys: route to the plugin list the
        // user last clicked into, but only while a plugin surface
        // is focused and no input/overlay owns the keyboard —
        // editor PageUp/PageDown is never stolen.
        if matches!(ks.key.as_str(), "pageup" | "pagedown" | "home" | "end")
            && !secondary
            && !alt
            && !modal_open
            && !self.palette_open
            && !self.plugin_input.is_focused()
            && !self.ai.input_focused
            && self.find.is_none()
            && self.context_menu.is_none()
            && self.plugin_popover.is_none()
        {
            let plugin_focused = self.plugin_sidebar.is_some()
                || self
                    .layout
                    .leaf(self.focused_leaf)
                    .and_then(|leaf| leaf.active_tab())
                    .map(|tab| parse_plugin_tab(tab).is_some())
                    .unwrap_or(false);
            if plugin_focused && schema_virtual::handle_key(&ks.key) {
                cx.notify();
                return;
            }
        }

        // Hotkey recording (settings → 快捷键): the next combination
        // becomes the binding; Esc cancels, plain Backspace/Delete
        // unbinds, modifier-only presses keep waiting.
        if self.settings_open && self.hotkey_recording.is_some() {
            let id = self.hotkey_recording.clone().unwrap();
            if ks.key == "escape" {
                self.hotkey_recording = None;
            } else if (ks.key == "backspace" || ks.key == "delete") && !secondary && !alt {
                self.hotkey_recording = None;
                self.apply_hotkey(&id, None);
            } else if let Some(binding) = hotkeys::record(&ks.key, secondary, shift, alt) {
                self.hotkey_recording = None;
                self.hotkey_error = None;
                match self.hotkeys.conflict(&id, &binding) {
                    Some(hotkeys::Conflict::Fixed(label)) => {
                        self.hotkey_error = Some(format!(
                            "{} 是固定快捷键（{label}），不能绑定。",
                            binding.display(cfg!(target_os = "macos"))
                        ));
                    }
                    Some(hotkeys::Conflict::Command(other)) => {
                        self.hotkey_conflict = Some((
                            id,
                            binding,
                            self.hotkeys
                                .title_of(&other)
                                .unwrap_or_else(|| other.clone()),
                        ));
                    }
                    None => self.apply_hotkey(&id, Some(binding)),
                }
            }
            cx.notify();
            return;
        }

        // Global shortcuts: rebindable commands routed through the
        // user's hotkey table (hotkeys.rs). Suppressed under
        // modals/menus except the palette/settings toggles, which
        // close their own overlay. A schema input / date-picker
        // popover owns the keyboard outright (typing must never
        // fire a command hotkey).
        if self.context_menu.is_none()
            && self.plugin_popover.is_none()
            && !self.plugin_input.is_focused()
        {
            // when-scoped plugin keybindings may share a key:
            // dispatch the first candidate whose context matches.
            let when_ctx = self.when_context();
            let routed = self
                .hotkeys
                .route_all(&ks.key, secondary, shift, alt)
                .into_iter()
                .find(|id| {
                    self.hotkeys
                        .when_of(id)
                        .map(|w| when::visible(Some(w), &when_ctx))
                        .unwrap_or(true)
                });
            if let Some(action) = routed {
                let allowed = match action.as_str() {
                    "palette" | "quick-switcher" | "settings" => {
                        !self.welcome
                            && self.confirm.is_none()
                            && self.approval_pending.is_none()
                            && self.market.pending.is_none()
                            && self.csv.is_none()
                    }
                    _ => !modal_open && !self.palette_open && !self.welcome,
                };
                if allowed {
                    match action.as_str() {
                        "palette" => {
                            if self.palette_open && self.palette_mode == PaletteMode::Commands {
                                self.close_palette();
                            } else if !self.settings_open {
                                self.open_palette(PaletteMode::Commands);
                            }
                        }
                        "quick-switcher" => {
                            if self.palette_open && self.palette_mode == PaletteMode::Notes {
                                self.close_palette();
                            } else if !self.settings_open {
                                self.open_palette(PaletteMode::Notes);
                            }
                        }
                        "settings" => {
                            self.settings_open = !self.settings_open;
                            self.editing_field = None;
                            self.hotkey_recording = None;
                            if !self.settings_open {
                                self.persist_settings();
                            }
                        }
                        "toggle-left" => {
                            self.left_visible = !self.left_visible;
                            self.persist_workspace();
                        }
                        "toggle-right" => {
                            self.right_visible = !self.right_visible;
                            self.persist_workspace();
                        }
                        "ai-sidebar" => self.open_ai_sidebar(None),
                        "split-right" => self.split_focused(SplitDir::Vertical, None),
                        "split-down" => self.split_focused(SplitDir::Horizontal, None),
                        "close-split" => self.close_focused_split(),
                        "new-note" => {
                            self.run_action(CommandAction::NewNote, cx);
                            return;
                        }
                        "new-tab" => self.new_empty_tab(),
                        "close-tab" => self.close_active_tab(),
                        "cycle-tab" => self.cycle_tab(1),
                        "cycle-tab-back" => self.cycle_tab(-1),
                        "graph" => {
                            self.run_action(CommandAction::OpenGraph, cx);
                            return;
                        }
                        "local-graph" => {
                            self.run_action(CommandAction::OpenLocalGraph, cx);
                            return;
                        }
                        "new-canvas" => {
                            self.run_action(CommandAction::NewCanvas, cx);
                            return;
                        }
                        "toggle-edit" => self.toggle_edit(),
                        "find" => {
                            let leaf = self.focused_leaf;
                            self.run_menu_action(MenuAction::TabFind { leaf }, cx);
                            return;
                        }
                        "replace" => {
                            let leaf = self.focused_leaf;
                            self.set_focus(leaf);
                            if self.mode_of(leaf) == EditorMode::Reading {
                                self.set_mode(leaf, EditorMode::LivePreview);
                            }
                            self.open_find(leaf, true);
                            cx.notify();
                            return;
                        }
                        "global-search" => {
                            self.left_visible = true;
                            self.left_view = LeftView::Search;
                            self.search_index = 0;
                            self.set_active_input(ActiveInput::Search);
                            self.persist_workspace();
                        }
                        "history-back" => {
                            let leaf = self.focused_leaf;
                            self.navigate_history(leaf, true);
                        }
                        "history-forward" => {
                            let leaf = self.focused_leaf;
                            self.navigate_history(leaf, false);
                        }
                        "insert-template" => {
                            self.run_action(CommandAction::InsertTemplate, cx);
                            return;
                        }
                        "insert-link" => {
                            if self.mode_of(self.focused_leaf) == EditorMode::Reading {
                                self.set_mode(self.focused_leaf, EditorMode::LivePreview);
                            }
                            self.run_menu_action(MenuAction::EditorInsertLink, cx);
                            return;
                        }
                        other => {
                            // Plugin command hotkey:
                            // plugin:<plugin-id>:<command-id>[#n]
                            if let Some(rest) = other.strip_prefix("plugin:") {
                                let rest = rest.split('#').next().unwrap_or(rest);
                                if let Some((pid, cmd)) = rest.rsplit_once(':') {
                                    let (pid, cmd) = (pid.to_string(), cmd.to_string());
                                    self.run_plugin_command(&pid, &cmd, cx);
                                    return;
                                }
                            }
                        }
                    }
                    cx.notify();
                    return;
                }
            }
        }
        if ks.key == "escape" && self.tree_drag.as_ref().map(|d| d.active).unwrap_or(false) {
            self.tree_drag = None;
            self.suppress_tree_click = true;
            cx.notify();
            return;
        }
        if self.context_menu.is_some() {
            self.menu_key(ks.key.as_str(), cx);
            return;
        }
        if self.plugin_popover.is_some() {
            // Date-picker keyboard: arrows move the day cursor,
            // PageUp/PageDown shift month, Enter picks, Esc and
            // click-outside close.
            match ks.key.as_str() {
                "escape" => self.plugin_popover = None,
                "left" => {
                    if let Some(pop) = &mut self.plugin_popover {
                        pop.state.move_focus(-1);
                    }
                }
                "right" => {
                    if let Some(pop) = &mut self.plugin_popover {
                        pop.state.move_focus(1);
                    }
                }
                "up" => {
                    if let Some(pop) = &mut self.plugin_popover {
                        pop.state.move_focus(-7);
                    }
                }
                "down" => {
                    if let Some(pop) = &mut self.plugin_popover {
                        pop.state.move_focus(7);
                    }
                }
                "pageup" => {
                    if let Some(pop) = &mut self.plugin_popover {
                        pop.state.shift_month(-1);
                    }
                }
                "pagedown" => {
                    if let Some(pop) = &mut self.plugin_popover {
                        pop.state.shift_month(1);
                    }
                }
                "enter" => {
                    let date = self
                        .plugin_popover
                        .as_ref()
                        .map(|pop| schema_calendar::format_day(pop.state.focused));
                    if let Some(date) = date {
                        self.date_picker_event(
                            "__datepicker_select",
                            &serde_json::json!({ "date": date }),
                            cx,
                        );
                    }
                }
                _ => {}
            }
            cx.notify();
            return;
        }
        if self.confirm.is_some() {
            match ks.key.as_str() {
                "escape" => self.confirm = None,
                "enter" => {
                    self.run_confirm(cx);
                    return;
                }
                _ => {}
            }
            cx.notify();
            return;
        }
        // Esc closes the topmost modal layer first.
        if ks.key == "escape" {
            if self.market.pending.is_some() {
                self.market.pending = None;
                cx.notify();
                return;
            }
            if self.market.open {
                self.market.open = false;
                cx.notify();
                return;
            }
            if self.csv.is_some() {
                self.csv = None;
                cx.notify();
                return;
            }
            if self.approval_pending.is_some() {
                self.approval_pending = None;
                cx.notify();
                return;
            }
            if self.vault_switcher_open {
                self.vault_switcher_open = false;
                cx.notify();
                return;
            }
        }
        // AI chat input owns the keyboard while focused (text itself
        // arrives via EntityInputHandler for IME; control keys here).
        if self.ai.input_focused
            && self.right_visible
            && self.right_view == RightView::Ai
            && !self.palette_open
            && !self.settings_open
            && !self.ai.input.is_composing()
        {
            match ks.key.as_str() {
                "escape" => self.clear_active_input(),
                "enter" if ks.modifiers.shift => {
                    self.ai.input.insert_text("\n");
                }
                "enter" => {
                    self.ai_send(cx);
                }
                "backspace" => self.ai.input.backspace(),
                "delete" => self.ai.input.delete_forward(),
                "left" => self.ai.input.move_left(ks.modifiers.shift),
                "right" => self.ai.input.move_right(ks.modifiers.shift),
                "up" => self.ai.input.move_line_start(ks.modifiers.shift),
                "down" => self.ai.input.move_line_end(ks.modifiers.shift),
                "a" if secondary => self.ai.input.select_all(),
                "c" if secondary => {
                    let text = self.ai.input.selected_text().to_string();
                    if !text.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                }
                "v" if secondary => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                        self.ai.input.insert_text(&text);
                    }
                }
                "x" if secondary => {
                    let text = self.ai.input.selected_text().to_string();
                    if !text.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        self.ai.input.insert_text("");
                    }
                }
                _ => {}
            }
            cx.notify();
            return;
        }
        if !self.palette_open && !self.settings_open && self.data_key(ks, cx) {
            return;
        }
        if !self.palette_open
            && !self.settings_open
            && (self.canvas_key(ks, secondary, shift, cx) || self.graph_key(ks, secondary, cx))
        {
            return;
        }
        if self.find.as_ref().map(|f| f.focused).unwrap_or(false)
            && !self.palette_open
            && !self.settings_open
        {
            match ks.key.as_str() {
                "escape" => {
                    self.find = None;
                    self.clear_active_input();
                }
                // Tab switches find/replace field (opens replace row).
                "tab" => {
                    if let Some(find) = &mut self.find {
                        find.replace_open = true;
                        find.focus_replace = !find.focus_replace;
                    }
                }
                // Enter: next match in the find field; replace the
                // current match in the replace field.
                "enter" => {
                    let in_replace = self
                        .find
                        .as_ref()
                        .map(|f| f.replace_open && f.focus_replace)
                        .unwrap_or(false);
                    if in_replace && !ks.modifiers.shift {
                        self.replace_current(cx);
                    } else {
                        self.find_jump(if ks.modifiers.shift { -1 } else { 1 });
                    }
                }
                // Undo/redo reach the editor while the bar is focused
                // (replace-all is one undo step).
                "z" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        if shift {
                            ed.redo();
                        } else {
                            ed.undo();
                        }
                    }
                    self.after_edit(cx);
                }
                "backspace" => {
                    if let Some(find) = &mut self.find {
                        if find.replace_open && find.focus_replace {
                            find.replacement.pop();
                        } else {
                            find.query.pop();
                            find.current = 0;
                        }
                        find.message = None;
                    }
                }
                _ => {
                    if let Some(ch) = &ks.key_char {
                        if !secondary && !alt {
                            let mut jump = false;
                            if let Some(find) = &mut self.find {
                                if find.replace_open && find.focus_replace {
                                    find.replacement.push_str(ch);
                                } else {
                                    find.query.push_str(ch);
                                    find.current = 0;
                                    jump = true;
                                }
                                find.message = None;
                            }
                            if jump {
                                self.find_jump(0);
                            }
                        }
                    }
                }
            }
            cx.notify();
            return;
        }
        if self.plugin_input.is_focused()
            && !self.palette_open
            && self.approval_pending.is_none()
            && !self.plugin_input.editor.is_composing()
        {
            // Schema input / editable owns the keyboard. Text
            // itself arrives via EntityInputHandler (IME), never
            // key_char here, so composition cannot double-insert;
            // this branch is control keys only (mirrors AI input).
            match ks.key.as_str() {
                "escape" => {
                    let cancel = self.plugin_input.cancel_event.take();
                    let target = self.plugin_input_target.take();
                    self.plugin_input.blur();
                    self.clear_active_input();
                    if let (Some(cancel), Some((pid, vid))) = (cancel, target) {
                        self.plugin_event(&pid, &vid, &cancel, serde_json::json!({}), cx);
                    }
                }
                "enter" if self.plugin_input.mode == schema_ui::SchemaInputMode::Composer => {
                    if shift {
                        self.plugin_input.editor.insert_text("\n");
                    } else if let (Some(event), Some((pid, vid))) = (
                        self.plugin_input.focused_event.clone(),
                        self.plugin_input_target.clone(),
                    ) {
                        // Composer submit: clear the buffer but keep
                        // focus so the next message can be typed
                        // immediately (chat behaviour). Empty submit
                        // is a no-op.
                        let value = self.plugin_input.editor.text.clone();
                        if !value.trim().is_empty() {
                            self.plugin_input.editor = editor::EditorState::new(String::new());
                            self.plugin_event(
                                &pid,
                                &vid,
                                &event,
                                serde_json::json!({"value": value}),
                                cx,
                            );
                        }
                    }
                }
                "enter" => {
                    if let (Some(event), Some((pid, vid))) = (
                        self.plugin_input.focused_event.take(),
                        self.plugin_input_target.take(),
                    ) {
                        let value = self.plugin_input.editor.text.clone();
                        self.plugin_input.blur();
                        self.clear_active_input();
                        self.plugin_event(
                            &pid,
                            &vid,
                            &event,
                            serde_json::json!({"value": value}),
                            cx,
                        );
                    }
                }
                "backspace" if alt => self.plugin_input.editor.backspace_word(),
                "backspace" => self.plugin_input.editor.backspace(),
                "delete" => self.plugin_input.editor.delete_forward(),
                "left" if alt => self.plugin_input.editor.move_word_left(shift),
                "left" if secondary => self.plugin_input.editor.move_line_start(shift),
                "left" => self.plugin_input.editor.move_left(shift),
                "right" if alt => self.plugin_input.editor.move_word_right(shift),
                "right" if secondary => self.plugin_input.editor.move_line_end(shift),
                "right" => self.plugin_input.editor.move_right(shift),
                "home" => self.plugin_input.editor.move_line_start(shift),
                "end" => self.plugin_input.editor.move_line_end(shift),
                "a" if secondary => self.plugin_input.editor.select_all(),
                "z" if secondary && shift => self.plugin_input.editor.redo(),
                "z" if secondary => self.plugin_input.editor.undo(),
                "c" if secondary => {
                    let text = self.plugin_input.editor.selected_text().to_string();
                    if !text.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                }
                "x" if secondary => {
                    let text = self.plugin_input.editor.selected_text().to_string();
                    if !text.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        self.plugin_input.editor.insert_text("");
                    }
                }
                "v" if secondary => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                        let text = if matches!(
                            self.plugin_input.mode,
                            schema_ui::SchemaInputMode::Textarea
                                | schema_ui::SchemaInputMode::Composer
                        ) {
                            text
                        } else {
                            text.replace(['\n', '\r'], " ")
                        };
                        self.plugin_input.editor.insert_text(&text);
                    }
                }
                _ => {}
            }
            cx.notify();
            return;
        }
        if self.welcome {
            match ks.key.as_str() {
                "backspace" => self.settings_backspace(),
                "enter" => match self.editing_field {
                    Some(TextField::WelcomeNewPath) => self.welcome_create(cx),
                    Some(TextField::WelcomeOpenPath) => self.welcome_open_existing(cx),
                    Some(TextField::VaultNewName) | Some(TextField::VaultNewParent) => {
                        self.vault_switcher_create(cx)
                    }
                    Some(TextField::VaultOpenPath) => self.vault_switcher_open_path(cx),
                    _ => {}
                },
                _ => {
                    if let Some(ch) = &ks.key_char {
                        if !secondary {
                            self.settings_type(ch);
                        }
                    }
                }
            }
            cx.notify();
            return;
        }
        if self.settings_open {
            match ks.key.as_str() {
                "escape" => {
                    if self.editing_field.take().is_none() {
                        self.settings_open = false;
                        self.hotkey_recording = None;
                    }
                    self.persist_settings();
                }
                "backspace" => self.settings_backspace(),
                "enter" => {
                    self.editing_field = None;
                    self.persist_settings();
                }
                _ => {
                    if let Some(ch) = &ks.key_char {
                        if !secondary {
                            self.settings_type(ch);
                        }
                    }
                }
            }
            cx.notify();
            return;
        }
        if self.palette_open {
            match ks.key.as_str() {
                "escape" => self.close_palette(),
                "down" => {
                    let len = self.palette_items().len();
                    if len > 0 {
                        self.palette_index = (self.palette_index + 1) % len;
                        *self.palette_scroll_to.borrow_mut() = Some(self.palette_index);
                    }
                }
                "up" => {
                    let len = self.palette_items().len();
                    if len > 0 {
                        self.palette_index = (self.palette_index + len - 1) % len;
                        *self.palette_scroll_to.borrow_mut() = Some(self.palette_index);
                    }
                }
                "enter" => {
                    if self.palette_mode == PaletteMode::Rename {
                        self.palette_open = false;
                        if let Some(old) = self.rename_target.take() {
                            let new_title = self.palette_query.clone();
                            self.rename_note(&old, &new_title);
                        }
                        cx.notify();
                        return;
                    }
                    let items = self.palette_items();
                    if let Some((_, _, _, pick)) = items.get(self.palette_index).cloned() {
                        self.palette_open = false;
                        self.rename_target = None;
                        match pick {
                            PalettePick::Action(a) => self.run_action(a, cx),
                            PalettePick::Template(rel) => self.insert_template(&rel, cx),
                            PalettePick::Snippet(snippet) => {
                                self.insert_snippet(&snippet, None, cx)
                            }
                            PalettePick::Note(rel) => self.open_note(&rel),
                            PalettePick::CreateNote(title) => {
                                let folder = self
                                    .settings
                                    .new_note_folder
                                    .trim()
                                    .trim_matches('/')
                                    .to_string();
                                let rel = if folder.is_empty() {
                                    format!("{title}.md")
                                } else {
                                    format!("{folder}/{title}.md")
                                };
                                let content = self.new_note_content(&title);
                                match vaultfs::atomic_write(
                                    &self.index.root,
                                    &rel,
                                    content.as_bytes(),
                                ) {
                                    Ok(()) => {
                                        self.record_self_write(&rel, &content);
                                        self.index.upsert_content(&rel, &content);
                                        self.open_note(&rel);
                                        self.status_msg = format!("已创建 {rel}");
                                    }
                                    Err(e) => self.status_msg = e,
                                }
                            }
                            PalettePick::MergeTarget(target) => {
                                if let Some(source) = self.merge_source.take() {
                                    self.confirm = Some(ConfirmState {
                                        title: "合并文件？".into(),
                                        body: format!(
                                            "「{}」的内容将追加到「{}」，源文件移入 .trash。",
                                            index::title_of(&source),
                                            index::title_of(&target)
                                        ),
                                        confirm_label: "合并".into(),
                                        action: ConfirmAction::Merge { source, target },
                                    });
                                }
                            }
                        }
                    }
                }
                "backspace" => {
                    self.palette_query.pop();
                    self.palette_index = 0;
                    *self.palette_scroll_to.borrow_mut() = Some(0);
                }
                _ => {
                    if let Some(ch) = &ks.key_char {
                        if !secondary {
                            self.palette_query.push_str(ch);
                            self.palette_index = 0;
                            *self.palette_scroll_to.borrow_mut() = Some(0);
                        }
                    }
                }
            }
            cx.notify();
            return;
        }
        // Inline tree rename owns typing.
        if self.active_input == ActiveInput::TreeRename && self.tree_rename.is_some() {
            match ks.key.as_str() {
                "escape" => {
                    self.tree_rename = None;
                    self.active_input = ActiveInput::None;
                }
                "enter" => self.commit_tree_rename(),
                "backspace" => {
                    if let Some(rename) = &mut self.tree_rename {
                        rename.buffer.pop();
                    }
                }
                _ => {
                    if let Some(ch) = &ks.key_char {
                        if !secondary && !alt {
                            if let Some(rename) = &mut self.tree_rename {
                                rename.buffer.push_str(ch);
                            }
                        }
                    }
                }
            }
            cx.notify();
            return;
        }
        // File-tree keyboard model (arrows/Enter/F2/Delete) while
        // the tree is focused and no input/modal owns the keyboard.
        if self.tree_focused
            && self.left_visible
            && self.left_view == LeftView::Files
            && self.active_input == ActiveInput::None
            && !self.palette_open
            && !self.settings_open
            && self.tree_key(ks.key.as_str(), secondary, shift, alt)
        {
            cx.notify();
            return;
        }
        // F2 renames the active note inline in the tree (Obsidian).
        if ks.key == "f2" && !secondary && !alt {
            if let Some(rel) = self.active_rel() {
                if rel.ends_with(".md") {
                    self.start_tree_rename(rel, false);
                    cx.notify();
                }
            }
            return;
        }
        // Global search input owns plain typing while focused, in
        // every editor mode (it must not leak into the note).
        if self.search_focused && self.left_visible && self.left_view == LeftView::Search {
            match ks.key.as_str() {
                "escape" => self.clear_active_input(),
                "backspace" => {
                    self.search_query.pop();
                    self.search_index = 0;
                }
                "down" | "up" => {
                    let hits = self.index.search(&self.search_query, 100);
                    if !hits.is_empty() {
                        let delta = if ks.key == "down" { 1 } else { -1 };
                        self.search_index = (self.search_index as i32 + delta)
                            .rem_euclid(hits.len() as i32)
                            as usize;
                        self.search_scroll.scroll_to_item(self.search_index);
                    }
                }
                "enter" => {
                    if !self.search_query.trim().is_empty() {
                        let hits = self.index.search(&self.search_query, 100);
                        if let Some(hit) = hits.get(self.search_index).or(hits.first()) {
                            let rel = hit.rel_path.clone();
                            let query = self.search_query.clone();
                            self.open_search_hit(&rel, &query, secondary);
                        }
                    }
                }
                _ => {
                    if let Some(ch) = &ks.key_char {
                        if !secondary && !alt {
                            self.search_query.push_str(ch);
                            self.search_index = 0;
                        }
                    }
                }
            }
            cx.notify();
            return;
        }
        // Plugin Markdown node drag-selection copy (chat replies
        // etc.): wins over editor copy only while a selection
        // exists and no input owns the keyboard; focus moves
        // clear it (set_active_input).
        if ks.key.as_str() == "c"
            && secondary
            && self.active_input == ActiveInput::None
            && !self.plugin_input.is_focused()
        {
            if let Some(text) = schema_markdown::selection_text() {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.status_msg = "已复制".into();
                cx.notify();
                return;
            }
        }
        if ks.key.as_str() == "escape" && schema_markdown::selection_text().is_some() {
            schema_markdown::clear_selection();
            cx.notify();
            return;
        }
        // Reading mode: copy / select-all / Esc clears selection.
        if self.mode_of(self.focused_leaf) == EditorMode::Reading
            && !self.graph_open()
            && self.active_input == ActiveInput::None
        {
            match ks.key.as_str() {
                "c" if secondary => {
                    if let Some(text) = self.reading_selected_text() {
                        if !text.is_empty() {
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                            self.status_msg = "已复制".into();
                        }
                    }
                    cx.notify();
                    return;
                }
                "a" if secondary => {
                    self.reading_select_all();
                    cx.notify();
                    return;
                }
                "escape" if self.reading_sel.is_some() => {
                    self.reading_sel = None;
                    cx.notify();
                    return;
                }
                _ => {}
            }
        }
        // Editor keyboard handling. Text insertion itself arrives via
        // EntityInputHandler (platform IME / key_char), never here, so
        // composition cannot double-insert.
        if self.mode_of(self.focused_leaf) != EditorMode::Reading && !self.graph_open() {
            let composing = self
                .active_rel()
                .and_then(|rel| self.editors.get(&(self.focused_leaf, rel)))
                .map(|e| e.is_composing())
                .unwrap_or(false);
            if composing {
                // IME owns the keyboard while composing.
                return;
            }
            // Snippet completion popup owns navigation keys while
            // open; typing/backspace fall through and refresh it.
            if self.snippet_popup.is_some() {
                match ks.key.as_str() {
                    "down" | "up" => {
                        if let Some(popup) = &mut self.snippet_popup {
                            let len = popup.items.len();
                            if len > 0 {
                                popup.selected = if ks.key == "down" {
                                    (popup.selected + 1) % len
                                } else {
                                    (popup.selected + len - 1) % len
                                };
                            }
                        }
                        cx.notify();
                        return;
                    }
                    "enter" | "tab" if !secondary && !alt => {
                        if self.accept_snippet_popup(cx) {
                            cx.notify();
                            return;
                        }
                    }
                    "escape" => {
                        if let Some(popup) = self.snippet_popup.take() {
                            self.snippet_dismissed = Some(popup.typed);
                        }
                        cx.notify();
                        return;
                    }
                    _ => {}
                }
            }
            let shift = ks.modifiers.shift;
            let alt = ks.modifiers.alt;
            let mut edited = false;
            let mut moved = false;
            match ks.key.as_str() {
                // Esc never leaves editing mode (Obsidian); overlays
                // above already consumed it when open. With
                // multi-cursor it collapses to the primary cursor.
                "escape" => {
                    if let Some((ed, _)) = self.focused_editor() {
                        if ed.is_multi() {
                            ed.collapse_cursors();
                            moved = true;
                        }
                    }
                }
                "enter" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.toggle_task();
                        edited = true;
                    }
                }
                "s" if secondary => {
                    self.save_all_dirty();
                    self.status_msg = "已保存".into();
                }
                "z" if secondary && shift => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.redo();
                    }
                    edited = true;
                }
                "z" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.undo();
                    }
                    edited = true;
                }
                "y" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.redo();
                    }
                    edited = true;
                }
                "a" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.select_all();
                    }
                    moved = true;
                }
                "b" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.wrap_selection("**");
                    }
                    edited = true;
                }
                "i" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.wrap_selection("*");
                    }
                    edited = true;
                }
                "c" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        // Multi-cursor copy joins selections by \n.
                        let text = ed.copy_text();
                        if !text.is_empty() {
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                        }
                    }
                }
                "x" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        let text = ed.copy_text();
                        if !text.is_empty() {
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                            ed.insert_text("");
                            edited = true;
                        }
                    }
                }
                "v" if secondary => {
                    let item = cx.read_from_clipboard();
                    let image = item.as_ref().and_then(|i| {
                        i.entries().iter().find_map(|e| match e {
                            gpui::ClipboardEntry::Image(img) => Some(img.clone()),
                            _ => None,
                        })
                    });
                    if let Some(img) = image {
                        let ext = match img.format {
                            gpui::ImageFormat::Png => "png",
                            gpui::ImageFormat::Jpeg => "jpg",
                            gpui::ImageFormat::Webp => "webp",
                            gpui::ImageFormat::Gif => "gif",
                            gpui::ImageFormat::Svg => "svg",
                            _ => "png",
                        };
                        if self.insert_attachment_bytes(&img.bytes, ext) {
                            edited = true;
                        }
                    } else if let Some(text) = item.and_then(|i| i.text()) {
                        if let Some((ed, _)) = self.focused_editor() {
                            ed.insert_text(&text);
                        }
                        edited = true;
                    }
                }
                "left" if secondary || alt => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.move_word_left(shift);
                    }
                    moved = true;
                }
                "right" if secondary || alt => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.move_word_right(shift);
                    }
                    moved = true;
                }
                "left" => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.move_left(shift);
                    }
                    moved = true;
                }
                "right" => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.move_right(shift);
                    }
                    moved = true;
                }
                "up" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.move_doc_start(shift);
                    }
                    moved = true;
                }
                "down" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.move_doc_end(shift);
                    }
                    moved = true;
                }
                "up" => {
                    self.move_visual(-1, shift);
                    moved = true;
                }
                "down" => {
                    self.move_visual(1, shift);
                    moved = true;
                }
                "pageup" => {
                    self.move_visual(-20, shift);
                    moved = true;
                }
                "pagedown" => {
                    self.move_visual(20, shift);
                    moved = true;
                }
                "home" => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.move_line_start(shift);
                    }
                    moved = true;
                }
                "end" => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.move_line_end(shift);
                    }
                    moved = true;
                }
                "backspace" if secondary || alt => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.backspace_word();
                    }
                    edited = true;
                }
                "backspace" => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.backspace();
                    }
                    edited = true;
                }
                "delete" => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.delete_forward();
                    }
                    edited = true;
                }
                "enter" => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.insert_newline();
                    }
                    edited = true;
                }
                "tab" if shift => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.outdent();
                    }
                    edited = true;
                }
                "tab" => {
                    if let Some((ed, _)) = self.focused_editor() {
                        ed.indent();
                    }
                    edited = true;
                }
                _ => {}
            }
            if !matches!(ks.key.as_str(), "up" | "down" | "pageup" | "pagedown") {
                self.goal_x = None;
            }
            if edited {
                self.after_edit(cx);
                if matches!(ks.key.as_str(), "backspace" | "delete") {
                    self.refresh_snippet_popup();
                    cx.notify();
                }
            } else {
                if moved {
                    self.snippet_popup = None;
                    self.reset_blink();
                    self.caret_follow.insert(self.focused_leaf);
                }
                cx.notify();
            }
        }
    }
}

#[derive(Clone)]
enum PalettePick {
    Action(CommandAction),
    Note(String),
    MergeTarget(String),
    /// Insert this template (rel path) at the caret.
    Template(String),
    /// Insert this plugin snippet at the caret.
    Snippet(plugin::SnippetDef),
    /// Quick switcher: create a note with this title.
    CreateNote(String),
}

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

fn collect_dirs(nodes: &[TreeNode], out: &mut Vec<String>) {
    for node in nodes {
        if node.is_dir {
            out.push(node.rel_path.clone());
            collect_dirs(&node.children, out);
        }
    }
}

/// File-tree order: folders first; then by name, or by modification time
/// (newest first) when the sort toggle is on.
fn sort_tree(nodes: &[TreeNode], by_mtime: bool, index: &VaultIndex) -> Vec<TreeNode> {
    let mut out: Vec<TreeNode> = nodes
        .iter()
        .map(|n| TreeNode {
            children: sort_tree(&n.children, by_mtime, index),
            ..n.clone()
        })
        .collect();
    out.sort_by(|a, b| {
        b.is_dir.cmp(&a.is_dir).then_with(|| {
            if by_mtime && !a.is_dir && !b.is_dir {
                let ma = index.note(&a.rel_path).and_then(|e| e.mtime);
                let mb = index.note(&b.rel_path).and_then(|e| e.mtime);
                mb.cmp(&ma).then(a.name.cmp(&b.name))
            } else {
                a.name.cmp(&b.name)
            }
        })
    });
    out
}

/// Obsidian-style tooltip bubble (dark pill, 12px, slight shadow),
/// shown by GPUI's tooltip machinery after a ~500ms hover delay.
struct TooltipView {
    text: String,
    bg: u32,
    fg: u32,
    border: u32,
}

impl Render for TooltipView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(6.))
            .bg(c(self.bg))
            .border_1()
            .border_color(c(self.border))
            .shadow_md()
            .text_size(px(12.))
            .text_color(c(self.fg))
            .child(self.text.clone())
    }
}

/// Attach an Obsidian-style tooltip (500ms delay) to any element.
fn with_tooltip(el: Stateful<Div>, t: &Theme, text: impl Into<String>) -> Stateful<Div> {
    let text = text.into();
    if text.is_empty() {
        return el;
    }
    let (bg, fg, border) = (t.modal_bg, t.text, t.modal_border);
    el.tooltip(move |_, cx| {
        cx.new(|_| TooltipView {
            text: text.clone(),
            bg,
            fg,
            border,
        })
        .into()
    })
    .tooltip_show_delay(Duration::from_millis(500))
}

fn icon_button(
    t: &Theme,
    id: impl Into<SharedString>,
    name: &str,
    active: bool,
    tooltip: &str,
) -> Stateful<Div> {
    // Icon buttons use the arrow cursor (Obsidian), not the hand.
    with_tooltip(
        div()
            .id(id.into())
            .size(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .when(active, |d| d.bg(c(t.bg_active)))
            .hover(|s| s.bg(c(t.bg_hover)))
            .child(icon(
                name,
                18.,
                c(if active { t.text } else { t.text_muted }),
            )),
        t,
        tooltip.to_string(),
    )
}

/// Unified overlay layering (menus, palette, settings, confirms,
/// approval, market, CSV): the scrim occludes the underlay so clicks
/// cannot leak through, and clicking it dismisses (confirm = cancel);
/// the panel occludes and stops mouse-down propagation so item
/// clicks dispatch to items, never to the scrim's close handler.
fn overlay_scrim(id: impl Into<SharedString>) -> Stateful<Div> {
    div().id(id.into()).absolute().inset_0().occlude()
}

fn overlay_panel(cx: &mut Context<AppView>) -> Div {
    div()
        .occlude()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|_, _: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
            }),
        )
}

/// Drag move/up surface for modals. The root div's on_mouse_move/
/// on_mouse_up never fire while a modal is open: GPUI hit-testing
/// stops at the first occluding hitbox (scrim / panel / grip all
/// occlude), so the root is not hovered and its drag handlers are
/// unreachable — modal move/resize drags set `this.drag` on
/// mouse-down and then never moved (2026-12-24 Mac report:
/// settings modal could not be resized). Attach move/up to each
/// occluding layer instead; occlusion guarantees exactly one of
/// grip / panel / scrim is hovered at any pointer position, so
/// the drag follows the pointer across the whole window and ends
/// wherever the button is released.
fn modal_drag_surface<E: InteractiveElement>(el: E, cx: &mut Context<AppView>) -> E {
    el.on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
        this.on_drag_move(event, cx);
    }))
    .on_mouse_up(
        MouseButton::Left,
        cx.listener(|this, _: &MouseUpEvent, _, cx| {
            this.on_drag_end(cx);
        }),
    )
}

/// Title/blank zone that drag-moves a modal (Obsidian settings /
/// market dialogs are draggable). Attach only to non-interactive
/// areas so inner controls keep their clicks; double-click
/// recenters. Position persists in workspace.json across reopen.
fn modal_drag_zone(
    el: Stateful<Div>,
    kind: ModalKind,
    pos: (f32, f32),
    modal_w: f32,
    modal_h: f32,
    win_w: f32,
    win_h: f32,
    cx: &mut Context<AppView>,
) -> Stateful<Div> {
    el.cursor(CursorStyle::OpenHand).on_mouse_down(
        MouseButton::Left,
        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            if event.click_count >= 2 {
                match kind {
                    ModalKind::Settings => this.settings_modal_pos = None,
                    ModalKind::Market => this.market_modal_pos = None,
                }
                this.drag = None;
                this.persist_workspace();
            } else {
                this.drag = Some(Drag::ModalMove {
                    kind,
                    start_x: f32::from(event.position.x),
                    start_y: f32::from(event.position.y),
                    start_pos: pos,
                    modal_w,
                    modal_h,
                    win_w,
                    win_h,
                });
            }
            cx.notify();
        }),
    )
}

/// Bottom-right drag-resize handle for modals (settings / market):
/// subtle diagonal grip, nwse cursor, double-click resets to the
/// default size and recenters. Mouse-down pins the current
/// position explicit (so resize anchors the top-left instead of
/// re-centering) and starts Drag::ModalResize; the root
/// mouse-move/up handlers drive and persist it.
fn modal_resize_handle(
    kind: ModalKind,
    cur_w: f32,
    cur_h: f32,
    pos: (f32, f32),
    t: &Theme,
    cx: &mut Context<AppView>,
) -> Stateful<Div> {
    let id = match kind {
        ModalKind::Settings => "settings-resize-handle",
        ModalKind::Market => "market-resize-handle",
    };
    modal_drag_surface(
        div()
            .id(id)
            .absolute()
            .right(px(0.))
            .bottom(px(0.))
            // 28px hit area (was 20px at a 2px offset): the corner
            // must be grabbable without pixel hunting.
            .size(px(28.))
            .flex()
            .items_end()
            .justify_end()
            .pr(px(5.))
            .pb(px(5.))
            .rounded_tl(px(10.))
            .cursor(CursorStyle::ResizeUpLeftDownRight)
            .occlude()
            .hover(|s| s.bg(rgb(t.accent_deep).opacity(0.18)))
            .child(
                div()
                    .size(px(11.))
                    .border_r_2()
                    .border_b_2()
                    .border_color(c(t.text_faint))
                    .rounded_br(px(7.))
                    .opacity(0.7),
            ),
        cx,
    )
    .on_mouse_down(
        MouseButton::Left,
        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            if event.click_count >= 2 {
                let (w, h) = match kind {
                    ModalKind::Settings => settings::SETTINGS_MODAL_DEFAULT,
                    ModalKind::Market => settings::MARKET_MODAL_DEFAULT,
                };
                match kind {
                    ModalKind::Settings => {
                        this.settings_modal_w = w;
                        this.settings_modal_h = h;
                        this.settings_modal_pos = None;
                    }
                    ModalKind::Market => {
                        this.market_modal_w = w;
                        this.market_modal_h = h;
                        this.market_modal_pos = None;
                    }
                }
                this.drag = None;
                this.persist_workspace();
            } else {
                match kind {
                    ModalKind::Settings => this.settings_modal_pos = Some(pos),
                    ModalKind::Market => this.market_modal_pos = Some(pos),
                }
                this.drag = Some(Drag::ModalResize {
                    kind,
                    start_x: f32::from(event.position.x),
                    start_y: f32::from(event.position.y),
                    start_w: cur_w,
                    start_h: cur_h,
                });
            }
            cx.notify();
        }),
    )
    // Released outside the grip (over panel/scrim): end the
    // drag here too; on_drag_end is idempotent, and the
    // panel/scrim surface firing as well is harmless.
    .on_mouse_up_out(
        MouseButton::Left,
        cx.listener(|this, _: &MouseUpEvent, _, cx| {
            this.on_drag_end(cx);
        }),
    )
}

/// Render inline spans as one flowing StyledText with highlight ranges.
fn styled_spans(spans: &[Span], t: &Theme) -> StyledText {
    let mut text = String::new();
    let mut highlights = Vec::new();
    for span in spans {
        let start = text.len();
        text.push_str(&span.text);
        let end = text.len();
        let mut style = HighlightStyle::default();
        let mut styled = false;
        if span.bold {
            style.font_weight = Some(FontWeight::BOLD);
            styled = true;
        }
        if span.italic {
            style.font_style = Some(FontStyle::Italic);
            styled = true;
        }
        if span.link.is_some() {
            style.color = Some(c(t.accent));
            styled = true;
        }
        if span.tag {
            style.color = Some(c(t.accent));
            style.background_color = Some(rgb(t.accent_deep).opacity(0.18).into());
            styled = true;
        }
        if span.code {
            style.color = Some(c(t.inline_code_fg));
            style.background_color = Some(c(t.inline_code_bg));
            styled = true;
        }
        if span.highlight {
            style.background_color = Some(rgb(0x8a6d00).opacity(0.45).into());
            styled = true;
        }
        if styled && end > start {
            highlights.push((start..end, style));
        }
    }
    StyledText::new(text).with_highlights(highlights)
}

/// Text with search-keyword highlights (case-insensitive).
fn highlighted_text(text: &str, query: &str, t: &Theme) -> StyledText {
    let q = query.trim().trim_start_matches('#');
    if q.is_empty() {
        return StyledText::new(text.to_string());
    }
    let mut style = HighlightStyle::default();
    style.background_color = Some(rgb(0xd97706).opacity(0.45).into());
    style.color = Some(c(t.text));
    let highlights: Vec<(Range<usize>, HighlightStyle)> =
        find_replace::find_ranges(text, q, find_replace::FindOptions::default())
            .unwrap_or_default()
            .into_iter()
            .map(|r| (r, style))
            .collect();
    StyledText::new(text.to_string()).with_highlights(highlights)
}

impl AppView {
    fn render_ribbon(&self, cx: &mut Context<Self>) -> Div {
        let mut ribbon = div()
            .w(px(44.))
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .py(px(8.))
            .gap(px(4.))
            .bg(c(self.theme().bg_secondary))
            .border_r_1()
            .border_color(c(self.theme().border));

        let core_items: [(&str, &str, String); 2] = [
            (
                "ribbon-switcher",
                "file-search",
                format!("快速切换{}", self.hotkey_suffix("quick-switcher")),
            ),
            (
                "ribbon-palette",
                "terminal",
                format!("命令面板{}", self.hotkey_suffix("palette")),
            ),
        ];
        for (id, name, tip) in core_items {
            let is_palette = id == "ribbon-palette";
            ribbon = ribbon.child(
                icon_button(
                    &self.theme(),
                    id,
                    name,
                    self.graph_open() && name == "graph",
                    &tip,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let mode = if is_palette {
                        PaletteMode::Commands
                    } else {
                        PaletteMode::Notes
                    };
                    if this.palette_open && this.palette_mode == mode {
                        this.close_palette();
                    } else {
                        this.open_palette(mode);
                    }
                    cx.notify();
                })),
            );
        }
        let when_ctx = self.when_context();
        for item in self
            .registry
            .ribbon
            .clone()
            .into_iter()
            .filter(|item| self.when_visible(item.when.as_deref(), &when_ctx))
        {
            let action = item.action.clone();
            let context_action = item.context_action.clone();
            let active = (item.icon == "graph" && self.graph_open())
                || self
                    .plugin_sidebar
                    .as_ref()
                    .map(|(pid, _)| pid == &item.plugin_id)
                    .unwrap_or(false);
            ribbon = ribbon.child(
                icon_button(
                    &self.theme(),
                    format!("ribbon-{}-{}", item.plugin_id, item.tooltip),
                    &item.icon,
                    active,
                    // Plugin-contributed tooltip, shown for real.
                    &item.tooltip,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.run_action(action.clone(), cx)))
                .when_some(context_action, |d, ctx_action| {
                    d.on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.run_action(ctx_action.clone(), cx);
                        }),
                    )
                }),
            );
        }

        // Sidebar toggles live in the topbar (Obsidian placement), not here.
        ribbon.child(div().flex_1()).child(
            icon_button(
                &self.theme(),
                "ribbon-settings",
                "settings",
                self.settings_open,
                &format!("设置{}", self.hotkey_suffix("settings")),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.settings_open = true;
                this.editing_field = None;
                cx.notify();
            })),
        )
    }

    fn render_tree_nodes(
        &self,
        nodes: &[TreeNode],
        depth: usize,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let mut out = Vec::new();
        let active = self.active_rel();
        let t = self.theme();
        // Drag state snapshot for row highlighting.
        let drag_target = self
            .tree_drag
            .as_ref()
            .filter(|d| d.active)
            .and_then(|d| d.target.clone());
        let drag_valid = self
            .tree_drag
            .as_ref()
            .filter(|d| d.active)
            .and_then(|d| {
                d.target
                    .as_ref()
                    .map(|target| tree_select::plan_move(&d.sources, target).is_ok())
            })
            .unwrap_or(false);
        for node in nodes {
            let indent = 8. + depth as f32 * 16.;
            let selected = self.tree_sel.is_selected(&node.rel_path);
            let is_cursor = self.tree_focused
                && self.tree_sel.cursor.as_deref() == Some(node.rel_path.as_str());
            // Selection highlight (Obsidian): selected rows get the
            // active background; the keyboard cursor row is stronger
            // while the tree is focused; a drag drop-target folder
            // tints accent (legal) or red (illegal).
            let row_bg = |is_drop_target: bool| -> Option<Hsla> {
                if is_drop_target {
                    Some(if drag_valid {
                        rgb(t.accent).opacity(0.24).into()
                    } else {
                        rgb(0xe5534b).opacity(0.20).into()
                    })
                } else if is_cursor {
                    Some(rgb(t.accent).opacity(0.30).into())
                } else if selected {
                    Some(c(t.bg_active))
                } else {
                    None
                }
            };
            if node.is_dir {
                let collapsed = self.collapsed_dirs.contains(&node.rel_path);
                let rel = node.rel_path.clone();
                let renaming = self
                    .tree_rename
                    .as_ref()
                    .filter(|r| r.rel == node.rel_path && r.is_dir)
                    .map(|r| r.buffer.clone());
                let is_drop_target = drag_target.as_deref() == Some(node.rel_path.as_str());
                let bg = row_bg(is_drop_target);
                out.push(
                    div()
                        .id(SharedString::from(format!("dir-{}", node.rel_path)))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .pl(px(indent))
                        .pr(px(8.))
                        .py(px(3.))
                        .rounded(px(4.))
                        .when_some(bg, |d, bg| d.bg(bg))
                        .hover(|s| s.bg(c(t.bg_hover)))
                        .child(icon(
                            if collapsed {
                                "chevron-right"
                            } else {
                                "chevron-down"
                            },
                            14.,
                            c(t.text_faint),
                        ))
                        .child(match &renaming {
                            Some(buffer) => div()
                                .flex_1()
                                .min_w(px(0.))
                                .px(px(4.))
                                .rounded(px(3.))
                                .bg(c(t.bg_primary))
                                .border_1()
                                .border_color(c(t.accent))
                                .text_size(px(self.ui_fs()))
                                .text_color(c(t.text))
                                .child(format!("{buffer}▏")),
                            None => div()
                                .text_size(px(self.ui_fs()))
                                .text_color(c(if selected || is_cursor {
                                    t.text
                                } else {
                                    t.text_muted
                                }))
                                .font_weight(FontWeight::MEDIUM)
                                .child(node.name.clone()),
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener({
                                let rel = rel.clone();
                                move |this, event: &MouseDownEvent, _, _| {
                                    this.tree_drag_start(
                                        &rel,
                                        f32::from(event.position.x),
                                        f32::from(event.position.y),
                                    );
                                }
                            }),
                        )
                        .on_mouse_move(cx.listener({
                            let rel = rel.clone();
                            move |this, event: &MouseMoveEvent, _, cx| {
                                if this.tree_drag_hover(
                                    rel.clone(),
                                    f32::from(event.position.x),
                                    f32::from(event.position.y),
                                ) {
                                    cx.notify();
                                }
                            }
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener({
                                let rel = rel.clone();
                                move |this, event: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.tree_right_click(
                                        rel.clone(),
                                        true,
                                        f32::from(event.position.x),
                                        f32::from(event.position.y),
                                    );
                                    cx.notify();
                                }
                            }),
                        )
                        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                            let mods = event.modifiers();
                            this.tree_click(&rel, true, mods.control || mods.platform, mods.shift);
                            cx.notify();
                        })),
                );
                if !collapsed {
                    if node.children.is_empty() {
                        out.push(
                            div()
                                .id(SharedString::from(format!("dir-empty-{}", node.rel_path)))
                                .ml(px(indent + 20.))
                                .py(px(2.))
                                .text_size(px(12.))
                                .text_color(c(t.text_faint))
                                .child("空文件夹（右键新建笔记）"),
                        );
                    }
                    out.extend(self.render_tree_nodes(&node.children, depth + 1, cx));
                }
            } else {
                let is_note = node.rel_path.ends_with(".md");
                let is_base = node.rel_path.ends_with(".base");
                let is_canvas = node.rel_path.ends_with(".canvas");
                let is_qbase = node.rel_path.ends_with(".sqlite");
                let is_qdoc = node.rel_path.ends_with(".xml");
                if !is_note
                    && !is_base
                    && !is_canvas
                    && !is_qbase
                    && !is_qdoc
                    && !self.settings.show_attachments
                {
                    continue;
                }
                let is_active =
                    active.as_deref() == Some(node.rel_path.as_str()) && !self.graph_open();
                let renaming = self
                    .tree_rename
                    .as_ref()
                    .filter(|r| r.rel == node.rel_path && !r.is_dir)
                    .map(|r| r.buffer.clone());
                let rel = node.rel_path.clone();
                let parent = tree_select::parent_dir(&node.rel_path).to_string();
                let title = if is_note {
                    node.name.trim_end_matches(".md").to_string()
                } else if is_base {
                    node.name.trim_end_matches(".base").to_string()
                } else if is_canvas {
                    node.name.trim_end_matches(".canvas").to_string()
                } else if is_qbase {
                    node.name.trim_end_matches(".sqlite").to_string()
                } else if is_qdoc {
                    node.name.trim_end_matches(".xml").to_string()
                } else {
                    node.name.clone()
                };
                // Active file keeps its highlight even unselected;
                // selection/cursor/drop tints win over it.
                let bg = row_bg(false).or_else(|| {
                    if is_active {
                        Some(c(t.bg_active))
                    } else {
                        None
                    }
                });
                out.push(
                    div()
                        .id(SharedString::from(format!("file-{}", node.rel_path)))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .ml(px(indent + 8.))
                        .mr(px(8.))
                        .px(px(6.))
                        .py(px(3.))
                        .rounded(px(4.))
                        .when_some(bg, |d, bg| d.bg(bg))
                        .hover(|s| s.bg(c(t.bg_hover)))
                        .when(!is_note, |d| {
                            d.child(icon(
                                if is_base {
                                    "database"
                                } else if is_qbase {
                                    "table"
                                } else if is_qdoc {
                                    "layout-grid"
                                } else {
                                    match assets::AssetKind::from_path(&node.rel_path) {
                                        assets::AssetKind::Image => "image",
                                        assets::AssetKind::Pdf => "file",
                                        assets::AssetKind::Audio => "music",
                                        assets::AssetKind::Video => "video",
                                        assets::AssetKind::Other => "paperclip",
                                    }
                                },
                                14.,
                                c(t.text_faint),
                            ))
                        })
                        .child(match &renaming {
                            Some(buffer) => div()
                                .flex_1()
                                .min_w(px(0.))
                                .px(px(4.))
                                .rounded(px(3.))
                                .bg(c(t.bg_primary))
                                .border_1()
                                .border_color(c(t.accent))
                                .text_size(px(self.ui_fs()))
                                .text_color(c(t.text))
                                .child(format!("{buffer}▏")),
                            None => div()
                                .text_size(px(self.ui_fs()))
                                .text_color(c(if is_active || selected || is_cursor {
                                    t.text
                                } else {
                                    t.text_muted
                                }))
                                .child(title),
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener({
                                let rel = rel.clone();
                                move |this, event: &MouseDownEvent, _, _| {
                                    this.tree_drag_start(
                                        &rel,
                                        f32::from(event.position.x),
                                        f32::from(event.position.y),
                                    );
                                }
                            }),
                        )
                        .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                            // Hovering a file targets its folder.
                            if this.tree_drag_hover(
                                parent.clone(),
                                f32::from(event.position.x),
                                f32::from(event.position.y),
                            ) {
                                cx.notify();
                            }
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener({
                                let rel = rel.clone();
                                move |this, event: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.tree_right_click(
                                        rel.clone(),
                                        false,
                                        f32::from(event.position.x),
                                        f32::from(event.position.y),
                                    );
                                    cx.notify();
                                }
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Middle,
                            cx.listener({
                                let rel = rel.clone();
                                move |this, _: &MouseDownEvent, _, cx| {
                                    this.tree_sel.select_single(&rel);
                                    this.open_note_new_tab(&rel);
                                    cx.notify();
                                }
                            }),
                        )
                        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                            let mods = event.modifiers();
                            this.tree_click(&rel, false, mods.control || mods.platform, mods.shift);
                            cx.notify();
                        })),
                );
            }
        }
        out
    }

    fn all_dirs_collapsed(&self) -> bool {
        let mut dirs = Vec::new();
        collect_dirs(&self.index.tree, &mut dirs);
        !dirs.is_empty() && dirs.iter().all(|d| self.collapsed_dirs.contains(d))
    }

    /// Expand ancestors of the active file and scroll it into view
    /// (Obsidian "Reveal current file in navigation").
    fn reveal_active_in_tree(&mut self) {
        self.left_visible = true;
        self.left_view = LeftView::Files;
        if let Some(rel) = self.active_rel() {
            let mut parts: Vec<&str> = rel.split('/').collect();
            parts.pop();
            let mut acc = String::new();
            for part in parts {
                if !acc.is_empty() {
                    acc.push('/');
                }
                acc.push_str(part);
                self.collapsed_dirs.remove(&acc);
            }
        }
        *self.tree_locate.borrow_mut() = true;
        *self.tree_locate_rel.borrow_mut() = self.active_rel();
    }

    /// Row index of the active file in the flattened visible tree,
    /// mirroring render_tree_nodes order/filtering.
    fn tree_row_index_of_active(&self) -> Option<usize> {
        let active = self
            .tree_locate_rel
            .borrow()
            .clone()
            .or_else(|| self.active_rel())?;
        fn walk(
            nodes: &[TreeNode],
            collapsed: &HashSet<String>,
            show_attachments: bool,
            active: &str,
            counter: &mut usize,
        ) -> Option<usize> {
            for node in nodes {
                if node.is_dir {
                    *counter += 1;
                    if !collapsed.contains(&node.rel_path) {
                        if let Some(i) =
                            walk(&node.children, collapsed, show_attachments, active, counter)
                        {
                            return Some(i);
                        }
                    }
                } else {
                    let is_note = node.rel_path.ends_with(".md");
                    let is_base = node.rel_path.ends_with(".base");
                    let is_qbase = node.rel_path.ends_with(".sqlite");
                    let is_qdoc = node.rel_path.ends_with(".xml");
                    if !is_note && !is_base && !is_qbase && !is_qdoc && !show_attachments {
                        continue;
                    }
                    if node.rel_path == active {
                        return Some(*counter);
                    }
                    *counter += 1;
                }
            }
            None
        }
        let sorted = sort_tree(&self.index.tree, self.sort_by_mtime, &self.index);
        walk(
            &sorted,
            &self.collapsed_dirs,
            self.settings.show_attachments,
            &active,
            &mut 0,
        )
    }

    fn new_folder(&mut self) {
        self.create_folder_in("");
    }

    /// Create an empty note in `dir` ("" = vault root), open it, and
    /// start inline rename in the tree (Obsidian: new note = empty
    /// body + name editable immediately).
    fn create_note_in(&mut self, dir: &str) {
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let mut n = 1;
        let mut rel = format!("{prefix}未命名.md");
        while self.index.entries.contains_key(&rel) || self.index.root.join(&rel).exists() {
            n += 1;
            rel = format!("{prefix}未命名 {n}.md");
        }
        let content = self.new_note_content(&index::title_of(&rel));
        match vaultfs::atomic_write(&self.index.root, &rel, content.as_bytes()) {
            Ok(()) => {
                self.record_self_write(&rel, &content);
                self.index.upsert_content(&rel, &content);
                self.open_note(&rel);
                self.start_tree_rename(rel.clone(), false);
                self.status_msg = format!("已新建 {rel}，输入名称后回车");
                self.emit_plugin_event("noteCreated", serde_json::json!({"path": rel}));
            }
            Err(err) => self.status_msg = err,
        }
    }

    /// 「用块编辑器打开当前笔记」: convert the active .md note into
    /// a sibling .xml 富文档 copy and open it in the block editor.
    /// The original .md is never modified (md→块→md cannot
    /// round-trip); an existing sibling copy is opened as-is.
    fn open_active_in_block_editor(&mut self) {
        let Some(rel) = self.active_rel() else {
            self.status_msg = "没有打开的笔记".into();
            return;
        };
        if rel.ends_with(".xml") {
            self.status_msg = "当前已是富文档（块编辑器）".into();
            return;
        }
        if !rel.ends_with(".md") {
            self.status_msg = "只有 Markdown 笔记可以转换到块编辑器".into();
            return;
        }
        let xml_rel = format!("{}.xml", rel.trim_end_matches(".md"));
        if self.index.root.join(&xml_rel).exists() {
            self.open_note(&xml_rel);
            self.status_msg = format!(
                "已打开同名富文档副本 {xml_rel}（原 {rel} 未改动；需重新转换请先改名或删除副本）"
            );
            return;
        }
        // Prefer the live buffer (unsaved edits included) over disk.
        let md = self
            .editors
            .get(&(self.focused_leaf, rel.clone()))
            .map(|ed| ed.text.clone())
            .or_else(|| std::fs::read_to_string(self.index.root.join(&rel)).ok());
        let Some(md) = md else {
            self.status_msg = format!("读取 {rel} 失败");
            return;
        };
        let converted = md_convert::markdown_to_document(&md, &index::title_of(&rel));
        let xml = qdoc::docxml::serialize(&converted.doc);
        match vaultfs::atomic_write(&self.index.root, &xml_rel, xml.as_bytes()) {
            Ok(()) => {
                self.record_self_write(&xml_rel, &xml);
                self.index.upsert_from_disk(&xml_rel);
                self.open_note(&xml_rel);
                self.status_msg = if converted.warnings.is_empty() {
                    format!("已生成块编辑副本 {xml_rel}，原 {rel} 未改动")
                } else {
                    format!(
                        "已生成块编辑副本 {xml_rel}，原 {rel} 未改动；降级保留：{}",
                        converted.warnings.join("；")
                    )
                };
            }
            Err(e) => self.status_msg = format!("生成富文档副本失败：{e}"),
        }
    }

    fn create_folder_in(&mut self, dir: &str) {
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let mut n = 1;
        let mut rel = format!("{prefix}未命名文件夹");
        while self.index.root.join(&rel).exists() {
            n += 1;
            rel = format!("{prefix}未命名文件夹 {n}");
        }
        match vaultfs::create_dir(&self.index.root, &rel) {
            Ok(()) => {
                self.index.add_dir(&rel);
                self.expand_tree_ancestors(&format!("{rel}/x"));
                self.start_tree_rename(rel.clone(), true);
                self.status_msg = format!("已新建文件夹 {rel}，输入名称后回车");
            }
            Err(err) => self.status_msg = err,
        }
    }

    fn start_tree_rename(&mut self, rel: String, is_dir: bool) {
        self.left_visible = true;
        self.left_view = LeftView::Files;
        self.expand_tree_ancestors(&rel);
        let buffer = if is_dir {
            rel.rsplit('/').next().unwrap_or(&rel).to_string()
        } else {
            index::title_of(&rel)
        };
        // Commit any previous inline rename, then take ownership.
        self.set_active_input(ActiveInput::TreeRename);
        self.tree_rename = Some(TreeRename {
            rel,
            buffer,
            is_dir,
        });
        self.persist_workspace();
    }

    fn commit_tree_rename(&mut self) {
        let Some(rename) = self.tree_rename.take() else {
            return;
        };
        if self.active_input == ActiveInput::TreeRename {
            self.active_input = ActiveInput::None;
        }
        let name = rename.buffer.trim().to_string();
        if name.is_empty() || name.contains('/') || name.contains('\\') {
            return;
        }
        if rename.is_dir {
            self.rename_folder(&rename.rel, &name);
        } else if name != index::title_of(&rename.rel) {
            self.rename_note(&rename.rel, &name);
        }
    }

    fn rename_folder(&mut self, old_rel: &str, new_name: &str) {
        let new_rel = match old_rel.rsplit_once('/') {
            Some((dir, _)) => format!("{dir}/{new_name}"),
            None => new_name.to_string(),
        };
        if new_rel == old_rel {
            return;
        }
        if self.index.root.join(&new_rel).exists() {
            self.status_msg = format!("已存在同名文件夹：{new_rel}");
            return;
        }
        // Flush unsaved edits inside the folder first.
        let inside: Vec<String> = self
            .index
            .entries
            .keys()
            .filter(|k| k.starts_with(&format!("{old_rel}/")))
            .cloned()
            .collect();
        for rel in &inside {
            self.save_rel(rel);
        }
        if let Err(err) = vaultfs::rename(&self.index.root, old_rel, &new_rel) {
            self.status_msg = err;
            return;
        }
        let pairs = self.index.rename_prefix(old_rel, &new_rel);
        self.apply_renamed_pairs(&pairs);
        self.tree_sel.remap_prefix(old_rel, &new_rel);
        self.rewrite_links_for_pairs(&pairs);
        self.collapsed_dirs = self
            .collapsed_dirs
            .iter()
            .map(|d| {
                if d == old_rel {
                    new_rel.clone()
                } else if let Some(rest) = d.strip_prefix(&format!("{old_rel}/")) {
                    format!("{new_rel}/{rest}")
                } else {
                    d.clone()
                }
            })
            .collect();
        self.status_msg = format!("已重命名文件夹为 {new_name}");
        self.persist_workspace();
    }

    /// Move a whole folder to vault .trash (recoverable).
    fn delete_folder(&mut self, rel: &str) {
        let inside: Vec<String> = self
            .index
            .entries
            .keys()
            .filter(|k| k.starts_with(&format!("{rel}/")))
            .cloned()
            .collect();
        for note in &inside {
            self.save_rel(note);
        }
        let name = rel.rsplit('/').next().unwrap_or(rel);
        let mut target = format!(".trash/{name}");
        let mut n = 1;
        while self.index.root.join(&target).exists() {
            n += 1;
            target = format!(".trash/{name}.{n}");
        }
        // .trash may not exist yet for a folder move.
        let _ = vaultfs::create_dir(&self.index.root, ".trash");
        match vaultfs::rename(&self.index.root, rel, &target) {
            Ok(()) => {
                let removed = self.index.remove_prefix(rel);
                for note in &removed {
                    self.bookmarks.retain(|b| b != note);
                    for hist in self.histories.values_mut() {
                        hist.remove(note);
                    }
                    self.editors.retain(|(_, r), _| r != note);
                    fn strip(node: &mut Node, rel: &str) {
                        match node {
                            Node::Leaf(l) => {
                                l.tabs.retain(|t| t != rel);
                                l.pinned.retain(|t| t != rel);
                                if l.active >= l.tabs.len() {
                                    l.active = l.tabs.len().saturating_sub(1);
                                }
                            }
                            Node::Split { a, b, .. } => {
                                strip(a, rel);
                                strip(b, rel);
                            }
                        }
                    }
                    strip(&mut self.layout, note);
                }
                self.tree_sel
                    .selected
                    .retain(|r| !tree_select::is_within(r, rel));
                if self
                    .tree_sel
                    .cursor
                    .as_deref()
                    .map(|c| tree_select::is_within(c, rel))
                    .unwrap_or(false)
                {
                    self.tree_sel.cursor = None;
                }
                if self
                    .tree_sel
                    .anchor
                    .as_deref()
                    .map(|c| tree_select::is_within(c, rel))
                    .unwrap_or(false)
                {
                    self.tree_sel.anchor = None;
                }
                self.collapsed_dirs
                    .retain(|d| !tree_select::is_within(d, rel));
                self.save_bookmarks();
                self.status_msg = format!("已将文件夹 {rel} 移入 .trash");
                self.persist_workspace();
            }
            Err(err) => self.status_msg = err,
        }
    }

    fn render_left(&self, cx: &mut Context<Self>) -> Div {
        // View switchers live in the topbar; below it sits the file-tree
        // tool row (new note / new folder / sort / collapse all).
        let t = self.theme();
        let tool_row = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(8.))
            .pt(px(6.))
            .pb(px(2.))
            .flex_none()
            .child(
                icon_button(
                    &t,
                    "tool-new-note",
                    "pen-line",
                    false,
                    &format!("新建笔记{}", self.hotkey_suffix("new-note")),
                )
                .on_click(
                    cx.listener(|this, _, _, cx| this.run_action(CommandAction::NewNote, cx)),
                ),
            )
            .child(
                icon_button(
                    &t,
                    "tool-new-qdoc",
                    "layout-grid",
                    false,
                    "新建富文档（块编辑器）",
                )
                .on_click(
                    cx.listener(|this, _, _, cx| this.run_action(CommandAction::NewQDoc, cx)),
                ),
            )
            .child(
                icon_button(&t, "tool-new-qbase", "table", false, "新建多维表").on_click(
                    cx.listener(|this, _, _, cx| this.run_action(CommandAction::NewQBase, cx)),
                ),
            )
            .child(
                icon_button(&t, "tool-new-folder", "folder-plus", false, "新建文件夹").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.new_folder();
                        cx.notify();
                    }),
                ),
            )
            .child(
                icon_button(
                    &t,
                    "tool-sort",
                    "arrow-up-narrow-wide",
                    self.sort_by_mtime,
                    "排序（名称/修改时间）",
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.sort_by_mtime = !this.sort_by_mtime;
                    this.status_msg = if this.sort_by_mtime {
                        "按修改时间排序".into()
                    } else {
                        "按名称排序".into()
                    };
                    this.persist_workspace();
                    cx.notify();
                })),
            )
            .child(
                icon_button(
                    &t,
                    "tool-collapse",
                    if self.all_dirs_collapsed() {
                        "chevrons-up-down"
                    } else {
                        "chevrons-down-up"
                    },
                    false,
                    if self.all_dirs_collapsed() {
                        "展开全部文件夹"
                    } else {
                        "折叠全部文件夹"
                    },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let mut dirs = Vec::new();
                    collect_dirs(&this.index.tree, &mut dirs);
                    if dirs.iter().all(|d| this.collapsed_dirs.contains(d)) {
                        this.collapsed_dirs.clear();
                    } else {
                        this.collapsed_dirs.extend(dirs);
                    }
                    this.persist_workspace();
                    cx.notify();
                })),
            )
            .child(
                icon_button(&t, "tool-locate", "crosshair", false, "定位当前文件").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.reveal_active_in_tree();
                        cx.notify();
                    }),
                ),
            );

        let body = match self.left_view {
            LeftView::Files => {
                if *self.tree_locate.borrow() {
                    *self.tree_locate.borrow_mut() = false;
                    if let Some(idx) = self.tree_row_index_of_active() {
                        self.tree_scroll.scroll_to_item(idx);
                    }
                }
                let root_drop = self
                    .tree_drag
                    .as_ref()
                    .filter(|d| d.active && d.target.as_deref() == Some(""))
                    .map(|d| tree_select::plan_move(&d.sources, "").is_ok());
                let mut tree = div()
                    .id("file-tree")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .track_scroll(&self.tree_scroll)
                    .px(px(4.))
                    .pb(px(12.))
                    .when_some(root_drop, |d, valid| {
                        d.bg(if valid {
                            rgb(t.accent).opacity(0.08)
                        } else {
                            rgb(0xe5534b).opacity(0.06)
                        })
                    })
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                        if this.tree_drag_hover_root(
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                        ) {
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            // Rows stop propagation via their own menu;
                            // reaching here means blank tree area.
                            if this.context_menu.is_none() {
                                this.tree_blank_menu(
                                    f32::from(event.position.x),
                                    f32::from(event.position.y),
                                );
                                cx.notify();
                            }
                        }),
                    )
                    .children(self.render_tree_nodes(
                        &sort_tree(&self.index.tree, self.sort_by_mtime, &self.index),
                        0,
                        cx,
                    ));
                if self.index.tree.is_empty() {
                    tree = tree.child(
                        div()
                            .px(px(12.))
                            .py(px(16.))
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(self.ui_fs()))
                                    .text_color(c(self.theme().text_muted))
                                    .child("这个 Vault 还没有笔记"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(c(self.theme().text_faint))
                                    .child(format!(
                                        "按 {} 新建第一篇，或右键空白处新建。",
                                        self.hotkey_label("new-note")
                                    )),
                            ),
                    );
                }
                let handle = self.tree_scroll.clone();
                self.scroll_wrap("file-tree", &handle, tree.into_any_element(), cx)
            }
            LeftView::Search => {
                // Title + full-text search over the resident index.
                // Empty query shows a hint, never the whole vault.
                let mut results: Vec<Stateful<Div>> = Vec::new();
                if self.search_query.trim().is_empty() {
                    results.push(
                        div()
                            .id("search-hint")
                            .px(px(10.))
                            .py(px(6.))
                            .text_size(px(self.ui_fs()))
                            .text_color(c(self.theme().text_faint))
                            .child(format!(
                                "输入关键词搜索全库（{}），#标签 按标签筛选，↑↓ 选择、回车打开。",
                                self.hotkey_label("global-search")
                            )),
                    );
                } else {
                    let hits = {
                        let mut cache = self.search_cache.borrow_mut();
                        let stale = cache
                            .as_ref()
                            .map(|(q, gen, _)| {
                                q != &self.search_query || *gen != self.index.generation
                            })
                            .unwrap_or(true);
                        if stale {
                            *cache = Some((
                                self.search_query.clone(),
                                self.index.generation,
                                self.index.search(&self.search_query, 100),
                            ));
                        }
                        cache.as_ref().unwrap().2.clone()
                    };
                    for (i, hit) in hits.iter().enumerate() {
                        let rel = hit.rel_path.clone();
                        let query = self.search_query.clone();
                        let selected = i == self.search_index;
                        let meta = if hit.hits > 0 {
                            format!("{} · {} 处匹配", hit.rel_path, hit.hits)
                        } else {
                            hit.rel_path.clone()
                        };
                        results.push(
                            div()
                                .id(SharedString::from(format!("search-{rel}")))
                                .px(px(10.))
                                .py(px(6.))
                                .rounded(px(4.))
                                .when(selected, |d| d.bg(c(self.theme().bg_active)))
                                .hover(|s| s.bg(c(self.theme().bg_hover)))
                                .child(
                                    div()
                                        .text_size(px(self.ui_fs()))
                                        .text_color(c(self.theme().text))
                                        .child(highlighted_text(
                                            &hit.title,
                                            &self.search_query,
                                            &self.theme(),
                                        )),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(c(self.theme().text_faint))
                                        .child(meta),
                                )
                                .when(!hit.snippet.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .mt(px(2.))
                                            .text_size(px(12.))
                                            .text_color(c(self.theme().text_muted))
                                            .child(highlighted_text(
                                                &hit.snippet,
                                                &self.search_query,
                                                &self.theme(),
                                            )),
                                    )
                                })
                                .on_mouse_move(cx.listener(
                                    move |this, _: &MouseMoveEvent, _, cx| {
                                        if this.search_index != i {
                                            this.search_index = i;
                                            cx.notify();
                                        }
                                    },
                                ))
                                .on_mouse_down(
                                    MouseButton::Middle,
                                    cx.listener({
                                        let rel = rel.clone();
                                        let query = query.clone();
                                        move |this, _: &MouseDownEvent, _, cx| {
                                            this.open_search_hit(&rel, &query, true);
                                            cx.notify();
                                        }
                                    }),
                                )
                                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                    let mods = event.modifiers();
                                    this.open_search_hit(
                                        &rel,
                                        &query,
                                        mods.control || mods.platform,
                                    );
                                    cx.notify();
                                })),
                        );
                    }
                    if results.is_empty() {
                        results.push(
                            div()
                                .id("search-empty")
                                .px(px(10.))
                                .py(px(6.))
                                .text_size(px(self.ui_fs()))
                                .text_color(c(self.theme().text_faint))
                                .child(if self.index.ready {
                                    "无匹配结果".to_string()
                                } else {
                                    "索引构建中…".to_string()
                                }),
                        );
                    }
                }
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("global-search-input")
                            .mx(px(10.))
                            .mb(px(8.))
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .bg(c(self.theme().bg_primary))
                            .border_1()
                            .border_color(c(if self.search_focused {
                                self.theme().accent
                            } else {
                                self.theme().border
                            }))
                            .cursor(CursorStyle::IBeam)
                            .text_size(px(self.ui_fs()))
                            .text_color(c(if self.search_query.is_empty() {
                                self.theme().text_faint
                            } else {
                                self.theme().text
                            }))
                            .child(if self.search_query.is_empty() {
                                "搜索…".to_string()
                            } else if self.search_focused {
                                format!("{}▏", self.search_query)
                            } else {
                                self.search_query.clone()
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.set_active_input(ActiveInput::Search);
                                    cx.notify();
                                }),
                            ),
                    )
                    .child({
                        let handle = self.search_scroll.clone();
                        self.scroll_wrap(
                            "search-results",
                            &handle,
                            div()
                                .id("search-results")
                                .flex_1()
                                .min_h(px(0.))
                                .overflow_y_scroll()
                                .track_scroll(&handle)
                                .px(px(4.))
                                .children(results)
                                .into_any_element(),
                            cx,
                        )
                    })
                    .into_any_element()
            }
            LeftView::Assets => self.render_assets_panel(cx),
            LeftView::Bookmarks => {
                let mut items = Vec::new();
                if self.bookmarks.is_empty() {
                    items.push(
                        div()
                            .id("bookmarks-empty")
                            .px(px(10.))
                            .py(px(6.))
                            .text_size(px(self.ui_fs()))
                            .text_color(c(self.theme().text_faint))
                            .child("暂无收藏（右键标签页 → 收藏）"),
                    );
                }
                for rel in self.bookmarks.clone() {
                    let title = self
                        .index
                        .entries
                        .get(&rel)
                        .map(|n| n.title.clone())
                        .unwrap_or_else(|| index::title_of(&rel));
                    let rel2 = rel.clone();
                    items.push(
                        div()
                            .id(SharedString::from(format!("bookmark-{rel}")))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(4.))
                            .hover(|s| s.bg(c(self.theme().bg_hover)))
                            .child(icon("bookmark", 14., c(self.theme().accent)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .truncate()
                                    .text_size(px(self.ui_fs()))
                                    .text_color(c(self.theme().text))
                                    .child(title),
                            )
                            .on_mouse_down(
                                MouseButton::Middle,
                                cx.listener({
                                    let rel2 = rel2.clone();
                                    move |this, _: &MouseDownEvent, _, cx| {
                                        this.open_note_new_tab(&rel2);
                                        cx.notify();
                                    }
                                }),
                            )
                            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                let mods = event.modifiers();
                                this.open_note_click(&rel2, mods.control || mods.platform);
                                cx.notify();
                            })),
                    );
                }
                let handle = self.bookmarks_scroll.clone();
                self.scroll_wrap(
                    "bookmarks",
                    &handle,
                    div()
                        .id("bookmarks")
                        .flex_1()
                        .min_h(px(0.))
                        .overflow_y_scroll()
                        .track_scroll(&handle)
                        .px(px(4.))
                        .children(items)
                        .into_any_element(),
                    cx,
                )
            }
        };

        div()
            .w(px(self.left_width))
            .flex_none()
            .flex()
            .flex_col()
            .bg(c(self.theme().bg_secondary))
            // No border_r here: the full-height resize overlay draws
            // the single 1px divider; a root border next to it read
            // as a double/thick line (Mac feedback 2026-12-24).
            .when(self.left_view == LeftView::Files, |d| d.child(tool_row))
            .when(self.left_view != LeftView::Files, |d| {
                d.child(div().h(px(8.)).flex_none())
            })
            .child(body)
            .child(
                div()
                    .id("vault-switcher-entry")
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .h(px(40.))
                    .border_t_1()
                    .border_color(c(self.theme().border))
                    .cursor_pointer()
                    .hover(|d| d.bg(c(self.theme().bg_hover)))
                    .child(icon("vault", 16., c(self.theme().text_muted)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .text_size(px(self.ui_fs()))
                            .text_color(c(self.theme().text))
                            .font_weight(FontWeight::MEDIUM)
                            .child(self.index.name.clone()),
                    )
                    .child(icon("chevrons-up-down", 14., c(self.theme().text_faint)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.vault_switcher_open = !this.vault_switcher_open;
                        this.vault_switcher_mode = "list";
                        this.vault_switch_error = None;
                        cx.notify();
                    })),
            )
    }

    /// Tab bar, Obsidian style (32px header): the active tab is
    /// editor-colored, top-rounded, side-bordered, and its bottom is
    /// flush with the editor — the header bottom border breaks under
    /// it (no line). Inactive tabs are transparent/muted with faint
    /// vertical separators and a hover pill. Tabs compress to a 44px
    /// floor when they overflow; "+" and the chevron stay reachable.
    fn render_tabs(
        &self,
        leaf: &Leaf,
        origin_x: f32,
        origin_y: f32,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let focused = leaf.id == self.focused_leaf;
        let t = self.theme();
        let leaf_id = leaf.id;
        let n = leaf.tabs.len() + if leaf.graph { 1 } else { 0 };
        // Reserve: left pad 6 + "+" 24 + gap + chevron 24 + right pad 4.
        let avail = (width - 62.).max(44.);
        let tab_w = if n == 0 {
            120.
        } else {
            // Tabs shrink below the old 44px floor; the wrap below
            // clips any remainder so "+" and chevron never clip.
            ((avail - 2. * n as f32) / n as f32).clamp(28., 200.)
        };
        self.tab_bar_rects
            .borrow_mut()
            .insert(leaf_id, (origin_x, origin_y, width, tab_w));
        let active_idx = if leaf.graph {
            Some(leaf.tabs.len())
        } else if leaf.tabs.is_empty() {
            None
        } else {
            Some(leaf.active)
        };
        // Bottom border segments (break under the active tab).
        let (seg_left_w, seg_right_x) = match active_idx {
            Some(ai) => {
                let ax = 6. + ai as f32 * (tab_w + 2.);
                (ax, ax + tab_w)
            }
            None => (width, width),
        };
        let mut bar = div()
            .relative()
            .flex()
            .items_end()
            .gap(px(2.))
            .pr(px(4.))
            .h(px(32.))
            .flex_none()
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .left(px(0.))
                    .bottom(px(0.))
                    .w(px(seg_left_w))
                    .h(px(1.))
                    .bg(c(t.border)),
            )
            .when(seg_right_x < width, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(seg_right_x))
                        .bottom(px(0.))
                        .w(px(width - seg_right_x))
                        .h(px(1.))
                        .bg(c(t.border)),
                )
            });

        // Tabs live in a clipping flex-1 wrap; "+" and the chevron
        // sit outside it and stay reachable at any tab count.
        let mut tabs_wrap = div()
            .relative()
            .flex()
            .items_end()
            .gap(px(2.))
            .pl(px(6.))
            .flex_1()
            .min_w(px(0.))
            .overflow_hidden();
        for (i, rel) in leaf.tabs.iter().enumerate() {
            let (title, tab_icon) = if is_empty_tab(rel) {
                ("新标签页".to_string(), "file-plus".to_string())
            } else if let Some((pid, vid)) = parse_plugin_tab(rel) {
                self.plugin_view_title(&pid, &vid)
            } else {
                (
                    self.index
                        .entries
                        .get(rel)
                        .map(|n| n.title.clone())
                        .unwrap_or_else(|| index::title_of(rel)),
                    if rel.ends_with(".sqlite") {
                        "table".to_string()
                    } else if rel.ends_with(".base") {
                        "database".to_string()
                    } else if rel.ends_with(".canvas") {
                        "layout-dashboard".to_string()
                    } else {
                        "file".to_string()
                    },
                )
            };
            let is_active = i == leaf.active && !leaf.graph;
            let pinned = leaf.is_pinned(rel);
            let dragging_this = self
                .tab_drag
                .as_ref()
                .map(|d| d.active && d.leaf == leaf_id && d.idx == i)
                .unwrap_or(false);
            // Faint separator before inactive tabs not adjacent to active.
            if i > 0 && !is_active && active_idx != Some(i - 1) {
                tabs_wrap = tabs_wrap.child(
                    div()
                        .flex_none()
                        .w(px(1.))
                        .h(px(16.))
                        .mb(px(8.))
                        .ml(px(-2.))
                        .mr(px(-1.))
                        .bg(c(t.border)),
                );
            }
            let group = format!("tab-group-{leaf_id}-{i}");
            let rel_down = rel.clone();
            let title_down = title.clone();
            // Freshly opened tab fades in (L3 micro-animation;
            // close has no exit animation, see anim.rs).
            let fade = self
                .tab_fade
                .as_ref()
                .filter(|(leaf, tab_rel, _)| *leaf == leaf_id && tab_rel == rel)
                .map(|(_, _, at)| anim::fade_at(at.elapsed().as_millis(), anim::TAB_FADE_MS));
            let mut tab = div()
                .id(SharedString::from(format!("tab-{leaf_id}-{i}")))
                .group(group.clone())
                .flex()
                .items_center()
                .gap(px(5.))
                .w(px(tab_w))
                .flex_none()
                .pl(px(9.))
                .pr(px(4.))
                .when(dragging_this, |d| d.opacity(0.35))
                .when_some(fade, |d, opacity| d.opacity(opacity));
            if is_active {
                tab = tab
                    .h(px(28.))
                    .rounded_t(px(7.))
                    .bg(c(t.bg_primary))
                    .border_l_1()
                    .border_r_1()
                    .border_t_1()
                    .border_color(c(t.border));
            } else {
                tab = tab
                    .h(px(26.))
                    .mb(px(3.))
                    .rounded(px(6.))
                    .hover(|s| s.bg(c(t.bg_hover)));
            }
            tab = tab
                .child(icon(
                    &tab_icon,
                    14.,
                    c(if is_active && focused {
                        t.accent
                    } else {
                        t.text_faint
                    }),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(px(self.ui_fs()))
                        .text_color(c(if is_active && focused {
                            t.text
                        } else {
                            t.text_muted
                        }))
                        .child(title),
                )
                .when(pinned, |d| d.child(icon("pin", 11., c(t.text_faint))))
                .child(
                    div()
                        .id(SharedString::from(format!("tab-close-{leaf_id}-{i}")))
                        .size(px(18.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .opacity(if is_active { 1. } else { 0. })
                        .group_hover(group, |s| s.opacity(1.))
                        .hover(|s| s.bg(c(t.bg_active)))
                        .child(icon("x", 12., c(t.text_muted)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _: &MouseDownEvent, _, cx| {
                                // Don't start a tab drag / activate.
                                cx.stop_propagation();
                            }),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.set_focus(leaf_id);
                            this.close_tab(leaf_id, i);
                            cx.notify();
                        })),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.tab_drag = Some(TabDrag {
                            leaf: leaf_id,
                            idx: i,
                            rel: rel_down.clone(),
                            title: title_down.clone(),
                            start_x: f32::from(event.position.x),
                            start_y: f32::from(event.position.y),
                            x: f32::from(event.position.x),
                            y: f32::from(event.position.y),
                            active: false,
                            target: None,
                        });
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                        this.set_focus(leaf_id);
                        this.close_tab(leaf_id, i);
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.set_focus(leaf_id);
                        if let Some(l) = this.layout.leaf_mut(leaf_id) {
                            l.active = i;
                            l.graph = false;
                        }
                        this.tab_context_menu(
                            leaf_id,
                            i,
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                        );
                        cx.notify();
                    }),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.suppress_tab_click {
                        this.suppress_tab_click = false;
                        return;
                    }
                    this.set_focus(leaf_id);
                    let prev = this
                        .layout
                        .leaf(leaf_id)
                        .and_then(|l| l.active_tab().map(|s| s.to_string()));
                    let target = this
                        .layout
                        .leaf(leaf_id)
                        .and_then(|l| l.tabs.get(i).cloned());
                    if let Some(l) = this.layout.leaf_mut(leaf_id) {
                        l.active = i;
                        l.graph = false;
                    }
                    if let Some(target) = target {
                        this.record_history(leaf_id, prev, &target);
                        this.touch_recent(&target);
                    }
                    this.context_menu = None;
                    this.clear_active_input();
                    this.persist_workspace();
                    cx.notify();
                }));
            tabs_wrap = tabs_wrap.child(tab);
        }
        if leaf.graph {
            tabs_wrap = tabs_wrap.child(
                div()
                    .id(SharedString::from(format!("tab-{leaf_id}-graph")))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .w(px(tab_w))
                    .flex_none()
                    .pl(px(9.))
                    .pr(px(4.))
                    .h(px(28.))
                    .rounded_t(px(7.))
                    .bg(c(t.bg_primary))
                    .border_l_1()
                    .border_r_1()
                    .border_t_1()
                    .border_color(c(t.border))
                    .child(icon(
                        "graph",
                        14.,
                        c(if focused { t.accent } else { t.text_faint }),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(12.))
                            .text_color(c(if focused { t.text } else { t.text_muted }))
                            .child("图谱"),
                    ),
            );
        }
        // Drop indicator for reorder drags targeting this bar.
        if let Some(drag) = &self.tab_drag {
            if drag.active {
                if let Some(TabDrop::Reorder { leaf: dl, insert }) = drag.target {
                    if dl == leaf_id {
                        let ix = 6. + insert as f32 * (tab_w + 2.) - 2.;
                        bar = bar.child(
                            div()
                                .absolute()
                                .left(px(ix))
                                .top(px(4.))
                                .w(px(2.))
                                .h(px(24.))
                                .rounded(px(1.))
                                .bg(c(t.accent)),
                        );
                    }
                }
            }
        }
        bar.child(
            tabs_wrap.child(
                // Blank tab-bar area: double-click creates a note (Obsidian).
                div()
                    .id(SharedString::from(format!("tab-bar-blank-{leaf_id}")))
                    .flex_1()
                    .min_w(px(4.))
                    .h_full()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            if event.click_count >= 2 {
                                this.set_focus(leaf_id);
                                this.run_action(CommandAction::NewNote, cx);
                            }
                        }),
                    ),
            ),
        )
        .child(with_tooltip(
            div()
                .id(SharedString::from(format!("tab-new-{leaf_id}")))
                .size(px(24.))
                .flex_none()
                .mb(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .hover(|s| s.bg(c(t.bg_hover)))
                .child(icon("plus", 16., c(t.text_muted)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_focus(leaf_id);
                    this.new_empty_tab();
                    cx.notify();
                })),
            &t,
            format!("新标签页{}", self.hotkey_suffix("new-tab")),
        ))
        .child(with_tooltip(
            div()
                .id(SharedString::from(format!("tab-list-{leaf_id}")))
                .size(px(24.))
                .flex_none()
                .mb(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .hover(|s| s.bg(c(t.bg_hover)))
                .child(icon("chevron-down", 16., c(t.text_muted)))
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    let pos = event.position();
                    this.tab_list_menu(leaf_id, f32::from(pos.x), f32::from(pos.y));
                    cx.notify();
                })),
            &t,
            "标签页列表".to_string(),
        ))
    }
    /// Second header row inside a leaf (Obsidian view header):
    /// back/forward (per-leaf history), breadcrumb title,
    /// reading/editing toggle and the "…" menu.
    fn render_view_header(&self, leaf: &Leaf, cx: &mut Context<Self>) -> Div {
        let t = self.theme();
        let leaf_id = leaf.id;
        let _focused = leaf_id == self.focused_leaf;
        let crumb = if leaf.graph {
            "图谱".to_string()
        } else if let Some((pid, vid)) = leaf.active_tab().and_then(|rel| parse_plugin_tab(rel)) {
            self.registry
                .view(&pid, &vid)
                .map(|v| v.title.clone())
                .unwrap_or(vid)
        } else if leaf.active_tab().map(|r| is_empty_tab(r)).unwrap_or(false) {
            "新标签页".to_string()
        } else if let Some(rel) = leaf.active_tab() {
            let title = self
                .index
                .entries
                .get(rel)
                .map(|n| n.title.clone())
                .unwrap_or_else(|| index::title_of(rel));
            match rel.rsplit_once('/') {
                Some((folder, _)) => format!("{folder} / {title}"),
                None => title,
            }
        } else {
            String::new()
        };
        let can_back = self.can_go_back(leaf_id);
        let can_forward = self.can_go_forward(leaf_id);
        let nav_btn = |id: String,
                       name: &'static str,
                       enabled: bool,
                       tip: String,
                       back: bool,
                       cx: &mut Context<Self>| {
            with_tooltip(
                div()
                    .id(SharedString::from(id))
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .when(enabled, |d| d.hover(|s| s.bg(c(t.bg_hover))))
                    .child(icon(
                        name,
                        16.,
                        c(if enabled { t.text_muted } else { t.text_faint }),
                    )),
                &t,
                tip,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if enabled {
                    this.navigate_history(leaf_id, back);
                    cx.notify();
                }
            }))
        };
        div()
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(10.))
            .h(px(40.))
            .flex_none()
            .child(nav_btn(
                format!("nav-back-{leaf_id}"),
                "arrow-left",
                can_back,
                format!("后退{}", self.hotkey_suffix("history-back")),
                true,
                cx,
            ))
            .child(nav_btn(
                format!("nav-forward-{leaf_id}"),
                "arrow-right",
                can_forward,
                format!("前进{}", self.hotkey_suffix("history-forward")),
                false,
                cx,
            ))
            .child(
                div()
                    .ml(px(6.))
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_size(px(self.ui_fs()))
                    .text_color(c(t.text_muted))
                    .child(crumb),
            )
            .child(
                icon_button(
                    &t,
                    format!("view-mode-{leaf_id}"),
                    // Icon shows the mode you switch TO (Obsidian).
                    match self.mode_of(leaf_id) {
                        EditorMode::Reading => "pen",
                        EditorMode::LivePreview | EditorMode::Source => "book-open",
                    },
                    self.mode_of(leaf_id) != EditorMode::Reading,
                    &format!(
                        "{}{}",
                        if self.mode_of(leaf_id) == EditorMode::Reading {
                            "编辑"
                        } else {
                            "阅读"
                        },
                        self.hotkey_suffix("toggle-edit")
                    ),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_focus(leaf_id);
                    this.toggle_edit();
                    cx.notify();
                })),
            )
            .child(
                icon_button(
                    &t,
                    format!("view-more-{leaf_id}"),
                    "ellipsis",
                    false,
                    "更多选项",
                )
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    let pos = event.position();
                    this.set_focus(leaf_id);
                    this.more_context_menu(leaf_id, f32::from(pos.x), f32::from(pos.y));
                    cx.notify();
                })),
            )
    }

    /// Reading-mode inline text: wikilinks / external links / tags
    /// are clickable (plain = follow, Ctrl/Cmd or middle = new tab),
    /// hover shows hand + underline, drag selects text for copying.
    fn interactive_spans(
        &self,
        spans: &[Span],
        leaf_id: u64,
        rel: &str,
        block_idx: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.interactive_spans_at(spans, leaf_id, rel, block_idx, 0, cx)
    }

    /// `text_base` is this text's byte offset inside the block's
    /// plain text (callout body lines); selection points are in
    /// block space, hover indices in local space.
    fn interactive_spans_at(
        &self,
        spans: &[Span],
        leaf_id: u64,
        rel: &str,
        block_idx: usize,
        text_base: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let mut text = String::new();
        let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
        let mut click_ranges: Vec<Range<usize>> = Vec::new();
        let mut targets: Vec<(String, bool, bool)> = Vec::new(); // (target, external, is_tag)
        let hover_range = self
            .reading_hover_link
            .as_ref()
            .filter(|(leaf, block, _)| *leaf == leaf_id && *block == block_idx)
            .map(|(_, _, r)| r.clone());
        // Selection range in this text's local offset space.
        let plain_len: usize = spans.iter().map(|s| s.text.len()).sum();
        let sel_range = self.reading_sel.as_ref().and_then(|sel| {
            if sel.leaf != leaf_id || sel.rel != rel {
                return None;
            }
            let block_range =
                reading::range_for_block(sel.anchor, sel.head, block_idx, text_base + plain_len)?;
            let from = block_range.start.max(text_base) - text_base;
            let to = block_range.end.min(text_base + plain_len) - text_base;
            if from < to {
                Some(from..to)
            } else {
                None
            }
        });
        for span in spans {
            let start = text.len();
            text.push_str(&span.text);
            let end = text.len();
            if end == start {
                continue;
            }
            let mut style = HighlightStyle::default();
            let mut styled = false;
            if span.bold {
                style.font_weight = Some(FontWeight::BOLD);
                styled = true;
            }
            if span.italic {
                style.font_style = Some(FontStyle::Italic);
                styled = true;
            }
            if span.link.is_some() {
                style.color = Some(c(t.accent));
                styled = true;
                click_ranges.push(start..end);
                targets.push((span.link.clone().unwrap(), span.external, false));
                if hover_range.as_ref() == Some(&(start..end)) {
                    style.underline = Some(UnderlineStyle {
                        color: Some(c(t.accent)),
                        thickness: px(1.),
                        wavy: false,
                    });
                }
            }
            if span.tag {
                style.color = Some(c(t.accent));
                style.background_color = Some(rgb(t.accent_deep).opacity(0.18).into());
                styled = true;
                click_ranges.push(start..end);
                targets.push((span.text.trim_start_matches('#').to_string(), false, true));
                if hover_range.as_ref() == Some(&(start..end)) {
                    style.underline = Some(UnderlineStyle {
                        color: Some(c(t.accent)),
                        thickness: px(1.),
                        wavy: false,
                    });
                }
            }
            if span.code {
                style.color = Some(c(t.inline_code_fg));
                style.background_color = Some(c(t.inline_code_bg));
                styled = true;
            }
            if span.highlight {
                style.background_color = Some(rgb(0x8a6d00).opacity(0.45).into());
                styled = true;
            }
            if styled {
                highlights.push((start..end, style));
            }
        }
        let highlights = match &sel_range {
            Some(sel) => apply_selection_bg(
                highlights,
                sel.clone(),
                text.len(),
                rgb(t.accent_deep).opacity(0.45).into(),
            ),
            None => highlights,
        };
        let plain = text.clone();
        let entity = cx.entity();
        let click_entity = entity.clone();
        let hover_entity = entity.clone();
        let hover_ranges = click_ranges.clone();
        let rel_hover = rel.to_string();
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hasher::write(&mut hasher, text.as_bytes());
        let text_hash = std::hash::Hasher::finish(&hasher);
        let interactive = InteractiveText::new(
            SharedString::from(format!("reading-{leaf_id}-{block_idx}-{text_hash:x}")),
            StyledText::new(text).with_highlights(highlights),
        )
        .on_click(click_ranges, move |ix, _window, app| {
            let Some((target, external, is_tag)) = targets.get(ix).cloned() else {
                return;
            };
            click_entity.update(app, |this, cx| {
                // A drag-selection ending on a link must not follow it.
                let dragged = this
                    .reading_sel
                    .as_ref()
                    .map(|sel| sel.anchor != sel.head)
                    .unwrap_or(false);
                if dragged {
                    return;
                }
                let new_tab = this.pending_link_new_tab;
                this.pending_link_new_tab = false;
                if is_tag {
                    this.search_for_tag(&target);
                } else {
                    this.follow_link(&target, external, new_tab);
                }
                cx.notify();
            });
        })
        .on_hover(move |index, event, _window, app| {
            hover_entity.update(app, |this, cx| {
                let mut changed = false;
                // Hover link underline state.
                let new_hover = index.and_then(|ix| {
                    hover_ranges
                        .iter()
                        .find(|r| r.contains(&ix))
                        .map(|r| (leaf_id, block_idx, r.clone()))
                });
                if this.reading_hover_link != new_hover {
                    this.reading_hover_link = new_hover;
                    changed = true;
                }
                // Drag selection: anchor stays where the drag
                // started, head follows across blocks (L3).
                if event.pressed_button == Some(MouseButton::Left) {
                    if let Some(ix) = index {
                        let point =
                            reading::SelPoint::new(block_idx, text_base + ix.min(plain.len()));
                        match &mut this.reading_sel {
                            Some(sel) if sel.leaf == leaf_id && sel.rel == rel_hover => {
                                if sel.head != point {
                                    sel.head = point;
                                    changed = true;
                                }
                            }
                            _ => {
                                this.reading_sel = Some(ReadingSel {
                                    leaf: leaf_id,
                                    rel: rel_hover.clone(),
                                    anchor: point,
                                    head: point,
                                });
                                changed = true;
                            }
                        }
                    }
                }
                if changed {
                    cx.notify();
                }
            });
        });
        div()
            .id(SharedString::from(format!(
                "reading-wrap-{leaf_id}-{block_idx}-{text_hash:x}"
            )))
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.pending_link_new_tab = event.modifiers.control || event.modifiers.platform;
                    if !event.modifiers.shift {
                        // Fresh click clears any old selection; a drag
                        // re-creates it via on_hover.
                        if this
                            .reading_sel
                            .as_ref()
                            .map(|sel| sel.anchor != sel.head)
                            .unwrap_or(false)
                        {
                            this.reading_sel = None;
                            cx.notify();
                        }
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _: &MouseDownEvent, _, _| {
                    this.pending_link_new_tab = true;
                }),
            )
            .child(interactive)
            .into_any_element()
    }

    fn render_block(
        &self,
        block: &Block,
        leaf_id: u64,
        rel: &str,
        block_idx: usize,
        // (folded, hidden line count) when this heading/list item
        // is foldable in reading mode.
        fold_info: Option<(bool, usize)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let fs = self.settings.editor_font_size;
        match block {
            Block::Properties(props) => {
                if !self.settings.show_properties {
                    return div();
                }
                let mut rows = vec![div()
                    .text_size(px(12.))
                    .text_color(c(self.theme().text_faint))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("属性")];
                for (k, v) in props {
                    rows.push(
                        div()
                            .flex()
                            .gap(px(12.))
                            .child(
                                div()
                                    .w(px(90.))
                                    .flex_none()
                                    .text_size(px(self.ui_fs()))
                                    .text_color(c(self.theme().text_muted))
                                    .child(k.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(self.ui_fs()))
                                    .text_color(c(self.theme().text))
                                    .child(v.clone()),
                            ),
                    );
                }
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .mb(px(20.))
                    .pb(px(14.))
                    .border_b_1()
                    .border_color(c(self.theme().border))
                    .children(rows)
            }
            Block::Heading { level, spans, line } => {
                let scale = fs / 16.;
                let (size, mt, mb) = match level {
                    1 => (28. * scale, 6., 14.),
                    2 => (22. * scale, 26., 10.),
                    3 => (18. * scale, 20., 8.),
                    _ => (15. * scale, 16., 6.),
                };
                let group = format!("reading-fold-{leaf_id}-{line}");
                let mut el = div()
                    .relative()
                    .group(group.clone())
                    .mt(px(mt))
                    .mb(px(mb))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(size))
                            .line_height(px(size * 1.35))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(self.theme().text))
                            .child(self.interactive_spans(spans, leaf_id, rel, block_idx, cx)),
                    );
                if let Some((folded, hidden)) = fold_info {
                    el = el.child(self.fold_arrow(
                        rel,
                        *line,
                        folded,
                        -22.,
                        (size * 1.35 - 18.) / 2.,
                        &group,
                        cx,
                    ));
                    if folded {
                        el = el.child(
                            div()
                                .flex_none()
                                .px(px(7.))
                                .py(px(1.))
                                .rounded_full()
                                .bg(c(self.theme().bg_active))
                                .text_size(px(12.))
                                .text_color(c(self.theme().text_muted))
                                .child(format!("\u{2026} {hidden} 行")),
                        );
                    }
                }
                el
            }
            Block::Paragraph(spans) => div()
                .mb(px(14.))
                .text_size(px(fs))
                .line_height(px(fs * 1.625))
                .text_color(c(self.theme().text))
                .child(self.interactive_spans(spans, leaf_id, rel, block_idx, cx)),
            Block::ListItem {
                indent,
                ordered,
                checked,
                spans,
                line,
            } => {
                let task_line = *line;
                let task_rel = rel.to_string();
                let marker = match (checked, ordered) {
                    (Some(true), _) => div()
                        .id(SharedString::from(format!("task-{leaf_id}-{block_idx}")))
                        .size(px(16.))
                        .flex_none()
                        .mt(px(4.))
                        .rounded(px(4.))
                        .bg(c(self.theme().accent_deep))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .child(icon("check", 11., c(0xffffff)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_task_at_line(&task_rel, task_line, cx);
                        }))
                        .into_any_element(),
                    (Some(false), _) => div()
                        .id(SharedString::from(format!("task-{leaf_id}-{block_idx}")))
                        .size(px(16.))
                        .flex_none()
                        .mt(px(4.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(c(self.theme().text_faint))
                        .cursor_pointer()
                        .hover(|s| s.border_color(c(self.theme().accent)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_task_at_line(&task_rel, task_line, cx);
                        }))
                        .into_any_element(),
                    (None, Some(num)) => div()
                        .flex_none()
                        .w(px(20.))
                        .text_size(px(15.))
                        .text_color(c(self.theme().text_muted))
                        .child(num.clone())
                        .into_any_element(),
                    (None, None) => div()
                        .flex_none()
                        .w(px(20.))
                        .flex()
                        .justify_center()
                        .pt(px(10.))
                        .child(
                            div()
                                .size(px(5.))
                                .rounded_full()
                                .bg(c(self.theme().text_muted)),
                        )
                        .into_any_element(),
                };
                let group = format!("reading-fold-{leaf_id}-{line}");
                let mut el = div()
                    .relative()
                    .group(group.clone())
                    .flex()
                    .gap(px(8.))
                    .ml(px(*indent as f32 * 22.))
                    .mb(px(5.))
                    .child(marker)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(fs))
                            .line_height(px(fs * 1.56))
                            .text_color(c(if *checked == Some(true) {
                                self.theme().text_faint
                            } else {
                                self.theme().text
                            }))
                            .child(self.interactive_spans(spans, leaf_id, rel, block_idx, cx)),
                    );
                if let Some((folded, hidden)) = fold_info {
                    el = el.child(self.fold_arrow(rel, *line, folded, -20., 2., &group, cx));
                    if folded {
                        el = el.child(
                            div()
                                .flex_none()
                                .mt(px(2.))
                                .px(px(7.))
                                .py(px(1.))
                                .rounded_full()
                                .bg(c(self.theme().bg_active))
                                .text_size(px(12.))
                                .text_color(c(self.theme().text_muted))
                                .child(format!("\u{2026} {hidden} 行")),
                        );
                    }
                }
                el
            }
            Block::Quote(spans) => div()
                .flex()
                .mb(px(14.))
                .child(
                    div()
                        .w(px(3.))
                        .flex_none()
                        .rounded_full()
                        .bg(c(self.theme().accent_deep)),
                )
                .child(
                    div()
                        .flex_1()
                        .pl(px(14.))
                        .text_size(px(fs - 1.))
                        .line_height(px(fs * 1.56))
                        .text_color(c(self.theme().text_muted))
                        .child(self.interactive_spans(spans, leaf_id, rel, block_idx, cx)),
                ),
            Block::Callout { kind, title, body } => {
                // Obsidian callout kinds each carry their own icon/color.
                let (callout_icon, accent) = match kind.as_str() {
                    "note" => ("pen-line", 0x4aa8e0),
                    "abstract" | "summary" | "tldr" => ("clipboard-list", 0x4ac8e0),
                    "info" => ("info", 0x4aa8e0),
                    "todo" => ("circle-check", 0x4aa8e0),
                    "tip" | "hint" | "important" => ("flame", 0x2fb8a6),
                    "success" | "check" | "done" => ("check", 0x4caf7d),
                    "question" | "help" | "faq" => ("circle-help", 0xe8a13a),
                    "warning" | "caution" | "attention" => ("triangle-alert", 0xe8a13a),
                    "failure" | "fail" | "missing" => ("circle-x", 0xe5534b),
                    "danger" | "error" => ("zap", 0xe5534b),
                    "bug" => ("bug", 0xe5534b),
                    "example" => ("list", self.theme().accent),
                    "quote" | "cite" => ("quote", self.theme().accent),
                    _ => ("info", 0x4aa8e0),
                };
                let mut inner = vec![div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(icon(callout_icon, 15., c(accent)))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(accent))
                            .child(title.clone()),
                    )];
                let mut line_base = title.len() + 1;
                for line in body {
                    let line_len: usize = line.iter().map(|s| s.text.len()).sum();
                    inner.push(
                        div()
                            .text_size(px(15.))
                            .line_height(px(24.))
                            .text_color(c(self.theme().text))
                            .child(self.interactive_spans_at(
                                line, leaf_id, rel, block_idx, line_base, cx,
                            )),
                    );
                    line_base += line_len + 1;
                }
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .mb(px(16.))
                    .px(px(16.))
                    .py(px(12.))
                    .rounded(px(8.))
                    .bg(rgb(accent).opacity(0.09))
                    .border_l_2()
                    .border_color(c(accent))
                    .children(inner)
            }
            Block::Code { lang, text } => {
                if let Some((pid, schema)) = self.code_block_schema(lang, text) {
                    let view_id = format!("__codeblock:{lang}");
                    let handler = self.plugin_event_handler(&pid, &view_id, cx);
                    return div().mb(px(16.)).child(schema_ui::render_schema(
                        &schema,
                        &self.schema_theme(),
                        &self.plugin_input,
                        &handler,
                        schema_ui::SchemaScope {
                            plugin: &pid,
                            view: &view_id,
                        },
                    ));
                }
                {
                    let highlights: Vec<(Range<usize>, HighlightStyle)> =
                        markdown::highlight_code(lang, text)
                            .into_iter()
                            .map(|(range, kind)| {
                                let mut style = HighlightStyle::default();
                                style.color = Some(c(match kind {
                                    markdown::CodeToken::Keyword => 0xc792ea,
                                    markdown::CodeToken::Str => 0x9ece6a,
                                    markdown::CodeToken::Comment => self.theme().text_faint,
                                    markdown::CodeToken::Number => 0xe8a13a,
                                }));
                                if kind == markdown::CodeToken::Comment {
                                    style.font_style = Some(FontStyle::Italic);
                                }
                                (range, style)
                            })
                            .collect();
                    let code_text = text.clone();
                    div()
                        .group("code-block")
                        .relative()
                        .mb(px(16.))
                        .rounded(px(8.))
                        .bg(c(self.theme().code_bg))
                        .border_1()
                        .border_color(c(self.theme().border))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .px(px(14.))
                                .pt(px(8.))
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(px(11.))
                                        .text_color(c(self.theme().text_faint))
                                        .child(lang.clone()),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "code-copy-{leaf_id}-{block_idx}"
                                        )))
                                        .flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .px(px(6.))
                                        .py(px(2.))
                                        .rounded(px(5.))
                                        .cursor_pointer()
                                        .hover(|st| st.bg(c(self.theme().bg_hover)))
                                        .child(icon("copy", 12., c(self.theme().text_muted)))
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(c(self.theme().text_muted))
                                                .child("复制"),
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                code_text.clone(),
                                            ));
                                            this.status_msg = "代码已复制".to_string();
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .px(px(14.))
                                .pb(px(12.))
                                .pt(px(4.))
                                .font(mono_font())
                                .text_size(px(self.ui_fs()))
                                .line_height(px(20.))
                                .text_color(c(self.theme().code_fg))
                                .child(StyledText::new(text.clone()).with_highlights(highlights)),
                        )
                }
            }
            Block::Table { headers, rows } => {
                let header_row =
                    div()
                        .flex()
                        .bg(c(self.theme().bg_secondary))
                        .children(headers.iter().map(|h| {
                            div()
                                .flex_1()
                                .px(px(12.))
                                .py(px(8.))
                                .text_size(px(self.ui_fs()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(self.theme().text))
                                .child(h.clone())
                        }));
                let mut table = div()
                    .mb(px(16.))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(c(self.theme().border))
                    .child(header_row);
                for row in rows {
                    table = table.child(
                        div()
                            .flex()
                            .border_t_1()
                            .border_color(c(self.theme().border))
                            .children(row.iter().map(|cell| {
                                div()
                                    .flex_1()
                                    .px(px(12.))
                                    .py(px(7.))
                                    .text_size(px(self.ui_fs()))
                                    .text_color(c(self.theme().text_muted))
                                    .child(cell.clone())
                            })),
                    );
                }
                table
            }
            Block::Rule => div().my(px(18.)).h(px(1.)).bg(c(self.theme().border)),
            Block::Embed { target, .. } => div()
                .mb(px(14.))
                .text_size(px(self.ui_fs()))
                .text_color(c(self.theme().text_faint))
                .child(format!("嵌入：{target}")),
            Block::Image { src, .. } => div()
                .mb(px(14.))
                .text_size(px(self.ui_fs()))
                .text_color(c(self.theme().text_faint))
                .child(format!("图片：{src}")),
        }
    }

    /// The text editor surface (Live Preview / source). Lines are shaped
    /// with GPUI's text system (soft wrap at readable width); shaped
    /// lines are cached by content hash so typing only reshapes the
    /// edited line. The layout cache feeds mouse hit-testing and IME
    /// candidate-window bounds.
    /// Shape one line exactly (through the per-line cache).
    #[allow(clippy::too_many_arguments)]
    fn shape_line_entry(
        &self,
        line: &str,
        hide: bool,
        fold_suffix: &str,
        mode: EditorMode,
        inner_w: f32,
        fs: f32,
        window: &mut Window,
    ) -> LineLayoutCacheEntry {
        let line_key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            line.hash(&mut h);
            (inner_w as u32).hash(&mut h);
            ((fs * 10.) as u32).hash(&mut h);
            (mode as u8).hash(&mut h);
            hide.hash(&mut h);
            fold_suffix.hash(&mut h);
            h.finish()
        };
        if let Some(entry) = self.editor_line_cache.borrow().get(&line_key).cloned() {
            return entry;
        }
        let t = self.theme();
        let editor_font = if mode == EditorMode::Source {
            mono_font()
        } else {
            ui_font()
        };
        let display = display_line(line, hide);
        let heading_level = display.spans.iter().find_map(|(_, k)| match k {
            SpanKind::Heading(l) => Some(*l),
            _ => None,
        });
        let fs_line = if mode == EditorMode::LivePreview {
            match heading_level {
                Some(1) => fs * 1.75,
                Some(2) => fs * 1.45,
                Some(3) => fs * 1.25,
                Some(_) => fs * 1.1,
                None => fs,
            }
        } else {
            fs
        };
        let mut runs: Vec<TextRun> = Vec::new();
        if display.text.is_empty() {
            runs.push(TextRun {
                len: 1,
                font: editor_font.clone(),
                color: c(t.text),
                background_color: None,
                underline: None,
                strikethrough: None,
            });
        }
        for (range, kind) in &display.spans {
            let mut font: Font = editor_font.clone();
            if matches!(kind, SpanKind::Heading(_) | SpanKind::Bold) {
                font = font.bold();
            }
            if matches!(kind, SpanKind::Italic) {
                font = font.italic();
            }
            runs.push(TextRun {
                len: range.len(),
                font,
                color: c(t.text),
                background_color: None,
                underline: None,
                strikethrough: None,
            });
        }
        if !fold_suffix.is_empty() {
            runs.push(TextRun {
                len: fold_suffix.len(),
                font: editor_font.clone(),
                color: c(t.text_faint),
                background_color: None,
                underline: None,
                strikethrough: None,
            });
        }
        let shape_text = if display.text.is_empty() && fold_suffix.is_empty() {
            " ".to_string()
        } else {
            format!("{}{}", display.text, fold_suffix)
        };
        let shaped = window
            .text_system()
            .shape_text(
                shape_text.into(),
                px(fs_line),
                &runs,
                Some(px(inner_w)),
                None,
            )
            .unwrap_or_default();
        let wrapped = Arc::new(shaped.into_iter().next().unwrap_or_default());
        let entry = LineLayoutCacheEntry {
            fs_line,
            rows: wrapped.wrap_boundaries.len() + 1,
            map: display.map.into(),
            wrapped,
        };
        let mut cache = self.editor_line_cache.borrow_mut();
        if cache.len() > 20000 {
            cache.clear();
        }
        cache.insert(line_key, entry.clone());
        entry
    }

    /// Build (or reuse) cached geometry for one editor leaf.
    /// Geometry covers the whole document with *estimated* line
    /// heights (char-width model, no shaping offscreen); visible
    /// and caret lines are shaped exactly and patched in by
    /// `ensure_exact_lines`. Rebuilt only when the key (text hash
    /// + width + font + mode + caret lines + folds) changes.
    #[allow(clippy::too_many_arguments)]
    fn editor_geom(
        &self,
        leaf_id: u64,
        rel: &str,
        text: &str,
        mode: EditorMode,
        inner_w: f32,
        fs: f32,
        caret_lines: &HashSet<usize>,
    ) -> (
        Rc<RefCell<Vec<LineLayoutInfo>>>,
        Rc<RefCell<Vec<(f32, f32)>>>,
        f32,
        bool,
    ) {
        let folded_set: HashSet<usize> = if mode == EditorMode::LivePreview {
            self.folds.get(rel).cloned().unwrap_or_default()
        } else {
            HashSet::new()
        };
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            rel.hash(&mut h);
            rendering::fast_hash(text.as_bytes()).hash(&mut h);
            (inner_w as u32).hash(&mut h);
            ((fs * 10.) as u32).hash(&mut h);
            (mode as u8).hash(&mut h);
            let mut caret_sorted: Vec<usize> = caret_lines.iter().copied().collect();
            caret_sorted.sort_unstable();
            caret_sorted.hash(&mut h);
            let mut folded_sorted: Vec<usize> = folded_set.iter().copied().collect();
            folded_sorted.sort_unstable();
            folded_sorted.hash(&mut h);
            h.finish()
        };
        if let Some(geom) = self.editor_geom_cache.borrow().get(&leaf_id) {
            if geom.key == key {
                return (geom.infos.clone(), geom.items.clone(), geom.total_h, true);
            }
        }
        let fold_ranges = if mode == EditorMode::LivePreview {
            fold::foldable_ranges(text)
        } else {
            Vec::new()
        };
        let hidden_lines: HashSet<usize> = fold_ranges
            .iter()
            .filter(|r| folded_set.contains(&r.header))
            .flat_map(|r| (r.header + 1)..r.end)
            .collect();
        let lines: Vec<&str> = text.split('\n').collect();
        let mut widgets: HashMap<usize, markdown::LpWidget> = HashMap::new();
        if mode == EditorMode::LivePreview {
            for widget in markdown::lp_widgets(&lines) {
                if !caret_lines
                    .iter()
                    .any(|l| *l >= widget.start && *l <= widget.end)
                {
                    widgets.insert(widget.start, widget);
                }
            }
        }
        let mut infos: Vec<LineLayoutInfo> = Vec::with_capacity(lines.len());
        let mut y = 0f32;
        let mut src_start = 0usize;
        let mut idx = 0usize;
        while idx < lines.len() {
            let line = lines[idx];
            if hidden_lines.contains(&idx) {
                src_start += line.len() + 1;
                idx += 1;
                continue;
            }
            if let Some(widget) = widgets.get(&idx) {
                let end_idx = widget.end;
                let lh = fs * 1.45;
                // Estimated widget height in editor rows; the
                // element is clipped to it so geometry and pixels
                // agree (estimate, see docs/rendering.md).
                let est_px = match &widget.block {
                    Block::Table { rows, .. } => (rows.len() as f32 + 1.) * 34. + 18.,
                    Block::Callout { body, .. } => 52. + body.len() as f32 * 26.,
                    Block::Code { text, .. } => {
                        44. + (text.matches('\n').count() as f32 + 1.) * 20.
                    }
                    Block::Embed { target, width } => {
                        if target.ends_with(".base") {
                            340.
                        } else if let Some(w) = width {
                            (*w * 0.62).clamp(120., 460.)
                        } else {
                            300.
                        }
                    }
                    Block::Image { .. } => 300.,
                    _ => 8. * lh,
                };
                let widget_rows = ((est_px / lh).ceil() as usize).max(2);
                let mut covered_start = src_start;
                for covered in idx..=end_idx {
                    let covered_len = lines[covered].len();
                    infos.push(LineLayoutInfo {
                        line_idx: covered,
                        src_start: covered_start,
                        src_end: covered_start + covered_len,
                        map: if covered_len < 4096 {
                            (0..=covered_len).collect::<Vec<_>>().into()
                        } else {
                            Arc::from([])
                        },
                        wrapped: Arc::new(WrappedLine::default()),
                        y,
                        rows: if covered == idx { widget_rows } else { 0 },
                        lh,
                        exact: true,
                    });
                    covered_start += covered_len + 1;
                }
                y += widget_rows as f32 * lh;
                src_start = covered_start;
                idx = end_idx + 1;
                continue;
            }
            // Estimated height: heading size by prefix, wrapped
            // rows by a char-width model (CJK = 1em, latin ~0.52em).
            // Exact shaping patches visible lines later.
            let fs_line = if mode == EditorMode::LivePreview {
                let hashes = line.chars().take_while(|ch| *ch == '#').count();
                if (1..=6).contains(&hashes) && line[hashes..].starts_with(' ') {
                    match hashes {
                        1 => fs * 1.75,
                        2 => fs * 1.45,
                        3 => fs * 1.25,
                        _ => fs * 1.1,
                    }
                } else {
                    fs
                }
            } else {
                fs
            };
            let lh_line = fs_line * 1.45;
            let fold_range = fold::range_at(&fold_ranges, idx).copied();
            let is_folded = fold_range
                .map(|r| folded_set.contains(&r.header))
                .unwrap_or(false);
            let mut est_w = 0f32;
            for ch in line.chars() {
                est_w += if (ch as u32) >= 0x2e80 {
                    fs_line
                } else if ch == '\t' {
                    fs_line * 2.
                } else if ch == ' ' {
                    fs_line * 0.28
                } else {
                    fs_line * 0.52
                };
            }
            if is_folded {
                est_w += fs_line * 6.;
            }
            let rows = ((est_w / inner_w).ceil() as usize).max(1);
            infos.push(LineLayoutInfo {
                line_idx: idx,
                src_start,
                src_end: src_start + line.len(),
                map: Arc::from([]),
                wrapped: Arc::new(WrappedLine::default()),
                y,
                rows,
                lh: lh_line,
                exact: false,
            });
            y += rows as f32 * lh_line;
            src_start += line.len() + 1;
            idx += 1;
        }
        // Covered widget lines (rows=0) inherit the widget height
        // in items so bottoms stay non-decreasing for binary search.
        let mut last_h = 0f32;
        let items: Vec<(f32, f32)> = infos
            .iter()
            .map(|info| {
                if info.rows > 0 {
                    last_h = info.rows as f32 * info.lh;
                }
                (info.y, last_h)
            })
            .collect();
        let infos_rc = Rc::new(RefCell::new(infos));
        let items_rc = Rc::new(RefCell::new(items));
        let geom = EditorGeom {
            key,
            infos: infos_rc.clone(),
            items: items_rc.clone(),
            total_h: y,
            widgets,
            fold_ranges,
            folded: folded_set,
        };
        self.editor_geom_cache.borrow_mut().insert(leaf_id, geom);
        (infos_rc, items_rc, y, false)
    }

    /// Shape the given info entries exactly and patch geometry
    /// (row-count deltas shift subsequent y). Visible + caret
    /// lines only; offscreen lines stay estimated.
    #[allow(clippy::too_many_arguments)]
    fn ensure_exact_lines(
        &self,
        leaf_id: u64,
        info_indices: &[usize],
        text: &str,
        mode: EditorMode,
        inner_w: f32,
        fs: f32,
        caret_lines: &HashSet<usize>,
        window: &mut Window,
    ) {
        // Collect work first (geom cache borrow released while shaping).
        struct Work {
            info_idx: usize,
            line: String,
            hide: bool,
            fold_suffix: String,
        }
        let work: Vec<Work> = {
            let cache = self.editor_geom_cache.borrow();
            let Some(geom) = cache.get(&leaf_id) else {
                return;
            };
            let infos = geom.infos.borrow();
            info_indices
                .iter()
                .filter_map(|&info_idx| {
                    let info = infos.get(info_idx)?;
                    if info.exact || info.rows == 0 || geom.widgets.contains_key(&info.line_idx) {
                        return None;
                    }
                    let fold_range = fold::range_at(&geom.fold_ranges, info.line_idx).copied();
                    let is_folded = fold_range
                        .map(|r| geom.folded.contains(&r.header))
                        .unwrap_or(false);
                    Some(Work {
                        info_idx,
                        line: text
                            .get(info.src_start..info.src_end)
                            .unwrap_or("")
                            .to_string(),
                        hide: mode == EditorMode::LivePreview
                            && !caret_lines.contains(&info.line_idx),
                        fold_suffix: if is_folded {
                            format!(
                                "  \u{2026} {} 行",
                                fold_range.map(|r| r.hidden_count()).unwrap_or(0)
                            )
                        } else {
                            String::new()
                        },
                    })
                })
                .collect()
        };
        if work.is_empty() {
            return;
        }
        let entries: Vec<(usize, LineLayoutCacheEntry)> = work
            .iter()
            .map(|w| {
                (
                    w.info_idx,
                    self.shape_line_entry(
                        &w.line,
                        w.hide,
                        &w.fold_suffix,
                        mode,
                        inner_w,
                        fs,
                        window,
                    ),
                )
            })
            .collect();
        let mut cache = self.editor_geom_cache.borrow_mut();
        let Some(geom) = cache.get_mut(&leaf_id) else {
            return;
        };
        let mut infos = geom.infos.borrow_mut();
        let mut items = geom.items.borrow_mut();
        for (info_idx, entry) in entries {
            if info_idx >= infos.len() || infos[info_idx].exact {
                continue;
            }
            let lh = entry.fs_line * 1.45;
            let delta = entry.rows as f32 * lh - infos[info_idx].rows as f32 * infos[info_idx].lh;
            infos[info_idx].rows = entry.rows;
            infos[info_idx].lh = lh;
            infos[info_idx].map = entry.map;
            infos[info_idx].wrapped = entry.wrapped;
            infos[info_idx].exact = true;
            items[info_idx].1 = entry.rows as f32 * lh;
            if delta != 0. {
                geom.total_h += delta;
                for later in infos.iter_mut().skip(info_idx + 1) {
                    later.y += delta;
                }
                for later in items.iter_mut().skip(info_idx + 1) {
                    later.0 += delta;
                }
            }
        }
    }

    fn render_editor(
        &mut self,
        leaf: &Leaf,
        rect: (f32, f32, f32, f32),
        top: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let perf = rendering::perf_start();
        let t = self.theme();
        let leaf_id = leaf.id;
        let focused = leaf_id == self.focused_leaf;
        let mode = self.mode_of(leaf_id);
        let rel = leaf.active_tab().unwrap_or_default().to_string();
        self.ensure_editor(leaf_id, &rel);
        let (head, marked, selections, heads) = {
            let ed = &self.editors[&(leaf_id, rel.clone())];
            (
                ed.head,
                ed.marked.clone(),
                ed.selections(),
                ed.cursor_heads(),
            )
        };
        let fs = if mode == EditorMode::Source {
            (self.settings.editor_font_size - 1.).max(12.)
        } else {
            self.settings.editor_font_size
        };
        let editor_font = if mode == EditorMode::Source {
            mono_font()
        } else {
            ui_font()
        };
        let inner_w = if self.settings.readable_line_length {
            self.settings.line_width.min((rect.2 - 48.).max(200.))
        } else {
            (rect.2 - 48.).max(200.)
        };
        let content_x = rect.0 + (rect.2 - inner_w) / 2.;
        let content_y = if mode == EditorMode::LivePreview {
            self.props_panel_bottom
                .borrow()
                .get(&leaf_id)
                .map(|bottom| bottom + 16.)
                .unwrap_or(rect.1 + if top { 0. } else { 32. } + 40. + 16.)
        } else {
            rect.1 + if top { 0. } else { 32. } + 40. + 16.
        };

        let handle = self
            .editor_scrolls
            .entry(leaf_id)
            .or_insert_with(ScrollHandle::new)
            .clone();
        // Screenshot staging: OBNOTE_DEMO_SCROLL=<px> pre-scrolls
        // the focused editor once (long-document shots).
        if focused {
            if let Ok(px_str) = std::env::var("OBNOTE_DEMO_SCROLL") {
                static APPLIED: std::sync::atomic::AtomicBool =
                    std::sync::atomic::AtomicBool::new(false);
                if !APPLIED.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    if let Ok(scroll_px) = px_str.parse::<f32>() {
                        handle.set_offset(point(px(0.), px(-scroll_px)));
                    }
                }
            }
        }
        let scroll_top = -f32::from(handle.offset().y);

        // Phase A (borrowed text, no full clone): geometry +
        // visible window + owned data for visible lines only.
        struct VisibleLine {
            info: LineLayoutInfo,
            line: String,
            widget: Option<markdown::LpWidget>,
            fold_range: Option<fold::FoldRange>,
            is_folded: bool,
        }
        let (
            infos_rc,
            visible,
            top_spacer,
            bottom_spacer,
            find_ranges,
            line_count,
            geom_hit,
            caret_rects,
            caret_line_set,
        ) = {
            let text = &self.editors[&(leaf_id, rel.clone())].text;
            let caret_lines: HashSet<usize> = heads
                .iter()
                .map(|h| text[..(*h).min(text.len())].matches('\n').count())
                .collect();
            let find_ranges: Vec<Range<usize>> = match &self.find {
                Some(find) if find.leaf == leaf_id && !find.query.is_empty() => self
                    .find_matches_cached(leaf_id, &rel, text)
                    .map(|ms| ms.into_iter().map(|m| m.range).collect())
                    .unwrap_or_default(),
                _ => Vec::new(),
            };
            let (infos_rc, items_rc, _total_h, geom_hit) =
                self.editor_geom(leaf_id, &rel, text, mode, inner_w, fs, &caret_lines);
            let line_count = infos_rc.borrow().len();
            // Visible window: viewport + 800px buffer each side.
            // scroll_top includes the 16px top padding.
            let range =
                rendering::visible_range(&items_rc.borrow(), scroll_top - 16., rect.3, 800.);
            // Shape visible + caret lines exactly, patch geometry,
            // then recompute the window once (row deltas shift y).
            let mut exact_indices: Vec<usize> = range.clone().collect();
            {
                let infos = infos_rc.borrow();
                for h in &heads {
                    let idx = infos
                        .partition_point(|info| info.src_start <= *h)
                        .saturating_sub(1);
                    if idx < infos.len() {
                        exact_indices.push(idx);
                    }
                }
            }
            self.ensure_exact_lines(
                leaf_id,
                &exact_indices,
                text,
                mode,
                inner_w,
                fs,
                &caret_lines,
                window,
            );
            let range =
                rendering::visible_range(&items_rc.borrow(), scroll_top - 16., rect.3, 800.);
            let total_h = self
                .editor_geom_cache
                .borrow()
                .get(&leaf_id)
                .map(|g| g.total_h)
                .unwrap_or(0.);
            let infos = infos_rc.borrow();
            let geom_cache = self.editor_geom_cache.borrow();
            let geom = geom_cache.get(&leaf_id);
            let mut visible: Vec<VisibleLine> = Vec::new();
            for info_idx in range.clone() {
                let info = &infos[info_idx];
                if info.rows == 0 {
                    continue; // widget-covered source line
                }
                let widget = geom.and_then(|g| g.widgets.get(&info.line_idx)).cloned();
                let fold_range =
                    geom.and_then(|g| fold::range_at(&g.fold_ranges, info.line_idx).copied());
                let is_folded = fold_range
                    .map(|r| geom.map(|g| g.folded.contains(&r.header)).unwrap_or(false))
                    .unwrap_or(false);
                visible.push(VisibleLine {
                    info: info.clone(),
                    line: text
                        .get(info.src_start..info.src_end)
                        .unwrap_or("")
                        .to_string(),
                    widget,
                    fold_range,
                    is_folded,
                });
            }
            let top_spacer = range
                .clone()
                .find(|i| infos[*i].rows > 0)
                .map(|i| infos[i].y)
                .unwrap_or(total_h);
            let bottom_spacer = range
                .rev()
                .find(|i| infos[*i].rows > 0)
                .map(|i| total_h - (infos[i].y + infos[i].rows as f32 * infos[i].lh))
                .unwrap_or(0.)
                .max(0.);
            // Caret rects (exact-shaped caret lines) + caret line set.
            let mut caret_rects: Vec<(f32, f32, f32)> = Vec::new();
            let mut caret_line_set: HashSet<usize> = HashSet::new();
            for h in &heads {
                let idx = infos
                    .partition_point(|info| info.src_start <= *h)
                    .saturating_sub(1);
                if let Some(info) = infos.get(idx) {
                    if *h >= info.src_start && *h <= info.src_end {
                        caret_line_set.insert(info.line_idx);
                        if focused {
                            let rel_off = h - info.src_start;
                            let disp = info
                                .map
                                .iter()
                                .position(|&s| s >= rel_off)
                                .unwrap_or_else(|| info.wrapped.text.len());
                            if let Some(pos) = info.wrapped.position_for_index(disp, px(info.lh)) {
                                caret_rects.push((
                                    f32::from(pos.x),
                                    16. + info.y + f32::from(pos.y) + 2.,
                                    info.lh - 4.,
                                ));
                            }
                        }
                    }
                }
            }
            drop(infos);
            drop(geom_cache);
            (
                infos_rc,
                visible,
                top_spacer,
                bottom_spacer,
                find_ranges,
                line_count,
                geom_hit,
                caret_rects,
                caret_line_set,
            )
        };
        self.editor_layouts.borrow_mut().insert(
            leaf_id,
            EditorLayout {
                content_x,
                content_y,
                lines: infos_rc,
            },
        );
        // Code-block plugin schemas for visible widgets (fill only
        // when the note content changed; registry usually empty).
        if mode == EditorMode::LivePreview && !self.registry.code_blocks.is_empty() {
            let needs_fill = visible
                .iter()
                .any(|v| matches!(&v.widget, Some(w) if matches!(w.block, Block::Code { .. })));
            if needs_fill {
                let hash = {
                    let text = &self.editors[&(leaf_id, rel.clone())].text;
                    vaultfs::content_hash(text.as_bytes())
                };
                let filled = self
                    .code_block_fill
                    .borrow()
                    .as_ref()
                    .map(|(r, h)| r == &rel && *h == hash)
                    .unwrap_or(false);
                if !filled {
                    let blocks = {
                        let text = &self.editors[&(leaf_id, rel.clone())].text;
                        self.code_blocks_to_fill(text)
                    };
                    self.fill_code_block_cache(blocks);
                    *self.code_block_fill.borrow_mut() = Some((rel.clone(), hash));
                }
            }
        }

        // Caret rects -> isolated caret layer (focused leaf).
        if focused {
            let mut state = self.caret_state.borrow_mut();
            if state.rects != caret_rects || state.color != t.text {
                state.rects = caret_rects;
                state.color = t.text;
                drop(state);
                self.caret_layer.update(cx, |_, cx| cx.notify());
            }
        }

        let perf_phase_a = perf.map(|t| t.elapsed().as_micros()).unwrap_or(0);
        // Phase B: build elements for visible lines only.
        let find_current = self.find.as_ref().map(|f| f.current).unwrap_or(usize::MAX);
        let mut line_els: Vec<AnyElement> = Vec::with_capacity(visible.len() + 2);
        if top_spacer > 0. {
            line_els.push(
                div()
                    .w(px(inner_w))
                    .h(px(top_spacer))
                    .flex_none()
                    .into_any_element(),
            );
        }
        for v in &visible {
            let info = &v.info;
            if let Some(widget) = &v.widget {
                line_els
                    .push(self.build_lp_widget_element(widget, leaf_id, &rel, info, inner_w, cx));
            } else {
                line_els.push(self.build_editor_line_element(
                    v.line.as_str(),
                    info,
                    mode,
                    &caret_line_set,
                    &selections,
                    &marked,
                    &find_ranges,
                    find_current,
                    v.fold_range,
                    v.is_folded,
                    leaf_id,
                    &rel,
                    inner_w,
                    &editor_font,
                    &t,
                    cx,
                ));
            }
        }
        if bottom_spacer > 0. {
            line_els.push(
                div()
                    .w(px(inner_w))
                    .h(px(bottom_spacer))
                    .flex_none()
                    .into_any_element(),
            );
        }
        let line_els_len = line_els.len();

        // Keep the caret in view only after caret movement / edits.
        if focused && self.caret_follow.remove(&leaf_id) {
            if let Some((_, cy, lh)) = self.caret_point(leaf_id, head) {
                let view_top = content_y;
                let view_bottom = rect.1 + rect.3 - 8.;
                let offset_y = f32::from(handle.offset().y);
                if cy < view_top {
                    handle.set_offset(point(px(0.), px(offset_y + (view_top - cy))));
                    cx.notify();
                } else if cy + lh > view_bottom {
                    handle.set_offset(point(px(0.), px(offset_y - (cy + lh - view_bottom))));
                    cx.notify();
                }
            }
        }

        let entity = cx.entity();
        let focus = self.focus.clone();
        let hovering_link = self
            .editor_hover_link
            .as_ref()
            .map(|(leaf, _, _)| *leaf == leaf_id)
            .unwrap_or(false);
        let caret_layer = self.caret_layer.clone();
        let scroll_el = div()
            .id(SharedString::from(format!("editor-{leaf_id}")))
            .relative()
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .track_scroll(&handle)
            .cursor(if hovering_link {
                CursorStyle::PointingHand
            } else {
                CursorStyle::IBeam
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.set_focus(leaf_id);
                    this.editor_context_menu(
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                    );
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.set_focus(leaf_id);
                    let x = f32::from(event.position.x);
                    let y = f32::from(event.position.y);
                    if let Some(offset) = this.offset_for_point(leaf_id, x, y) {
                        if let Some(EditorHit::Link {
                            target, external, ..
                        }) = this.editor_hit(leaf_id, offset)
                        {
                            this.follow_link(&target, external, true);
                        }
                    }
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.set_focus(leaf_id);
                    this.clear_active_input();
                    this.caret_follow.insert(leaf_id);
                    let x = f32::from(event.position.x);
                    let y = f32::from(event.position.y);
                    if let Some(offset) = this.offset_for_point(leaf_id, x, y) {
                        if event.click_count == 1 && !event.modifiers.shift {
                            let mode = this.mode_of(leaf_id);
                            let secondary = event.modifiers.control || event.modifiers.platform;
                            let caret_line = this.caret_line(leaf_id);
                            match this.editor_hit(leaf_id, offset) {
                                Some(EditorHit::Task { rel, line })
                                    if mode == EditorMode::LivePreview =>
                                {
                                    this.toggle_task_at_line(&rel, line, cx);
                                    return;
                                }
                                Some(EditorHit::Link {
                                    target,
                                    external,
                                    line,
                                    ..
                                }) if secondary
                                    || (mode == EditorMode::LivePreview
                                        && caret_line != Some(line)) =>
                                {
                                    this.follow_link(&target, external, secondary);
                                    cx.notify();
                                    return;
                                }
                                Some(EditorHit::Tag { tag, line })
                                    if mode == EditorMode::LivePreview
                                        && caret_line != Some(line) =>
                                {
                                    this.search_for_tag(&tag);
                                    cx.notify();
                                    return;
                                }
                                _ if secondary => {
                                    let rel = this.active_rel().unwrap_or_default();
                                    this.ensure_editor(leaf_id, &rel);
                                    if let Some(ed) = this.editors.get_mut(&(leaf_id, rel)) {
                                        ed.add_cursor(offset);
                                    }
                                    this.editor_drag = None;
                                    this.reset_blink();
                                    this.goal_x = None;
                                    cx.notify();
                                    return;
                                }
                                _ => {}
                            }
                        }
                        let rel = this.active_rel().unwrap_or_default();
                        this.ensure_editor(leaf_id, &rel);
                        if let Some(ed) = this.editors.get_mut(&(leaf_id, rel)) {
                            match event.click_count {
                                2 => ed.select_word_at(offset),
                                3 => ed.select_line_at(offset),
                                _ => ed.set_caret(offset, event.modifiers.shift),
                            }
                        }
                        this.editor_drag = Some(leaf_id);
                        this.reset_blink();
                        this.goal_x = None;
                    }
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button.is_none() {
                    let x = f32::from(event.position.x);
                    let y = f32::from(event.position.y);
                    let new_hover = if this.mode_of(leaf_id) == EditorMode::LivePreview {
                        let caret_line = this.caret_line(leaf_id);
                        this.offset_for_point(leaf_id, x, y).and_then(|offset| {
                            match this.editor_hit(leaf_id, offset) {
                                Some(EditorHit::Link { range, line, .. })
                                    if caret_line != Some(line) =>
                                {
                                    Some((leaf_id, line, range))
                                }
                                _ => None,
                            }
                        })
                    } else {
                        None
                    };
                    if this.editor_hover_link != new_hover {
                        this.editor_hover_link = new_hover;
                        cx.notify();
                    }
                }
                if this.editor_drag == Some(leaf_id)
                    && event.pressed_button == Some(MouseButton::Left)
                {
                    let x = f32::from(event.position.x);
                    let y = f32::from(event.position.y);
                    if let Some(offset) = this.offset_for_point(leaf_id, x, y) {
                        let rel = this.active_rel().unwrap_or_default();
                        if let Some(ed) = this.editors.get_mut(&(leaf_id, rel)) {
                            ed.set_caret(offset, true);
                        }
                        cx.notify();
                    }
                }
            }))
            .child(
                div()
                    .relative()
                    .w(px(inner_w))
                    .mx_auto()
                    .py(px(16.))
                    .flex()
                    .flex_col()
                    .children(line_els)
                    .when(focused, |d| d.child(caret_layer)),
            )
            .when(focused, |d| {
                d.child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, cx| {
                            window.handle_input(
                                &focus,
                                ElementInputHandler::new(bounds, entity),
                                cx,
                            );
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
            });
        rendering::perf_log(
            "editor",
            &format!(
                "leaf={leaf_id} mode={mode:?} lines={line_count} els={line_els_len} geom_hit={geom_hit} phase_a_us={perf_phase_a}"
            ),
            perf,
        );
        let group = format!("editor-scroll-{leaf_id}");
        div()
            .relative()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .group(group.clone())
            .child(scroll_el)
            .children(self.render_scrollbar(&format!("editor-{leaf_id}"), &group, &handle, cx))
            .into_any_element()
    }

    /// One LP widget element (table/callout/code/embed/image),
    /// clipped to its estimated geometry height.
    fn build_lp_widget_element(
        &mut self,
        widget: &markdown::LpWidget,
        leaf_id: u64,
        rel: &str,
        info: &LineLayoutInfo,
        inner_w: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let idx = info.line_idx;
        let inner: AnyElement = match &widget.block {
            Block::Code { lang, text: code } => {
                if let Some((pid, schema)) = self.code_block_schema(lang, code) {
                    let view_id = format!("__codeblock:{lang}");
                    let handler = self.plugin_event_handler(&pid, &view_id, cx);
                    schema_ui::render_schema(
                        &schema,
                        &self.schema_theme(),
                        &self.plugin_input,
                        &handler,
                        schema_ui::SchemaScope {
                            plugin: &pid,
                            view: &view_id,
                        },
                    )
                    .into_any_element()
                } else {
                    self.render_block(&widget.block, leaf_id, rel, idx, None, cx)
                        .into_any_element()
                }
            }
            Block::Embed { target, width } => self
                .render_embed(target, *width, Some(rel), cx)
                .into_any_element(),
            Block::Image { src, .. } => self
                .render_embed(src, None, Some(rel), cx)
                .into_any_element(),
            _ => self
                .render_block(&widget.block, leaf_id, rel, idx, None, cx)
                .into_any_element(),
        };
        let caret_at = info.src_start;
        let rel_click = rel.to_string();
        div()
            .id(SharedString::from(format!("lp-widget-{leaf_id}-{idx}")))
            .w(px(inner_w))
            .h(px(info.rows as f32 * info.lh))
            .flex_none()
            .overflow_hidden()
            .child(inner)
            .on_click(cx.listener(move |this, _, _, cx| {
                // Clicking a widget puts the caret into its source.
                this.set_focus(leaf_id);
                if let Some(ed) = this.editors.get_mut(&(leaf_id, rel_click.clone())) {
                    ed.set_caret(caret_at, false);
                }
                cx.notify();
            }))
            .into_any_element()
    }

    /// One editor line element (visible window only). Highlights
    /// merge span styles with selection / marked / find / hover by
    /// segmenting at every boundary (GPUI highlights must not
    /// overlap). Carets render in the isolated CaretLayer.
    #[allow(clippy::too_many_arguments)]
    fn build_editor_line_element(
        &mut self,
        line: &str,
        info: &LineLayoutInfo,
        mode: EditorMode,
        caret_lines: &HashSet<usize>,
        selections: &[Range<usize>],
        marked: &Option<Range<usize>>,
        find_ranges: &[Range<usize>],
        find_current: usize,
        fold_range: Option<fold::FoldRange>,
        is_folded: bool,
        leaf_id: u64,
        rel: &str,
        inner_w: f32,
        editor_font: &Font,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *t;
        let idx = info.line_idx;
        let src_start = info.src_start;
        let src_end = info.src_end;
        let hide = mode == EditorMode::LivePreview && !caret_lines.contains(&idx);
        let display = display_line(line, hide);
        let to_display = |src: usize| -> usize {
            let rel_off = src.saturating_sub(src_start).min(line.len());
            display.source_to_display(rel_off)
        };
        let sel_disps: Vec<Range<usize>> = selections
            .iter()
            .filter(|sel| sel.start < src_end + 1 && sel.end > src_start)
            .map(|sel| to_display(sel.start.max(src_start))..to_display(sel.end.min(src_end)))
            .collect();
        let marked_disp = marked.as_ref().and_then(|m| {
            if m.start < src_end + 1 && m.end > src_start {
                Some(to_display(m.start.max(src_start))..to_display(m.end.min(src_end)))
            } else {
                None
            }
        });
        let fs_line = info.lh / 1.45;
        let lh_line = info.lh;
        let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
        let span_style = |kind: SpanKind| -> (Hsla, bool, bool) {
            match kind {
                SpanKind::Heading(_) => (c(t.text), true, false),
                SpanKind::Bold => (c(t.text), true, false),
                SpanKind::Italic => (c(t.text), false, true),
                SpanKind::Code => (c(t.inline_code_fg), false, false),
                SpanKind::Link | SpanKind::Tag => (c(t.accent), false, false),
                SpanKind::Quote => (c(t.text_muted), false, false),
                SpanKind::Marker => (c(t.text_faint), false, false),
                SpanKind::Highlight => (c(t.text), false, false),
                SpanKind::Strike => (c(t.text_muted), false, false),
                SpanKind::Text => (c(t.text), false, false),
            }
        };
        for (range, kind) in &display.spans {
            let (color, bold, italic) = span_style(*kind);
            let mut style = HighlightStyle::default();
            style.color = Some(color);
            if bold {
                style.font_weight = Some(FontWeight::BOLD);
            }
            if italic {
                style.font_style = Some(FontStyle::Italic);
            }
            if *kind == SpanKind::Code {
                style.background_color = Some(c(t.inline_code_bg));
            }
            if *kind == SpanKind::Highlight {
                style.background_color = Some(rgb(0x8a6d00).opacity(0.45).into());
            }
            if *kind == SpanKind::Strike {
                style.strikethrough = Some(gpui::StrikethroughStyle {
                    thickness: px(1.),
                    color: Some(color),
                });
            }
            highlights.push((range.clone(), style));
        }
        {
            let mut bounds: Vec<usize> = vec![0, display.text.len()];
            for (range, _) in &display.spans {
                bounds.push(range.start);
                bounds.push(range.end);
            }
            for sd in &sel_disps {
                bounds.push(sd.start);
                bounds.push(sd.end);
            }
            if let Some(md) = &marked_disp {
                bounds.push(md.start);
                bounds.push(md.end);
            }
            let find_disp: Vec<(Range<usize>, bool)> = find_ranges
                .iter()
                .enumerate()
                .filter(|(_, r)| r.start < src_end + 1 && r.end > src_start)
                .map(|(i, r)| {
                    (
                        to_display(r.start.max(src_start))..to_display(r.end.min(src_end)),
                        i == find_current,
                    )
                })
                .collect();
            for (fd, _) in &find_disp {
                bounds.push(fd.start);
                bounds.push(fd.end);
            }
            let hover_disp = self
                .editor_hover_link
                .as_ref()
                .and_then(|(leaf, line_no, range)| {
                    if *leaf == leaf_id && *line_no == idx {
                        Some(
                            to_display(range.start.max(src_start))
                                ..to_display(range.end.min(src_end)),
                        )
                    } else {
                        None
                    }
                });
            if let Some(hd) = &hover_disp {
                bounds.push(hd.start);
                bounds.push(hd.end);
            }
            bounds.sort_unstable();
            bounds.dedup();
            let base_highlights = std::mem::take(&mut highlights);
            for w in bounds.windows(2) {
                let (a, b) = (w[0], w[1]);
                if a >= b || b > display.text.len() {
                    continue;
                }
                let mut style = base_highlights
                    .iter()
                    .find(|(r, _)| r.start <= a && a < r.end)
                    .map(|(_, st)| *st)
                    .unwrap_or_default();
                let mut styled = style.color.is_some()
                    || style.font_weight.is_some()
                    || style.background_color.is_some();
                if sel_disps
                    .iter()
                    .any(|sd| a >= sd.start && b <= sd.end && sd.start < sd.end)
                {
                    style.background_color = Some(rgb(t.accent_deep).opacity(0.45).into());
                    styled = true;
                }
                for (fd, is_current) in &find_disp {
                    if a >= fd.start && b <= fd.end && fd.start < fd.end {
                        style.background_color = Some(
                            rgb(if *is_current { 0xd97706 } else { 0x8a6d00 })
                                .opacity(if *is_current { 0.65 } else { 0.40 })
                                .into(),
                        );
                        styled = true;
                    }
                }
                if let Some(hd) = &hover_disp {
                    if a >= hd.start && b <= hd.end && hd.start < hd.end {
                        style.underline = Some(UnderlineStyle {
                            color: Some(c(t.accent)),
                            thickness: px(1.),
                            wavy: false,
                        });
                        styled = true;
                    }
                }
                if let Some(md) = &marked_disp {
                    if a >= md.start && b <= md.end && md.start < md.end {
                        style.underline = Some(UnderlineStyle {
                            color: Some(c(t.accent)),
                            thickness: px(1.5),
                            wavy: false,
                        });
                        styled = true;
                    }
                }
                if styled {
                    highlights.push((a..b, style));
                }
            }
        }
        let fold_suffix = if is_folded {
            format!(
                "  \u{2026} {} 行",
                fold_range.map(|r| r.hidden_count()).unwrap_or(0)
            )
        } else {
            String::new()
        };
        if !fold_suffix.is_empty() {
            let mut style = HighlightStyle::default();
            style.color = Some(c(t.text_faint));
            highlights.push((
                display.text.len()..display.text.len() + fold_suffix.len(),
                style,
            ));
        }
        let mut line_el = div()
            .relative()
            .w(px(inner_w))
            .h(px(info.rows as f32 * lh_line))
            .flex_none()
            .text_size(px(fs_line))
            .line_height(px(lh_line))
            .font(editor_font.clone())
            .text_color(c(t.text));
        if !display.text.is_empty() || !fold_suffix.is_empty() {
            line_el = line_el.child(
                StyledText::new(format!("{}{}", display.text, fold_suffix))
                    .with_highlights(highlights),
            );
        }
        // Fold arrow in the left gutter (hover reveals; folded
        // header keeps it visible). Click toggles the fold.
        if let Some(range) = fold_range {
            let group_name = format!("fold-line-{leaf_id}-{idx}");
            line_el = line_el.group(group_name.clone());
            let fs = fs_line;
            let indent_px = match range.kind {
                fold::FoldKind::Heading(_) => 0.,
                fold::FoldKind::List(indent) => indent as f32 * fs * 0.28,
            };
            let rel_fold = rel.to_string();
            let show = is_folded || self.demo_fold_arrows;
            line_el = line_el.child(
                div()
                    .id(SharedString::from(format!("fold-arrow-{leaf_id}-{idx}")))
                    .absolute()
                    .left(px(indent_px - 22.))
                    .top(px(((lh_line - 18.) / 2.).max(0.)))
                    .w(px(18.))
                    .h(px(18.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .opacity(if show { 1. } else { 0. })
                    .group_hover(group_name, |s| s.opacity(1.))
                    .child(icon(
                        if is_folded {
                            "chevron-right"
                        } else {
                            "chevron-down"
                        },
                        14.,
                        c(t.text_faint),
                    ))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.set_focus(leaf_id);
                            this.toggle_fold(&rel_fold, idx);
                            cx.notify();
                        }),
                    ),
            );
        }
        line_el.into_any_element()
    }

    /// Empty leaf / new-tab page: Obsidian-style actions with hints.
    fn render_empty_state(&self, leaf_id: u64, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme();
        let action = |id: &'static str,
                      icon_name: &'static str,
                      label: String,
                      hint: String,
                      cx: &mut Context<Self>,
                      f: fn(&mut Self, &mut Context<Self>)| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(10.))
                .w(px(300.))
                .px(px(14.))
                .py(px(10.))
                .rounded(px(8.))
                .hover(|s| s.bg(c(t.bg_hover)))
                .child(icon(icon_name, 16., c(t.accent)))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(14.))
                        .text_color(c(t.text))
                        .child(label),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(c(t.text_faint))
                        .child(hint),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_focus(leaf_id);
                    f(this, cx);
                    cx.notify();
                }))
        };
        div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .child(icon("file-plus", 40., c(t.text_faint)))
            .child(
                div()
                    .mt(px(8.))
                    .mb(px(14.))
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(t.text))
                    .child("新标签页"),
            )
            .child(action(
                "empty-new-note",
                "pen-line",
                if self.settings.default_editor == DefaultEditor::Block {
                    "新建笔记（富文档 · 块编辑器）".into()
                } else {
                    "新建笔记".into()
                },
                self.hotkey_label("new-note"),
                cx,
                |this, cx| this.run_action(CommandAction::NewNote, cx),
            ))
            .child(action(
                "empty-new-qdoc",
                "layout-grid",
                "新建富文档（块编辑器）".into(),
                ".xml".into(),
                cx,
                |this, cx| this.run_action(CommandAction::NewQDoc, cx),
            ))
            .child(action(
                "empty-new-qbase",
                "table",
                "新建多维表".into(),
                "飞书式表格".into(),
                cx,
                |this, cx| this.run_action(CommandAction::NewQBase, cx),
            ))
            .when(self.index.contains_file("项目/富文档演示.xml"), |d| {
                d.child(action(
                    "empty-open-qdoc-demo",
                    "layout-grid",
                    "打开富文档演示（块编辑器）".into(),
                    "示例库".into(),
                    cx,
                    |this, _cx| this.open_note("项目/富文档演示.xml"),
                ))
            })
            .when(
                self.index.root.join("欢迎使用 obnote.md").exists()
                    && self.index.root.join("项目/项目数据库.base").exists(),
                |d| {
                    d.child(action(
                        "empty-open-qbase-demo",
                        "table",
                        "打开多维表演示".into(),
                        "示例库".into(),
                        cx,
                        |this, _cx| {
                            this.ensure_sample_qbase();
                            this.open_note("项目/项目管理.sqlite");
                        },
                    ))
                },
            )
            .child(action(
                "empty-quick-switch",
                "file-search",
                "快速切换到笔记…".into(),
                self.hotkey_label("quick-switcher"),
                cx,
                |this, _cx| this.open_palette(PaletteMode::Notes),
            ))
            .child(action(
                "empty-commands",
                "terminal",
                "打开命令面板…".into(),
                self.hotkey_label("palette"),
                cx,
                |this, _cx| this.open_palette(PaletteMode::Commands),
            ))
            .child(
                div()
                    .mt(px(14.))
                    .w(px(340.))
                    .text_size(px(12.))
                    .text_color(c(t.text_faint))
                    .child(
                        "块编辑器编辑 .xml 富文档，Markdown 编辑器编辑 .md 笔记（设置→编辑器可切换默认）；多维表是 .sqlite 文件，演示表只在示例库中，本库可直接新建。",
                    ),
            )
            .into_any_element()
    }

    /// Estimated reading-mode block height (char-width model +
    /// render_block margins). Estimates only drive the visible
    /// window and spacer heights; visible blocks lay out for real,
    /// so a wrong estimate shifts scroll position slightly when a
    /// block enters the window (buffer absorbs most of it).
    fn estimate_block_height(&self, block: &Block, inner_w: f32) -> f32 {
        let fs = self.settings.editor_font_size;
        let span_rows = |spans: &[Span], font: f32, width: f32| -> f32 {
            let mut w = 0f32;
            for span in spans {
                for ch in span.text.chars() {
                    w += if (ch as u32) >= 0x2e80 {
                        font
                    } else if ch == ' ' {
                        font * 0.28
                    } else {
                        font * 0.52
                    };
                }
            }
            ((w / width.max(80.)).ceil()).max(1.)
        };
        match block {
            Block::Properties(props) => {
                if self.settings.show_properties {
                    34. + (props.len() as f32 + 1.) * 26.
                } else {
                    0.
                }
            }
            Block::Heading { level, spans, .. } => {
                let scale = fs / 16.;
                let (size, mt, mb) = match level {
                    1 => (28. * scale, 6., 14.),
                    2 => (22. * scale, 26., 10.),
                    3 => (18. * scale, 20., 8.),
                    _ => (15. * scale, 16., 6.),
                };
                mt + mb + size * 1.35 * span_rows(spans, size, inner_w)
            }
            Block::Paragraph(spans) => 14. + fs * 1.625 * span_rows(spans, fs, inner_w),
            Block::ListItem { indent, spans, .. } => {
                5. + fs * 1.56 * span_rows(spans, fs, inner_w - *indent as f32 * 22. - 28.)
            }
            Block::Quote(spans) => 14. + fs * 1.56 * span_rows(spans, fs - 1., inner_w - 17.),
            Block::Callout { body, .. } => {
                16. + 24.
                    + 25.
                    + body
                        .iter()
                        .map(|line| 24. * span_rows(line, 15., inner_w - 32.) + 5.)
                        .sum::<f32>()
            }
            Block::Code { text, .. } => 16. + 44. + (text.matches('\n').count() as f32 + 1.) * 20.,
            Block::Table { rows, .. } => 16. + (rows.len() as f32 + 1.) * 34. + 18.,
            Block::Rule => 28.,
            Block::Embed { target, width } => {
                16. + if target.ends_with(".base") {
                    340.
                } else if let Some(w) = width {
                    (*w * 0.62).clamp(120., 460.)
                } else {
                    300.
                }
            }
            Block::Image { .. } => 316.,
        }
    }

    /// Reading mode with visible-block virtualization: parsed
    /// blocks + estimated heights are cached per leaf; only blocks
    /// intersecting the viewport (+1200px buffer) build elements,
    /// spacers preserve total scroll height.
    fn render_reading(
        &mut self,
        leaf_id: u64,
        rel: &str,
        rect: (f32, f32, f32, f32),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let perf = rendering::perf_start();
        let inner_w = if self.settings.readable_line_length {
            self.settings.line_width.min((rect.2 - 48.).max(200.))
        } else {
            (rect.2 - 48.).max(200.)
        };
        let reading_handle = self
            .reading_scrolls
            .entry(leaf_id)
            .or_insert_with(ScrollHandle::new)
            .clone();
        if leaf_id == self.focused_leaf {
            if let Ok(px_str) = std::env::var("OBNOTE_DEMO_SCROLL") {
                static APPLIED: std::sync::atomic::AtomicBool =
                    std::sync::atomic::AtomicBool::new(false);
                if !APPLIED.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    if let Ok(scroll_px) = px_str.parse::<f32>() {
                        reading_handle.set_offset(point(px(0.), px(-scroll_px)));
                    }
                }
            }
        }
        let scroll_top = -f32::from(reading_handle.offset().y);

        // Phase A: borrowed text -> cached geometry -> visible items.
        enum VisibleItem {
            Panel,
            Block(usize, Block, Option<(bool, usize)>),
        }
        let (visible, top_spacer, bottom_spacer, block_count, is_empty, geom_hit) = {
            let owned: String;
            let text: &str =
                if let Some(content) = self.index.note(rel).and_then(|n| n.content.as_deref()) {
                    content
                } else if let Some(ed) = self.editors.get(&(leaf_id, rel.to_string())) {
                    &ed.text
                } else {
                    owned = std::fs::read_to_string(self.index.root.join(rel)).unwrap_or_default();
                    &owned
                };
            let folded_set: HashSet<usize> = self.folds.get(rel).cloned().unwrap_or_default();
            let key = {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                rel.hash(&mut h);
                rendering::fast_hash(text.as_bytes()).hash(&mut h);
                (inner_w as u32).hash(&mut h);
                ((self.settings.editor_font_size * 10.) as u32).hash(&mut h);
                self.settings.show_properties.hash(&mut h);
                let mut folded_sorted: Vec<usize> = folded_set.iter().copied().collect();
                folded_sorted.sort_unstable();
                folded_sorted.hash(&mut h);
                h.finish()
            };
            let hit = self
                .reading_cache
                .borrow()
                .get(&leaf_id)
                .map(|g| g.key == key)
                .unwrap_or(false);
            if !hit {
                let blocks = markdown::parse(text);
                let fold_ranges = fold::foldable_ranges(text);
                let mut items: Vec<(ReadingItem, f32)> = Vec::new();
                let mut skip_heading: Option<usize> = None;
                let mut skip_list: Option<usize> = None;
                let mut has_properties = false;
                for (block_idx, block) in blocks.into_iter().enumerate() {
                    let fold_info = match &block {
                        Block::Heading { line, .. } | Block::ListItem { line, .. } => {
                            fold::range_at(&fold_ranges, *line)
                                .map(|r| (folded_set.contains(&r.header), r.hidden_count()))
                        }
                        _ => None,
                    };
                    match &block {
                        Block::Heading { level, line, .. } => {
                            if let Some(skip) = skip_heading {
                                if *level > skip {
                                    continue;
                                }
                                skip_heading = None;
                            }
                            skip_list = None;
                            if folded_set.contains(line) {
                                skip_heading = Some(*level);
                            }
                        }
                        Block::ListItem { indent, line, .. } => {
                            if skip_heading.is_some() {
                                continue;
                            }
                            if let Some(skip) = skip_list {
                                if *indent > skip {
                                    continue;
                                }
                                skip_list = None;
                            }
                            if folded_set.contains(line) {
                                skip_list = Some(*indent);
                            }
                        }
                        _ => {
                            if skip_heading.is_some() {
                                continue;
                            }
                            skip_list = None;
                        }
                    }
                    if matches!(block, Block::Properties(_)) {
                        has_properties = true;
                        // Panel height estimate: header + prop rows.
                        let est = if self.settings.show_properties {
                            120.
                        } else {
                            0.
                        };
                        items.push((ReadingItem::Panel, est));
                    } else {
                        let est = self.estimate_block_height(&block, inner_w);
                        items.push((ReadingItem::Block(block_idx, block, fold_info), est));
                    }
                }
                if !has_properties {
                    items.insert(0, (ReadingItem::Panel, 48.));
                }
                let mut y = 0f32;
                let mut geom_items: Vec<(f32, f32)> = Vec::with_capacity(items.len());
                for (_, h) in &items {
                    geom_items.push((y, *h));
                    y += h;
                }
                let geom = ReadingGeom {
                    key,
                    blocks: items,
                    items: geom_items,
                    total_h: y,
                    is_empty: text.trim().is_empty(),
                };
                self.reading_cache.borrow_mut().insert(leaf_id, geom);
            }
            let cache = self.reading_cache.borrow();
            let geom = cache.get(&leaf_id).unwrap();
            let range = rendering::visible_range(&geom.items, scroll_top - 16., rect.3, 1200.);
            let mut visible: Vec<VisibleItem> = Vec::new();
            for i in range.clone() {
                match &geom.blocks[i].0 {
                    ReadingItem::Panel => visible.push(VisibleItem::Panel),
                    ReadingItem::Block(idx, block, fold_info) => {
                        visible.push(VisibleItem::Block(*idx, block.clone(), *fold_info))
                    }
                }
            }
            let top_spacer = range
                .clone()
                .next()
                .map(|i| geom.items[i].0)
                .unwrap_or(geom.total_h);
            let bottom_spacer = range
                .rev()
                .next()
                .map(|i| geom.total_h - (geom.items[i].0 + geom.items[i].1))
                .unwrap_or(0.)
                .max(0.);
            (
                visible,
                top_spacer,
                bottom_spacer,
                geom.blocks.len(),
                geom.is_empty,
                hit,
            )
        };

        // Code-block plugin schemas for visible code blocks.
        if !self.registry.code_blocks.is_empty()
            && visible
                .iter()
                .any(|v| matches!(v, VisibleItem::Block(_, Block::Code { .. }, _)))
        {
            let hash = self
                .index
                .note(rel)
                .and_then(|n| n.content.as_deref())
                .map(|t| vaultfs::content_hash(t.as_bytes()))
                .unwrap_or(0);
            let filled = self
                .code_block_fill
                .borrow()
                .as_ref()
                .map(|(r, h)| r == rel && *h == hash)
                .unwrap_or(false);
            if !filled {
                let blocks = self
                    .index
                    .note(rel)
                    .and_then(|n| n.content.as_deref())
                    .map(|text| self.code_blocks_to_fill(text))
                    .unwrap_or_default();
                self.fill_code_block_cache(blocks);
                *self.code_block_fill.borrow_mut() = Some((rel.to_string(), hash));
            }
        }

        let mut rendered: Vec<AnyElement> = Vec::with_capacity(visible.len() + 2);
        if top_spacer > 0. {
            rendered.push(div().h(px(top_spacer)).flex_none().into_any_element());
        }
        for item in &visible {
            match item {
                VisibleItem::Panel => {
                    rendered.push(self.render_properties_panel(rel, cx).into_any_element());
                }
                VisibleItem::Block(block_idx, Block::Embed { target, width }, _) => {
                    rendered.push(
                        self.render_embed(target, *width, Some(rel), cx)
                            .into_any_element(),
                    );
                    let _ = block_idx;
                }
                VisibleItem::Block(_, Block::Image { src, .. }, _) => {
                    rendered.push(
                        self.render_embed(src, None, Some(rel), cx)
                            .into_any_element(),
                    );
                }
                VisibleItem::Block(block_idx, block, fold_info) => {
                    rendered.push(
                        self.render_block(block, leaf_id, rel, *block_idx, *fold_info, cx)
                            .into_any_element(),
                    );
                }
            }
        }
        if bottom_spacer > 0. {
            rendered.push(div().h(px(bottom_spacer)).flex_none().into_any_element());
        }
        if is_empty {
            rendered.push(
                div()
                    .py(px(24.))
                    .text_size(px(14.))
                    .text_color(c(self.theme().text_faint))
                    .child(format!(
                        "空笔记。按 {} 切换到编辑，或直接开始输入。",
                        self.hotkey_label("toggle-edit")
                    ))
                    .into_any_element(),
            );
        }
        let els = rendered.len();
        let reading_el = div()
            .id(SharedString::from(format!("editor-reading-{leaf_id}")))
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .track_scroll(&reading_handle)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.set_focus(leaf_id);
                    this.reading_context_menu(
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                    );
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w_full()
                    .when(self.settings.readable_line_length, |d| {
                        d.max_w(px(self.settings.line_width + 48.)).mx_auto()
                    })
                    .px(px(24.))
                    .py(px(16.))
                    .flex()
                    .flex_col()
                    .children(rendered),
            );
        rendering::perf_log(
            "reading",
            &format!("leaf={leaf_id} blocks={block_count} els={els} geom_hit={geom_hit}"),
            perf,
        );
        self.scroll_wrap(
            &format!("reading-{leaf_id}"),
            &reading_handle,
            reading_el.into_any_element(),
            cx,
        )
    }

    /// Render one leaf (tab group + content). `rect` is its window-space
    /// rectangle, used to position split-divider drags precisely.
    fn render_leaf(
        &mut self,
        leaf: &Leaf,
        rect: (f32, f32, f32, f32),
        top: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let leaf_id = leaf.id;
        let _focused = leaf_id == self.focused_leaf;
        let mode = self.mode_of(leaf_id);
        let plugin_tab = leaf.active_tab().and_then(|rel| parse_plugin_tab(rel));
        let content = if leaf.graph {
            self.render_graph(leaf_id, rect, cx).into_any_element()
        } else if leaf
            .active_tab()
            .map(|r| is_empty_tab(r))
            .unwrap_or(leaf.tabs.is_empty())
        {
            self.render_empty_state(leaf_id, cx)
        } else if let Some((pid, vid)) = plugin_tab {
            let schema = self
                .plugin_view_cache
                .get(&(pid.clone(), vid.clone()))
                .cloned();
            let handler = self.plugin_event_handler(&pid, &vid, cx);
            let title = self
                .registry
                .view(&pid, &vid)
                .map(|v| v.title.clone())
                .unwrap_or_else(|| vid.clone());
            div()
                .id(SharedString::from(format!("plugin-view-{leaf_id}")))
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .child(
                    div()
                        .w_full()
                        .max_w(px(1180.))
                        .mx_auto()
                        .px(px(24.))
                        .py(px(16.))
                        .child(match schema {
                            Some(schema) => schema_ui::render_schema(
                                &self.localize_schema(&pid, &schema),
                                &self.schema_theme(),
                                &self.plugin_input,
                                &handler,
                                schema_ui::SchemaScope {
                                    plugin: &pid,
                                    view: &vid,
                                },
                            ),
                            None => div()
                                .text_size(px(self.ui_fs()))
                                .text_color(c(self.theme().text_faint))
                                .child(format!("插件视图「{title}」未加载")),
                        }),
                )
                .into_any_element()
        } else if leaf
            .active_tab()
            .map(|rel| rel.ends_with(".base"))
            .unwrap_or(false)
        {
            let rel = leaf.active_tab().unwrap().to_string();
            self.render_base_view(&rel, cx)
        } else if leaf
            .active_tab()
            .map(|rel| rel.ends_with(".sqlite"))
            .unwrap_or(false)
        {
            let rel = leaf.active_tab().unwrap().to_string();
            self.render_qbase_view(&rel, cx)
        } else if leaf
            .active_tab()
            .map(|rel| rel.ends_with(".xml"))
            .unwrap_or(false)
        {
            let rel = leaf.active_tab().unwrap().to_string();
            self.render_qdoc_view(&rel, rect, window, cx)
        } else if leaf
            .active_tab()
            .map(|rel| rel.ends_with(".canvas"))
            .unwrap_or(false)
        {
            let rel = leaf.active_tab().unwrap().to_string();
            self.render_canvas(&rel, leaf_id, rect, cx)
        } else if leaf
            .active_tab()
            .map(|rel| !rel.ends_with(".md") && !rel.starts_with("plugin:"))
            .unwrap_or(false)
        {
            let rel = leaf.active_tab().unwrap().to_string();
            self.render_asset_tab(&rel, cx)
        } else if mode != EditorMode::Reading && leaf.active_tab().is_some() {
            let editor = self.render_editor(leaf, rect, top, window, cx);
            if mode == EditorMode::LivePreview {
                if let Some(rel) = leaf.active_tab().map(|r| r.to_string()) {
                    let panel = self.render_properties_panel(&rel, cx);
                    let bottoms = self.props_panel_bottom.clone();
                    div()
                        .flex_1()
                        .min_h(px(0.))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .relative()
                                .w_full()
                                .when(self.settings.readable_line_length, |d| {
                                    d.max_w(px(self.settings.line_width + 48.)).mx_auto()
                                })
                                .px(px(24.))
                                .pt(px(12.))
                                .flex_none()
                                .child(panel)
                                .child(
                                    canvas(
                                        |_, _, _| {},
                                        move |bounds, _, _, _| {
                                            bottoms.borrow_mut().insert(
                                                leaf_id,
                                                f32::from(bounds.origin.y + bounds.size.height),
                                            );
                                        },
                                    )
                                    .absolute()
                                    .inset_0(),
                                ),
                        )
                        .child(editor)
                        .into_any_element()
                } else {
                    editor
                }
            } else {
                editor
            }
        } else if let Some(rel) = leaf.active_tab().map(|r| r.to_string()) {
            self.render_reading(leaf_id, &rel, rect, cx)
        } else {
            self.render_empty_state(leaf_id, cx)
        };

        // 默认编辑器=块编辑器时，.md 叶顶部横幅直达块编辑（转换副本，
        // 原文件不变）——解决「切了块编辑器打开 .md 却没变化」。
        let content = if self.settings.default_editor == DefaultEditor::Block
            && leaf
                .active_tab()
                .map(|r| r.ends_with(".md"))
                .unwrap_or(false)
            && !leaf.graph
        {
            let t = self.theme();
            div()
                .flex_1()
                .min_h(px(0.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(16.))
                        .py(px(7.))
                        .bg(c(t.bg_secondary))
                        .border_b_1()
                        .border_color(c(t.border))
                        .child(icon("layout-grid", 14., c(t.accent)))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_size(px(12.5))
                                .text_color(c(t.text_muted))
                                .child(
                                    "默认编辑器为块编辑器；此文件是 Markdown（.md），仍用 Markdown 编辑器打开。",
                                ),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("md-to-block-{leaf_id}")))
                                .flex_none()
                                .px(px(10.))
                                .py(px(4.))
                                .rounded(px(6.))
                                .bg(c(t.accent))
                                .text_size(px(12.5))
                                .text_color(c(t.bg_primary))
                                .hover(|s| s.opacity(0.88))
                                .child("用块编辑器打开（转换副本，原文件不变）")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.run_action(CommandAction::OpenInBlockEditor, cx);
                                    cx.notify();
                                })),
                        ),
                )
                .child(content)
                .into_any_element()
        } else {
            content
        };

        self.leaf_rects.borrow_mut().insert(leaf_id, rect);
        div()
            .id(SharedString::from(format!("leaf-{leaf_id}")))
            .size_full()
            .min_w(px(0.))
            .min_h(px(0.))
            .flex()
            .flex_col()
            .bg(c(self.theme().bg_primary))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    if this.focused_leaf != leaf_id {
                        this.set_focus(leaf_id);
                        this.persist_workspace();
                        cx.notify();
                    }
                }),
            )
            // Top-edge leaves keep their tab bar in the unified topbar;
            // lower split leaves carry their own tab bar here.
            .when(!top, |d| {
                d.child(self.render_tabs(leaf, rect.0, rect.1, rect.2, cx))
            })
            .child(self.render_view_header(leaf, cx))
            .children(self.render_find_bar(leaf_id, cx))
            .child(content)
    }

    /// Recursive workspace tree. `rect` = (x, y, w, h) in window space.
    fn render_node(
        &mut self,
        node: &Node,
        rect: (f32, f32, f32, f32),
        top: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match node {
            Node::Leaf(leaf) => self
                .render_leaf(leaf, rect, top, window, cx)
                .into_any_element(),
            Node::Split {
                id,
                dir,
                ratio,
                a,
                b,
            } => {
                let (x, y, w, h) = rect;
                let t = self.theme();
                let dragging = matches!(self.drag, Some(Drag::Split { id: d, .. }) if d == *id);
                let split_id = *id;
                let dir = *dir;
                let divider = div()
                    .id(SharedString::from(format!("split-divider-{split_id}")))
                    .group(format!("split-divider-group-{split_id}"))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(match dir {
                        SplitDir::Vertical => CursorStyle::ResizeLeftRight,
                        SplitDir::Horizontal => CursorStyle::ResizeUpDown,
                    })
                    .when(dir == SplitDir::Vertical, |d| d.w(px(5.)).h_full())
                    .when(dir == SplitDir::Horizontal, |d| d.h(px(5.)).w_full())
                    .child(
                        div()
                            .when(dir == SplitDir::Vertical, |d| d.w(px(1.)).h_full())
                            .when(dir == SplitDir::Horizontal, |d| d.h(px(1.)).w_full())
                            .bg(c(if dragging { t.accent } else { t.border }))
                            .group_hover(format!("split-divider-group-{split_id}"), |s| {
                                s.bg(c(t.accent))
                            }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            this.drag = Some(Drag::Split {
                                id: split_id,
                                dir,
                                origin: match dir {
                                    SplitDir::Vertical => x,
                                    SplitDir::Horizontal => y,
                                },
                                extent: match dir {
                                    SplitDir::Vertical => w,
                                    SplitDir::Horizontal => h,
                                },
                            });
                            cx.notify();
                        }),
                    );
                match dir {
                    SplitDir::Vertical => {
                        let aw = ((w - 5.) * ratio).max(120.);
                        let bw = (w - 5. - aw).max(120.);
                        div()
                            .size_full()
                            .flex()
                            .child(div().w(px(aw)).h_full().flex_none().child(self.render_node(
                                a,
                                (x, y, aw, h),
                                top,
                                window,
                                cx,
                            )))
                            .child(divider)
                            .child(div().w(px(bw)).h_full().flex_none().child(self.render_node(
                                b,
                                (x + aw + 5., y, bw, h),
                                top,
                                window,
                                cx,
                            )))
                            .into_any_element()
                    }
                    SplitDir::Horizontal => {
                        let ah = ((h - 5.) * ratio).max(100.);
                        let bh = (h - 5. - ah).max(100.);
                        div()
                            .size_full()
                            .flex()
                            .flex_col()
                            .child(div().h(px(ah)).w_full().flex_none().child(self.render_node(
                                a,
                                (x, y, w, ah),
                                top,
                                window,
                                cx,
                            )))
                            .child(divider)
                            .child(div().h(px(bh)).w_full().flex_none().child(self.render_node(
                                b,
                                (x, y + ah + 5., w, bh),
                                false,
                                window,
                                cx,
                            )))
                            .into_any_element()
                    }
                }
            }
        }
    }

    /// Sidebar resize handle: 5px grab strip over the 1px border,
    /// hover/drag accent line, double-click resets to default width.
    /// Full window height (Obsidian): the line and its drag hot zone
    /// run through the topbar and the status bar, not just the
    /// middle row — rendered as an absolute overlay at `edge_x`
    /// (the sidebar/center boundary) above all three bands.
    fn render_resize_handle(
        &self,
        left: bool,
        edge_x: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme();
        let dragging = self.demo_divider
            || matches!(self.drag, Some(Drag::LeftSidebar { .. }) if left)
            || matches!(self.drag, Some(Drag::RightSidebar { .. }) if !left);
        div()
            .id(if left { "resize-left" } else { "resize-right" })
            .group(if left {
                "resize-left-group"
            } else {
                "resize-right-group"
            })
            .absolute()
            .left(px(edge_x - 2.))
            .top(px(0.))
            .bottom(px(0.))
            .w(px(5.))
            .flex()
            .justify_center()
            .cursor(CursorStyle::ResizeLeftRight)
            .child(
                div()
                    .w(px(1.))
                    .h_full()
                    .bg(c(if dragging { t.accent } else { t.border }))
                    .group_hover(
                        if left {
                            "resize-left-group"
                        } else {
                            "resize-right-group"
                        },
                        |s| s.bg(c(t.accent)),
                    ),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    let x = f32::from(event.position.x);
                    this.drag = Some(if left {
                        Drag::LeftSidebar {
                            start_x: x,
                            start_w: this.left_width,
                        }
                    } else {
                        Drag::RightSidebar {
                            start_x: x,
                            start_w: this.right_width,
                        }
                    });
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.click_count() >= 2 {
                    if left {
                        this.left_width = settings::LEFT_DEFAULT;
                    } else {
                        this.right_width = settings::RIGHT_DEFAULT;
                    }
                    this.drag = None;
                    this.persist_workspace();
                    cx.notify();
                }
            }))
    }

    fn render_right(&self, cx: &mut Context<Self>) -> Div {
        if let Some((pid, vid)) = self.plugin_sidebar.clone() {
            let t = self.theme();
            let (title, view_icon) = self.plugin_view_title(&pid, &vid);
            let schema = self
                .plugin_view_cache
                .get(&(pid.clone(), vid.clone()))
                .cloned();
            let handler = self.plugin_event_handler(&pid, &vid, cx);
            return div()
                .w(px(self.right_width))
                .flex_none()
                .flex()
                .flex_col()
                .bg(c(t.bg_secondary))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(14.))
                        .pt(px(12.))
                        .pb(px(8.))
                        .child(icon(&view_icon, 14., c(t.accent)))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(t.text_muted))
                                .child(title),
                        )
                        .child(
                            icon_button(&t, "plugin-sidebar-close", "x", false, "关闭插件面板")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.plugin_sidebar = None;
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    self.scroll_wrap(
                        "plugin-sidebar",
                        &self.plugin_scroll.clone(),
                        div()
                            .id("plugin-sidebar-scroll")
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .track_scroll(&self.plugin_scroll)
                            .px(px(14.))
                            .pb(px(16.))
                            .child(match schema {
                                Some(schema) => schema_ui::render_schema(
                                    &self.localize_schema(&pid, &schema),
                                    &self.schema_theme(),
                                    &self.plugin_input,
                                    &handler,
                                    schema_ui::SchemaScope {
                                        plugin: &pid,
                                        view: &vid,
                                    },
                                ),
                                None => div()
                                    .text_size(px(self.ui_fs()))
                                    .text_color(c(t.text_faint))
                                    .child("插件视图未加载"),
                            })
                            .into_any_element(),
                        cx,
                    ),
                );
        }
        if self.right_view == RightView::Ai {
            return self.render_ai_sidebar(cx);
        }
        if self.right_view == RightView::Review {
            return self.render_review_center(cx);
        }
        // View switchers live in the topbar; the panel shows one view.
        let mut scroll = div()
            .id("right-scroll")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .track_scroll(&self.right_scroll)
            .px(px(14.))
            .pt(px(12.))
            .pb(px(16.))
            .flex()
            .flex_col()
            .gap(px(18.));

        let mut outline = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .child(section_title(&self.theme(), "大纲"));
        if let Some(note) = self.active_note().cloned() {
            if note.headings.is_empty() {
                outline = outline.child(
                    div()
                        .px(px(6.))
                        .py(px(2.))
                        .text_size(px(self.ui_fs()))
                        .text_color(c(self.theme().text_faint))
                        .child("当前笔记没有标题（用 # 添加标题后这里会出现大纲）"),
                );
            }
            // Current heading: last heading at/before the caret
            // (editing) or the reading scroll position (reading).
            let leaf_id = self.focused_leaf;
            let caret = self
                .editors
                .get(&(leaf_id, note.rel_path.clone()))
                .map(|e| e.head)
                .unwrap_or(0);
            let reading_frac = if self.mode_of(leaf_id) == EditorMode::Reading {
                self.reading_scrolls.get(&leaf_id).map(|h| {
                    let off = -f32::from(h.offset().y);
                    let max = f32::from(h.max_offset().y);
                    if max > 0. {
                        (off / max).clamp(0., 1.)
                    } else {
                        0.
                    }
                })
            } else {
                None
            };
            let content_len = note.content.as_ref().map(|c| c.len()).unwrap_or(0);
            let probe = match reading_frac {
                Some(frac) => (frac * content_len as f32) as usize,
                None => caret,
            };
            let current_idx = note.headings.iter().rposition(|h| h.offset <= probe);
            for (i, heading) in note.headings.iter().enumerate() {
                let rel = note.rel_path.clone();
                let offset = heading.offset;
                let is_current = current_idx == Some(i);
                outline = outline.child(
                    div()
                        .id(SharedString::from(format!("outline-{i}")))
                        .pl(px((heading.level.saturating_sub(1)) as f32 * 14. + 6.))
                        .pr(px(6.))
                        .py(px(3.))
                        .rounded(px(4.))
                        .when(is_current, |d| d.bg(c(self.theme().bg_active)))
                        .hover(|s| s.bg(c(self.theme().bg_hover)))
                        .text_size(px(self.ui_fs()))
                        .text_color(c(if is_current || heading.level == 1 {
                            self.theme().text
                        } else {
                            self.theme().text_muted
                        }))
                        .when(is_current, |d| d.font_weight(FontWeight::SEMIBOLD))
                        .child(heading.text.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.jump_to_offset(&rel, offset);
                            cx.notify();
                        })),
                );
            }
        } else {
            outline = outline.child(
                div()
                    .px(px(6.))
                    .py(px(2.))
                    .text_size(px(self.ui_fs()))
                    .text_color(c(self.theme().text_faint))
                    .child("打开一篇笔记后显示大纲"),
            );
        }
        if self.right_view == RightView::Outline {
            scroll = scroll.child(outline);
        }

        let mut backlinks = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .child(section_title(&self.theme(), "反向链接"));
        if let Some(note) = self.active_note() {
            let links = self.index.backlinks(&note.rel_path.clone());
            if links.is_empty() {
                backlinks = backlinks.child(
                    div()
                        .px(px(6.))
                        .py(px(2.))
                        .text_size(px(self.ui_fs()))
                        .text_color(c(self.theme().text_faint))
                        .child("暂无反向链接"),
                );
            }
            for (rel, title) in links {
                backlinks = backlinks.child(
                    div()
                        .id(SharedString::from(format!("backlink-{rel}")))
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .px(px(6.))
                        .py(px(4.))
                        .rounded(px(4.))
                        .hover(|s| s.bg(c(self.theme().bg_hover)))
                        .child(icon("link", 13., c(self.theme().accent)))
                        .child(
                            div()
                                .text_size(px(self.ui_fs()))
                                .text_color(c(self.theme().text_muted))
                                .child(title),
                        )
                        .on_mouse_down(
                            MouseButton::Middle,
                            cx.listener({
                                let rel = rel.clone();
                                move |this, _: &MouseDownEvent, _, cx| {
                                    this.open_note_new_tab(&rel);
                                    cx.notify();
                                }
                            }),
                        )
                        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                            if this
                                .tree_rename
                                .as_ref()
                                .map(|r| r.rel == rel)
                                .unwrap_or(false)
                            {
                                return;
                            }
                            let mods = event.modifiers();
                            this.open_note_click(&rel, mods.control || mods.platform);
                            cx.notify();
                        })),
                );
            }
        }
        if self.right_view == RightView::Links {
            // Outgoing links of the focused note, resolved to titles.
            let mut outgoing = div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(section_title(&self.theme(), "出链"));
            if let Some(note) = self.active_note() {
                let out_links = self.index.outgoing(&note.rel_path.clone());
                if out_links.is_empty() {
                    outgoing = outgoing.child(
                        div()
                            .px(px(6.))
                            .py(px(2.))
                            .text_size(px(self.ui_fs()))
                            .text_color(c(self.theme().text_faint))
                            .child("暂无出链（用 [[笔记名]] 添加链接）"),
                    );
                }
                for (rel, title) in out_links {
                    outgoing = outgoing.child(
                        div()
                            .id(SharedString::from(format!("outlink-{rel}")))
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .px(px(6.))
                            .py(px(4.))
                            .rounded(px(4.))
                            .hover(|s| s.bg(c(self.theme().bg_hover)))
                            .child(icon("link", 13., c(self.theme().accent)))
                            .child(
                                div()
                                    .text_size(px(self.ui_fs()))
                                    .text_color(c(self.theme().text_muted))
                                    .child(title),
                            )
                            .on_mouse_down(
                                MouseButton::Middle,
                                cx.listener({
                                    let rel = rel.clone();
                                    move |this, _: &MouseDownEvent, _, cx| {
                                        this.open_note_new_tab(&rel);
                                        cx.notify();
                                    }
                                }),
                            )
                            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                let mods = event.modifiers();
                                this.open_note_click(&rel, mods.control || mods.platform);
                                cx.notify();
                            })),
                    );
                }
            }
            // 多维表 Note 字段反链：引用当前笔记的记录。
            let mut qbase_links = div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(section_title(&self.theme(), "多维表引用"));
            if let Some(note) = self.active_note() {
                let generation = self.index.generation;
                let mut cache = self.qbase_backlink_cache.borrow_mut();
                let stale = cache
                    .as_ref()
                    .map(|(n, g, _)| n != &note.rel_path || *g != generation)
                    .unwrap_or(true);
                if stale {
                    let files: Vec<String> = self.index.qbases.iter().cloned().collect();
                    let links = crate::qbase_query::qbase_backlinks(
                        &self.index.root,
                        &files,
                        &note.rel_path,
                    );
                    *cache = Some((note.rel_path.clone(), generation, links));
                }
                let links = cache
                    .as_ref()
                    .map(|(_, _, l)| l.clone())
                    .unwrap_or_default();
                drop(cache);
                if links.is_empty() {
                    qbase_links = qbase_links.child(
                        div()
                            .px(px(6.))
                            .py(px(2.))
                            .text_size(px(self.ui_fs()))
                            .text_color(c(self.theme().text_faint))
                            .child("暂无多维表记录引用"),
                    );
                }
                for link in links {
                    let file = link.file.clone();
                    let table_idx = link.table_idx;
                    let rec = link.rec;
                    qbase_links = qbase_links.child(
                        div()
                            .id(SharedString::from(format!(
                                "qbase-backlink-{}-{rec}",
                                link.file
                            )))
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .px(px(6.))
                            .py(px(4.))
                            .rounded(px(4.))
                            .hover(|s| s.bg(c(self.theme().bg_hover)))
                            .child(icon("table", 13., c(self.theme().accent)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_size(px(self.ui_fs()))
                                            .text_color(c(self.theme().text_muted))
                                            .child(link.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(c(self.theme().text_faint))
                                            .child(format!(
                                                "{} · {} · {}",
                                                link.file, link.table, link.field
                                            )),
                                    ),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.qbase_open_backlink(&file, table_idx, rec);
                                cx.notify();
                            })),
                    );
                }
            }
            scroll = scroll.child(backlinks).child(outgoing).child(qbase_links);
        }

        let mut chips = div().flex().flex_wrap().gap(px(6.));
        if self.index.tag_counts().is_empty() {
            chips = chips.child(
                div()
                    .px(px(6.))
                    .py(px(2.))
                    .text_size(px(self.ui_fs()))
                    .text_color(c(self.theme().text_faint))
                    .child("暂无标签（在笔记中写 #标签 后这里会出现）"),
            );
        }
        for (tag, count) in self.index.tag_counts().iter() {
            let tag_owned = tag.clone();
            chips = chips.child(
                div()
                    .id(SharedString::from(format!("tag-chip-{tag}")))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .px(px(8.))
                    .py(px(3.))
                    .rounded_full()
                    .bg(rgb(self.theme().accent_deep).opacity(0.16))
                    .hover(|s| s.bg(rgb(self.theme().accent_deep).opacity(0.30)))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(self.theme().accent))
                            .child(format!("#{tag}")),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(c(self.theme().text_faint))
                            .child(count.to_string()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.search_for_tag(&tag_owned);
                        cx.notify();
                    })),
            );
        }
        if self.right_view == RightView::Tags {
            scroll = scroll.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(section_title(&self.theme(), "标签"))
                    .child(chips),
            );
        }

        div()
            .w(px(self.right_width))
            .flex_none()
            .flex()
            .flex_col()
            .bg(c(self.theme().bg_secondary))
            .child({
                let handle = self.right_scroll.clone();
                self.scroll_wrap("right-panel", &handle, scroll.into_any_element(), cx)
            })
    }

    /// Leaves touching the top edge, with their topbar segment widths.
    /// Vertical splits share the topbar; a horizontal split's lower
    /// leaf keeps its own tab bar inside the content area.
    fn top_leaves(node: &Node, width: f32, out: &mut Vec<(Leaf, f32)>) {
        match node {
            Node::Leaf(leaf) => out.push((leaf.clone(), width)),
            Node::Split {
                dir, ratio, a, b, ..
            } => match dir {
                SplitDir::Vertical => {
                    let aw = ((width - 5.) * ratio).max(120.);
                    let bw = (width - 5. - aw).max(120.);
                    Self::top_leaves(a, aw, out);
                    Self::top_leaves(b, bw, out);
                }
                SplitDir::Horizontal => Self::top_leaves(a, width, out),
            },
        }
    }

    /// Unified 40px header across the whole window (Obsidian titlebar):
    /// left view switchers + left sidebar toggle, the top leaves' tab
    /// bars, right view switchers + right sidebar toggle. The toggles
    /// migrate with sidebar state: open = at the sidebar's inner edge,
    /// closed = at the window edge, so they are always reachable.
    fn render_topbar(
        &self,
        win_w: f32,
        left_disp: f32,
        right_disp: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme();
        // macOS: transparent titlebar, traffic lights sit inside our
        // 32px topbar at x=12 (group ~52px wide) -> reserve 72px.
        // Other platforms keep native decorations, no reserve.
        let traffic_pad = if cfg!(target_os = "macos") { 72. } else { 0. };
        let ribbon_w = if self.settings.show_ribbon { 44. } else { 0. };

        // Segments follow the animated widths; the collapsed
        // minimum keeps the toggle (and mac traffic lights) put.
        // A sidebar dragged to max squeezes the center tab bar to
        // nothing, but both toggles stay inside the window: shrink
        // the larger segment when the two would overflow.
        let mut left_seg_w = (ribbon_w + left_disp).max(traffic_pad + 44.);
        let mut right_seg_w = right_disp.max(44.);
        if left_seg_w + right_seg_w > win_w {
            let excess = left_seg_w + right_seg_w - win_w;
            if left_seg_w >= right_seg_w {
                left_seg_w = (left_seg_w - excess).max(44.);
            } else {
                right_seg_w = (right_seg_w - excess).max(44.);
            }
        }
        let center_w = (win_w - left_seg_w - right_seg_w).max(0.);

        // --- left segment ---
        let mut left_seg = div()
            .w(px(left_seg_w))
            .flex_none()
            .overflow_hidden()
            .h_full()
            .border_b_1()
            .border_color(c(t.border))
            .flex()
            .items_center()
            .gap(px(2.))
            .pr(px(6.));
        if self.left_visible {
            left_seg = left_seg.pl(px(ribbon_w.max(traffic_pad) + 4.));
            let tabs: [(&str, &str, LeftView, String); 4] = [
                (
                    "top-left-files",
                    "folder",
                    LeftView::Files,
                    "文件列表".into(),
                ),
                (
                    "top-left-search",
                    "search",
                    LeftView::Search,
                    format!("搜索{}", self.hotkey_suffix("global-search")),
                ),
                (
                    "top-left-bookmarks",
                    "bookmark",
                    LeftView::Bookmarks,
                    "书签".into(),
                ),
                (
                    "top-left-assets",
                    "paperclip",
                    LeftView::Assets,
                    "附件".into(),
                ),
            ];
            for (id, name, view, tip) in tabs {
                left_seg = left_seg.child(
                    icon_button(&t, id, name, self.left_view == view, &tip).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.left_view = view;
                            this.left_visible = true;
                            if view == LeftView::Search {
                                this.set_active_input(ActiveInput::Search);
                            }
                            this.persist_workspace();
                            cx.notify();
                        },
                    )),
                );
            }
            left_seg = left_seg.child(div().flex_1());
        } else {
            left_seg = left_seg.pl(px(traffic_pad + 6.));
        }
        left_seg = left_seg.child(
            icon_button(
                &t,
                "toggle-left",
                "panel-left",
                self.left_visible,
                &format!("切换左侧边栏{}", self.hotkey_suffix("toggle-left")),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.left_visible = !this.left_visible;
                this.persist_workspace();
                cx.notify();
            })),
        );

        // --- center: top leaves' tab bars ---
        let mut leaves = Vec::new();
        Self::top_leaves(&self.layout, center_w, &mut leaves);
        let mut center = div()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .flex()
            .overflow_hidden();
        let mut center_x = left_seg_w;
        for (i, (leaf, w)) in leaves.iter().enumerate() {
            if i > 0 {
                center = center.child(
                    div()
                        .w(px(5.))
                        .flex_none()
                        .flex()
                        .justify_center()
                        .child(div().w(px(1.)).h_full().bg(c(t.border))),
                );
            }
            if i > 0 {
                center_x += 5.;
            }
            center = center.child(
                div()
                    .w(px(*w))
                    .flex_none()
                    .h_full()
                    .child(self.render_tabs(leaf, center_x, 0., *w, cx)),
            );
            center_x += *w;
        }

        // --- right segment ---
        let mut right_seg = div()
            .w(px(right_seg_w))
            .flex_none()
            .overflow_hidden()
            .h_full()
            .border_b_1()
            .border_color(c(t.border))
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(6.));
        if self.right_visible {
            let tabs: [(&str, &str, RightView, &str); 5] = [
                ("top-right-outline", "list", RightView::Outline, "大纲"),
                ("top-right-links", "link", RightView::Links, "反向链接"),
                ("top-right-tags", "tags", RightView::Tags, "标签"),
                ("top-right-ai", "sparkles", RightView::Ai, "AI 助手"),
                (
                    "top-right-review",
                    "shield-check",
                    RightView::Review,
                    "审核中心",
                ),
            ];
            for (id, name, view, tip) in tabs {
                right_seg = right_seg.child(
                    icon_button(&t, id, name, self.right_view == view, tip).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.right_view = view;
                            this.plugin_sidebar = None;
                            this.persist_workspace();
                            cx.notify();
                        },
                    )),
                );
            }
            right_seg = right_seg.child(div().flex_1());
        }
        right_seg = right_seg.child(
            icon_button(
                &t,
                "toggle-right",
                "panel-right",
                self.right_visible,
                &format!("切换右侧边栏{}", self.hotkey_suffix("toggle-right")),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.right_visible = !this.right_visible;
                this.persist_workspace();
                cx.notify();
            })),
        );

        div()
            .h(px(32.))
            .flex_none()
            .flex()
            .bg(c(t.header_bg))
            // No container bottom border: side segments carry their
            // own, tab bars break theirs under the active tab.
            // Blank topbar area drags the window; buttons/tabs above it
            // keep their clicks. Double-click zooms (macOS behaviour).
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, event: &MouseDownEvent, window, _| {
                    if event.click_count == 2 {
                        window.titlebar_double_click();
                    }
                }),
            )
            .child(left_seg)
            .child(center)
            .child(right_seg)
    }

    fn tab_list_menu(&mut self, leaf_id: u64, x: f32, y: f32) {
        let Some(leaf) = self.layout.leaf(leaf_id).cloned() else {
            return;
        };
        let mut actions = HashMap::new();
        let mut items = Vec::new();
        for (i, rel) in leaf.tabs.iter().enumerate() {
            let title = self
                .index
                .entries
                .get(rel)
                .map(|n| n.title.clone())
                .unwrap_or_else(|| index::title_of(rel));
            let id = format!("pick-{i}");
            actions.insert(
                id.clone(),
                MenuAction::TabListPick {
                    leaf: leaf_id,
                    idx: i,
                },
            );
            items.push(
                menu::MenuItem::new(&id, &title)
                    .icon(if leaf.is_pinned(rel) { "pin" } else { "file" })
                    .checked(i == leaf.active && !leaf.graph),
            );
        }
        self.open_menu(x - 220., y + 8., items, actions);
    }

    fn more_context_menu(&mut self, leaf_id: u64, x: f32, y: f32) {
        use menu::MenuItem as M;
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        for (id, mode) in [
            ("reading", EditorMode::Reading),
            ("live", EditorMode::LivePreview),
            ("source", EditorMode::Source),
        ] {
            a.insert(
                id.into(),
                MenuAction::MoreMode {
                    leaf: leaf_id,
                    mode,
                },
            );
        }
        a.insert(
            "split-right".into(),
            MenuAction::MoreSplit {
                leaf: leaf_id,
                dir: SplitDir::Vertical,
            },
        );
        a.insert(
            "split-down".into(),
            MenuAction::MoreSplit {
                leaf: leaf_id,
                dir: SplitDir::Horizontal,
            },
        );
        a.insert(
            "close-split".into(),
            MenuAction::MoreCloseSplit { leaf: leaf_id },
        );
        a.insert("rename".into(), MenuAction::MoreRename { leaf: leaf_id });
        a.insert(
            "close-tab".into(),
            MenuAction::MoreCloseTab { leaf: leaf_id },
        );
        a.insert("settings".into(), MenuAction::MoreSettings);
        let mode = self.mode_of(leaf_id);
        let items = vec![
            M::new("reading", "阅读模式")
                .icon("book-open")
                .checked(mode == EditorMode::Reading),
            M::new("live", "实时预览")
                .icon("pen")
                .checked(mode == EditorMode::LivePreview),
            M::new("source", "源码模式")
                .icon("terminal")
                .checked(mode == EditorMode::Source),
            M::new("split-right", "左右分屏").icon("columns").sep(),
            M::new("split-down", "上下分屏").icon("rows"),
            M::new("close-split", "关闭当前分屏").icon("x"),
            M::new("rename", "重命名笔记…").icon("pen-line").sep(),
            M::new("close-tab", "关闭标签页").icon("x"),
            M::new("settings", "打开设置").icon("settings").sep(),
        ];
        self.open_menu(x - 220., y + 8., items, a);
    }

    /// Generic context-menu overlay (menu.rs model): Obsidian shape —
    /// rounded, deep shadow, separators, hover highlight, checked
    /// tick, shortcut hints, submenu chevron, danger items red.
    /// Placement flips at window edges; scrim click / Esc closes.
    fn render_menus(&self, win_w: f32, win_h: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.context_menu.as_ref()?;
        let t = self.theme();
        let menu_w = 264.;
        let menu_h = menu::menu_height(&open.items);
        let (mx, my) = menu::place_menu(open.x, open.y, menu_w, menu_h, win_w, win_h);

        let render_items = |items: &[menu::MenuItem],
                            selected: Option<usize>,
                            submenu_of: Option<usize>,
                            in_submenu: bool,
                            cx: &mut Context<Self>| {
            let mut col = div().flex().flex_col().p(px(6.));
            for (i, item) in items.iter().enumerate() {
                if item.separator_before {
                    col = col.child(div().h(px(1.)).my(px(4.)).mx(px(8.)).bg(c(t.border)));
                }
                let id = item.id.clone();
                let has_sub = !item.submenu.is_empty();
                let disabled = item.disabled;
                let highlighted = selected == Some(i) || submenu_of == Some(i);
                let mut row = div()
                    .id(SharedString::from(format!(
                        "menu-{}-{i}-{id}",
                        if in_submenu { "sub" } else { "main" }
                    )))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(30.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .when(highlighted && !disabled, |d| d.bg(c(t.bg_hover)))
                    .child(
                        div()
                            .w(px(16.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(item.checked, |d| {
                                d.child(icon("check", 14., c(t.text_muted)))
                            }),
                    )
                    .child(
                        div()
                            .w(px(18.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .children(item.icon.as_ref().map(|name| {
                                icon(
                                    name,
                                    15.,
                                    c(if disabled {
                                        t.text_faint
                                    } else if item.danger {
                                        0xe5534b
                                    } else {
                                        t.text_muted
                                    }),
                                )
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(self.ui_fs() + 1.))
                            .text_color(c(if disabled {
                                t.text_faint
                            } else if item.danger {
                                0xe5534b
                            } else {
                                t.text
                            }))
                            .child(item.label.clone()),
                    );
                if let Some(shortcut) = &item.shortcut {
                    row = row.child(
                        div()
                            .flex_none()
                            .text_size(px(11.))
                            .text_color(c(t.text_faint))
                            .child(shortcut.clone()),
                    );
                }
                if has_sub {
                    row = row.child(icon("chevron-right", 14., c(t.text_faint)));
                }
                if disabled {
                    // Clicking a disabled item does nothing and must
                    // not close the menu (Obsidian).
                    row = row.on_click(cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }));
                }
                if !disabled {
                    row = row
                        .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
                            if let Some(menu) = &mut this.context_menu {
                                if in_submenu {
                                    if menu.sub_selected != Some(i) {
                                        menu.sub_selected = Some(i);
                                        cx.notify();
                                    }
                                } else if menu.selected != Some(i)
                                    || menu.submenu != if has_sub { Some(i) } else { None }
                                {
                                    menu.selected = Some(i);
                                    menu.submenu = if has_sub { Some(i) } else { None };
                                    menu.sub_selected = None;
                                    cx.notify();
                                }
                            }
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if has_sub {
                                if let Some(menu) = &mut this.context_menu {
                                    menu.submenu = Some(i);
                                    menu.selected = Some(i);
                                }
                                cx.notify();
                                return;
                            }
                            let action = this
                                .context_menu
                                .as_ref()
                                .and_then(|m| m.actions.get(&id).cloned());
                            this.context_menu = None;
                            if let Some(action) = action {
                                this.run_menu_action(action, cx);
                            }
                            cx.notify();
                        }));
                }
                col = col.child(row);
            }
            col
        };

        let mut root = overlay_scrim("menu-scrim")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.context_menu = None;
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.context_menu = None;
                    cx.notify();
                }),
            )
            .child(
                overlay_panel(cx)
                    .absolute()
                    .left(px(mx))
                    .top(px(my))
                    .w(px(menu_w))
                    .rounded(px(10.))
                    .bg(c(t.modal_bg))
                    .border_1()
                    .border_color(c(t.modal_border))
                    .shadow_lg()
                    .child(render_items(
                        &open.items,
                        open.selected,
                        open.submenu,
                        false,
                        cx,
                    )),
            );
        if let Some(sub_idx) = open.submenu {
            if let Some(parent) = open.items.get(sub_idx) {
                if !parent.submenu.is_empty() {
                    // Parent row top edge (menu::item_offset_y is
                    // the single source for row geometry).
                    let item_y = my + menu::item_offset_y(&open.items, sub_idx);
                    let sub_w = 208.;
                    let sub_h = menu::menu_height(&parent.submenu);
                    let (sx, sy) =
                        menu::place_submenu(mx, menu_w, item_y - 6., sub_w, sub_h, win_w, win_h);
                    root = root.child(
                        overlay_panel(cx)
                            .absolute()
                            .left(px(sx))
                            .top(px(sy))
                            .w(px(sub_w))
                            .rounded(px(10.))
                            .bg(c(t.modal_bg))
                            .border_1()
                            .border_color(c(t.modal_border))
                            .shadow_lg()
                            .child(render_items(
                                &parent.submenu,
                                open.sub_selected,
                                None,
                                true,
                                cx,
                            )),
                    );
                }
            }
        }
        Some(root.into_any_element())
    }

    fn render_confirm(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let confirm = self.confirm.as_ref()?;
        let t = self.theme();
        Some(
            overlay_scrim("confirm-scrim")
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(0x000000).opacity(t.scrim))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        // Click outside a confirm = cancel.
                        this.confirm = None;
                        cx.notify();
                    }),
                )
                .child(
                    overlay_panel(cx)
                        .w(px(380.))
                        .p(px(20.))
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .rounded(px(12.))
                        .bg(c(t.modal_bg))
                        .border_1()
                        .border_color(c(t.modal_border))
                        .shadow_lg()
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(t.text))
                                .child(confirm.title.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(self.ui_fs()))
                                .text_color(c(t.text_muted))
                                .child(confirm.body.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .mt(px(6.))
                                .child(
                                    div()
                                        .id("confirm-cancel")
                                        .px(px(14.))
                                        .py(px(6.))
                                        .rounded(px(6.))
                                        .bg(c(t.bg_hover))
                                        .text_size(px(self.ui_fs()))
                                        .text_color(c(t.text))
                                        .child("取消")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.confirm = None;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    div()
                                        .id("confirm-ok")
                                        .px(px(14.))
                                        .py(px(6.))
                                        .rounded(px(6.))
                                        .bg(c(0xc93a32))
                                        .text_size(px(self.ui_fs()))
                                        .text_color(c(0xffffff))
                                        .child(confirm.confirm_label.clone())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.run_confirm(cx);
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Eight-dot spinner for the background index build; phase
    /// advances with wall time, repainted by the 120ms poll loop.
    fn index_spinner(&self) -> Div {
        let t = self.theme();
        let phase = self
            .index_spin_start
            .map(|at| (at.elapsed().as_millis() / 100) as usize % 8)
            .unwrap_or(0);
        let mut spinner = div().relative().size(px(14.)).flex_none();
        for i in 0..8 {
            let angle = i as f32 * std::f32::consts::TAU / 8.;
            let x = 5.75 + 4.75 * angle.cos();
            let y = 5.75 + 4.75 * angle.sin();
            let behind = (phase + 8 - i) % 8;
            let opacity = 1. - behind as f32 * 0.11;
            spinner = spinner.child(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .size(px(2.5))
                    .rounded_full()
                    .bg(c(t.accent))
                    .opacity(opacity),
            );
        }
        spinner
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> Div {
        let words = self
            .active_rel()
            .and_then(|rel| {
                self.editors
                    .get(&(self.focused_leaf, rel.clone()))
                    .map(|e| vault::word_count(&e.text))
                    .or_else(|| self.index.note(&rel).map(|n| n.word_count))
            })
            .unwrap_or(0);
        let mut bar = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .px(px(12.))
            .h(px(26.))
            .flex_none()
            .bg(c(self.theme().bg_primary_alt))
            .border_t_1()
            .border_color(c(self.theme().border))
            .text_size(px(12.))
            .text_color(c(self.theme().text_muted))
            .when(!self.index.ready, |d| d.child(self.index_spinner()))
            .child(div().child(if self.index.ready {
                format!("{} 篇笔记", self.index.len())
            } else {
                format!("{} 篇笔记 · 索引构建中…", self.index.len())
            }));
        bar = bar.child(div().flex_1());
        let when_ctx = self.when_context();
        for item in self
            .registry
            .status
            .clone()
            .into_iter()
            .filter(|item| self.when_visible(item.when.as_deref(), &when_ctx))
        {
            let text = self
                .plugin_status
                .get(&item.plugin_id)
                .cloned()
                .unwrap_or_else(|| item.text.clone());
            let mut el = div()
                .id(format!("status-{}", item.plugin_id))
                .flex()
                .items_center()
                .gap(px(5.))
                .child(text);
            if let Some(action) = item.action.clone() {
                el = el
                    .cursor_pointer()
                    .hover(|d| d.text_color(c(self.theme().text)))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.run_action(action.clone(), cx)),
                    );
            }
            bar = bar.child(el);
        }
        let cursor_count = self
            .active_rel()
            .and_then(|rel| self.editors.get(&(self.focused_leaf, rel)))
            .map(|e| e.cursor_heads().len())
            .unwrap_or(1);
        if cursor_count > 1 {
            bar = bar.child(
                div()
                    .text_color(c(self.theme().accent))
                    .child(format!("{cursor_count} 个光标 · Esc 取消")),
            );
        }
        bar.child(div().child(format!("{words} 字")))
            .child(div().child({
                let dirty = self
                    .active_rel()
                    .and_then(|rel| self.editors.get(&(self.focused_leaf, rel)))
                    .map(|e| e.dirty)
                    .unwrap_or(false);
                let truncated = self
                    .active_rel()
                    .and_then(|rel| self.index.note(&rel))
                    .map(|n| n.truncated)
                    .unwrap_or(false);
                if truncated {
                    "大文件 · 仅元数据索引".to_string()
                } else {
                    match self.mode_of(self.focused_leaf) {
                        EditorMode::Reading => "阅读模式".to_string(),
                        EditorMode::LivePreview if dirty => "实时预览 · 未保存".to_string(),
                        EditorMode::LivePreview => "实时预览".to_string(),
                        EditorMode::Source if dirty => "源码模式 · 未保存".to_string(),
                        EditorMode::Source => "源码模式".to_string(),
                    }
                }
            }))
    }

    fn apply_toggle(&mut self, which: &str) {
        match which {
            "readable" => self.settings.readable_line_length = !self.settings.readable_line_length,
            "properties" => self.settings.show_properties = !self.settings.show_properties,
            "attachments" => self.settings.show_attachments = !self.settings.show_attachments,
            "ribbon" => self.settings.show_ribbon = !self.settings.show_ribbon,
            "status" => self.settings.show_status_bar = !self.settings.show_status_bar,
            "inspiration" => {
                self.settings.inspiration_enabled = !self.settings.inspiration_enabled;
                self.rebuild_registry();
            }
            "graph" => {
                self.settings.core_graph_enabled = !self.settings.core_graph_enabled;
                self.rebuild_registry();
            }
            "canvas" => {
                self.settings.core_canvas_enabled = !self.settings.core_canvas_enabled;
                self.rebuild_registry();
            }
            "daily" => {
                self.settings.core_daily_enabled = !self.settings.core_daily_enabled;
                self.rebuild_registry();
            }
            "templates" => {
                self.settings.core_templates_enabled = !self.settings.core_templates_enabled;
                self.rebuild_registry();
            }
            "template-on-new" => {
                self.settings.template_on_new_note = !self.settings.template_on_new_note;
            }
            "hot-reload" => {
                self.settings.plugin_dev_hot_reload = !self.settings.plugin_dev_hot_reload;
                if self.settings.plugin_dev_hot_reload {
                    self.snapshot_plugin_mtimes();
                }
            }
            _ => {}
        }
        self.persist_settings();
    }

    fn toggle_control(&self, id: &'static str, on: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme();
        div()
            .id(id)
            .w(px(40.))
            .h(px(22.))
            .flex_none()
            .flex()
            .items_center()
            .px(px(2.))
            .rounded_full()
            .bg(c(if on { t.accent_deep } else { t.bg_active }))
            .hover(|s| s.opacity(0.85))
            .child(
                div()
                    .size(px(18.))
                    .rounded_full()
                    .bg(c(0xffffff))
                    .when(on, |d| d.ml(px(18.))),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.apply_toggle(id);
                cx.notify();
            }))
    }

    fn segmented(
        &self,
        options: Vec<(&'static str, bool, &'static str)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme();
        let mut bar = div()
            .flex()
            .gap(px(2.))
            .p(px(3.))
            .rounded(px(8.))
            .bg(c(t.bg_primary_alt))
            .border_1()
            .border_color(c(t.border));
        for (label, selected, action) in options {
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("seg-{action}")))
                    .px(px(14.))
                    .py(px(5.))
                    .rounded(px(6.))
                    .when(selected, |d| d.bg(c(t.bg_active)))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .text_size(px(self.ui_fs()))
                    .text_color(c(if selected { t.text } else { t.text_muted }))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        match action {
                            "theme-dark" => {
                                this.settings.theme = ThemeKind::Dark;
                                this.settings.theme_id = "dark".into();
                                this.settings.accent_override = false;
                            }
                            "theme-light" => {
                                this.settings.theme = ThemeKind::Light;
                                this.settings.theme_id = "light".into();
                                this.settings.accent_override = false;
                            }
                            "editor-md" => this.settings.default_editor = DefaultEditor::Markdown,
                            "editor-block" => this.settings.default_editor = DefaultEditor::Block,
                            "mode-reading" => this.settings.default_mode = DefaultMode::Reading,
                            "mode-live" => this.settings.default_mode = DefaultMode::LivePreview,
                            "mode-source" => this.settings.default_mode = DefaultMode::Source,
                            "link-wiki" => this.settings.link_format = LinkFormat::Wikilink,
                            "link-md" => this.settings.link_format = LinkFormat::Markdown,
                            "lang-zh" | "lang-en" => {
                                this.settings.language =
                                    if action == "lang-zh" { "zh" } else { "en" }.into();
                                // Plugin views re-render in the new
                                // language on next open/refresh.
                                this.plugin_view_cache.clear();
                                this.plugin_settings_cache.clear();
                            }
                            _ => {}
                        }
                        this.persist_settings();
                        cx.notify();
                    })),
            );
        }
        bar
    }

    fn slider_control(
        &self,
        kind: SliderKind,
        frac: f32,
        value_label: String,
        modal_w: f32,
        win_w: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme();
        // Track geometry mirrors the modal layout so drags map 1:1.
        let track_w = 180.;
        let modal_left = (win_w - modal_w) / 2.;
        let x0 = modal_left + modal_w - 32. - 240.;
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .w(px(240.))
            .child(
                div()
                    .id(SharedString::from(format!("slider-{kind:?}")))
                    .w(px(track_w))
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .relative()
                            .w(px(track_w))
                            .h(px(4.))
                            .rounded_full()
                            .bg(c(t.bg_active))
                            .child(
                                div()
                                    .absolute()
                                    .left(px(0.))
                                    .top(px(0.))
                                    .h(px(4.))
                                    .w(px(track_w * frac.clamp(0., 1.)))
                                    .rounded_full()
                                    .bg(c(t.accent)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .left(px(track_w * frac.clamp(0., 1.) - 8.))
                                    .top(px(-6.))
                                    .size(px(16.))
                                    .rounded_full()
                                    .bg(c(0xffffff))
                                    .border_1()
                                    .border_color(c(t.border))
                                    .shadow_sm(),
                            ),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            let x = f32::from(event.position.x);
                            this.drag = Some(Drag::Slider {
                                kind,
                                x0,
                                width: track_w,
                            });
                            this.apply_slider(kind, (x - x0) / track_w);
                            cx.notify();
                        }),
                    ),
            )
            .child(
                div()
                    .w(px(48.))
                    .text_size(px(self.ui_fs()))
                    .text_color(c(t.text_muted))
                    .child(value_label),
            )
    }

    fn text_field_control(
        &self,
        field: TextField,
        value: &str,
        placeholder: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme();
        let editing = self.editing_field == Some(field);
        div()
            .id(SharedString::from(format!("field-{field:?}")))
            .w(px(240.))
            .px(px(10.))
            .py(px(6.))
            .rounded(px(6.))
            .bg(c(t.bg_primary))
            .border_1()
            .border_color(c(if editing { t.accent } else { t.border }))
            .cursor(CursorStyle::IBeam)
            .text_size(px(self.ui_fs()))
            .text_color(c(if value.is_empty() {
                t.text_faint
            } else {
                t.text
            }))
            .child(if value.is_empty() {
                placeholder.to_string()
            } else if editing {
                format!("{value}▌")
            } else {
                value.to_string()
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_active_input(ActiveInput::SettingsField);
                this.editing_field = Some(field);
                cx.notify();
            }))
    }

    fn setting_row(&self, title: &str, desc: &str, control: AnyElement) -> Div {
        let t = self.theme();
        div()
            .flex()
            .items_center()
            .gap(px(24.))
            .py(px(14. * t.density))
            .border_b_1()
            .border_color(c(t.border))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(c(t.text))
                            .child(title.to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(c(t.text_muted))
                            .child(desc.to_string()),
                    ),
            )
            .child(div().flex_none().child(control))
    }

    fn settings_page_content(
        &self,
        modal_w: f32,
        win_w: f32,
        cx: &mut Context<Self>,
    ) -> (String, Div) {
        let t = self.theme();
        let s = &self.settings;
        let body = div().flex().flex_col();
        match self.settings_page {
            SettingsPage::Editor => (
                "编辑器".into(),
                body.child(self.setting_row(
                    "默认编辑器",
                    "Markdown 编辑器打开 .md 笔记（实时预览/阅读/源码）；块编辑器（Quiet 式）打开 .xml 富文档。选块编辑器后新建笔记默认建富文档；打开 .md 时顶部会出现「用块编辑器打开」——它生成同名 .xml 转换副本供块编辑，原 .md 文件永不改动（两种格式无法无损互转，副本与原文之后各自独立）。",
                    self.segmented(
                        vec![
                            (
                                "Markdown 编辑器",
                                s.default_editor == DefaultEditor::Markdown,
                                "editor-md",
                            ),
                            (
                                "块编辑器",
                                s.default_editor == DefaultEditor::Block,
                                "editor-block",
                            ),
                        ],
                        cx,
                    )
                    .into_any_element(),
                ))
                .child(self.setting_row(
                    "正文字号",
                    "阅读视图的正文字体大小，标题按比例缩放。",
                    self.slider_control(
                        SliderKind::EditorFontSize,
                        (s.editor_font_size - 13.) / 9.,
                        format!("{} px", s.editor_font_size as i32),
                        modal_w,
                        win_w,
                        cx,
                    )
                    .into_any_element(),
                ))
                .child(self.setting_row(
                    "可读行宽",
                    "限制正文最大宽度并居中，关闭后铺满分屏。",
                    self.toggle_control("readable", s.readable_line_length, cx)
                        .into_any_element(),
                ))
                .child(self.setting_row(
                    "行宽",
                    "可读行宽开启时的正文最大宽度。",
                    self.slider_control(
                        SliderKind::LineWidth,
                        (s.line_width - 480.) / 520.,
                        format!("{} px", s.line_width as i32),
                        modal_w,
                        win_w,
                        cx,
                    )
                    .into_any_element(),
                ))
                .child(self.setting_row(
                    "默认编辑模式",
                    "新打开的笔记与新分屏进入的模式（已打开的分屏不受影响）。",
                    self.segmented(
                        vec![
                            (
                                "阅读",
                                s.default_mode == DefaultMode::Reading,
                                "mode-reading",
                            ),
                            (
                                "实时预览",
                                s.default_mode == DefaultMode::LivePreview,
                                "mode-live",
                            ),
                            (
                                "源码",
                                s.default_mode == DefaultMode::Source,
                                "mode-source",
                            ),
                        ],
                        cx,
                    )
                    .into_any_element(),
                ))
                .child(self.setting_row(
                    "显示属性区",
                    "在正文顶部显示 frontmatter 属性（tags、created 等）。",
                    self.toggle_control("properties", s.show_properties, cx)
                        .into_any_element(),
                )),
            ),
            SettingsPage::Appearance => {
                let accents: [(u32, &str); 5] = [
                    (0xa882ff, "紫"),
                    (0x4aa8e0, "蓝"),
                    (0x4caf7d, "绿"),
                    (0xe8a13a, "橙"),
                    (0xe06a9a, "粉"),
                ];
                let mut swatches = div().flex().gap(px(8.)).w(px(240.)).justify_end();
                for (color, _name) in accents {
                    let selected = s.accent == color;
                    swatches = swatches.child(
                        div()
                            .id(SharedString::from(format!("accent-{color:x}")))
                            .size(px(26.))
                            .rounded_full()
                            .bg(c(color))
                            .when(selected, |d| {
                                d.border_2().border_color(c(t.text))
                            })
                            .hover(|st| st.opacity(0.85))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.accent = color;
                                this.settings.accent_override = true;
                                this.persist_settings();
                                cx.notify();
                            })),
                    );
                }
                (
                    "外观".into(),
                    body.child(self.appearance_theme_section(cx))
                    .child(self.setting_row(
                        "强调色",
                        "双链、标签、选中态等高亮颜色。点选后覆盖主题包的强调色；切换主题时恢复主题色。",
                        swatches.into_any_element(),
                    ))
                    .child(self.setting_row(
                        "界面字号",
                        "文件树与标签页的字体大小。",
                        self.slider_control(
                            SliderKind::UiFontSize,
                            (s.ui_font_size - 12.) / 3.,
                            format!("{} px", s.ui_font_size as i32),
                            modal_w,
                            win_w,
                            cx,
                        )
                        .into_any_element(),
                    ))
                    .child(self.setting_row(
                        "显示 Ribbon",
                        "最左侧图标栏。关闭后可用命令面板操作。",
                        self.toggle_control("ribbon", s.show_ribbon, cx)
                            .into_any_element(),
                    ))
                    .child(self.setting_row(
                        "插件界面语言",
                        "插件字符串表（localizations）与 {{t.*}} 文案跟随此设置；宿主界面暂未全量翻译。",
                        self.segmented(
                            vec![
                                ("中文", s.language == "zh", "lang-zh"),
                                ("English", s.language == "en", "lang-en"),
                            ],
                            cx,
                        )
                        .into_any_element(),
                    ))
                    .child(self.setting_row(
                        "显示状态栏",
                        "底部笔记数、字数与插件状态项。",
                        self.toggle_control("status", s.show_status_bar, cx)
                            .into_any_element(),
                    )),
                )
            }
            SettingsPage::FilesLinks => (
                "文件与链接".into(),
                body.child(self.setting_row(
                    "新建笔记位置",
                    "相对 Vault 的文件夹，留空为 Vault 根目录。点击后直接打字修改，Enter 确认。",
                    self.text_field_control(
                        TextField::NewNoteFolder,
                        &s.new_note_folder,
                        "Vault 根目录",
                        cx,
                    )
                    .into_any_element(),
                ))
                .child(self.setting_row(
                    "附件文件夹",
                    "粘贴或拖入图片/文件时的存放位置，链接自动插入当前笔记。",
                    self.text_field_control(
                        TextField::AttachmentFolder,
                        &s.attachment_folder,
                        "附件",
                        cx,
                    )
                    .into_any_element(),
                ))
                .child(self.setting_row(
                    "文件树显示附件",
                    "在左侧文件树中显示图片、PDF 等非 Markdown 文件。",
                    self.toggle_control("attachments", s.show_attachments, cx)
                        .into_any_element(),
                ))
                .child(self.setting_row(
                    "链接格式",
                    "插入链接时使用的格式（灵感卡片等插件插入动作会遵循）。",
                    self.segmented(
                        vec![
                            (
                                "[[双链]]",
                                s.link_format == LinkFormat::Wikilink,
                                "link-wiki",
                            ),
                            (
                                "Markdown",
                                s.link_format == LinkFormat::Markdown,
                                "link-md",
                            ),
                        ],
                        cx,
                    )
                    .into_any_element(),
                )),
            ),
            SettingsPage::Hotkeys => {
                let q = self.hotkey_query.to_lowercase();
                let mac = cfg!(target_os = "macos");
                let mut list = div().flex().flex_col().child(
                    div()
                        .py(px(10.))
                        .child(self.text_field_control(
                            TextField::HotkeySearch,
                            &self.hotkey_query,
                            "搜索命令…（直接打字）",
                            cx,
                        )),
                );
                if let Some(error) = &self.hotkey_error {
                    list = list.child(
                        div()
                            .px(px(12.))
                            .py(px(8.))
                            .mb(px(8.))
                            .rounded(px(8.))
                            .bg(rgb(0xe5534b).opacity(0.14))
                            .text_size(px(self.ui_fs()))
                            .text_color(c(0xe5534b))
                            .child(error.clone()),
                    );
                }
                if let Some((id, binding, owner)) = &self.hotkey_conflict {
                    let title = hotkeys::command_title(id).unwrap_or(id.as_str());
                    list = list.child(
                        div()
                            .px(px(12.))
                            .py(px(10.))
                            .mb(px(8.))
                            .rounded(px(8.))
                            .bg(rgb(t.accent_deep).opacity(0.16))
                            .border_1()
                            .border_color(c(t.accent_deep))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .text_size(px(self.ui_fs()))
                                    .line_height(px(19.))
                                    .text_color(c(t.text))
                                    .child(format!(
                                        "{} 已被「{owner}」使用。替换后「{owner}」将解除绑定，「{title}」改用该组合键。",
                                        binding.display(mac)
                                    )),
                            )
                            .child(
                                div()
                                    .id("hotkey-conflict-replace")
                                    .flex_none()
                                    .px(px(12.))
                                    .py(px(5.))
                                    .rounded(px(6.))
                                    .bg(c(t.accent_deep))
                                    .text_size(px(self.ui_fs()))
                                    .text_color(c(0xffffff))
                                    .hover(|st| st.opacity(0.85))
                                    .child("替换")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some((id, binding, _)) =
                                            this.hotkey_conflict.take()
                                        {
                                            // Steal: unbind the owner,
                                            // then assign.
                                            if let Some(
                                                hotkeys::Conflict::Command(
                                                    owner,
                                                ),
                                            ) = this.hotkeys.conflict(&id, &binding)
                                            {
                                                this.hotkeys.set(&owner, None);
                                            }
                                            this.apply_hotkey(&id, Some(binding));
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("hotkey-conflict-cancel")
                                    .flex_none()
                                    .px(px(12.))
                                    .py(px(5.))
                                    .rounded(px(6.))
                                    .bg(c(t.bg_hover))
                                    .text_size(px(self.ui_fs()))
                                    .text_color(c(t.text))
                                    .hover(|st| st.opacity(0.85))
                                    .child("取消")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.hotkey_conflict = None;
                                        cx.notify();
                                    })),
                            ),
                    );
                }
                // Built-in commands + plugin commands (suggested
                // hotkeys enter the same rebind table).
                let mut hotkey_rows: Vec<(String, String)> = hotkeys::COMMANDS
                    .iter()
                    .map(|(id, title, _)| (id.to_string(), title.to_string()))
                    .collect();
                for dyn_cmd in self.hotkeys.dynamic() {
                    hotkey_rows.push((dyn_cmd.id.clone(), dyn_cmd.title.clone()));
                }
                for (id, title) in &hotkey_rows {
                    let id = id.as_str();
                    let title = title.as_str();
                    if !q.is_empty() && !title.to_lowercase().contains(&q) {
                        continue;
                    }
                    let recording = self.hotkey_recording.as_deref() == Some(id);
                    let binding = self.hotkeys.effective(id);
                    let custom = self.hotkeys.is_custom(id);
                    let id_owned = id.to_string();
                    let id_reset = id.to_string();
                    let id_unbind = id.to_string();
                    let chip_label = if recording {
                        "按下组合键…（Esc 取消）".to_string()
                    } else {
                        match &binding {
                            Some(b) => b.display(mac),
                            None => "未绑定".to_string(),
                        }
                    };
                    let mut row = div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .py(px(9.))
                        .border_b_1()
                        .border_color(c(t.border))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .text_size(px(self.ui_fs()))
                                        .text_color(c(t.text))
                                        .child(title.to_string()),
                                )
                                .when(custom, |d| {
                                    d.child(
                                        div()
                                            .px(px(6.))
                                            .py(px(1.))
                                            .rounded_full()
                                            .bg(rgb(t.accent_deep).opacity(0.18))
                                            .text_size(px(11.))
                                            .text_color(c(t.accent))
                                            .child("已自定义"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("hotkey-chip-{id}")))
                                .min_w(px(120.))
                                .px(px(10.))
                                .py(px(5.))
                                .rounded(px(6.))
                                .text_center()
                                .bg(c(if recording {
                                    t.bg_active
                                } else {
                                    t.bg_primary_alt
                                }))
                                .border_1()
                                .border_color(c(if recording {
                                    t.accent
                                } else {
                                    t.border
                                }))
                                .text_size(px(12.))
                                .text_color(c(if binding.is_some() || recording {
                                    t.text
                                } else {
                                    t.text_faint
                                }))
                                .hover(|st| st.border_color(c(t.accent)))
                                .child(chip_label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.hotkey_error = None;
                                    this.hotkey_conflict = None;
                                    this.hotkey_recording =
                                        if this.hotkey_recording.as_deref()
                                            == Some(id_owned.as_str())
                                        {
                                            None
                                        } else {
                                            Some(id_owned.clone())
                                        };
                                    cx.notify();
                                })),
                        );
                    if binding.is_some() && !recording {
                        row = row.child(icon_button(
                            &t,
                            format!("hotkey-unbind-{id}"),
                            "x",
                            false,
                            "解除绑定",
                        ).on_click(cx.listener(move |this, _, _, cx| {
                            this.apply_hotkey(&id_unbind, None);
                            cx.notify();
                        })));
                    }
                    if custom {
                        row = row.child(icon_button(
                            &t,
                            format!("hotkey-reset-{id}"),
                            "rotate-ccw",
                            false,
                            "恢复默认",
                        ).on_click(cx.listener(move |this, _, _, cx| {
                            this.hotkeys.reset(&id_reset);
                            this.hotkeys.save(&this.index.root);
                            cx.notify();
                        })));
                    }
                    list = list.child(row);
                }
                // Registry commands without a rebindable binding yet.
                let others: Vec<String> = self
                    .registry
                    .commands
                    .iter()
                    .filter(|cmd| {
                        hotkey_id_for_action(&cmd.action).is_none()
                            && !matches!(
                                cmd.action,
                                CommandAction::PluginCommand { .. }
                            )
                    })
                    .map(|cmd| cmd.title.clone())
                    .filter(|title| q.is_empty() || title.to_lowercase().contains(&q))
                    .collect();
                if !others.is_empty() {
                    list = list.child(
                        div()
                            .pt(px(16.))
                            .pb(px(4.))
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text_faint))
                            .child("其他命令（暂不支持绑定快捷键）"),
                    );
                    for title in others {
                        list = list.child(
                            div()
                                .flex()
                                .items_center()
                                .py(px(9.))
                                .border_b_1()
                                .border_color(c(t.border))
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(px(self.ui_fs()))
                                        .text_color(c(t.text_muted))
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .px(px(8.))
                                        .py(px(3.))
                                        .text_size(px(12.))
                                        .text_color(c(t.text_faint))
                                        .child("—"),
                                ),
                        );
                    }
                }
                (
                    "快捷键".into(),
                    body.child(list)
                        .child(
                            div()
                                .pt(px(14.))
                                .flex()
                                .items_center()
                                .gap(px(12.))
                                .child(
                                    div()
                                        .id("hotkey-reset-all")
                                        .px(px(12.))
                                        .py(px(6.))
                                        .rounded(px(6.))
                                        .bg(c(t.bg_hover))
                                        .text_size(px(self.ui_fs()))
                                        .text_color(c(t.text))
                                        .hover(|st| st.opacity(0.85))
                                        .child("恢复全部默认")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.hotkeys.reset_all();
                                            this.hotkeys.save(&this.index.root);
                                            this.hotkey_recording = None;
                                            this.hotkey_conflict = None;
                                            this.hotkey_error = None;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(px(12.))
                                        .line_height(px(17.))
                                        .text_color(c(t.text_faint))
                                        .child(
                                            "点击组合键后按下新组合即可改绑（需含 ⌘/Ctrl 或 Alt）；录制时按 Backspace 解除绑定。改绑保存在 .obnote/hotkeys.json，菜单与命令面板提示随之更新。",
                                        ),
                                ),
                        ),
                )
            }
            SettingsPage::CorePlugins => (
                "核心插件".into(),
                body.child(self.setting_row(
                    "图谱视图",
                    "Ribbon 图谱入口与「打开图谱」命令。",
                    self.toggle_control("graph", s.core_graph_enabled, cx)
                        .into_any_element(),
                ))
                .child(self.setting_row(
                    "Canvas 白板",
                    "Ribbon 白板入口与「新建 Canvas」命令；.canvas 为 JSON Canvas 格式，与 Obsidian 互通。",
                    self.toggle_control("canvas", s.core_canvas_enabled, cx)
                        .into_any_element(),
                ))
                .child(self.setting_row(
                    "日记",
                    "Ribbon 日记入口与「打开今日日记」命令。",
                    self.toggle_control("daily", s.core_daily_enabled, cx)
                        .into_any_element(),
                ))
                .child(self.setting_row(
                    "模板",
                    "Ribbon 模板入口与「插入模板」命令；模板是模板文件夹里的普通笔记，支持 {{title}} / {{date}} / {{time}} 变量。",
                    self.toggle_control("templates", s.core_templates_enabled, cx)
                        .into_any_element(),
                ))
                .when(s.core_templates_enabled, |d| {
                    let count = templates::list_templates(
                        &self.index.root,
                        &s.template_folder,
                    )
                    .len();
                    d.child(self.setting_row(
                        "模板文件夹",
                        &format!(
                            "相对 Vault 的文件夹，当前找到 {count} 个模板。点击后直接打字修改，Enter 确认。"
                        ),
                        self.text_field_control(
                            TextField::TemplateFolder,
                            &s.template_folder,
                            "模板",
                            cx,
                        )
                        .into_any_element(),
                    ))
                    .child(self.setting_row(
                        "新建笔记套用模板",
                        "新建笔记时自动套用下方默认模板（变量按新笔记标题替换）。",
                        self.toggle_control(
                            "template-on-new",
                            s.template_on_new_note,
                            cx,
                        )
                        .into_any_element(),
                    ))
                    .child(self.setting_row(
                        "默认模板",
                        "模板的相对路径，如 模板/日记.md。点击后直接打字修改，Enter 确认。",
                        self.text_field_control(
                            TextField::DefaultTemplate,
                            &s.default_template,
                            "模板/日记.md",
                            cx,
                        )
                        .into_any_element(),
                    ))
                })
                .child(self.setting_row(
                    "灵感卡片（示例插件）",
                    "通过插件注册表贡献 Ribbon 图标、命令与状态栏项。关闭后三处立即消失。",
                    self.toggle_control("inspiration", s.inspiration_enabled, cx)
                        .into_any_element(),
                ))
                .child(
                    div()
                        .pt(px(14.))
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(c(t.text_faint))
                        .child(
                            "文件浏览器、搜索、命令面板等核心功能始终启用。核心插件与第三方 TSX 插件走同一贡献注册表；第三方插件在「第三方插件」页管理（受限模式 + 权限审批 + 沙箱）。",
                        ),
                ),
            ),
            SettingsPage::CommunityPlugins =>
                ("第三方插件".into(), self.community_plugins_page(cx)),
            SettingsPage::Ai => self.ai_settings_content(cx),
            SettingsPage::Mcp => self.mcp_settings_content(cx),
            SettingsPage::About => (
                "关于".into(),
                body.child(self.setting_row(
                    "ObNote",
                    "纯 Rust + GPUI 的桌面笔记应用，布局与交互对齐 Obsidian。",
                    div()
                        .text_size(px(self.ui_fs()))
                        .text_color(c(t.text_muted))
                        .child(format!("版本 {}", env!("CARGO_PKG_VERSION")))
                        .into_any_element(),
                ))
                .child(self.setting_row(
                    "GPUI",
                    "Zed 的 GPU 渲染 UI 框架（Apache 2.0）。",
                    div()
                        .text_size(px(self.ui_fs()))
                        .text_color(c(t.text_muted))
                        .child("0.3.0")
                        .into_any_element(),
                ))
                .child(self.setting_row(
                    "仓库",
                    "github.com/levenzsh-cloud/obnote",
                    div()
                        .text_size(px(self.ui_fs()))
                        .text_color(c(t.accent))
                        .child("levenzsh-cloud/obnote")
                        .into_any_element(),
                ))
                .child(self.setting_row(
                    "配置目录",
                    "设置与布局保存在 Vault 的 .obnote/ 下（settings.json / workspace.json）。",
                    div().into_any_element(),
                ))
                .child(self.setting_row(
                    "检查更新",
                    "查询 GitHub Releases 最新版本；ObNote 不自动下载或安装更新。",
                    self.small_button(
                        "about-check-update".into(),
                        if self.update_checking { "检查中…" } else { "检查更新" },
                        false,
                        cx,
                        |this, _| this.start_update_check(),
                    )
                    .into_any_element(),
                ))
                .when_some(self.update_status.clone(), |body, status| {
                    body.child(
                        div()
                            .py(px(8.))
                            .text_size(px(self.ui_fs()))
                            .text_color(c(t.accent))
                            .child(status),
                    )
                })
                .child(self.setting_row(
                    "诊断信息",
                    "复制版本 / 系统 / Vault 笔记数 / 崩溃日志尾部（已脱敏，不含笔记内容与密钥），用于反馈问题。",
                    self.small_button(
                        "about-copy-diagnostics".into(),
                        "复制诊断信息",
                        false,
                        cx,
                        |this, cx| {
                            let text = release::diagnostics(&this.index.root, this.index.len());
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                            this.update_status = Some("诊断信息已复制到剪贴板".into());
                        },
                    )
                    .into_any_element(),
                ))
                .child(self.setting_row(
                    "崩溃日志",
                    &format!("panic 记录追加到 {}（设置页诊断信息包含其尾部）。", release::crash_log_path().display()),
                    div().into_any_element(),
                )),
            ),
        }
    }

    fn plugin_toggle(
        &self,
        id: String,
        on: bool,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let t = self.theme();
        div()
            .id(SharedString::from(id))
            .w(px(40.))
            .h(px(22.))
            .flex_none()
            .flex()
            .items_center()
            .px(px(2.))
            .rounded_full()
            .bg(c(if on { t.accent_deep } else { t.bg_active }))
            .hover(|s| s.opacity(0.85))
            .child(
                div()
                    .size(px(18.))
                    .rounded_full()
                    .bg(c(0xffffff))
                    .when(on, |d| d.ml(px(18.))),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                on_click(this, cx);
                cx.notify();
            }))
    }

    fn small_button(
        &self,
        id: String,
        label: &str,
        primary: bool,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let t = self.theme();
        div()
            .id(SharedString::from(id))
            .flex_none()
            .px(px(12.))
            .py(px(5.))
            .rounded(px(6.))
            .text_size(px(self.ui_fs()))
            .when(primary, |d| d.bg(c(t.accent_deep)).text_color(c(0xffffff)))
            .when(!primary, |d| {
                d.bg(c(t.bg_hover))
                    .border_1()
                    .border_color(c(t.border))
                    .text_color(c(t.text))
            })
            .hover(|s| s.opacity(0.85))
            .child(label.to_string())
            .on_click(cx.listener(move |this, _, _, cx| {
                on_click(this, cx);
                cx.notify();
            }))
    }

    /// Settings → 第三方插件：restricted mode switch, discovered plugins
    /// with enable/approve/uninstall, per-plugin Schema settings.
    fn community_plugins_page(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme();
        let trust = self.trust_store.trust_for(&self.index.root);
        let mut page = div().flex().flex_col();

        // Restricted mode row.
        page = page.child(
            div()
                .flex()
                .items_center()
                .gap(px(24.))
                .py(px(14.))
                .border_b_1()
                .border_color(c(t.border))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .text_color(c(t.text))
                                        .child("信任此 Vault 的第三方插件"),
                                )
                                .child(
                                    div()
                                        .px(px(7.))
                                        .py(px(1.))
                                        .rounded_full()
                                        .bg(rgb(if trust.trusted {
                                            0x4caf7d
                                        } else {
                                            0xe8a13a
                                        })
                                        .opacity(0.18))
                                        .text_size(px(11.))
                                        .text_color(c(if trust.trusted {
                                            0x4caf7d
                                        } else {
                                            0xe8a13a
                                        }))
                                        .child(if trust.trusted {
                                            "已信任"
                                        } else {
                                            "受限模式"
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(17.))
                                .text_color(c(t.text_muted))
                                .child(
                                    "关闭时（受限模式）不运行任何第三方插件代码。信任开关保存在 Vault 之外，Vault 不能自行开启；每个插件启用时还需逐项批准权限。",
                                ),
                        ),
                )
                .child(self.plugin_toggle(
                    "vault-trust-toggle".into(),
                    trust.trusted,
                    cx,
                    move |this, _cx| {
                        let root = this.index.root.clone();
                        let now = this.trust_store.trust_for(&root).trusted;
                        this.trust_store.set_trusted(&root, !now);
                        this.reload_plugins();
                        this.status_msg = if !now {
                            "已信任此 Vault，插件按审批状态加载".into()
                        } else {
                            "已进入受限模式，第三方插件已停用".into()
                        };
                    },
                )),
        );

        // Market + developer rows (P5).
        page = page.child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .py(px(14.))
                .border_b_1()
                .border_color(c(t.border))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .text_color(c(t.text))
                                .child("插件市场"),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(17.))
                                .text_color(c(t.text_muted))
                                .child(
                                    "浏览/搜索/安装插件：下载后验签（Ed25519）与静态校验，安装默认不启用。注册表 URL 可在下方修改，离线时显示内置示例目录。",
                                ),
                        ),
                )
                .child(self.small_button(
                    "open-market".into(),
                    "浏览市场",
                    true,
                    cx,
                    |this, _cx| this.open_market(),
                )),
        );
        page = page.child(
            self.setting_row(
                "注册表 URL",
                "市场 catalog JSON 地址。留空则只用内置示例目录。",
                self.text_field_control(
                    TextField::RegistryUrl,
                    &self.settings.market_registry_url.clone(),
                    "https://…/registry.json",
                    cx,
                )
                .into_any_element(),
            ),
        );
        // GitHub Release 直接安装（Obsidian 式，安全管线与市场一致）。
        page = page.child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .py(px(14.))
                .border_b_1()
                .border_color(c(t.border))
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(c(t.text))
                        .child("从 GitHub 安装"),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(c(t.text_muted))
                        .child(
                            "输入 owner/repo 或 GitHub 仓库 URL，从 Release 安装 TSX 插件（资产 manifest.json + main.tsx，或 .obnote-plugin 包）。下载后验签/吊销/apiVersion 校验与市场一致，确认页可审计源码，安装默认不启用。",
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(self.text_field_control(
                            TextField::GithubRepo,
                            &self.market.github_repo.clone(),
                            "owner/repo",
                            cx,
                        ))
                        .child(self.text_field_control(
                            TextField::GithubTag,
                            &self.market.github_tag.clone(),
                            "tag（留空=latest）",
                            cx,
                        ))
                        .child(self.small_button(
                            "github-install".into(),
                            if self.market.busy { "拉取中…" } else { "安装" },
                            true,
                            cx,
                            |this, _cx| {
                                if !this.market.busy {
                                    this.github_install_start();
                                }
                            },
                        ))
                        .child(self.small_button(
                            "github-check-updates".into(),
                            "检查更新",
                            false,
                            cx,
                            |this, _cx| {
                                if !this.market.busy {
                                    this.github_check_updates();
                                }
                            },
                        )),
                )
                .when_some(self.market.github_message.clone(), |d, message| {
                    d.child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(c(t.text_muted))
                            .child(message),
                    )
                })
                .children(self.market.github_updates.clone().into_iter().map(
                    |(plugin_id, tag)| {
                        let pid = plugin_id.clone();
                        let tag_label = tag.clone();
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .text_size(px(12.))
                                    .text_color(c(t.text))
                                    .child(format!("{plugin_id} 有新版本 {tag_label}")),
                            )
                            .child(self.small_button(
                                format!("github-update-{plugin_id}"),
                                "更新",
                                true,
                                cx,
                                move |this, _cx| {
                                    this.github_update_plugin(&pid, &tag);
                                },
                            ))
                    },
                )),
        );
        page = page.child(
            self.setting_row(
                "开发者热重载",
                "监听已启用插件目录变化并自动重载；改坏时保留旧版运行并报错。插件日志见本页底部。",
                self.toggle_control("hot-reload", self.settings.plugin_dev_hot_reload, cx)
                    .into_any_element(),
            ),
        );

        if self.discovered_plugins.is_empty() {
            page = page.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(12.))
                    .py(px(48.))
                    .child(icon("puzzle", 40., c(t.text_faint)))
                    .child(
                        div()
                            .text_size(px(15.))
                            .text_color(c(t.text_muted))
                            .child("尚未安装第三方插件"),
                    )
                    .child(
                        div()
                            .max_w(px(440.))
                            .text_size(px(self.ui_fs()))
                            .line_height(px(20.))
                            .text_color(c(t.text_faint))
                            .child(
                                "TSX 是唯一公开插件轨道：从市场/GitHub 安装 TSX 源码包，或把插件放进 Vault 的 .obnote/plugins/<id>/（manifest.json + main.tsx），或先安装内置示例插件。",
                            ),
                    )
                    .child(self.small_button(
                        "install-example".into(),
                        "安装示例插件（字数统计）",
                        true,
                        cx,
                        |this, _cx| {
                            this.install_example_plugin();
                            this.reload_plugins();
                        },
                    )),
            );
            page = page.child(self.plugin_logs_section(cx));
            return page;
        }

        for entry in self.discovered_plugins.clone() {
            let pid = entry.id().to_string();
            let enabled = self.settings.enabled_plugins.iter().any(|id| id == &pid);
            let loaded = self.loaded_plugins.contains_key(&pid);
            let broken = entry.error.is_some();
            let (name, meta, desc, permissions) = match &entry.manifest {
                Some(m) => (
                    m.name.clone(),
                    format!(
                        "v{} · {}{}",
                        m.version,
                        m.kind.label(),
                        if m.author.is_empty() {
                            String::new()
                        } else {
                            format!(" · {}", m.author)
                        }
                    ),
                    m.description.clone(),
                    m.permissions.clone(),
                ),
                None => (
                    entry.folder.clone(),
                    String::new(),
                    String::new(),
                    Vec::new(),
                ),
            };
            let unapproved = entry.manifest.as_ref().map(|m| {
                if plugin_host::needs_approval(m, &trust) {
                    plugin_host::pending_permissions(m, &trust)
                } else {
                    Vec::new()
                }
            });
            let scope_pending = entry
                .manifest
                .as_ref()
                .map(|m| {
                    plugin_host::needs_approval(m, &trust)
                        && plugin_host::pending_permissions(m, &trust).is_empty()
                })
                .unwrap_or(false);
            let status = if broken {
                ("无法加载", 0xe06a5a)
            } else if loaded {
                ("运行中", 0x4caf7d)
            } else if !trust.trusted {
                ("受限模式未运行", 0xe8a13a)
            } else if enabled
                && (unapproved.as_ref().map(|u| !u.is_empty()).unwrap_or(false) || scope_pending)
            {
                ("待权限审批", 0xe8a13a)
            } else if enabled {
                ("已启用未加载", 0xe8a13a)
            } else {
                ("未启用", t.text_faint)
            };

            let mut card = div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .py(px(14.))
                .border_b_1()
                .border_color(c(t.border))
                .when(broken, |d| d.opacity(0.55));
            // Header row: icon, name/meta, status, toggle.
            let pid_toggle = pid.clone();
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(icon("puzzle", 18., c(t.accent)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(t.text))
                                    .child(name),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(c(t.text_faint))
                                    .child(meta),
                            )
                            .child(
                                div()
                                    .px(px(7.))
                                    .py(px(1.))
                                    .rounded_full()
                                    .bg(rgb(status.1).opacity(0.16))
                                    .text_size(px(11.))
                                    .text_color(c(status.1))
                                    .child(status.0),
                            ),
                    )
                    .when(!broken, |d| {
                        d.child(self.plugin_toggle(
                            format!("plugin-toggle-{pid}"),
                            enabled,
                            cx,
                            move |this, _cx| {
                                let now = this
                                    .settings
                                    .enabled_plugins
                                    .iter()
                                    .any(|id| id == &pid_toggle);
                                this.set_plugin_enabled(&pid_toggle, !now);
                            },
                        ))
                    }),
            );
            if !desc.is_empty() {
                card = card.child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(c(t.text_muted))
                        .child(desc),
                );
            }
            if let Some(err) = &entry.error {
                card = card.child(
                    div()
                        .text_size(px(12.))
                        .text_color(c(0xe06a5a))
                        .child(err.clone()),
                );
            }
            if let Some(err) = self.plugin_errors.get(&pid) {
                if !broken {
                    card = card.child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(c(0xe06a5a))
                            .child(err.clone()),
                    );
                }
            }
            // Revoked installed plugin: red warning + one-click disable.
            // Never auto-disabled (stale revocation data must not
            // kill a working plugin); the user decides.
            if let Some(revoked) = entry
                .manifest
                .as_ref()
                .and_then(|m| self.revocation(&pid, &m.version).cloned())
            {
                let pid_disable = pid.clone();
                card = card.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .px(px(12.))
                        .py(px(9.))
                        .rounded(px(8.))
                        .bg(rgb(0xe06a5a).opacity(0.12))
                        .border_1()
                        .border_color(c(0xe06a5a))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_size(px(12.))
                                .line_height(px(17.))
                                .text_color(c(0xe06a5a))
                                .child(if revoked.reason.is_empty() {
                                    "⛔ 此已安装版本已被市场吊销，建议立即禁用。".to_string()
                                } else {
                                    format!(
                                        "⛔ 此已安装版本已被市场吊销：{}。建议立即禁用。",
                                        revoked.reason
                                    )
                                }),
                        )
                        .when(enabled, |d| {
                            d.child(self.small_button(
                                format!("plugin-disable-revoked-{pid}"),
                                "一键禁用",
                                true,
                                cx,
                                move |this, _cx| {
                                    this.set_plugin_enabled(&pid_disable, false);
                                    this.status_msg = format!("已禁用被吊销插件 {pid_disable}");
                                },
                            ))
                        }),
                );
            }
            if !permissions.is_empty() {
                // Per-item grants once anything was approved/revoked:
                // each permission can be revoked/restored on its own;
                // the plugin keeps running, denied calls fail per-call.
                let approved = trust.approvals.get(&pid).cloned().unwrap_or_default();
                let revoked_perms = trust.revoked.get(&pid).cloned().unwrap_or_default();
                if approved.is_empty() && revoked_perms.is_empty() {
                    let mut chips = div().flex().flex_wrap().gap(px(6.)).items_center().child(
                        div()
                            .text_size(px(11.))
                            .text_color(c(t.text_faint))
                            .child("权限（启用时逐项审批）"),
                    );
                    for perm in &permissions {
                        chips = chips.child(
                            div()
                                .px(px(7.))
                                .py(px(1.))
                                .rounded_full()
                                .bg(c(t.bg_hover))
                                .border_1()
                                .border_color(c(t.border))
                                .text_size(px(11.))
                                .text_color(c(t.text_muted))
                                .child(format!("{} · {}", perm.as_str(), perm.describe().0)),
                        );
                    }
                    card = card.child(chips);
                } else {
                    let mut rows = div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .p(px(10.))
                        .rounded(px(8.))
                        .bg(c(t.bg_secondary))
                        .border_1()
                        .border_color(c(t.border))
                        .child(
                            div()
                                .text_size(px(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(t.text_faint))
                                .child("权限逐项管理（撤销后该项调用立即被拒，插件其余功能继续）"),
                        );
                    for perm in &permissions {
                        let perm = *perm;
                        let dangerous = matches!(
                            perm,
                            plugin::Permission::VaultWrite
                                | plugin::Permission::Network
                                | plugin::Permission::Clipboard
                        );
                        let (state_label, state_color) = if approved.contains(&perm) {
                            ("已批准", 0x4caf7d)
                        } else if revoked_perms.contains(&perm) {
                            ("已撤销", 0xe06a5a)
                        } else {
                            ("待审批", 0xe8a13a)
                        };
                        let pid_row = pid.clone();
                        let pid_row2 = pid.clone();
                        let is_approved = approved.contains(&perm);
                        let is_revoked = revoked_perms.contains(&perm);
                        rows = rows.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .text_size(px(12.))
                                        .text_color(c(if dangerous { 0xe06a5a } else { t.text }))
                                        .child(format!(
                                            "{} · {}{}",
                                            perm.as_str(),
                                            perm.describe().0,
                                            if dangerous { "（高风险）" } else { "" }
                                        )),
                                )
                                .child(
                                    div()
                                        .px(px(7.))
                                        .py(px(1.))
                                        .rounded_full()
                                        .bg(rgb(state_color).opacity(0.16))
                                        .text_size(px(11.))
                                        .text_color(c(state_color))
                                        .child(state_label),
                                )
                                .when(is_approved, |d| {
                                    d.child(self.small_button(
                                        format!("perm-revoke-{pid}-{}", perm.as_str()),
                                        "撤销",
                                        false,
                                        cx,
                                        move |this, _cx| {
                                            let root = this.index.root.clone();
                                            this.trust_store
                                                .revoke_permission(&root, &pid_row, perm);
                                            this.status_msg = format!(
                                                "已撤销 {pid_row} 的 {} 权限",
                                                perm.as_str()
                                            );
                                            this.reload_plugins();
                                        },
                                    ))
                                })
                                .when(is_revoked, |d| {
                                    d.child(self.small_button(
                                        format!("perm-restore-{pid}-{}", perm.as_str()),
                                        "恢复批准",
                                        false,
                                        cx,
                                        move |this, _cx| {
                                            let root = this.index.root.clone();
                                            this.trust_store
                                                .restore_permission(&root, &pid_row2, perm);
                                            this.status_msg = format!(
                                                "已恢复 {pid_row2} 的 {} 权限",
                                                perm.as_str()
                                            );
                                            this.reload_plugins();
                                        },
                                    ))
                                }),
                        );
                        // Network scope narrowing rows under the
                        // network permission.
                        if perm == plugin::Permission::Network && is_approved {
                            if let Some(m) = &entry.manifest {
                                let ceiling = plugin_host::NetworkScope::of(m);
                                let scope = trust
                                    .network_scopes
                                    .get(&pid)
                                    .cloned()
                                    .unwrap_or_else(|| ceiling.clone());
                                for domain in &ceiling.domains {
                                    let domain = domain.clone();
                                    let active = scope.domains.contains(&domain);
                                    let manifest_scope = m.clone();
                                    let scope_now = scope.clone();
                                    rows = rows.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .pl(px(16.))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w(px(0.))
                                                    .text_size(px(11.))
                                                    .text_color(c(t.text_muted))
                                                    .child(format!(
                                                        "域名 {domain}{}",
                                                        if active {
                                                            ""
                                                        } else {
                                                            "（已收窄移除）"
                                                        }
                                                    )),
                                            )
                                            .child(self.small_button(
                                                format!("net-domain-{pid}-{domain}"),
                                                if active { "移除" } else { "恢复" },
                                                false,
                                                cx,
                                                move |this, _cx| {
                                                    let mut next = scope_now.clone();
                                                    if active {
                                                        next.domains.retain(|d| d != &domain);
                                                    } else if !next.domains.contains(&domain) {
                                                        next.domains.push(domain.clone());
                                                    }
                                                    let root = this.index.root.clone();
                                                    this.trust_store.set_network_scope(
                                                        &root,
                                                        &manifest_scope,
                                                        next,
                                                    );
                                                    this.reload_plugins();
                                                },
                                            )),
                                    );
                                }
                                if ceiling.allow_local {
                                    let manifest_scope = m.clone();
                                    let scope_now = scope.clone();
                                    rows = rows.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .pl(px(16.))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w(px(0.))
                                                    .text_size(px(11.))
                                                    .text_color(c(0xe06a5a))
                                                    .child(format!(
                                                        "本机网络访问（高风险）{}",
                                                        if scope.allow_local {
                                                            ""
                                                        } else {
                                                            "（已收窄关闭）"
                                                        }
                                                    )),
                                            )
                                            .child(self.small_button(
                                                format!("net-local-{pid}"),
                                                if scope.allow_local {
                                                    "关闭"
                                                } else {
                                                    "恢复"
                                                },
                                                false,
                                                cx,
                                                move |this, _cx| {
                                                    let mut next = scope_now.clone();
                                                    next.allow_local = !next.allow_local;
                                                    let root = this.index.root.clone();
                                                    this.trust_store.set_network_scope(
                                                        &root,
                                                        &manifest_scope,
                                                        next,
                                                    );
                                                    this.reload_plugins();
                                                },
                                            )),
                                    );
                                }
                            }
                        }
                    }
                    card = card.child(rows);
                }
            }
            // Actions row.
            let mut actions = div().flex().gap(px(8.)).items_center();
            if enabled
                && !loaded
                && (unapproved.as_ref().map(|u| !u.is_empty()).unwrap_or(false) || scope_pending)
            {
                let pid_approve = pid.clone();
                actions = actions.child(self.small_button(
                    format!("plugin-approve-{pid}"),
                    "审批权限",
                    true,
                    cx,
                    move |this, _cx| {
                        this.approval_pending = Some(pid_approve.clone());
                    },
                ));
            }
            if market::has_backup(&self.index.root, &pid) {
                let pid_rollback = pid.clone();
                actions = actions.child(self.small_button(
                    format!("plugin-rollback-{pid}"),
                    "回滚旧版",
                    false,
                    cx,
                    move |this, _cx| {
                        match market::rollback(&this.index.root, &pid_rollback) {
                            Ok(version) => {
                                this.status_msg =
                                    format!("插件 {pid_rollback} 已回滚到 v{version}");
                            }
                            Err(err) => this.status_msg = err,
                        }
                        this.reload_plugins();
                        this.snapshot_plugin_mtimes();
                    },
                ));
            }
            if self.uninstall_pending.as_deref() == Some(pid.as_str()) {
                let pid_keep = pid.clone();
                let pid_delete = pid.clone();
                actions = actions
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(0xe06a5a))
                            .child("卸载并如何处理插件数据与密钥？"),
                    )
                    .child(self.small_button(
                        format!("plugin-uninstall-keep-{pid}"),
                        "保留数据与密钥卸载",
                        true,
                        cx,
                        move |this, _cx| this.uninstall_plugin(&pid_keep, true),
                    ))
                    .child(self.small_button(
                        format!("plugin-uninstall-delete-{pid}"),
                        "删除数据与密钥卸载",
                        false,
                        cx,
                        move |this, _cx| this.uninstall_plugin(&pid_delete, false),
                    ))
                    .child(self.small_button(
                        format!("plugin-uninstall-cancel-{pid}"),
                        "取消",
                        false,
                        cx,
                        |this, _cx| this.uninstall_pending = None,
                    ));
            } else {
                let pid_uninstall = pid.clone();
                actions = actions.child(self.small_button(
                    format!("plugin-uninstall-{pid}"),
                    "卸载",
                    false,
                    cx,
                    move |this, _cx| {
                        this.uninstall_pending = Some(pid_uninstall.clone());
                    },
                ));
            }
            card = card.child(actions);
            // Plugin's own settings (Schema) when loaded.
            if loaded
                && entry
                    .manifest
                    .as_ref()
                    .map(|m| m.contributes.settings_page)
                    .unwrap_or(false)
            {
                if let Some(schema) = self.plugin_settings_cache.get(&pid) {
                    let handler = self.plugin_event_handler(&pid, "__settings", cx);
                    card = card.child(
                        div()
                            .mt(px(4.))
                            .p(px(12.))
                            .rounded(px(8.))
                            .bg(c(t.bg_secondary))
                            .border_1()
                            .border_color(c(t.border))
                            .child(schema_ui::render_schema(
                                &self.localize_schema(&pid, schema),
                                &self.schema_theme(),
                                &self.plugin_input,
                                &handler,
                                schema_ui::SchemaScope {
                                    plugin: &pid,
                                    view: "__settings",
                                },
                            )),
                    );
                }
            }

            // Network scope + schedules + permission usage log.
            if let Some(m) = &entry.manifest {
                if m.permissions.contains(&plugin::Permission::Network) {
                    let scope = if m.network_domains.is_empty() {
                        "网络范围：任意公网域名（禁内网）".to_string()
                    } else {
                        format!("网络范围：仅 {}", m.network_domains.join("、"))
                    };
                    let scope = if m.allow_local_network {
                        format!("{scope} · 含本机网络")
                    } else {
                        scope
                    };
                    card = card.child(
                        div()
                            .text_size(px(11.))
                            .text_color(c(t.text_faint))
                            .child(scope),
                    );
                }
                for sched in &m.contributes.schedules {
                    let key = format!("{pid}:{}", sched.id);
                    let paused = self.settings.paused_schedules.contains(&key);
                    let next_text = if paused {
                        "已暂停".to_string()
                    } else if let Some(next) = self.schedule_next.get(&key) {
                        format!("下次 {}", format_unix_local(*next))
                    } else {
                        "等待调度".to_string()
                    };
                    let key_toggle = key.clone();
                    card = card.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon("clock", 13., c(t.text_faint)))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(12.))
                                    .text_color(c(t.text_muted))
                                    .child(format!(
                                        "定时「{}」（{}）· {}",
                                        sched.title, sched.spec, next_text
                                    )),
                            )
                            .child(self.small_button(
                                format!("sched-toggle-{key}"),
                                if paused { "恢复" } else { "暂停" },
                                false,
                                cx,
                                move |this, _cx| {
                                    if this.settings.paused_schedules.contains(&key_toggle) {
                                        this.settings.paused_schedules.retain(|k| k != &key_toggle);
                                        this.schedule_next.remove(&key_toggle);
                                    } else {
                                        this.settings.paused_schedules.push(key_toggle.clone());
                                    }
                                    this.persist_settings();
                                },
                            )),
                    );
                }
            }
            let usage = self.plugin_usage.recent(&pid, 8);
            if !usage.is_empty() {
                let mut log = div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .p(px(10.))
                    .rounded(px(8.))
                    .bg(c(t.bg_secondary))
                    .border_1()
                    .border_color(c(t.border))
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text_faint))
                            .child("权限使用日志（最近）"),
                    );
                for entry_log in usage {
                    log = log.child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .text_size(px(11.))
                            .child(
                                div()
                                    .text_color(c(t.text_faint))
                                    .child(format_unix_local(entry_log.unix_secs)),
                            )
                            .child(
                                div()
                                    .text_color(c(if entry_log.ok { 0x4caf7d } else { 0xe06a5a }))
                                    .child(if entry_log.ok { "✓" } else { "✗" }),
                            )
                            .child(
                                div()
                                    .text_color(c(t.text_muted))
                                    .child(format!("{} · {}", entry_log.method, entry_log.detail)),
                            ),
                    );
                }
                card = card.child(log);
            }
            page = page.child(card);
        }

        if !self.author_trust.authors().is_empty() {
            let mut authors = div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .py(px(14.))
                .border_t_1()
                .border_color(c(t.border))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(t.text))
                        .child("已信任的插件作者"),
                );
            for author in self.author_trust.authors().to_vec() {
                let key = author.public_key.clone();
                authors = authors.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.))
                                .text_color(c(t.text_muted))
                                .child(format!(
                                    "{} · 指纹 {}",
                                    if author.name.is_empty() {
                                        "（未命名作者）"
                                    } else {
                                        &author.name
                                    },
                                    market::fingerprint(&author.public_key)
                                )),
                        )
                        .child(self.small_button(
                            format!("revoke-author-{}", &key[..8.min(key.len())]),
                            "撤销信任",
                            false,
                            cx,
                            move |this, _cx| {
                                this.author_trust.revoke(&key);
                                this.status_msg = "已撤销该作者信任".into();
                            },
                        )),
                );
            }
            page = page.child(authors);
        }
        page = page.child(self.plugin_logs_section(cx));
        // Install example affordance when it is not present yet.
        if !self
            .discovered_plugins
            .iter()
            .any(|d| d.id() == "word-stats")
        {
            page = page.child(div().py(px(14.)).child(self.small_button(
                "install-example".into(),
                "安装示例插件（字数统计）",
                false,
                cx,
                |this, _cx| {
                    this.install_example_plugin();
                    this.reload_plugins();
                },
            )));
        }
        page
    }

    /// Permission approval modal (shown when enabling a plugin whose
    /// declared permissions are not yet approved).
    fn render_approval_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pid = self.approval_pending.clone()?;
        let entry = self.discovered_plugins.iter().find(|d| d.id() == pid)?;
        let manifest = entry.manifest.clone()?;
        let t = self.theme();
        let trust = self.trust_store.trust_for(&self.index.root);
        let mut rows = div().flex().flex_col().gap(px(10.));
        if manifest.permissions.is_empty() {
            rows = rows.child(
                div()
                    .text_size(px(self.ui_fs()))
                    .text_color(c(t.text_muted))
                    .child("此插件不请求任何敏感权限。"),
            );
        }
        for perm in &manifest.permissions {
            let (label, desc) = perm.describe();
            rows = rows.child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(icon("check", 16., c(t.accent)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(px(self.ui_fs()))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(c(t.text))
                                            .child(label),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(c(t.text_faint))
                                            .child(perm.as_str()),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(c(t.text_muted))
                                    .child(desc),
                            ),
                    ),
            );
        }
        // Network scope: exact domains the approval binds to.
        if manifest.permissions.contains(&plugin::Permission::Network) {
            let scope_text = if manifest.network_domains.is_empty() {
                "网络范围：任意公网域名（HTTPS，仍禁止内网/localhost，限 1MB/10s/60 次每分钟）"
                    .to_string()
            } else {
                format!(
                    "网络范围：仅 {}（HTTPS，禁止内网，限 1MB/10s/60 次每分钟）",
                    manifest.network_domains.join("、")
                )
            };
            rows = rows.child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(icon("globe", 16., c(t.accent)))
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(c(t.text_muted))
                            .child(scope_text),
                    ),
            );
            if manifest.allow_local_network {
                rows = rows.child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .child(icon("triangle-alert", 16., c(0xe06a5a)))
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(17.))
                                .text_color(c(0xe06a5a))
                                .child(
                                    "警告：请求访问本机网络（localhost/127.0.0.1 任意端口，含 HTTP）。仅当你信任它连接本地服务时批准。",
                                ),
                        ),
                );
            }
        }
        if !manifest.contributes.events.is_empty() || !manifest.contributes.schedules.is_empty() {
            let mut parts = Vec::new();
            if !manifest.contributes.events.is_empty() {
                parts.push(format!(
                    "订阅事件：{}",
                    manifest.contributes.events.join("、")
                ));
            }
            for sched in &manifest.contributes.schedules {
                parts.push(format!(
                    "定时任务「{}」（{}，仅应用运行期）",
                    sched.title, sched.spec
                ));
            }
            rows = rows.child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(icon("clock", 16., c(t.accent)))
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(c(t.text_muted))
                            .child(parts.join("；")),
                    ),
            );
        }
        // Contribution surface the approval enables: snippets
        // (editor writes), keybindings, when-scoped items,
        // localization tables.
        {
            let mut parts = Vec::new();
            if !manifest.contributes.snippets.is_empty() {
                let triggers: Vec<&str> = manifest
                    .contributes
                    .snippets
                    .iter()
                    .map(|s| s.trigger.as_str())
                    .collect();
                parts.push(format!(
                    "文本片段 {} 个（触发词 {}，选中即插入当前笔记）",
                    triggers.len(),
                    triggers.join("、")
                ));
            }
            if !manifest.contributes.keybindings.is_empty() {
                let keys: Vec<String> = manifest
                    .contributes
                    .keybindings
                    .iter()
                    .map(|k| match &k.when {
                        Some(when) => format!("{}（when: {when}）", k.key),
                        None => k.key.clone(),
                    })
                    .collect();
                parts.push(format!(
                    "快捷键建议 {}（不抢占已有绑定，可在设置中改）",
                    keys.join("、")
                ));
            }
            if !manifest.contributes.localizations.is_empty() {
                let langs: Vec<&str> = manifest
                    .contributes
                    .localizations
                    .keys()
                    .map(|k| k.as_str())
                    .collect();
                parts.push(format!("界面字符串表：{}", langs.join("、")));
            }
            if !parts.is_empty() {
                rows = rows.child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .child(icon("scissors", 16., c(t.accent)))
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(17.))
                                .text_color(c(t.text_muted))
                                .child(parts.join("；")),
                        ),
                );
            }
        }
        let pid_approve = pid.clone();
        let modal = overlay_panel(cx)
            .id("approval-modal")
            .w(px(460.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .p(px(24.))
            .rounded(px(12.))
            .bg(c(t.modal_bg))
            .border_1()
            .border_color(c(t.modal_border))
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(icon("puzzle", 22., c(t.accent)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(t.text))
                                    .child(format!("启用插件「{}」？", manifest.name)),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(c(t.text_faint))
                                    .child(format!(
                                        "{} · v{}{}",
                                        manifest.id,
                                        manifest.version,
                                        if manifest.author.is_empty() {
                                            String::new()
                                        } else {
                                            format!(" · {}", manifest.author)
                                        }
                                    )),
                            ),
                    ),
            )
            .when(!manifest.description.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(self.ui_fs()))
                        .line_height(px(19.))
                        .text_color(c(t.text_muted))
                        .child(manifest.description.clone()),
                )
            })
            .child(
                div()
                    .text_size(px(self.ui_fs()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(t.text))
                    .child("它请求以下权限，宿主会在每次调用时复检："),
            )
            .child(rows)
            .when(!trust.trusted, |d| {
                d.child(
                    div()
                        .px(px(12.))
                        .py(px(9.))
                        .rounded(px(8.))
                        .bg(rgb(0xe8a13a).opacity(0.12))
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(c(0xe8a13a))
                        .child(
                            "当前 Vault 处于受限模式：批准权限后仍需在设置页打开「信任此 Vault」插件才会运行。",
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(10.))
                    .child(self.small_button(
                        "approval-cancel".into(),
                        "取消",
                        false,
                        cx,
                        |this, _cx| this.approval_pending = None,
                    ))
                    .child(self.small_button(
                        "approval-confirm".into(),
                        "批准并启用",
                        true,
                        cx,
                        move |this, _cx| this.approve_plugin(&pid_approve),
                    )),
            );
        Some(
            overlay_scrim("approval-scrim")
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(0x000000).opacity(t.scrim))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        this.approval_pending = None;
                        cx.notify();
                    }),
                )
                .child(modal)
                .into_any_element(),
        )
    }

    fn render_settings(&self, win_w: f32, win_h: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme();
        let (modal_w, modal_h) =
            settings::clamp_modal_size(self.settings_modal_w, self.settings_modal_h, win_w, win_h);
        let modal_pos =
            settings::modal_pos(self.settings_modal_pos, modal_w, modal_h, win_w, win_h);
        let nav_item = |label: &'static str,
                        icon_name: &'static str,
                        page: SettingsPage,
                        cx: &mut Context<Self>| {
            let selected = self.settings_page == page;
            div()
                .id(SharedString::from(format!("settings-nav-{label}")))
                .flex()
                .items_center()
                .gap(px(9.))
                .px(px(12.))
                .py(px(7.))
                .rounded(px(6.))
                .when(selected, |d| d.bg(c(t.bg_active)))
                .hover(|s| s.bg(c(t.bg_hover)))
                .child(icon(
                    icon_name,
                    16.,
                    c(if selected { t.accent } else { t.text_muted }),
                ))
                .child(
                    div()
                        .text_size(px(self.ui_fs()))
                        .text_color(c(if selected { t.text } else { t.text_muted }))
                        .child(label),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings_page = page;
                    this.editing_field = None;
                    if page == SettingsPage::CommunityPlugins {
                        this.reload_plugins();
                        let loaded: Vec<String> = this.loaded_plugins.keys().cloned().collect();
                        for pid in loaded {
                            this.refresh_plugin_settings(&pid);
                        }
                    }
                    cx.notify();
                }))
        };
        let nav_header = |label: &'static str| {
            div()
                .px(px(12.))
                .pt(px(16.))
                .pb(px(6.))
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(t.text_faint))
                .child(label)
        };
        let nav = div()
            .w(px(220.))
            .flex_none()
            .flex()
            .flex_col()
            .px(px(10.))
            .pb(px(16.))
            .bg(c(t.bg_secondary))
            // GPUI overflow_hidden clips rectangular, not rounded:
            // the nav column must round its own left corners or its
            // square background pokes past the modal radius.
            .rounded_tl(px(11.))
            .rounded_bl(px(11.))
            .border_r_1()
            .border_color(c(t.border))
            .child(modal_drag_zone(
                nav_header("选项").id("settings-drag-nav"),
                ModalKind::Settings,
                modal_pos,
                modal_w,
                modal_h,
                win_w,
                win_h,
                cx,
            ))
            .child(nav_item("编辑器", "type", SettingsPage::Editor, cx))
            .child(nav_item("文件与链接", "link", SettingsPage::FilesLinks, cx))
            .child(nav_item("外观", "palette", SettingsPage::Appearance, cx))
            .child(nav_item("快捷键", "keyboard", SettingsPage::Hotkeys, cx))
            .child(nav_item("AI", "sparkles", SettingsPage::Ai, cx))
            .child(nav_item("MCP", "plug", SettingsPage::Mcp, cx))
            .child(nav_header("插件"))
            .child(nav_item(
                "核心插件",
                "sliders",
                SettingsPage::CorePlugins,
                cx,
            ))
            .child(nav_item(
                "第三方插件",
                "puzzle",
                SettingsPage::CommunityPlugins,
                cx,
            ))
            .child(modal_drag_zone(
                div().id("settings-drag-nav-blank").flex_1(),
                ModalKind::Settings,
                modal_pos,
                modal_w,
                modal_h,
                win_w,
                win_h,
                cx,
            ))
            .child(nav_item("关于", "info", SettingsPage::About, cx));

        let (title, content) = self.settings_page_content(modal_w, win_w, cx);
        let right = div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .bg(c(t.modal_bg))
            .rounded_tr(px(11.))
            .rounded_br(px(11.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .px(px(32.))
                    .pt(px(24.))
                    .pb(px(4.))
                    .child(modal_drag_zone(
                        div()
                            .id("settings-drag-title")
                            .flex_1()
                            .py(px(4.))
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text))
                            .child(title),
                        ModalKind::Settings,
                        modal_pos,
                        modal_w,
                        modal_h,
                        win_w,
                        win_h,
                        cx,
                    ))
                    .child(
                        icon_button(&t, "settings-close", "x", false, "关闭设置 (Esc)")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|_, _: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                }),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings_open = false;
                                this.editing_field = None;
                                this.hotkey_recording = None;
                                this.persist_settings();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                self.scroll_wrap(
                    "settings",
                    &self.settings_scroll.clone(),
                    div()
                        .id("settings-scroll")
                        .flex_1()
                        .min_h(px(0.))
                        .overflow_y_scroll()
                        .track_scroll(&self.settings_scroll)
                        .px(px(32.))
                        .pb(px(28.))
                        .child(content)
                        .into_any_element(),
                    cx,
                ),
            );

        modal_drag_surface(
            overlay_scrim("settings-scrim")
                .bg(rgb(0x000000).opacity(t.scrim))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        this.settings_open = false;
                        this.editing_field = None;
                        this.persist_settings();
                        cx.notify();
                    }),
                ),
            cx,
        )
        .child(modal_drag_surface(
            overlay_panel(cx)
                .id("settings-modal")
                .absolute()
                .left(px(modal_pos.0))
                .top(px(modal_pos.1))
                .w(px(modal_w))
                .h(px(modal_h))
                .flex()
                .rounded(px(12.))
                .overflow_hidden()
                .bg(c(t.modal_bg))
                .border_1()
                .border_color(c(t.modal_border))
                .shadow_lg()
                .on_click(cx.listener(|_, _, _, cx| {
                    cx.stop_propagation();
                }))
                .child(nav)
                .child(right)
                .child(modal_resize_handle(
                    ModalKind::Settings,
                    modal_w,
                    modal_h,
                    modal_pos,
                    &t,
                    cx,
                )),
            cx,
        ))
    }

    /// Snippet completion popup anchored below the caret.
    fn render_snippet_popup(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let popup = self.snippet_popup.as_ref()?;
        let (x, y, lh) = self.caret_point(self.focused_leaf, popup.range.end)?;
        let t = self.theme();
        let mut panel = div()
            .id("snippet-popup")
            .occlude()
            .absolute()
            .left(px(x.min((self.win_w - 340.).max(8.))))
            .top(px((y + lh + 4.).min((self.win_h - 240.).max(8.))))
            .w(px(320.))
            .p(px(4.))
            .rounded(px(10.))
            .bg(c(t.modal_bg))
            .border_1()
            .border_color(c(t.modal_border))
            .shadow_lg()
            .flex()
            .flex_col();
        for (i, snippet) in popup.items.iter().enumerate() {
            let selected = i == popup.selected;
            let snippet_click = snippet.clone();
            let range = popup.range.clone();
            panel = panel.child(
                div()
                    .id(SharedString::from(format!(
                        "snippet-{}-{}",
                        snippet.plugin_id, snippet.id
                    )))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .when(selected, |d| d.bg(c(t.bg_active)))
                    .hover(|st| st.bg(c(t.bg_hover)))
                    .cursor_pointer()
                    .child(icon("scissors", 14., c(t.accent)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(self.ui_fs()))
                                    .text_color(c(t.text))
                                    .child(snippet.name.clone()),
                            )
                            .child(div().text_size(px(11.)).text_color(c(t.text_faint)).child(
                                if snippet.description.is_empty() {
                                    snippet.plugin_name.clone()
                                } else {
                                    format!("{} · {}", snippet.plugin_name, snippet.description)
                                },
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(c(t.text_muted))
                            .child(snippet.trigger.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.insert_snippet(&snippet_click, Some(range.clone()), cx);
                        cx.notify();
                    })),
            );
        }
        Some(panel.into_any_element())
    }

    fn render_palette(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let items = self.palette_items();
        if let Some(idx) = self.palette_scroll_to.borrow_mut().take() {
            self.palette_scroll
                .scroll_to_item(idx.min(items.len().saturating_sub(1)));
        }
        let placeholder = match self.palette_mode {
            PaletteMode::Commands => "输入命令…",
            PaletteMode::Notes => "输入笔记名…",
            PaletteMode::Rename => "输入新名称，回车确认…",
            PaletteMode::Merge => "选择合并目标笔记…",
            PaletteMode::Templates => "选择模板插入到光标处…",
        };
        let mut list = div()
            .id("palette-list")
            .flex()
            .flex_col()
            .py(px(6.))
            .max_h(px(420.))
            .overflow_y_scroll()
            .track_scroll(&self.palette_scroll);
        for (i, (title, hint, shortcut, pick)) in items.iter().enumerate() {
            let selected = i == self.palette_index;
            let pick = pick.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("palette-{i}")))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .mx(px(6.))
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(6.))
                    .when(selected, |d| {
                        d.bg(rgb(self.theme().accent_deep).opacity(0.30))
                    })
                    .hover(|s| s.bg(c(self.theme().bg_hover)))
                    .child(icon(
                        match &pick {
                            PalettePick::CreateNote(_) => "file-plus",
                            PalettePick::Template(_) => "layout-template",
                            PalettePick::Snippet(_) => "scissors",
                            _ => match self.palette_mode {
                                PaletteMode::Commands => "terminal",
                                PaletteMode::Notes => "file-search",
                                PaletteMode::Templates => "layout-template",
                                PaletteMode::Rename | PaletteMode::Merge => "file",
                            },
                        },
                        15.,
                        c(if selected {
                            self.theme().accent
                        } else {
                            self.theme().text_faint
                        }),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(self.ui_fs() + 1.))
                            .text_color(c(self.theme().text))
                            .child(title.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(self.theme().text_faint))
                            .child(hint.clone()),
                    )
                    .when(!shortcut.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_none()
                                .min_w(px(64.))
                                .text_right()
                                .text_size(px(12.))
                                .text_color(c(self.theme().text_faint))
                                .child(shortcut.clone()),
                        )
                    })
                    .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
                        if this.palette_index != i {
                            this.palette_index = i;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Not close_palette(): a merge pick still needs
                        // merge_source below.
                        this.palette_open = false;
                        this.rename_target = None;
                        match pick.clone() {
                            PalettePick::Action(a) => this.run_action(a, cx),
                            PalettePick::Template(rel) => {
                                this.insert_template(&rel, cx);
                                cx.notify();
                            }
                            PalettePick::Snippet(snippet) => {
                                this.insert_snippet(&snippet, None, cx);
                                cx.notify();
                            }
                            PalettePick::Note(rel) => {
                                this.open_note(&rel);
                                cx.notify();
                            }
                            PalettePick::CreateNote(title) => {
                                let folder = this
                                    .settings
                                    .new_note_folder
                                    .trim()
                                    .trim_matches('/')
                                    .to_string();
                                let rel = if folder.is_empty() {
                                    format!("{title}.md")
                                } else {
                                    format!("{folder}/{title}.md")
                                };
                                let content = this.new_note_content(&title);
                                match vaultfs::atomic_write(
                                    &this.index.root,
                                    &rel,
                                    content.as_bytes(),
                                ) {
                                    Ok(()) => {
                                        this.record_self_write(&rel, &content);
                                        this.index.upsert_content(&rel, &content);
                                        this.open_note(&rel);
                                    }
                                    Err(e) => this.status_msg = e,
                                }
                                cx.notify();
                            }
                            PalettePick::MergeTarget(target) => {
                                if let Some(source) = this.merge_source.take() {
                                    this.confirm = Some(ConfirmState {
                                        title: "合并文件？".into(),
                                        body: format!(
                                            "「{}」的内容将追加到「{}」，源文件移入 .trash。",
                                            index::title_of(&source),
                                            index::title_of(&target)
                                        ),
                                        confirm_label: "合并".into(),
                                        action: ConfirmAction::Merge { source, target },
                                    });
                                }
                                cx.notify();
                            }
                        }
                    })),
            );
        }
        if items.is_empty() {
            list = list.child(
                div()
                    .px(px(18.))
                    .py(px(12.))
                    .text_size(px(self.ui_fs()))
                    .text_color(c(self.theme().text_faint))
                    .child(match self.palette_mode {
                        PaletteMode::Rename => "回车确认重命名，全库双链将自动更新",
                        PaletteMode::Templates => {
                            "模板文件夹里还没有模板（设置 → 核心插件 → 模板）"
                        }
                        _ => "无匹配结果",
                    }),
            );
        }

        overlay_scrim("palette-scrim")
            .flex()
            .justify_center()
            .items_start()
            .bg(rgb(0x000000).opacity(self.theme().scrim))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.close_palette();
                    cx.notify();
                }),
            )
            .child(
                overlay_panel(cx)
                    .mt(px(90.))
                    .w(px(560.))
                    .flex()
                    .flex_col()
                    .rounded(px(12.))
                    .bg(c(self.theme().modal_bg))
                    .border_1()
                    .border_color(c(self.theme().modal_border))
                    .shadow_lg()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .px(px(16.))
                            .py(px(14.))
                            .border_b_1()
                            .border_color(c(self.theme().border))
                            .child(icon("search", 17., c(self.theme().text_muted)))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(15.))
                                    .text_color(c(if self.palette_query.is_empty() {
                                        self.theme().text_faint
                                    } else {
                                        self.theme().text
                                    }))
                                    .child(if self.palette_query.is_empty() {
                                        placeholder.to_string()
                                    } else {
                                        self.palette_query.clone()
                                    }),
                            )
                            .child(
                                div()
                                    .px(px(6.))
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .bg(c(self.theme().bg_active))
                                    .text_size(px(11.))
                                    .text_color(c(self.theme().text_muted))
                                    .child("esc"),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .group("palette-scroll-group")
                            .child(list)
                            .children(self.render_scrollbar(
                                "palette",
                                "palette-scroll-group",
                                &self.palette_scroll,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .px(px(16.))
                            .py(px(8.))
                            .border_t_1()
                            .border_color(c(self.theme().border))
                            .text_size(px(11.))
                            .text_color(c(self.theme().text_faint))
                            .child("↑↓ 选择 · Enter 执行 · 命令来自核心与插件注册表"),
                    ),
            )
    }
}

fn section_title(t: &Theme, text: &str) -> Div {
    div()
        .pb(px(6.))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c(t.text_faint))
        .child(text.to_string())
}

/// IME / text-input bridge for the focused leaf's editor. All platform
/// ranges are UTF-16 code units; the editor core speaks UTF-8 bytes.
impl AppView {
    /// Schema input/editable is the text-input target (IME
    /// included): a focused plugin input owns composition even
    /// inside the settings modal (plugin settings pages).
    fn plugin_input_active(&self) -> bool {
        self.plugin_input.is_focused()
            && !self.palette_open
            && self.context_menu.is_none()
            && self.plugin_popover.is_none()
            && self.confirm.is_none()
            && self.approval_pending.is_none()
    }

    /// AI chat input is the text-input target (IME included).
    fn ai_input_active(&self) -> bool {
        self.ai.input_focused
            && self.right_visible
            && self.right_view == RightView::Ai
            && !self.palette_open
            && !self.settings_open
            && self.context_menu.is_none()
            && self.confirm.is_none()
    }
}

impl EntityInputHandler for AppView {
    fn accepts_text_input(&self, _window: &mut Window, _cx: &mut Context<Self>) -> bool {
        // qbase inline inputs type via key_char; declining here is
        // what lets key_down deliver the characters at all.
        if self.qbase_keyboard_active() {
            return false;
        }
        if self.plugin_input_active() {
            return true;
        }
        if self.ai_input_active() {
            return true;
        }
        if self.canvas_input_active() {
            return true;
        }
        if self.qdoc_input_active() {
            return true;
        }
        // A canvas leaf that is not inline-editing a card takes no
        // text input; falling through would route typing into an
        // EditorState loaded with the raw .canvas JSON.
        if self
            .active_rel()
            .map(|r| r.ends_with(".canvas"))
            .unwrap_or(false)
        {
            return false;
        }
        !self.palette_open
            && !self.settings_open
            && self.find.as_ref().map(|f| !f.focused).unwrap_or(true)
            && self.context_menu.is_none()
            && self.confirm.is_none()
            && !self.graph_open()
            && !self.search_focused
            && !self
                .active_rel()
                .map(|r| is_empty_tab(&r) || r.starts_with("plugin:"))
                .unwrap_or(true)
            && self.mode_of(self.focused_leaf) != EditorMode::Reading
    }

    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        if self.plugin_input_active() {
            let text = self
                .plugin_input
                .editor
                .text_for_utf16_range(range.clone())?;
            *adjusted_range = Some(range);
            return Some(text);
        }
        if self.ai_input_active() {
            let text = self.ai.input.text_for_utf16_range(range.clone())?;
            *adjusted_range = Some(range);
            return Some(text);
        }
        if self.canvas_input_active() {
            let text = self.canvas_input_text_for_range(range.clone())?;
            *adjusted_range = Some(range);
            return Some(text);
        }
        if self.qdoc_input_active() {
            let text = self.qdoc_input_text_for_range(range.clone())?;
            *adjusted_range = Some(range);
            return Some(text);
        }
        let (ed, _) = self.focused_editor()?;
        let text = ed.text_for_utf16_range(range.clone())?;
        *adjusted_range = Some(range);
        Some(text)
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        if self.plugin_input_active() {
            let ed = &self.plugin_input.editor;
            let sel = ed.selection();
            return Some(UTF16Selection {
                range: ed.byte_to_utf16(sel.start)..ed.byte_to_utf16(sel.end),
                reversed: ed.anchor > ed.head,
            });
        }
        if self.ai_input_active() {
            let ed = &self.ai.input;
            let sel = ed.selection();
            return Some(UTF16Selection {
                range: ed.byte_to_utf16(sel.start)..ed.byte_to_utf16(sel.end),
                reversed: ed.anchor > ed.head,
            });
        }
        if self.canvas_input_active() {
            let (range, reversed) = self.canvas_input_selection()?;
            return Some(UTF16Selection { range, reversed });
        }
        if self.qdoc_input_active() {
            let (range, reversed) = self.qdoc_input_selection()?;
            return Some(UTF16Selection { range, reversed });
        }
        let (ed, _) = self.focused_editor()?;
        let sel = ed.selection();
        Some(UTF16Selection {
            range: ed.byte_to_utf16(sel.start)..ed.byte_to_utf16(sel.end),
            reversed: ed.anchor > ed.head,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        if self.plugin_input_active() {
            let ed = &self.plugin_input.editor;
            return ed
                .marked
                .as_ref()
                .map(|m| ed.byte_to_utf16(m.start)..ed.byte_to_utf16(m.end));
        }
        if self.ai_input_active() {
            let ed = &self.ai.input;
            return ed
                .marked
                .as_ref()
                .map(|m| ed.byte_to_utf16(m.start)..ed.byte_to_utf16(m.end));
        }
        if self.canvas_input_active() {
            return self.canvas_input_marked_range();
        }
        if self.qdoc_input_active() {
            return self.qdoc_input_marked_range();
        }
        let rel = self.active_rel()?;
        let ed = self.editors.get(&(self.focused_leaf, rel))?;
        ed.marked
            .as_ref()
            .map(|m| ed.byte_to_utf16(m.start)..ed.byte_to_utf16(m.end))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.plugin_input_active() {
            self.plugin_input.editor.unmark();
            cx.notify();
            return;
        }
        if self.ai_input_active() {
            self.ai.input.unmark();
            cx.notify();
            return;
        }
        if self.canvas_input_active() {
            self.canvas_input_unmark();
            cx.notify();
            return;
        }
        if self.qdoc_input_active() {
            self.qdoc_input_unmark();
            cx.notify();
            return;
        }
        if let Some((ed, _)) = self.focused_editor() {
            ed.unmark();
        }
        self.after_edit(cx);
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts_text_input(_window, cx) {
            return;
        }
        if self.plugin_input_active() {
            let byte_range = range.map(|r| {
                self.plugin_input.editor.utf16_to_byte(r.start)
                    ..self.plugin_input.editor.utf16_to_byte(r.end)
            });
            // Single-line nodes never take a newline from IME /
            // dictation commits.
            let text = if matches!(
                self.plugin_input.mode,
                schema_ui::SchemaInputMode::Textarea | schema_ui::SchemaInputMode::Composer
            ) {
                text.to_string()
            } else {
                text.replace(['\n', '\r'], " ")
            };
            self.plugin_input.editor.commit_text(byte_range, &text);
            cx.notify();
            return;
        }
        if self.ai_input_active() {
            let byte_range = range
                .map(|r| self.ai.input.utf16_to_byte(r.start)..self.ai.input.utf16_to_byte(r.end));
            self.ai.input.commit_text(byte_range, text);
            cx.notify();
            return;
        }
        if self.canvas_input_active() {
            self.canvas_input_commit(range, text);
            cx.notify();
            return;
        }
        if self.qdoc_input_active() {
            self.qdoc_input_commit(range, text);
            cx.notify();
            return;
        }
        // Convert UTF-16 range to bytes before borrowing mutably twice.
        let byte_range = match (range, self.active_rel()) {
            (Some(r), Some(rel)) => self
                .editors
                .get(&(self.focused_leaf, rel))
                .map(|ed| ed.utf16_to_byte(r.start)..ed.utf16_to_byte(r.end)),
            _ => None,
        };
        if let Some((ed, _)) = self.focused_editor() {
            ed.commit_text(byte_range, text);
        }
        self.after_edit(cx);
        self.refresh_snippet_popup();
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts_text_input(_window, cx) {
            return;
        }
        if self.plugin_input_active() {
            let byte_range = range.map(|r| {
                self.plugin_input.editor.utf16_to_byte(r.start)
                    ..self.plugin_input.editor.utf16_to_byte(r.end)
            });
            let selected = new_selected_range.map(|r| {
                let conv = |u: usize| {
                    let mut units = 0usize;
                    for (i, ch) in new_text.char_indices() {
                        if units >= u {
                            return i;
                        }
                        units += ch.len_utf16();
                    }
                    new_text.len()
                };
                conv(r.start)..conv(r.end)
            });
            if new_text.is_empty() {
                self.plugin_input.editor.cancel_marked();
            } else {
                self.plugin_input
                    .editor
                    .set_marked(byte_range, new_text, selected);
            }
            cx.notify();
            return;
        }
        if self.ai_input_active() {
            let byte_range = range
                .map(|r| self.ai.input.utf16_to_byte(r.start)..self.ai.input.utf16_to_byte(r.end));
            let selected = new_selected_range.map(|r| {
                let conv = |u: usize| {
                    let mut units = 0usize;
                    for (i, ch) in new_text.char_indices() {
                        if units >= u {
                            return i;
                        }
                        units += ch.len_utf16();
                    }
                    new_text.len()
                };
                conv(r.start)..conv(r.end)
            });
            if new_text.is_empty() {
                self.ai.input.cancel_marked();
            } else {
                self.ai.input.set_marked(byte_range, new_text, selected);
            }
            cx.notify();
            return;
        }
        if self.canvas_input_active() {
            // Marked text renders underlined in the card; nothing is
            // written to the document until the edit commits.
            self.canvas_input_mark(range, new_text, new_selected_range);
            cx.notify();
            return;
        }
        if self.qdoc_input_active() {
            self.qdoc_input_mark(range, new_text, new_selected_range);
            cx.notify();
            return;
        }
        let byte_range = match (range, self.active_rel()) {
            (Some(r), Some(rel)) => self
                .editors
                .get(&(self.focused_leaf, rel))
                .map(|ed| ed.utf16_to_byte(r.start)..ed.utf16_to_byte(r.end)),
            _ => None,
        };
        // Selected range inside marked text is UTF-16 relative to it.
        let selected = new_selected_range.map(|r| {
            let conv = |u: usize| {
                let mut units = 0usize;
                for (i, ch) in new_text.char_indices() {
                    if units >= u {
                        return i;
                    }
                    units += ch.len_utf16();
                }
                new_text.len()
            };
            conv(r.start)..conv(r.end)
        });
        if let Some((ed, _)) = self.focused_editor() {
            if new_text.is_empty() {
                ed.cancel_marked();
            } else {
                ed.set_marked(byte_range, new_text, selected);
            }
        }
        // Marked text renders underlined in place; after_edit skips
        // autosave while composing.
        self.after_edit(cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        if self.plugin_input_active() {
            // Anchor the candidate window at the input's click
            // point (schema nodes have no shaped-text geometry).
            let (x, y) = self.plugin_input_rect;
            return Some(Bounds {
                origin: point(px(x), px(y + 18.)),
                size: size(px(2.), px(18.)),
            });
        }
        if self.ai_input_active() {
            let (x, y, w, h) = *self.ai.input_rect.borrow();
            return Some(Bounds {
                origin: point(px(x), px(y)),
                size: size(px(w.max(2.)), px(h.max(18.))),
            });
        }
        if self.canvas_input_active() {
            // Approximate caret rect recorded at render time; the
            // candidate window anchors below the editing line.
            let (x, y, w, h) = self.canvas_input_caret_bounds()?;
            return Some(Bounds {
                origin: point(px(x), px(y)),
                size: size(px(w), px(h)),
            });
        }
        if self.qdoc_input_active() {
            let (x, y, w, h) = self.qdoc_input_caret_bounds()?;
            return Some(Bounds {
                origin: point(px(x), px(y)),
                size: size(px(w), px(h)),
            });
        }
        let rel = self.active_rel()?;
        let ed = self.editors.get(&(self.focused_leaf, rel))?;
        let start = ed.utf16_to_byte(range_utf16.start);
        let end = ed.utf16_to_byte(range_utf16.end);
        let (x1, y, lh) = self.caret_point(self.focused_leaf, start)?;
        let (x2, _, _) = self
            .caret_point(self.focused_leaf, end)
            .unwrap_or((x1, y, lh));
        Some(Bounds {
            origin: point(px(x1.min(x2)), px(y)),
            size: size(px((x2 - x1).abs().max(2.)), px(lh)),
        })
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        if self.plugin_input_active() {
            let ed = &self.plugin_input.editor;
            return Some(ed.byte_to_utf16(ed.head));
        }
        if self.ai_input_active() {
            return Some(self.ai.input.byte_to_utf16(self.ai.input.head));
        }
        if self.canvas_input_active() {
            // No shaped-text hit testing in cards yet; report the
            // caret (same approximation as the AI input).
            return self.canvas_input_head_utf16();
        }
        if self.qdoc_input_active() {
            return self.qdoc_input_head_utf16();
        }
        let offset =
            self.offset_for_point(self.focused_leaf, f32::from(point.x), f32::from(point.y))?;
        let rel = self.active_rel()?;
        let ed = self.editors.get(&(self.focused_leaf, rel))?;
        Some(ed.byte_to_utf16(offset))
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.plugin_input_active() {
            self.plugin_input.editor.anchor =
                self.plugin_input.editor.utf16_to_byte(range_utf16.start);
            self.plugin_input.editor.head = self.plugin_input.editor.utf16_to_byte(range_utf16.end);
            cx.notify();
            return;
        }
        if self.ai_input_active() {
            self.ai.input.anchor = self.ai.input.utf16_to_byte(range_utf16.start);
            self.ai.input.head = self.ai.input.utf16_to_byte(range_utf16.end);
            cx.notify();
            return;
        }
        if self.canvas_input_active() {
            self.canvas_input_set_selection(range_utf16);
            cx.notify();
            return;
        }
        if self.qdoc_input_active() {
            self.qdoc_input_set_selection(range_utf16);
            cx.notify();
            return;
        }
        let byte_range = match self.active_rel() {
            Some(rel) => self
                .editors
                .get(&(self.focused_leaf, rel))
                .map(|ed| ed.utf16_to_byte(range_utf16.start)..ed.utf16_to_byte(range_utf16.end)),
            None => None,
        };
        if let Some((range, (ed, _))) = byte_range.zip(self.focused_editor()) {
            ed.anchor = range.start;
            ed.head = range.end;
        }
        cx.notify();
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        if self.plugin_input_active() {
            let ed = &self.plugin_input.editor;
            return Some(ed.byte_to_utf16(ed.text.len()));
        }
        if self.ai_input_active() {
            return Some(self.ai.input.byte_to_utf16(self.ai.input.text.len()));
        }
        if self.canvas_input_active() {
            return self.canvas_input_text_len_utf16();
        }
        if self.qdoc_input_active() {
            return self.qdoc_input_text_len_utf16();
        }
        let (ed, _) = self.focused_editor()?;
        Some(ed.byte_to_utf16(ed.text.len()))
    }
}

impl AppView {
    fn schema_theme(&self) -> schema_ui::SchemaTheme {
        let t = self.theme();
        schema_ui::SchemaTheme {
            bg_primary: t.bg_primary,
            bg_secondary: t.bg_secondary,
            bg_hover: t.bg_hover,
            bg_active: t.bg_active,
            border: t.border,
            text: t.text,
            text_muted: t.text_muted,
            text_faint: t.text_faint,
            accent: t.accent,
            accent_deep: t.accent_deep,
            code_bg: t.code_bg,
            code_fg: t.code_fg,
            inline_code_bg: t.inline_code_bg,
            inline_code_fg: t.inline_code_fg,
            modal_bg: t.modal_bg,
            modal_border: t.modal_border,
            ui_font_size: self.ui_fs(),
            vault_root: Some(self.index.root.clone()),
        }
    }

    fn plugin_event_handler(
        &self,
        plugin_id: &str,
        view_id: &str,
        cx: &mut Context<Self>,
    ) -> schema_ui::EventHandler {
        let weak = cx.weak_entity();
        let plugin_id = plugin_id.to_string();
        let view_id = view_id.to_string();
        std::rc::Rc::new(move |event, payload, _window, cx| {
            let plugin_id = plugin_id.clone();
            let view_id = view_id.clone();
            let _ = weak.update(cx, |this, cx| {
                this.plugin_event(&plugin_id, &view_id, &event, payload, cx);
                cx.notify();
            });
        })
    }

    /// Install the bundled example plugin into this vault (explicit user
    /// action from settings; never auto-installed, never auto-enabled).
    fn install_builtin_plugin(&mut self, id: &str) {
        let Some(files) = market::builtin_package_files(id) else {
            return;
        };
        for (name, bytes) in files {
            let _ = vaultfs::atomic_write(
                &self.index.root,
                &format!(".obnote/plugins/{id}/{name}"),
                &bytes,
            );
        }
        self.discovered_plugins = plugin_host::discover(&self.index.root);
    }

    fn install_example_plugin(&mut self) {
        // Built-in TSX example (word-stats); never auto-enabled.
        self.install_builtin_plugin("word-stats");
        if self
            .discovered_plugins
            .iter()
            .any(|d| d.id() == "word-stats" && d.error.is_none())
        {
            self.status_msg = "示例插件已安装（未启用）".into();
        } else {
            self.status_msg = "安装示例插件失败".into();
        }
    }

    /// (Re)discover plugins and load those that pass trust + enablement +
    /// approval. Everything else stays unloaded with a visible reason.
    /// Plugin views currently open: sidebar + every center tab.
    fn open_plugin_views(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        if let Some(pair) = &self.plugin_sidebar {
            out.push(pair.clone());
        }
        fn collect(node: &Node, out: &mut Vec<(String, String)>) {
            match node {
                Node::Leaf(leaf) => {
                    for tab in &leaf.tabs {
                        if let Some(pair) = parse_plugin_tab(tab) {
                            if !out.contains(&pair) {
                                out.push(pair);
                            }
                        }
                    }
                }
                Node::Split { a, b, .. } => {
                    collect(a, out);
                    collect(b, out);
                }
            }
        }
        collect(&self.layout, &mut out);
        out
    }

    fn reload_plugins(&mut self) {
        // Hot reload keeps TSX hooks state (best effort snapshot).
        let mut tsx_states: std::collections::HashMap<String, serde_json::Value> =
            std::collections::HashMap::new();
        for (pid, plugin) in self.loaded_plugins.iter_mut() {
            if let Some(state) = plugin.snapshot_state() {
                tsx_states.insert(pid.clone(), state);
            }
        }
        for (_, mut plugin) in self.loaded_plugins.drain() {
            plugin.unload();
        }
        self.plugin_errors.clear();
        self.plugin_view_cache.clear();
        self.plugin_settings_cache.clear();
        self.code_block_cache.borrow_mut().clear();
        self.discovered_plugins = plugin_host::discover(&self.index.root);
        let trust = self.trust_store.trust_for(&self.index.root);
        let discovered = self.discovered_plugins.clone();
        for entry in &discovered {
            let Some(manifest) = &entry.manifest else {
                continue;
            };
            if entry.error.is_some() {
                continue;
            }
            let enabled = self
                .settings
                .enabled_plugins
                .iter()
                .any(|id| id == &manifest.id);
            if let Err(reason) = plugin_host::can_load(&trust, enabled, manifest) {
                if enabled {
                    self.plugin_errors.insert(manifest.id.clone(), reason);
                }
                continue;
            }
            let grants = plugin_host::PluginGrants::effective(manifest, &trust);
            match plugin_host::load_plugin_with_state(
                &self.index.root,
                entry,
                tsx_states.get(&manifest.id),
                &grants,
            ) {
                Ok(plugin) => {
                    self.loaded_plugins.insert(manifest.id.clone(), plugin);
                }
                Err(err) => {
                    self.plugin_errors.insert(manifest.id.clone(), err);
                }
            }
        }
        if let Some((pid, _)) = &self.plugin_sidebar {
            if !self.loaded_plugins.contains_key(pid) {
                self.plugin_sidebar = None;
            }
        }
        self.rebuild_registry();
        // The cache was cleared above; re-render every plugin view
        // that is currently open (sidebar + center tabs) so a reload
        // (index ready, hot reload, enable/disable) never leaves an
        // open view stuck on 「未加载」.
        for (pid, vid) in self.open_plugin_views() {
            if self.loaded_plugins.contains_key(&pid) {
                self.refresh_plugin_view(&pid, &vid);
            }
        }
    }

    fn set_plugin_enabled(&mut self, plugin_id: &str, enabled: bool) {
        if enabled {
            if !self
                .settings
                .enabled_plugins
                .iter()
                .any(|id| id == plugin_id)
            {
                self.settings.enabled_plugins.push(plugin_id.to_string());
            }
            // Enabling surfaces the permission approval before any load.
            let trust = self.trust_store.trust_for(&self.index.root);
            if let Some(manifest) = self
                .discovered_plugins
                .iter()
                .find(|d| d.id() == plugin_id)
                .and_then(|d| d.manifest.clone())
            {
                if plugin_host::needs_approval(&manifest, &trust) {
                    self.approval_pending = Some(plugin_id.to_string());
                }
            }
        } else {
            self.settings.enabled_plugins.retain(|id| id != plugin_id);
            if self.approval_pending.as_deref() == Some(plugin_id) {
                self.approval_pending = None;
            }
        }
        self.persist_settings();
        self.reload_plugins();
    }

    fn approve_plugin(&mut self, plugin_id: &str) {
        if let Some(manifest) = self
            .discovered_plugins
            .iter()
            .find(|d| d.id() == plugin_id)
            .and_then(|d| d.manifest.clone())
        {
            let root = self.index.root.clone();
            self.trust_store.approve_manifest(&root, &manifest);
        }
        self.approval_pending = None;
        self.reload_plugins();
        if self.loaded_plugins.contains_key(plugin_id) {
            self.status_msg = format!("插件 {plugin_id} 已批准并加载");
        }
    }

    fn uninstall_plugin(&mut self, plugin_id: &str, keep_data: bool) {
        self.settings.enabled_plugins.retain(|id| id != plugin_id);
        self.persist_settings();
        match market::uninstall(&self.index.root, plugin_id, keep_data) {
            Ok(()) => {
                // Deleting plugin data also clears its keychain
                // secrets (the uninstall dialog asks keep vs
                // delete for both together).
                let mut secret_note = "";
                if !keep_data {
                    let ns = secrets::plugin_namespace(plugin_id);
                    match secrets::default_store().delete_namespace(&ns) {
                        Ok(0) => {}
                        Ok(_) => secret_note = "，插件密钥已清除",
                        Err(_) => secret_note = "，但插件密钥清除失败（可在钥匙串中手动删除）",
                    }
                }
                self.status_msg = format!(
                    "插件 {plugin_id} 已卸载{}{}",
                    if keep_data {
                        "（数据与密钥已保留）"
                    } else {
                        ""
                    },
                    secret_note
                )
            }
            Err(err) => self.status_msg = err,
        }
        self.uninstall_pending = None;
        self.reload_plugins();
        self.snapshot_plugin_mtimes();
    }

    fn host_context(&mut self) -> HostContext {
        self.host_context_full(None, true)
    }

    /// Full context for command/event entry points: clipboard
    /// snapshot (readable only here, never during render) and an
    /// index-backed vault.search closure.
    fn host_context_full(&mut self, clipboard: Option<String>, with_search: bool) -> HostContext {
        let notes = self
            .index
            .entries
            .values()
            .map(|n| plugin_host::NoteInfo {
                path: n.rel_path.clone(),
                title: n.title.clone(),
                word_count: n.word_count,
                tags: n.tags.clone(),
            })
            .collect();
        let mut contents = HashMap::new();
        let active = self.active_rel().and_then(|rel| {
            if rel.starts_with("plugin:") {
                return None;
            }
            let leaf = self.focused_leaf;
            let (selection, text) = match self.editors.get(&(leaf, rel.clone())) {
                Some(ed) => (ed.selected_text().to_string(), Some(ed.text.clone())),
                None => (String::new(), None),
            };
            if let Some(text) = text {
                contents.insert(rel.clone(), text);
            }
            Some(plugin_host::ActiveNote {
                title: index::title_of(&rel),
                path: rel,
                selection,
            })
        });
        let search = if with_search {
            // Snapshot entries so the closure can run the resident
            // index search without borrowing the app; cached per
            // index generation so render-triggered async jobs
            // (e.g. a chat plugin sending on load) also search
            // the real index instead of the title-substring
            // fallback.
            let generation = self.index.generation;
            let stale = self
                .plugin_search_cache
                .as_ref()
                .map(|(gen, _)| *gen != generation)
                .unwrap_or(true);
            if stale {
                let snapshot = self.index.snapshot_for_search();
                let closure = std::sync::Arc::new(move |query: &str, limit: usize| {
                    snapshot
                        .search(query, limit)
                        .into_iter()
                        .map(|h| plugin_host::SearchHitLite {
                            path: h.rel_path,
                            title: h.title,
                            hits: h.hits,
                            snippet: h.snippet,
                        })
                        .collect::<Vec<_>>()
                })
                    as std::sync::Arc<
                        dyn Fn(&str, usize) -> Vec<plugin_host::SearchHitLite> + Send + Sync,
                    >;
                self.plugin_search_cache = Some((generation, closure));
            }
            self.plugin_search_cache
                .as_ref()
                .map(|(_, closure)| closure.clone())
        } else {
            None
        };
        // Active .xml serialized from the open editor state so
        // block APIs see unsaved edits; dispatch falls back to
        // disk when the state is not loaded yet.
        let active_xml = active.as_ref().and_then(|a| {
            if !a.path.ends_with(".xml") {
                return None;
            }
            self.qdoc_states
                .get(&a.path)
                .and_then(|state| state.core.as_ref())
                .map(|core| crate::qdoc::docxml::serialize(&core.doc))
        });
        HostContext {
            notes,
            contents,
            active,
            active_xml,
            data_notes: self.note_data_all(),
            ai_config: Some(self.ai.config.clone()),
            clipboard,
            search,
            language: self.settings.language.clone(),
        }
    }

    fn merge_plugin_usage(&mut self, plugin: &mut plugin_host::PluginRuntime) {
        for entry in plugin.take_usage() {
            self.plugin_usage.record(
                &entry.plugin,
                &entry.method,
                entry.ok,
                &entry.detail,
                entry.unix_secs,
            );
        }
    }

    /// Queue a plugin event; delivery (throttled/coalesced) happens
    /// on the poll tick so bursts cannot storm plugin code.
    fn emit_plugin_event(&mut self, name: &str, payload: serde_json::Value) {
        if self.loaded_plugins.is_empty() {
            return;
        }
        // Coalesce identical (event,path) already queued.
        let path = payload.get("path").cloned();
        if self
            .pending_plugin_events
            .iter()
            .any(|(n, p)| n == name && p.get("path").cloned() == path && path.is_some())
        {
            return;
        }
        if self.pending_plugin_events.len() < 256 {
            self.pending_plugin_events.push((name.to_string(), payload));
        }
    }

    /// Land one validated plugin block write: flush the open
    /// editor first, refuse if the file changed since dispatch
    /// computed it (base_hash), then atomic write + index +
    /// editor reload + noteChanged.
    fn apply_block_write(
        &mut self,
        plugin_id: &str,
        path: &str,
        xml: &str,
        base_hash: u64,
        summary: &str,
    ) {
        self.qdoc_save(path);
        let current = std::fs::read_to_string(self.index.root.join(path)).unwrap_or_default();
        if crate::vaultfs::content_hash(current.as_bytes()) != base_hash {
            self.status_msg =
                format!("插件 {plugin_id} 的块操作已放弃：{path} 在调用后已被修改，请重试");
            return;
        }
        match vaultfs::atomic_write(&self.index.root, path, xml.as_bytes()) {
            Ok(()) => {
                self.record_self_write(path, xml);
                self.index.upsert_content(path, xml);
                self.qdoc_reload(path);
                self.status_msg = format!("插件 {plugin_id}：{summary}（{path}）");
                self.emit_plugin_event("noteChanged", serde_json::json!({ "path": path }));
            }
            Err(err) => {
                self.status_msg = format!("插件 {plugin_id} 块操作落盘失败：{err}");
            }
        }
    }

    fn apply_plugin_effects(
        &mut self,
        plugin_id: &str,
        effects: Vec<Effect>,
        cx: &mut Context<Self>,
    ) {
        for effect in effects {
            match effect {
                Effect::Notice(message) => self.status_msg = message,
                Effect::Log(message) => {
                    eprintln!("obnote: plugin {plugin_id}: {message}");
                    self.push_plugin_log(plugin_id, &message);
                }
                Effect::SetStatus(text) => {
                    self.plugin_status.insert(plugin_id.to_string(), text);
                }
                Effect::InsertText(text) => {
                    if let Some(rel) = self.active_rel() {
                        if !rel.starts_with("plugin:") {
                            let leaf = self.focused_leaf;
                            self.ensure_editor(leaf, &rel);
                            if let Some(ed) = self.editors.get_mut(&(leaf, rel)) {
                                ed.insert_text(&text);
                            }
                            self.after_edit(cx);
                        }
                    }
                }
                Effect::CreateNote { path, content } => {
                    if path.ends_with(".xml") {
                        self.status_msg = "插件不能以文本新建富文档，请用「新建富文档」".into();
                    } else if self.index.entries.contains_key(&path) {
                        self.status_msg = format!("插件新建失败：{path} 已存在");
                    } else {
                        match vaultfs::atomic_write(&self.index.root, &path, content.as_bytes()) {
                            Ok(()) => {
                                self.record_self_write(&path, &content);
                                self.index.upsert_content(&path, &content);
                                self.status_msg = format!("插件已新建 {path}");
                                self.emit_plugin_event(
                                    "noteCreated",
                                    serde_json::json!({"path": path}),
                                );
                            }
                            Err(err) => self.status_msg = format!("插件新建失败：{err}"),
                        }
                    }
                }
                Effect::UpdateNote { path, content } => {
                    // .xml: content 是投影，只翻译属性/待办勾选。
                    let content = if path.ends_with(".xml") {
                        self.qdoc_save(&path);
                        match std::fs::read_to_string(self.index.root.join(&path))
                            .map_err(|e| e.to_string())
                            .and_then(|xml| {
                                crate::qdoc_index::apply_projection_edit(&xml, &content)
                            }) {
                            Ok(xml) => xml,
                            Err(e) => {
                                self.status_msg = format!("插件更新富文档失败：{e}");
                                continue;
                            }
                        }
                    } else {
                        content
                    };
                    match vaultfs::atomic_write(&self.index.root, &path, content.as_bytes()) {
                        Ok(()) => {
                            self.record_self_write(&path, &content);
                            self.index.upsert_content(&path, &content);
                            if self.is_open(&path) && !self.rel_is_dirty(&path) {
                                self.refresh_editors(&path, &content);
                            } else if self.is_open(&path) {
                                self.conflicts.insert(path.clone(), content);
                            }
                            if path.ends_with(".xml") {
                                self.qdoc_reload(&path);
                            }
                            self.status_msg = format!("插件已更新 {path}");
                            self.emit_plugin_event(
                                "noteChanged",
                                serde_json::json!({"path": path}),
                            );
                        }
                        Err(err) => self.status_msg = format!("插件更新失败：{err}"),
                    }
                }
                Effect::ReplaceSelection(text) => {
                    if let Some(rel) = self.active_rel() {
                        if !rel.starts_with("plugin:") {
                            let leaf = self.focused_leaf;
                            self.ensure_editor(leaf, &rel);
                            if let Some(ed) = self.editors.get_mut(&(leaf, rel)) {
                                ed.insert_text(&text);
                            }
                            self.after_edit(cx);
                        }
                    }
                }
                Effect::SetCursor {
                    offset,
                    line,
                    column,
                } => {
                    if let Some(rel) = self.active_rel() {
                        if !rel.starts_with("plugin:") {
                            let leaf = self.focused_leaf;
                            self.ensure_editor(leaf, &rel);
                            if let Some(ed) = self.editors.get_mut(&(leaf, rel)) {
                                let target = match (offset, line) {
                                    (Some(off), _) => {
                                        let mut off = off.min(ed.text.len());
                                        while off > 0 && !ed.text.is_char_boundary(off) {
                                            off -= 1;
                                        }
                                        off
                                    }
                                    (None, Some(line)) => {
                                        let col = column.unwrap_or(1).max(1);
                                        let mut pos = 0usize;
                                        for (i, l) in ed.text.split_inclusive('\n').enumerate() {
                                            if i + 1 == line {
                                                let line_text = l.trim_end_matches('\n');
                                                let byte_col = line_text
                                                    .char_indices()
                                                    .nth(col - 1)
                                                    .map(|(b, _)| b)
                                                    .unwrap_or(line_text.len());
                                                pos += byte_col;
                                                break;
                                            }
                                            pos += l.len();
                                        }
                                        pos.min(ed.text.len())
                                    }
                                    (None, None) => ed.head,
                                };
                                ed.head = target;
                                ed.anchor = target;
                                ed.extra.clear();
                            }
                            cx.notify();
                        }
                    }
                }
                Effect::DeleteNote { path } => {
                    if self.index.entries.contains_key(&path) {
                        self.delete_note(&path);
                        self.status_msg = format!("插件已删除 {path}（移入 .trash）");
                    } else {
                        self.status_msg = format!("插件删除失败：{path} 不存在");
                    }
                }
                Effect::RenameNote { from, to } => {
                    self.plugin_rename_note(&from, &to);
                }
                Effect::OpenNote { path, new_tab } => {
                    if self.index.entries.contains_key(&path) {
                        self.open_note_with(
                            &path,
                            if new_tab {
                                OpenMode::NewTab
                            } else {
                                OpenMode::Current
                            },
                        );
                        cx.notify();
                    } else {
                        self.status_msg = format!("插件打开失败：{path} 不存在");
                    }
                }
                Effect::OpenView { view_id } => {
                    self.open_plugin_view(plugin_id, &view_id);
                    cx.notify();
                }
                Effect::SetViewTitle {
                    view_id,
                    title,
                    icon,
                } => {
                    self.plugin_view_titles
                        .insert((plugin_id.to_string(), view_id), (title, icon));
                    cx.notify();
                }
                Effect::BlockWrite {
                    path,
                    xml,
                    base_hash,
                    summary,
                    ..
                } => {
                    self.apply_block_write(plugin_id, &path, &xml, base_hash, &summary);
                    cx.notify();
                }
                Effect::ClipboardWrite(text) => {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                }
            }
        }
    }

    /// Call a plugin export; on trap/error the plugin is unloaded and
    /// the error surfaces in settings + status bar (host stays up).
    fn call_plugin(
        &mut self,
        plugin_id: &str,
        export: &str,
        payload: serde_json::Value,
        cx: &mut Context<Self>,
    ) -> Option<serde_json::Value> {
        let mut plugin = self.loaded_plugins.remove(plugin_id)?;
        let clipboard = cx.read_from_clipboard().and_then(|item| item.text());
        let ctx = self.host_context_full(clipboard, true);
        match plugin.call_json(export, &payload, ctx) {
            Ok((value, effects)) => {
                self.merge_plugin_usage(&mut plugin);
                self.loaded_plugins.insert(plugin_id.to_string(), plugin);
                self.apply_plugin_effects(plugin_id, effects, cx);
                Some(value)
            }
            Err(err) => {
                self.merge_plugin_usage(&mut plugin);
                self.plugin_errors
                    .insert(plugin_id.to_string(), err.clone());
                self.status_msg = format!("插件 {plugin_id} 出错已停用：{err}");
                self.code_block_cache.borrow_mut().clear();
                self.rebuild_registry();
                None
            }
        }
    }

    fn run_plugin_command(&mut self, plugin_id: &str, command_id: &str, cx: &mut Context<Self>) {
        self.run_plugin_command_payload(
            plugin_id,
            command_id,
            serde_json::json!({"commandId": command_id}),
            cx,
        );
    }

    fn run_plugin_command_payload(
        &mut self,
        plugin_id: &str,
        _command_id: &str,
        payload: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        if !self.loaded_plugins.contains_key(plugin_id) {
            self.status_msg = format!("插件 {plugin_id} 未加载（受限模式/未启用/待审批）");
            return;
        }
        if let Some(response) = self.call_plugin(plugin_id, "obnote_on_command", payload, cx) {
            if let Some(view_id) = response.get("openView").and_then(|v| v.as_str()) {
                let view_id = view_id.to_string();
                self.open_plugin_view(plugin_id, &view_id);
            }
        }
    }

    fn refresh_plugin_view(&mut self, plugin_id: &str, view_id: &str) {
        // No Context handy on every path; effects from view renders are
        // applied with a detached no-op context via call_plugin_raw.
        if let Some(schema) = self.call_plugin_no_cx(
            plugin_id,
            "obnote_on_view_render",
            serde_json::json!({"viewId": view_id}),
        ) {
            self.plugin_view_cache
                .insert((plugin_id.to_string(), view_id.to_string()), schema);
        }
    }

    /// call_plugin variant for render/index paths without a Context:
    /// effects that need the editor are queued into status only. View
    /// renders should be pure; insert/write effects still apply.
    fn call_plugin_no_cx(
        &mut self,
        plugin_id: &str,
        export: &str,
        payload: serde_json::Value,
    ) -> Option<serde_json::Value> {
        let mut plugin = self.loaded_plugins.remove(plugin_id)?;
        let ctx = self.host_context();
        match plugin.call_json(export, &payload, ctx) {
            Ok((value, effects)) => {
                self.merge_plugin_usage(&mut plugin);
                self.loaded_plugins.insert(plugin_id.to_string(), plugin);
                for effect in effects {
                    match effect {
                        Effect::Notice(message) => self.status_msg = message,
                        Effect::Log(message) => {
                            eprintln!("obnote: plugin {plugin_id}: {message}");
                            self.push_plugin_log(plugin_id, &message);
                        }
                        Effect::SetStatus(text) => {
                            self.plugin_status.insert(plugin_id.to_string(), text);
                        }
                        // Writes from a render are applied directly.
                        Effect::CreateNote { path, content }
                        | Effect::UpdateNote { path, content } => {
                            if vaultfs::atomic_write(&self.index.root, &path, content.as_bytes())
                                .is_ok()
                            {
                                self.record_self_write(&path, &content);
                                self.index.upsert_content(&path, &content);
                            }
                        }
                        Effect::InsertText(_) | Effect::ReplaceSelection(_) => {
                            self.status_msg = "插件在渲染期间请求插入文本，已忽略".into();
                        }
                        Effect::DeleteNote { path } => {
                            if self.index.entries.contains_key(&path) {
                                self.delete_note(&path);
                            }
                        }
                        Effect::RenameNote { from, to } => {
                            self.plugin_rename_note(&from, &to);
                        }
                        Effect::OpenNote { path, new_tab } => {
                            if self.index.entries.contains_key(&path) {
                                self.open_note_with(
                                    &path,
                                    if new_tab {
                                        OpenMode::NewTab
                                    } else {
                                        OpenMode::Current
                                    },
                                );
                            }
                        }
                        Effect::OpenView { view_id } => {
                            let pid = plugin_id.to_string();
                            self.open_plugin_view(&pid, &view_id);
                        }
                        Effect::SetViewTitle {
                            view_id,
                            title,
                            icon,
                        } => {
                            self.plugin_view_titles
                                .insert((plugin_id.to_string(), view_id), (title, icon));
                        }
                        Effect::BlockWrite {
                            path,
                            xml,
                            base_hash,
                            summary,
                            ..
                        } => {
                            self.apply_block_write(plugin_id, &path, &xml, base_hash, &summary);
                        }
                        Effect::ClipboardWrite(text) => {
                            self.pending_clipboard_write = Some(text);
                        }
                        Effect::SetCursor { .. } => {}
                    }
                }
                Some(value)
            }
            Err(err) => {
                self.plugin_errors
                    .insert(plugin_id.to_string(), err.clone());
                self.status_msg = format!("插件 {plugin_id} 出错已停用：{err}");
                self.rebuild_registry();
                None
            }
        }
    }

    /// Effective view title/icon: ui.setViewTitle override wins
    /// over the manifest declaration.
    fn plugin_view_title(&self, plugin_id: &str, view_id: &str) -> (String, String) {
        let base = self.registry.view(plugin_id, view_id);
        let mut title = base
            .map(|v| v.title.clone())
            .unwrap_or_else(|| view_id.to_string());
        let mut icon_name = base
            .map(|v| {
                if v.icon.is_empty() {
                    "puzzle".to_string()
                } else {
                    v.icon.clone()
                }
            })
            .unwrap_or_else(|| "puzzle".to_string());
        if let Some((t, icon)) = self
            .plugin_view_titles
            .get(&(plugin_id.to_string(), view_id.to_string()))
        {
            title = t.clone();
            if let Some(icon) = icon {
                if !icon.is_empty() {
                    icon_name = icon.clone();
                }
            }
        }
        (title, icon_name)
    }

    fn open_plugin_view(&mut self, plugin_id: &str, view_id: &str) {
        let placement = self
            .registry
            .view(plugin_id, view_id)
            .map(|v| v.placement)
            .unwrap_or(ViewPlacement::Sidebar);
        self.refresh_plugin_view(plugin_id, view_id);
        match placement {
            ViewPlacement::Sidebar => {
                self.plugin_sidebar = Some((plugin_id.to_string(), view_id.to_string()));
                self.right_visible = true;
            }
            ViewPlacement::Center => {
                let tab = format!("plugin:{plugin_id}:{view_id}");
                let default_mode = self.default_tab_mode();
                if let Some(leaf) = self.layout.leaf_mut(self.focused_leaf) {
                    leaf.open(&tab, default_mode);
                    leaf.graph = false;
                }
            }
        }
        self.persist_workspace();
    }

    fn refresh_plugin_settings(&mut self, plugin_id: &str) {
        // Only plugins that declared a settings page get a
        // __settings render; calling it on others (e.g. task-board)
        // surfaced as a spurious "视图 __settings 未注册" error.
        let declared = self
            .loaded_plugins
            .get(plugin_id)
            .map(|p| p.manifest().contributes.settings_page)
            .unwrap_or(false);
        if !declared {
            return;
        }
        if let Some(schema) = self.call_plugin_no_cx(
            plugin_id,
            "obnote_on_view_render",
            serde_json::json!({"viewId": "__settings"}),
        ) {
            self.plugin_settings_cache
                .insert(plugin_id.to_string(), schema);
        }
    }

    /// Date-picker panel interactions (internal events from
    /// schema_popover's overlay). Select/clear close the panel
    /// and fire the node's event into the owning plugin view;
    /// nav/today only move the panel state.
    fn date_picker_event(
        &mut self,
        event: &str,
        payload: &serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        match event {
            "__datepicker_close" => self.plugin_popover = None,
            "__datepicker_nav" => {
                if let Some(pop) = &mut self.plugin_popover {
                    pop.state
                        .shift_month(payload.get("delta").and_then(|v| v.as_i64()).unwrap_or(0));
                }
            }
            "__datepicker_today" => {
                if let Some(pop) = &mut self.plugin_popover {
                    pop.state.focus_today();
                }
            }
            "__datepicker_select" | "__datepicker_clear" => {
                let Some(pop) = self.plugin_popover.take() else {
                    return;
                };
                let value = if event == "__datepicker_clear" {
                    serde_json::Value::Null
                } else {
                    match payload.get("date").and_then(|v| v.as_str()) {
                        Some(date) => serde_json::json!(date),
                        None => return,
                    }
                };
                self.plugin_event(
                    &pop.plugin_id,
                    &pop.view_id,
                    &pop.event,
                    serde_json::json!({ "value": value }),
                    cx,
                );
            }
            _ => {}
        }
    }

    /// Root overlay for an open schema date-picker. Scrim +
    /// panel occlude inside schema_popover's renderer (guard
    /// test there); this layer only routes its internal events
    /// back to the owning plugin view.
    fn render_plugin_popover(
        &self,
        win_w: f32,
        win_h: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let pop = self.plugin_popover.as_ref()?;
        let handler = self.plugin_event_handler(&pop.plugin_id, &pop.view_id, cx);
        Some(
            schema_popover::render_date_picker_overlay(
                &pop.state,
                &self.schema_theme(),
                pop.x,
                pop.y,
                win_w,
                win_h,
                pop.allow_clear,
                &pop.clear_label,
                &pop.today_label,
                &handler,
            )
            .into_any_element(),
        )
    }

    fn plugin_event(
        &mut self,
        plugin_id: &str,
        view_id: &str,
        event: &str,
        payload: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        // Internal schema-component events (menu / date-picker /
        // editable triggers): handled by the host, never forwarded
        // to the plugin as-is.
        if event == "__copy_text" {
            // Host Markdown code-block copy button.
            if let Some(text) = payload.get("text").and_then(|v| v.as_str()) {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
                self.status_msg = "代码已复制".into();
            }
            return;
        }
        if event == "__composer_submit" {
            // Send-button submit: clear the focused composer buffer
            // (focus stays), then forward to the plugin's event.
            let node_event = payload
                .get("event")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let value = payload
                .get("value")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if node_event.is_empty() || value.trim().is_empty() {
                return;
            }
            if self.plugin_input.focused_event.as_deref() == Some(node_event.as_str()) {
                self.plugin_input.editor = editor::EditorState::new(String::new());
            }
            self.plugin_event(
                plugin_id,
                view_id,
                &node_event,
                serde_json::json!({"value": value}),
                cx,
            );
            return;
        }
        if event == "__focus_input" {
            let mode = match payload.get("mode").and_then(|v| v.as_str()) {
                Some("textarea") => schema_ui::SchemaInputMode::Textarea,
                Some("editable") => schema_ui::SchemaInputMode::Editable,
                Some("composer") => schema_ui::SchemaInputMode::Composer,
                _ => schema_ui::SchemaInputMode::Input,
            };
            // Single keyboard owner: blur whatever held typing.
            self.set_active_input(ActiveInput::Plugin);
            if let Some(event_id) = payload.get("event").and_then(|v| v.as_str()) {
                self.plugin_input.focus(
                    event_id.to_string(),
                    payload
                        .get("cancelEvent")
                        .and_then(|v| v.as_str())
                        .filter(|v| !v.is_empty())
                        .map(|v| v.to_string()),
                    payload
                        .get("value")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    mode,
                );
                self.plugin_input_target = Some((plugin_id.to_string(), view_id.to_string()));
                self.plugin_input_rect = (
                    payload.get("x").and_then(|v| v.as_f64()).unwrap_or(0.) as f32,
                    payload.get("y").and_then(|v| v.as_f64()).unwrap_or(0.) as f32,
                );
            }
            return;
        }
        if event == "__open_menu" {
            let node_event = payload
                .get("event")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let items = schema_popover::parse_menu_items(
                payload.get("items").unwrap_or(&serde_json::Value::Null),
            );
            if node_event.is_empty() || items.is_empty() {
                return;
            }
            self.plugin_popover = None;
            let mut actions: HashMap<String, MenuAction> = HashMap::new();
            let mut host_items = schema_popover::to_host_menu_items(&items);
            for (i, (host, item)) in host_items.iter_mut().zip(items.iter()).enumerate() {
                // Host ids must be unique even if the plugin
                // repeats an id; the plugin-facing id rides in
                // the payload.
                host.id = format!("schema-menu-{i}");
                actions.insert(
                    host.id.clone(),
                    MenuAction::PluginSchema {
                        plugin_id: plugin_id.to_string(),
                        view_id: view_id.to_string(),
                        event: node_event.clone(),
                        payload: serde_json::json!({
                            "id": item.id,
                            "payload": item.payload,
                        }),
                    },
                );
            }
            let x = payload.get("x").and_then(|v| v.as_f64()).unwrap_or(0.) as f32;
            let y = payload.get("y").and_then(|v| v.as_f64()).unwrap_or(0.) as f32;
            self.open_menu(x, y + 6., host_items, actions);
            return;
        }
        if event == "__open_date_picker" {
            let node_event = payload
                .get("event")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if node_event.is_empty() {
                return;
            }
            self.context_menu = None;
            let text = |key: &str| {
                payload
                    .get(key)
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string()
            };
            self.plugin_popover = Some(PluginPopover {
                plugin_id: plugin_id.to_string(),
                view_id: view_id.to_string(),
                event: node_event,
                x: payload.get("x").and_then(|v| v.as_f64()).unwrap_or(0.) as f32,
                y: payload.get("y").and_then(|v| v.as_f64()).unwrap_or(0.) as f32,
                state: schema_popover::date_picker_state(
                    &text("value"),
                    &text("today"),
                    payload
                        .get("weekStart")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(1) as u32,
                ),
                allow_clear: payload
                    .get("allowClear")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true),
                clear_label: text("clearLabel"),
                today_label: text("todayLabel"),
            });
            return;
        }
        if event.starts_with("__datepicker_") {
            self.date_picker_event(event, &payload, cx);
            return;
        }
        if let Some(schema) = self.call_plugin(
            plugin_id,
            "obnote_on_event",
            serde_json::json!({
                "viewId": view_id,
                "eventId": event,
                "payload": payload,
            }),
            cx,
        ) {
            if view_id == "__settings" {
                self.plugin_settings_cache
                    .insert(plugin_id.to_string(), schema);
            } else if let Some(lang) = view_id.strip_prefix("__codeblock:") {
                let _ = lang;
                self.code_block_cache.borrow_mut().clear();
            } else {
                self.plugin_view_cache
                    .insert((plugin_id.to_string(), view_id.to_string()), schema);
            }
        }
    }

    /// Fill the code-block schema cache for registered languages in
    /// `text` (reading + Live Preview render from cache; disabling a
    /// plugin clears it via reload).
    /// Code blocks in `text` handled by plugins and not yet
    /// cached: (plugin_id, lang, source). Extracted under a
    /// borrowed text so callers never clone the whole note.
    fn code_blocks_to_fill(&self, text: &str) -> Vec<(String, String, String)> {
        if self.registry.code_blocks.is_empty() {
            return Vec::new();
        }
        markdown::parse(text)
            .into_iter()
            .filter_map(|block| match block {
                Block::Code { lang, text: source } => {
                    let plugin_id = self.registry.code_block_plugin(&lang)?.to_string();
                    let key = (
                        plugin_id.clone(),
                        lang.clone(),
                        vaultfs::content_hash(source.as_bytes()),
                    );
                    if self.code_block_cache.borrow().contains_key(&key) {
                        None
                    } else {
                        Some((plugin_id, lang, source))
                    }
                }
                _ => None,
            })
            .collect()
    }

    fn fill_code_block_cache(&mut self, blocks: Vec<(String, String, String)>) {
        for (plugin_id, lang, source) in blocks {
            let key = (
                plugin_id.clone(),
                lang.clone(),
                vaultfs::content_hash(source.as_bytes()),
            );
            if let Some(schema) = self.call_plugin_no_cx(
                &plugin_id,
                "obnote_on_code_block",
                serde_json::json!({"language": lang, "source": source}),
            ) {
                self.code_block_cache.borrow_mut().insert(key, schema);
            }
        }
    }

    fn code_block_schema(&self, lang: &str, source: &str) -> Option<(String, serde_json::Value)> {
        let plugin_id = self.registry.code_block_plugin(lang)?.to_string();
        let key = (
            plugin_id.clone(),
            lang.to_string(),
            vaultfs::content_hash(source.as_bytes()),
        );
        self.code_block_cache
            .borrow()
            .get(&key)
            .cloned()
            .map(|schema| (plugin_id, schema))
    }
}

/// Parse a `plugin:<pluginId>:<viewId>` center tab id.
fn parse_plugin_tab(tab: &str) -> Option<(String, String)> {
    let rest = tab.strip_prefix("plugin:")?;
    let (plugin_id, view_id) = rest.split_once(':')?;
    Some((plugin_id.to_string(), view_id.to_string()))
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if rendering::perf_enabled() {
            static RENDERS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = RENDERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            eprintln!("[perf] app_render #{n}");
        }
        if self.activation_sub.is_none() {
            self.activation_sub = Some(cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.close_transient_overlays();
                    cx.notify();
                }
            }));
        }
        if !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
        if self.welcome {
            return self.render_welcome(cx);
        }
        let win = window.bounds().size;
        let win_w = f32::from(win.width);
        let win_h = f32::from(win.height);
        self.win_w = win_w;
        self.win_h = win_h;
        let ribbon_w = if self.settings.show_ribbon { 44. } else { 0. };
        let (left_w, right_w) = self.sidebar_widths(win_w, cx);
        let status_h = if self.settings.show_status_bar {
            26.
        } else {
            0.
        };
        // A sidebar dragged to max squeezes the center to nothing
        // (Obsidian); leaf/tab state is untouched, drag back to
        // restore. The center container clips at its real width.
        let center_rect = (
            ribbon_w + left_w,
            32.,
            (win_w - ribbon_w - left_w - right_w).max(0.),
            (win_h - status_h - 32.).max(0.),
        );
        let layout = self.layout.clone();
        div()
            .id("root")
            .relative()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                // Esc cancels an in-flight plugin drag before any
                // other Esc handling (menus, palette, …).
                if event.keystroke.key == "escape" && schema_drag::is_active() {
                    schema_drag::mark_cancelled();
                    cx.stop_active_drag(window);
                    cx.notify();
                    return;
                }
                // Esc likewise cancels a qdoc block drag.
                if event.keystroke.key == "escape" && this.qdoc_drag_active() {
                    this.qdoc_cancel_drag();
                    cx.stop_active_drag(window);
                    cx.notify();
                    return;
                }
                this.on_key(event, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    // Click-outside blur: any click that did not just
                    // focus an input releases the keyboard owner
                    // (committing inline edits). Modal inputs
                    // (palette/settings) manage their own layers.
                    if this.active_input != ActiveInput::None
                        && this.active_input != ActiveInput::Palette
                        && this.active_input_at.elapsed() > Duration::from_millis(80)
                    {
                        // Editable commits on blur when changed
                        // (Enter commits, Esc cancels); other
                        // schema inputs just lose focus.
                        if this.plugin_input.mode == schema_ui::SchemaInputMode::Editable
                            && this.plugin_input.editor.text != this.plugin_input.original
                        {
                            if let (Some(event), Some((pid, vid))) = (
                                this.plugin_input.focused_event.take(),
                                this.plugin_input_target.take(),
                            ) {
                                let value = this.plugin_input.editor.text.clone();
                                this.plugin_input.blur();
                                this.plugin_event(
                                    &pid,
                                    &vid,
                                    &event,
                                    serde_json::json!({"value": value}),
                                    cx,
                                );
                            }
                        }
                        this.clear_active_input();
                        cx.notify();
                    }
                    // Clicking outside the tree (editor etc.) hands
                    // arrow/Delete keys back to the editor. Tree row
                    // clicks re-focus in on_click, after this runs.
                    if this.tree_focused
                        && this.tree_focused_at.elapsed() > Duration::from_millis(80)
                    {
                        this.tree_focused = false;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let x = f32::from(event.position.x);
                let y = f32::from(event.position.y);
                if this.tab_drag.is_some() && this.on_tab_drag_move(x, y) {
                    cx.notify();
                }
                if this.tree_drag.is_some() {
                    let dock = (ribbon_w, ribbon_w + left_w);
                    if this.tree_drag_move(x, y, dock) {
                        cx.notify();
                    }
                }
                if this.scrollbar_drag.is_some() && this.scrollbar_drag_move(y) {
                    cx.notify();
                }
                this.on_drag_move(event, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.editor_drag = None;
                    this.scrollbar_drag = None;
                    this.tree_drag_end(cx);
                    this.on_tab_drag_end(cx);
                    this.on_drag_end(cx);
                }),
            )
            .size_full()
            .flex()
            .flex_col()
            .bg(c(self.theme().bg_primary))
            .font(ui_font())
            .text_size(px(self.ui_fs()))
            .text_color(c(self.theme().text))
            .child(self.render_topbar(win_w, left_w, right_w, cx))
            .children(self.render_conflict_banner(cx))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .when(self.settings.show_ribbon, |d| {
                        d.child(self.render_ribbon(cx))
                    })
                    .when(left_w > 0.5, |d| {
                        // Clip at the animated width; content keeps
                        // its final width (no reflow jitter).
                        d.child(
                            div()
                                .w(px(left_w))
                                .flex_none()
                                .overflow_hidden()
                                .flex()
                                .child(self.render_left(cx)),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .overflow_hidden()
                            .child(self.render_node(&layout, center_rect, true, window, cx)),
                    )
                    .when(right_w > 0.5, |d| {
                        d.child(
                            div()
                                .w(px(right_w))
                                .flex_none()
                                .overflow_hidden()
                                .flex()
                                .justify_end()
                                .child(self.render_right(cx)),
                        )
                    }),
            )
            .when(self.settings.show_status_bar, |d| {
                d.child(self.render_status_bar(cx))
            })
            // Full-height sidebar dividers: over topbar, middle row
            // and status bar alike (below menus/modals).
            .when(left_w > 0.5, |d| {
                d.child(self.render_resize_handle(true, ribbon_w + left_w, cx))
            })
            .when(right_w > 0.5, |d| {
                d.child(self.render_resize_handle(false, win_w - right_w, cx))
            })
            .children(self.render_toast(cx))
            .children(self.render_vault_switcher(win_w, win_h, cx))
            .children(self.render_menus(win_w, win_h, cx))
            .children(self.render_qbase_field_editor(win_w, win_h, cx))
            .children(self.render_qbase_note_picker(win_w, win_h, cx))
            .children(self.render_plugin_popover(win_w, win_h, cx))
            .children(self.render_relation_editor(win_w, win_h, cx))
            .when(self.demo_tooltip, |d| {
                // OBNOTE_DEMO=tooltip: forced tooltip bubble next to
                // the ribbon command-palette button (screenshot).
                let t = self.theme();
                d.child(
                    div()
                        .absolute()
                        .left(px(54.))
                        .top(px(74.))
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(6.))
                        .bg(c(t.modal_bg))
                        .border_1()
                        .border_color(c(t.modal_border))
                        .shadow_md()
                        .text_size(px(12.))
                        .text_color(c(t.text))
                        .child(format!("命令面板{}", self.hotkey_suffix("palette"))),
                )
            })
            .children(self.render_confirm(cx))
            .children(self.render_tab_drag_ghost())
            .children(self.render_tree_drag_ghost())
            .children(self.render_snippet_popup(cx))
            .when(self.palette_open, |d| d.child(self.render_palette(cx)))
            .when(self.settings_open, |d| {
                d.child(self.render_settings(win_w, win_h, cx))
            })
            .children(self.render_approval_modal(cx))
            .children(self.render_market_overlay(win_w, win_h, cx))
            .children(self.render_install_confirm(cx))
            .children(self.render_csv_dialog(win_w, win_h, cx))
            .when(self.plugin_input.is_focused(), |d| {
                let focus = self.focus.clone();
                let entity = cx.entity();
                d.child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, cx| {
                            window.handle_input(
                                &focus,
                                ElementInputHandler::new(bounds, entity),
                                cx,
                            );
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
            })
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
                let paths: Vec<PathBuf> = paths.paths().to_vec();
                this.handle_dropped_files(&paths);
                cx.notify();
            }))
    }
}

/// (line, column-in-chars) of a byte offset.
fn line_col_of(text: &str, offset: usize) -> (usize, usize) {
    let offset = offset.min(text.len());
    let mut line = 0;
    let mut line_start = 0;
    for (i, ch) in text.char_indices() {
        if i >= offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            line_start = i + 1;
        }
    }
    (line, text[line_start..offset].chars().count())
}

/// Byte offset of (line, column-in-chars), clamped to the text.
fn offset_of_line_col(text: &str, line: usize, col: usize) -> usize {
    let mut cur = 0;
    let mut start = 0;
    for (i, ch) in text.char_indices() {
        if cur == line {
            break;
        }
        if ch == '\n' {
            cur += 1;
            start = i + 1;
        }
    }
    if cur < line {
        return text.len();
    }
    let line_text = &text[start..];
    let line_end = line_text.find('\n').unwrap_or(line_text.len());
    let mut offset = start;
    for ch in line_text[..line_end].chars().take(col) {
        offset += ch.len_utf8();
    }
    offset.min(start + line_end)
}

/// Local UTC offset in seconds. Pure std has no tz database; use
/// the TZ environment when it is a plain POSIX offset form, else
/// fall back to the system `date +%z` once per call site cache is
/// overkill — schedules check 1/s, so cache in a static.
/// "MM-DD HH:MM" in local time (fixed offset, no tz database).
fn format_unix_local(unix_secs: i64) -> String {
    let local = unix_secs + local_tz_offset_secs(unix_secs);
    let days = local.div_euclid(86_400);
    let secs = local.rem_euclid(86_400);
    // Civil from days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let _year = if m <= 2 { y + 1 } else { y };
    format!(
        "{:02}-{:02} {:02}:{:02}",
        m,
        d,
        secs / 3600,
        (secs % 3600) / 60
    )
}

fn local_tz_offset_secs(_now_unix: i64) -> i64 {
    use std::sync::OnceLock;
    static OFFSET: OnceLock<i64> = OnceLock::new();
    *OFFSET.get_or_init(|| {
        // `date +%z` prints +HHMM / -HHMM in local time.
        let out = std::process::Command::new("date")
            .arg("+%z")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .unwrap_or_default();
        let out = out.trim();
        if out.len() == 5 {
            let sign = if out.starts_with('-') { -1 } else { 1 };
            let hours: i64 = out[1..3].parse().unwrap_or(0);
            let mins: i64 = out[3..5].parse().unwrap_or(0);
            return sign * (hours * 3600 + mins * 60);
        }
        0
    })
}

fn main() {
    // MCP stdio server subcommand: `obnote mcp --vault <path>`.
    // Headless: no GPUI, JSON-RPC on stdin/stdout. Default off —
    // run_stdio refuses until the user enables MCP in settings.
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(|a| a.as_str()) == Some("mcp") {
        let mut vault: Option<PathBuf> = None;
        let mut i = 2;
        while i < args.len() {
            match args[i].as_str() {
                "--vault" => {
                    vault = args.get(i + 1).map(PathBuf::from);
                    i += 2;
                }
                other if other.starts_with("--vault=") => {
                    vault = Some(PathBuf::from(&other["--vault=".len()..]));
                    i += 1;
                }
                _ => i += 1,
            }
        }
        let Some(vault) = vault else {
            eprintln!("usage: obnote mcp --vault <path>");
            std::process::exit(2);
        };
        if !vault.is_dir() {
            eprintln!("obnote mcp: vault 不存在：{}", vault.display());
            std::process::exit(2);
        }
        std::process::exit(mcp_server::run_stdio(&vault));
    }
    // Developer CLI: `obnote plugin keygen|pack|sign|verify …`.
    if args.get(1).map(|a| a.as_str()) == Some("plugin") {
        std::process::exit(market::run_cli(&args));
    }
    release::install_crash_hook();
    // Vault resolution (P6 first-run launcher):
    //   obnote <path>     -> open that vault (remembered as recent)
    //   obnote --welcome  -> launcher
    //   obnote            -> most recent vault, else the launcher
    // OBNOTE_DEMO (screenshot states) keeps the old sample-vault
    // default so demo scripts are unaffected.
    let arg_path = args
        .get(1)
        .filter(|a| !a.starts_with("--"))
        .map(PathBuf::from);
    let demo_mode = std::env::var("OBNOTE_DEMO").unwrap_or_default();
    let vault_path = if let Some(path) = arg_path {
        if path.is_dir() {
            release::remember_vault(&path);
            path
        } else {
            eprintln!("obnote: vault 不存在：{}，打开启动器", path.display());
            std::env::set_var("OBNOTE_WELCOME", "1");
            release::sample_vault_path().unwrap_or_else(|| PathBuf::from("."))
        }
    } else if args.iter().any(|a| a == "--welcome") || demo_mode == "welcome" {
        std::env::set_var("OBNOTE_WELCOME", "1");
        release::sample_vault_path().unwrap_or_else(|| PathBuf::from("."))
    } else if !demo_mode.is_empty() {
        release::sample_vault_path().unwrap_or_else(|| PathBuf::from("sample-vault"))
    } else if let Some(recent) = release::recent_vaults().into_iter().next() {
        recent
    } else {
        std::env::set_var("OBNOTE_WELCOME", "1");
        release::sample_vault_path().unwrap_or_else(|| PathBuf::from("."))
    };
    // Path-only scan for instant first paint; full index builds on a
    // background thread inside AppView.
    let index = VaultIndex::scan_paths(&vault_path);
    eprintln!(
        "obnote: vault={} notes={} (indexing in background)",
        index.root.display(),
        index.len()
    );

    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                // macOS: transparent titlebar so the traffic lights sit
                // inside our own 32px topbar (Obsidian-style, one row,
                // no native title). Windows/Linux keep native
                // decorations for now (no double title: title only).
                titlebar: Some(if cfg!(target_os = "macos") {
                    gpui::TitlebarOptions {
                        title: None,
                        appears_transparent: true,
                        traffic_light_position: Some(point(px(12.), px(10.))),
                    }
                } else {
                    gpui::TitlebarOptions {
                        title: Some("obnote".into()),
                        ..Default::default()
                    }
                }),
                ..Default::default()
            },
            |_, cx| cx.new(|cx| AppView::new(index, cx)),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

#[cfg(test)]
mod tab_slice_tests {
    use super::*;

    #[test]
    fn find_matches_counts_and_offsets() {
        let text = "插件系统与插件平台，Plugin 插件";
        let m = find_matches(text, "插件");
        assert_eq!(m.len(), 3);
        assert_eq!(&text[m[0].clone()], "插件");
        assert_eq!(find_matches(text, "plugin").len(), 1);
        assert!(find_matches(text, "").is_empty());
        assert!(find_matches(text, "不存在").is_empty());
    }

    #[test]
    fn global_shortcut_routing_guards_shift_and_alt() {
        // L3: routing goes through the rebindable hotkey table;
        // defaults preserve the old hardcoded behavior exactly
        // (full table asserted in hotkeys::tests).
        let hk = hotkeys::Hotkeys::default();
        assert_eq!(
            hk.route("p", true, false, false),
            Some("palette".to_string())
        );
        assert_eq!(hk.route("p", true, true, false), None);
        assert_eq!(
            hk.route("f", true, true, false),
            Some("global-search".to_string())
        );
        assert_eq!(
            hk.route("left", true, false, true),
            Some("history-back".to_string())
        );
        assert_eq!(hk.route("left", false, false, true), None);
        // Every rebindable command id is dispatchable: ids are
        // unique and defaults never collide with each other or
        // with fixed editor keys.
        let mut seen = std::collections::HashSet::new();
        for (id, _, _) in hotkeys::COMMANDS {
            assert!(seen.insert(id), "duplicate hotkey id {id}");
            if let Some(binding) = hk.effective(id) {
                assert_eq!(hk.conflict(id, &binding), None, "{id} default conflicts");
            }
        }
    }

    #[test]
    fn fuzzy_score_matches_subsequence_and_ranks() {
        assert!(fuzzy_score("", "任意标题").is_some());
        assert!(fuzzy_score("笔记", "我的笔记").is_some());
        assert!(fuzzy_score("xyz", "我的笔记").is_none());
        // Contiguous + word-start beats scattered.
        let tight = fuzzy_score("abc", "abc 笔记").unwrap();
        let loose = fuzzy_score("abc", "a 笔记 b 笔记 c").unwrap();
        assert!(tight > loose, "{tight} vs {loose}");
        // Case-insensitive.
        assert!(fuzzy_score("ABC", "abc").is_some());
    }

    #[test]
    fn percent_decode_handles_utf8_and_bad_input() {
        assert_eq!(percent_decode("a%20b"), "a b");
        assert_eq!(percent_decode("%E7%AC%94%E8%AE%B0"), "笔记");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
    }

    #[test]
    fn focus_model_and_tooltip_coverage() {
        // Structural guard: one keyboard owner (ActiveInput), root
        // click-outside blur, every icon_button carries a tooltip.
        let src = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/main.rs"),
        )
        .unwrap();
        for needle in [
            "enum ActiveInput",
            "fn set_active_input",
            "fn clear_active_input",
            "Click-outside blur",
            "Duration::from_millis(500)",
            "item.tooltip",
        ] {
            assert!(src.contains(needle), "missing {needle}");
        }
        // Menu items carry icons in tab/tree/editor menus.
        for needle in [".icon(\"pin\")", ".icon(\"trash\")", ".icon(\"scissors\")"] {
            assert!(src.contains(needle), "missing menu icon {needle}");
        }
    }

    #[test]
    fn overlay_scrims_and_panels_occlude() {
        // Click-dispatch regression guard (GPUI test harness needs
        // the test-support feature; this pins the structural fix):
        // every overlay render fn must occlude its scrim and panel
        // so mouse_down cannot reach the underlay / close handler
        // before on_click fires on mouse_up.
        let src = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/main.rs"),
        )
        .unwrap();
        for (func, min_occludes) in [
            ("fn render_menus", 3),    // scrim + menu + submenu
            ("fn render_confirm", 2),  // scrim + panel
            ("fn render_palette", 2),  // scrim + panel
            ("fn render_settings", 2), // scrim + modal
            ("fn render_approval_modal", 2),
        ] {
            let start = src.find(func).unwrap_or_else(|| panic!("{func} missing"));
            let body = &src[start..(start + 12000).min(src.len())];
            let count = body.matches("overlay_scrim(").count()
                + body.matches("overlay_panel(").count()
                + body.matches(".occlude()").count();
            assert!(
                count >= min_occludes,
                "{func} has {count} occlude() calls, want >= {min_occludes}"
            );
        }
        // Plugin date-picker popover: scrim + panel occlude in
        // schema_popover's renderer, routed from render_plugin_popover.
        assert!(src.contains("fn render_plugin_popover"));
        assert!(
            src.contains("plugin-datepicker-scrim") || {
                let popover = std::fs::read_to_string(
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/schema_popover.rs"),
                )
                .unwrap();
                popover.matches(".occlude()").count() >= 2
                    && popover.contains("plugin-datepicker-scrim")
                    && popover.matches("stop_propagation").count() >= 2
            }
        );
        for file in ["src/market_ui.rs", "src/data_ui.rs"] {
            let src = std::fs::read_to_string(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(file),
            )
            .unwrap();
            assert!(
                src.matches("overlay_scrim(").count() + src.matches("overlay_panel(").count() >= 2,
                "{file} overlays must use the overlay helper (scrim + panel)"
            );
        }
        // Scrim click-outside handlers exist for palette/menu/confirm.
        for id in ["menu-scrim", "palette-scrim", "confirm-scrim"] {
            assert!(src.contains(id), "missing {id}");
        }
        assert!(src.contains("observe_window_activation"));
        assert!(src.contains("close_transient_overlays"));
    }

    #[test]
    fn market_entry_and_modal_resize_stay_wired() {
        // Regression guard (2026-12-24 Mac report): the market row
        // text column lacked min_w(0), so the long description
        // pushed the 浏览市场 button off the modal's right edge and
        // plugins could not be installed by browsing. Pin the
        // entry, its click dispatch, the shrinkable text column,
        // and the modal resize handles.
        let src = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/main.rs"),
        )
        .unwrap();
        let start = src.find("fn community_plugins_page").unwrap();
        let body = &src[start..(start + 9000).min(src.len())];
        assert!(body.contains("\"open-market\""), "browse entry missing");
        assert!(
            body.contains("this.open_market()"),
            "browse click not dispatched"
        );
        let market_row = body.find("插件市场").unwrap();
        let before = &body[..market_row];
        assert!(
            before.rfind(".min_w(px(0.))").is_some(),
            "market row text column must be shrinkable (min_w 0)"
        );
        for needle in [
            "fn modal_resize_handle",
            "Drag::ModalResize",
            "settings-resize-handle",
            "rounded_tl(px(11.))",
            "rounded_br(px(11.))",
            // Modal drag-move (2026-12-24 Mac report): title zones
            // wired for both modals, position persisted.
            "fn modal_drag_zone",
            "Drag::ModalMove",
            "settings-drag-title",
            "settings_modal_pos",
            // Sidebar drag-to-max: geometric cap, no 480 ceiling.
            "sidebar_max_width",
        ] {
            assert!(src.contains(needle), "missing {needle}");
        }
        let market_src = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/market_ui.rs"),
        )
        .unwrap();
        assert!(
            market_src.contains("market-resize-handle") || market_src.contains("ModalKind::Market")
        );
        assert!(
            market_src.contains("market-drag-title"),
            "market modal drag zone missing"
        );
        // Modal drag move/up must live on the occluding layers
        // (grip/panel/scrim), not only on the root div: GPUI
        // hit-testing stops at the first occluding hitbox, so the
        // root never sees mouse-move while a modal is open and
        // resize/move drags froze after mouse-down (2026-12-24
        // Mac report, settings modal could not be resized).
        assert!(
            src.matches("modal_drag_surface(").count() >= 4,
            "settings grip/panel/scrim must each carry modal_drag_surface"
        );
        assert!(
            market_src.matches("modal_drag_surface(").count() >= 2,
            "market panel/scrim must each carry modal_drag_surface"
        );
        let grip = src.find("fn modal_resize_handle").unwrap();
        let grip_body = &src[grip..(grip + 4500).min(src.len())];
        assert!(
            grip_body.contains(".size(px(28.))"),
            "resize grip hit area must stay >= 28px"
        );
        assert!(
            grip_body.contains("on_mouse_up_out"),
            "resize grip must end the drag on release outside it"
        );
    }

    #[test]
    fn insert_property_creates_and_appends() {
        let (out, caret) = insert_property("# 标题\n");
        assert!(out.starts_with("---\n属性: \n---\n"));
        assert_eq!(&out[..caret], "---\n属性: ");
        let (out, _) = insert_property("---\ntags: [a]\n---\n正文");
        assert!(out.contains("tags: [a]\n属性: \n---"));
        // CRLF note: insert into the existing block, keep CRLF,
        // never prepend a second frontmatter block.
        let (out, caret) = insert_property("---\r\ntags: [a]\r\n---\r\n正文");
        assert!(
            out.contains("tags: [a]\r\n属性: \r\n---\r\n正文"),
            "{out:?}"
        );
        assert_eq!(&out[caret - "属性: ".len()..caret], "属性: ");
    }
}

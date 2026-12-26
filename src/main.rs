//! obnote — S0 spike: a pure-Rust GPUI desktop notes app with an
//! Obsidian-style layout (ribbon / sidedocks / tabbed workspace / status
//! bar / command palette) over a folder of Markdown files.
//!
//! Run: `cargo run -- [vault-path]` (defaults to ./sample-vault).
//! Set OBNOTE_DEMO=palette to start with the command palette open
//! (used for screenshot verification).

mod ai;
mod app;

pub(crate) use app::helpers::*;
pub(crate) use app::render_root::parse_plugin_tab;
pub(crate) use app::widgets::*;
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
mod image_ops;
mod index;
mod latex;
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
mod clip_html;
mod clipboard_html;
#[allow(dead_code)]
mod qbase;
mod qbase_attach_ui;
mod qbase_csv_ui;
mod qbase_field_panel;
mod qbase_gallery_ui;
mod qbase_query;
mod qbase_ui;
mod qdoc;
mod qdoc_blocks;
mod qdoc_comments_ui;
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
    /// 列统计: set/clear a column's footer aggregate (view config).
    QBaseStat {
        rel: String,
        vid: u64,
        fid: u64,
        stat: Option<qbase::table_model::Stat>,
    },
    /// 冻结列: freeze the first `count` visible columns (0 = none).
    QBaseFreeze {
        rel: String,
        vid: u64,
        count: usize,
    },
    QBaseCsvExport {
        rel: String,
    },
    QBaseCsvImport {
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

struct CoreState {
    index: VaultIndex,
    registry: Registry,
    settings: Settings,
    focus: FocusHandle,
    /// Last rendered window size; drag geometry (sidebar maximum)
    /// is computed from it outside render.
    win_w: f32,
    win_h: f32,
    status_msg: String,
    /// Bottom-right toast (Obsidian notice): mirrors status_msg
    /// changes, auto-expires; status bar no longer carries it inline.
    toast: Option<(String, Instant)>,
    toast_seen: String,
    save_gen: u64,
}

struct SpaceState {
    layout: Node,
    focused_leaf: u64,
    next_id: u64,
    /// Per-leaf back/forward navigation history.
    histories: HashMap<u64, NavHistory>,
    nav_suppress: bool,
    /// Recently opened notes, most recent first (quick switcher).
    recent_notes: Vec<String>,
    /// Last active note seen by poll (activeNoteChanged source).
    last_active_rel: Option<String>,
    bookmarks: Vec<String>,
}

struct SidebarState {
    left_width: f32,
    right_width: f32,
    collapsed_dirs: HashSet<String>,
    left_visible: bool,
    right_visible: bool,
    left_view: LeftView,
    right_view: RightView,
    sort_by_mtime: bool,
    /// File-tree scroll + one-shot "reveal active file" request.
    tree_scroll: ScrollHandle,
    tree_locate: RefCell<bool>,
    tree_locate_rel: RefCell<Option<String>>,
    search_query: String,
    /// Global search input owns plain typing while focused.
    search_focused: bool,
    /// Global-search keyboard selection + scroll.
    search_index: usize,
    search_scroll: ScrollHandle,
    /// (query, index generation, hits) — search runs once per change,
    /// not per render frame.
    search_cache: RefCell<Option<(String, u64, Vec<index::SearchHit>)>>,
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
    right_scroll: ScrollHandle,
    bookmarks_scroll: ScrollHandle,
    /// Sidebar slide state + last rendered widths (anim.rs).
    left_anim: Option<SidebarAnim>,
    right_anim: Option<SidebarAnim>,
    left_shown_w: f32,
    right_shown_w: f32,
    anim_ticking: bool,
    /// When the background index build started (spinner phase).
    index_spin_start: Option<Instant>,
}

struct TabsState {
    tab_drag: Option<TabDrag>,
    suppress_tab_click: bool,
    /// leaf id -> window rect, refreshed each render (tab drop zones).
    leaf_rects: RefCell<HashMap<u64, (f32, f32, f32, f32)>>,
    /// leaf id -> (x, y, width, tab width) of its tab bar.
    tab_bar_rects: RefCell<HashMap<u64, (f32, f32, f32, f32)>>,
    /// Freshly opened tab fade-in: (leaf, rel, opened at).
    tab_fade: Option<(u64, String, Instant)>,
    /// Button/modifier captured on mouse-down over a reading link,
    /// consumed by InteractiveText's click (which lacks modifiers).
    pending_link_new_tab: bool,
}

struct EditState {
    /// Per-(leaf, note) editor state: independent caret/selection per
    /// leaf, text synced across leaves showing the same note.
    editors: HashMap<(u64, String), EditorState>,
    editor_scrolls: HashMap<u64, ScrollHandle>,
    editor_layouts: RefCell<HashMap<u64, EditorLayout>>,
    editor_geom_cache: RefCell<HashMap<u64, EditorGeom>>,
    editor_line_cache: RefCell<HashMap<u64, LineLayoutCacheEntry>>,
    /// Reading-mode scroll handles per leaf (outline jump).
    reading_scrolls: HashMap<u64, ScrollHandle>,
    /// Reading-mode parsed blocks + height estimates, keyed by
    /// leaf with a content/width/fold hash inside.
    reading_cache: RefCell<HashMap<u64, ReadingGeom>>,
    reading_sel: Option<ReadingSel>,
    /// Hovered link in reading view: (leaf, block, plain-text range).
    reading_hover_link: Option<(u64, usize, Range<usize>)>,
    /// Hovered link in the editor: (leaf, line, source range).
    editor_hover_link: Option<(u64, usize, Range<usize>)>,
    /// Leaves whose caret must be scrolled into view on next render
    /// (set on caret move/edit only, never by blink/scroll).
    caret_follow: HashSet<u64>,
    caret_state: Rc<RefCell<CaretState>>,
    caret_layer: Entity<CaretLayer>,
    editor_drag: Option<u64>,
    /// Per-note folded header lines (heading/list folding, L2),
    /// persisted to `.obnote/folds.json` — never into note text.
    folds: HashMap<String, HashSet<usize>>,
    goal_x: Option<f32>,
    /// leaf id -> measured bottom y of the LP properties panel
    /// wrapper (canvas paint callback). content_y must include the
    /// panel or caret_point/offset_for_point (click mapping, IME
    /// candidate anchor, snippet popup) drift by the panel height.
    props_panel_bottom: Rc<RefCell<HashMap<u64, f32>>>,
    /// OBNOTE_DEMO=folding: force fold arrows visible for the shot.
    demo_fold_arrows: bool,
    /// OBNOTE_DEMO=divider*: dividers forced accent (hover look)
    /// for the full-height screenshot.
    demo_divider: bool,
    scrollbar_drag: Option<ScrollbarDrag>,
    find: Option<FindState>,
    /// (leaf, rel, query, case, regex, text hash) -> matches/error,
    /// so regex compile + scan run once per change, not per frame.
    find_cache: RefCell<Option<FindCacheEntry>>,
    /// (rel, text hash) last filled into the code-block schema cache.
    code_block_fill: RefCell<Option<(String, u64)>>,
    /// Unified keyboard-owner model (see ActiveInput).
    active_input: ActiveInput,
    /// When the active input was set; the root click-outside
    /// handler ignores the same click that focused an input.
    active_input_at: Instant,
    editing_field: Option<TextField>,
    drag: Option<Drag>,
}

struct OverlaysState {
    context_menu: Option<OpenMenu>,
    confirm: Option<ConfirmState>,
    merge_source: Option<String>,
    palette_open: bool,
    palette_mode: PaletteMode,
    palette_query: String,
    palette_index: usize,
    /// Palette list scroll (selected item kept visible).
    palette_scroll: ScrollHandle,
    palette_scroll_to: RefCell<Option<usize>>,
    /// Snippet completion popup while typing a trigger.
    snippet_popup: Option<SnippetPopup>,
    /// Trigger text the user Esc-dismissed; popup stays closed
    /// until the typed prefix changes.
    snippet_dismissed: Option<String>,
    /// OBNOTE_DEMO=tooltip screenshot state.
    demo_tooltip: bool,
}

struct PrefsState {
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
    custom_themes: Vec<theme::ThemePack>,
    custom_snippets: Vec<theme::Snippet>,
}

struct SyncState {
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
    /// Window-activation observer (transient overlays close on blur).
    activation_sub: Option<gpui::Subscription>,
}

struct PluginsState {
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
    plugin_logs: Vec<(String, String)>,
    author_trust: market::AuthorTrustStore,
    plugin_mtimes: HashMap<String, u64>,
    last_hot_reload_check: Instant,
    // --- P5 ecosystem state ---
    market: market_ui::MarketState,
}

struct DataState {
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
    /// Last rich-document copy (plain text + exact blocks): pasting
    /// back into a rich document restores the blocks verbatim when
    /// the clipboard text still matches (GPUI carries no HTML or
    /// DocxXML flavor of ours; other apps get text + HTML).
    qdoc_clip_stash: Option<(String, Vec<qdoc::model::Block>)>,
    base_col_widths: HashMap<String, std::collections::BTreeMap<String, f64>>,
    asset_filter: Option<assets::AssetKind>,
    asset_selected: Option<String>,
    asset_edit: Option<(String, String)>,
    csv: Option<data_ui::CsvUi>,
    // --- P6 release state ---
    /// Graph view state (global/local, filters, physics cache).
    graph_state: graph_ui::GraphState,
    /// Canvas documents by rel path (loaded lazily per tab).
    canvas_states: HashMap<String, canvas_ui::CanvasState>,
}

struct AssistState {
    ai: ai_ui::AiState,
    mcp: mcp_ui::McpUiState,
}

struct ShellState {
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
}

struct AppView {
    core: CoreState,
    space: SpaceState,
    sidebar: SidebarState,
    tabs: TabsState,
    edit: EditState,
    overlays: OverlaysState,
    prefs: PrefsState,
    sync: SyncState,
    plugins: PluginsState,
    data: DataState,
    assist: AssistState,
    shell: ShellState,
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

    /// main.rs + src/app/*.rs concatenated (AppView split by domain);
    /// structural guards scan the same code as before the split.
    fn app_source() -> String {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut src = String::new();
        let mut files: Vec<_> = std::fs::read_dir(root.join("src/app"))
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .collect();
        files.sort();
        for f in files {
            src.push_str(&std::fs::read_to_string(f).unwrap());
        }
        src.push_str(&std::fs::read_to_string(root.join("src/main.rs")).unwrap());
        src
    }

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
        let src = app_source();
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
        let src = app_source();
        for (func, min_occludes) in [
            ("fn render_menus(&self", 3),    // scrim + menu + submenu
            ("fn render_confirm(&self", 2),  // scrim + panel
            ("fn render_palette(&self", 2),  // scrim + panel
            ("fn render_settings(&self", 2), // scrim + modal
            ("fn render_approval_modal(&self", 2),
        ] {
            let start = src.find(func).unwrap_or_else(|| panic!("{func} missing"));
            let mut end = (start + 12000).min(src.len());
            while !src.is_char_boundary(end) {
                end -= 1;
            }
            let body = &src[start..end];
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
        let src = app_source();
        let start = src.find("fn community_plugins_page(&self").unwrap();
        let mut end = (start + 9000).min(src.len());
        while !src.is_char_boundary(end) {
            end -= 1;
        }
        let body = &src[start..end];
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

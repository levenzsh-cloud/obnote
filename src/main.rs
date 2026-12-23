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
mod changeset_store;
mod declarative;
mod assets;
mod base;
mod csv_import;
mod data_ui;
mod editor;
mod icons;
mod index;
mod markdown;
mod market;
mod market_ui;
mod mcp_client;
mod mcp_server;
mod mcp_ui;
mod menu;
mod plugin;
mod plugin_host;
mod properties;
mod schema_ui;
mod settings;
mod theme;
mod vault;
mod vaultfs;
mod watcher;
mod workspace;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::Instant;

use gpui::{
    canvas, div, point, prelude::*, px, rgb, size, AnyElement, App, Bounds, ClickEvent,
    ClipboardItem, Context, CursorStyle, Div, ElementInputHandler, EntityInputHandler,
    FocusHandle, Font, FontStyle, FontWeight, HighlightStyle, Hsla, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollHandle, SharedString, Stateful,
    StyledText, TextRun, UTF16Selection, UnderlineStyle, Window, WindowBounds,
    WindowControlArea, WindowOptions, WrappedLine,
};
use gpui_platform::application;

use editor::{display_line, EditorMode, EditorState, SpanKind};
use icons::icon;
use markdown::{Block, Span};
use plugin::{CommandAction, PluginOptions, Registry, ViewPlacement};
use plugin_host::{DiscoveredPlugin, Effect, HostContext, PluginHost, PluginRuntime, TrustStore};
use settings::{DefaultMode, LinkFormat, Settings, ThemeKind, WorkspaceState};
use workspace::{Leaf, Node, SplitDir};
use index::{NoteEntry, VaultIndex};
use vault::TreeNode;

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

const FONT: &str = "Noto Sans CJK SC";
const FONT_MONO: &str = "Noto Sans Mono CJK SC";

#[derive(Clone, Copy, PartialEq)]
enum LeftView {
    Files,
    Search,
    Bookmarks,
    Assets,
}

#[derive(Clone, Copy, PartialEq)]
enum RightView {
    Outline,
    Links,
    Tags,
    Ai,
    Review,
}

#[derive(Clone, Copy, PartialEq)]
enum PaletteMode {
    Commands,
    Notes,
    Rename,
    Merge,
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
    ThemeImportPath,
}

/// An in-progress mouse drag: sidebar resize, split divider, or a
/// settings slider. Geometry is captured at drag start so move events
/// only need the pointer position.
#[derive(Clone, Copy)]
enum Drag {
    LeftSidebar { start_x: f32, start_w: f32 },
    RightSidebar { start_x: f32, start_w: f32 },
    Split { id: u64, dir: SplitDir, origin: f32, extent: f32 },
    Slider { kind: SliderKind, x0: f32, width: f32 },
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
    TabClose { leaf: u64, idx: usize },
    TabCloseOthers { leaf: u64, idx: usize },
    TabCloseRight { leaf: u64, idx: usize },
    TabCloseAll { leaf: u64 },
    TabPin { leaf: u64, idx: usize },
    TabLink { leaf: u64 },
    TabMode { leaf: u64, mode: EditorMode },
    TabFind { leaf: u64 },
    TabSplit { leaf: u64, idx: usize, dir: SplitDir },
    TabRename { leaf: u64, idx: usize },
    TabBookmark { idx_rel: String },
    TabMerge { source: String },
    TabAddProperty { leaf: u64, idx: usize },
    CopyPath { rel: String, kind: CopyKind },
    RevealInTree { rel: String },
    OpenRightView { view: RightView },
    OpenDefault { rel: String },
    RevealOs { rel: String },
    DeleteNote { rel: String },
    FileOpen { rel: String },
    FileOpenNewTab { rel: String },
    FileSplit { rel: String, dir: SplitDir },
    FileRename { rel: String },
    FolderNewNote { dir: String },
    FolderNewFolder { dir: String },
    EditorCut,
    EditorCopy,
    EditorPaste,
    EditorSelectAll,
    EditorBold,
    EditorItalic,
    EditorInsertLink,
    TabListPick { leaf: u64, idx: usize },
    MoreMode { leaf: u64, mode: EditorMode },
    MoreSplit { leaf: u64, dir: SplitDir },
    MoreCloseSplit { leaf: u64 },
    MoreCloseTab { leaf: u64 },
    MoreRename { leaf: u64 },
    MoreSettings,
    PropSetType { key: String, ty: properties::PropType },
    PropDelete { rel: String, key: String },
    AiInline { action: String },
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
    DeleteAsset(String),
    Merge { source: String, target: String },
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
}

#[derive(Clone, Copy, PartialEq)]
enum TabDrop {
    Reorder { leaf: u64, insert: usize },
    Split { leaf: u64, dir: SplitDir, before: bool },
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
struct LineLayoutInfo {
    src_start: usize,
    src_end: usize,
    map: Vec<usize>,
    wrapped: Arc<WrappedLine>,
    y: f32,
    rows: usize,
    lh: f32,
}

struct EditorLayout {
    content_x: f32,
    content_y: f32,
    lines: Vec<LineLayoutInfo>,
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
    /// leaf id -> (x, y, width, tab width) of its tab bar.
    tab_bar_rects: RefCell<HashMap<u64, (f32, f32, f32, f32)>>,
    search_query: String,
    /// (query, index generation, hits) — search runs once per change,
    /// not per render frame.
    search_cache: RefCell<Option<(String, u64, Vec<index::SearchHit>)>>,
    palette_open: bool,
    palette_mode: PaletteMode,
    palette_query: String,
    palette_index: usize,
    settings_open: bool,
    settings_page: SettingsPage,
    hotkey_query: String,
    editing_field: Option<TextField>,
    drag: Option<Drag>,
    /// Per-(leaf, note) editor state: independent caret/selection per
    /// leaf, text synced across leaves showing the same note.
    editors: HashMap<(u64, String), EditorState>,
    leaf_modes: HashMap<u64, EditorMode>,
    editor_scrolls: HashMap<u64, ScrollHandle>,
    editor_layouts: RefCell<HashMap<u64, EditorLayout>>,
    editor_shape_cache: RefCell<HashMap<u64, Arc<WrappedLine>>>,
    editor_drag: Option<u64>,
    blink_on: bool,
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
    plugin_host: Option<PluginHost>,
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
    plugin_status: HashMap<String, String>,
    // --- P2 data layer state ---
    prop_types: std::collections::BTreeMap<String, properties::PropType>,
    props_collapsed: HashSet<String>,
    prop_edit: Option<data_ui::PropEdit>,
    base_states: HashMap<String, data_ui::BaseUiState>,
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
    focus: FocusHandle,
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

/// Insert a new frontmatter property line; returns (text, caret).
/// Creates the frontmatter block when missing. Never rewrites
/// existing properties.
fn insert_property(text: &str) -> (String, usize) {
    if let Some(rest) = text.strip_prefix("---\n") {
        if let Some(end) = rest.find("\n---") {
            let insert_at = 4 + end + 1;
            let mut out = text.to_string();
            out.insert_str(insert_at, "属性: \n");
            return (out, insert_at + "属性: ".len());
        }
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
                daily: settings.core_daily_enabled,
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
        layout.retain_tabs(&|t| index.contains_file(t));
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
        let mut view = AppView {
            index,
            registry,
            settings,
            layout,
            focused_leaf,
            next_id,
            left_width: ws.left_width,
            right_width: ws.right_width,
            collapsed_dirs: HashSet::new(),
            left_visible: ws.left_visible,
            right_visible: ws.right_visible,
            left_view: LeftView::Files,
            right_view: RightView::Outline,
            sort_by_mtime: false,
            context_menu: None,
            confirm: None,
            find: None,
            bookmarks,
            merge_source: None,
            tab_drag: None,
            suppress_tab_click: false,
            leaf_rects: RefCell::new(HashMap::new()),
            tab_bar_rects: RefCell::new(HashMap::new()),
            search_query: String::new(),
            search_cache: RefCell::new(None),
            palette_open: demo == "palette",
            palette_mode: PaletteMode::Commands,
            palette_query: String::new(),
            palette_index: 0,
            settings_open: demo.starts_with("settings"),
            settings_page: if demo == "settings-plugins" {
                SettingsPage::CorePlugins
            } else {
                SettingsPage::Appearance
            },
            hotkey_query: String::new(),
            editing_field: None,
            drag: None,
            editors: HashMap::new(),
            leaf_modes: HashMap::new(),
            editor_scrolls: HashMap::new(),
            editor_layouts: RefCell::new(HashMap::new()),
            editor_shape_cache: RefCell::new(HashMap::new()),
            editor_drag: None,
            blink_on: true,
            save_gen: 0,
            goal_x: None,
            status_msg: String::new(),
            index_rx: None,
            watcher: None,
            self_writes: HashMap::new(),
            conflicts: HashMap::new(),
            deleted_open: HashSet::new(),
            rename_target: None,
            plugin_host: PluginHost::new().ok(),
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
            plugin_status: HashMap::new(),
            prop_types: std::collections::BTreeMap::new(),
            props_collapsed: HashSet::new(),
            prop_edit: None,
            base_states: HashMap::new(),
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
        // Screenshot states for the P1 plugin platform. The demo config
        // dir is isolated via OBNOTE_CONFIG_DIR by the screenshot script,
        // so trust/approval here never touches the user's real store.
        if demo.starts_with("plugin-") {
            view.install_example_plugin();
            view.reload_plugins();
            if demo == "plugin-settings" {
                view.settings_open = true;
                view.settings_page = SettingsPage::CommunityPlugins;
            } else if demo == "plugin-approval" {
                view.settings_open = true;
                view.settings_page = SettingsPage::CommunityPlugins;
                view.approval_pending = Some("word-stats".to_string());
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
                if !view.settings.enabled_plugins.iter().any(|id| id == "word-stats") {
                    view.settings.enabled_plugins.push("word-stats".to_string());
                }
                view.reload_plugins();
                view.open_plugin_view("word-stats", "stats");
            }
        }
        // Screenshot states for the editor slice.
        if demo.starts_with("editor-") {
            let mode = if demo == "editor-source" {
                EditorMode::Source
            } else {
                EditorMode::LivePreview
            };
            view.leaf_modes.insert(view.focused_leaf, mode);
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
                    view.layout = Node::Leaf(Leaf::new(
                        1,
                        vec!["项目/GPUI 复刻计划.md".to_string()],
                    ));
                    view.focused_leaf = 1;
                    view.next_id = 2;
                }
                "p2-base-table" | "p2-base-board" => {
                    view.layout = Node::Leaf(Leaf::new(
                        1,
                        vec!["项目/项目数据库.base".to_string()],
                    ));
                    view.focused_leaf = 1;
                    view.next_id = 2;
                    if demo == "p2-base-board" {
                        view.base_states
                            .entry("项目/项目数据库.base".to_string())
                            .or_default()
                            .view_idx = 1;
                    }
                }
                "p2-assets" => {
                    view.left_view = LeftView::Assets;
                    view.asset_selected = Some("附件/架构图.svg".to_string());
                    view.layout = Node::Leaf(Leaf::new(
                        1,
                        vec!["项目/数据层设计.md".to_string()],
                    ));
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
        if !demo.starts_with("plugin-") {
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
                    view.layout = Node::Leaf(Leaf::new(
                        1,
                        vec!["项目/插件系统设计.md".to_string()],
                    ));
                    view.focused_leaf = 1;
                    view.next_id = 2;
                    view.open_ai_sidebar(Some(ai::AiMode::Edit));
                    // Demo selection: first paragraph of the note.
                    view.ensure_editor(1, "项目/插件系统设计.md");
                    if let Some(ed) =
                        view.editors.get_mut(&(1, "项目/插件系统设计.md".to_string()))
                    {
                        if let (Some(a), Some(b)) =
                            (ed.text.find("插件通过注册表"), ed.text.find("吃自己的狗粮。"))
                        {
                            ed.anchor = a;
                            ed.head = b + "吃自己的狗粮。".len();
                        }
                    }
                    view.ai.demo_pending =
                        Some("总结以下文本为简洁要点".to_string());
                }
                _ => {
                    view.open_ai_sidebar(Some(ai::AiMode::Ask));
                    view.ai.demo_pending =
                        Some("插件系统如何做沙箱隔离和权限审批？".to_string());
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
                    view.mcp.clients_file.servers.push(mcp_client::McpClientConfig {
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
                    let before = std::fs::read_to_string(
                        root.join("项目/插件系统设计.md"),
                    )
                    .unwrap_or_default();
                    let after = before.replace(
                        "吃自己的狗粮。",
                        "吃自己的狗粮。P4 起声明式插件与 AI 生成插件走同一注册表。",
                    );
                    let _ = changeset_store::submit(
                        &root,
                        "mcp",
                        "MCP 修改 项目/插件系统设计.md",
                        ai::ChangeSet::single(
                            "项目/插件系统设计.md",
                            "MCP 修改",
                            &before,
                            &after,
                        ),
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
                    // p4-ai-plugin
                    view.right_width = 400.;
                    view.ai.config = ai::AiConfig::default();
                    view.open_generate(mcp_ui::GenerateKind::Plugin);
                    view.mcp.demo_generate =
                        Some("统计 Vault 字数并列出每篇".into());
                }
            }
        }
        if demo.starts_with("p5-") {
            // Screenshot states for P5 ecosystem.
            match demo.as_str() {
                "p5-theme" => {
                    view.settings_open = true;
                    view.settings_page = SettingsPage::Appearance;
                    if let Some(pack) = view
                        .all_themes()
                        .into_iter()
                        .find(|t| t.id == "warm-paper")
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
        view.snapshot_plugin_mtimes();
        view.start_index_and_watcher(cx);
        // Caret blink loop (only repaints; rendering checks focus/mode).
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(530))
                .await;
            if this
                .update(cx, |this, cx| {
                    this.blink_on = !this.blink_on;
                    cx.notify();
                })
                .is_err()
            {
                break;
            }
        })
        .detach();
        view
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

    fn persist_workspace(&self) {
        WorkspaceState {
            left_width: self.left_width,
            right_width: self.right_width,
            left_visible: self.left_visible,
            right_visible: self.right_visible,
            layout: Some(self.layout.clone()),
            focused_leaf: self.focused_leaf,
        }
        .save(&self.index.root);
    }

    /// Kick off the background index build + filesystem watcher, and a
    /// poll loop that drains both on the UI thread. The window renders
    /// immediately from the path-only stub index.
    fn start_index_and_watcher(&mut self, cx: &mut Context<Self>) {
        let root = self.index.root.clone();
        let (tx, rx) = std::sync::mpsc::channel::<VaultIndex>();
        self.index_rx = Some(rx);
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
    fn poll_external(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        if let Some(rx) = &self.index_rx {
            if let Ok(built) = rx.try_recv() {
                self.index = built;
                self.index_rx = None;
                // Edits/saves that raced the build win over its snapshot.
                let dirty: Vec<(String, String)> = self
                    .editors
                    .iter()
                    .filter(|(_, e)| e.dirty)
                    .map(|((_, r), e)| (r.clone(), e.text.clone()))
                    .collect();
                for (rel, text) in dirty {
                    self.index.upsert_content(&rel, &text);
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
                // Plugin views/code blocks rendered against the stub
                // index need a refresh with real data.
                self.code_block_cache.borrow_mut().clear();
                if let Some((pid, vid)) = self.plugin_sidebar.clone() {
                    self.refresh_plugin_view(&pid, &vid);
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
        if self.hot_reload_check() {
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
        changed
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
            if self.is_open(rel) {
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
            if self.is_open(rel) {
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
        let external_count =
            report.created.len() + report.modified.len() + report.deleted.len();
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
        self.all_open_rels().iter().any(|r| r == rel)
            || self.editors.keys().any(|(_, r)| r == rel)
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
        fn walk(node: &mut Node, old: &str, new: &str) {
            match node {
                Node::Leaf(leaf) => {
                    for tab in leaf.tabs.iter_mut() {
                        if tab == old {
                            *tab = new.to_string();
                        }
                    }
                }
                Node::Split { a, b, .. } => {
                    walk(a, old, new);
                    walk(b, old, new);
                }
            }
        }
        walk(&mut self.layout, old, new);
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
        let content = self
            .editors
            .iter()
            .find(|((_, r), _)| r == rel)
            .map(|(_, e)| e.text.clone())
            .unwrap_or_default();
        match vaultfs::atomic_write(&self.index.root, rel, content.as_bytes()) {
            Ok(()) => {
                self.record_self_write(rel, &content);
                self.index.upsert_content(rel, &content);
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

    /// In-app rename: move the file, then rewrite every wikilink/md link
    /// in the vault that resolved to it (alias/anchor preserved).
    fn rename_note(&mut self, old_rel: &str, new_title: &str) {
        let new_title = new_title.trim().trim_end_matches(".md");
        if new_title.is_empty() || new_title.contains('/') || new_title.contains('\\') {
            self.status_msg = "名称无效".into();
            return;
        }
        let new_rel = match old_rel.rsplit_once('/') {
            Some((dir, _)) => format!("{dir}/{new_title}.md"),
            None => format!("{new_title}.md"),
        };
        if new_rel == old_rel {
            return;
        }
        if self.index.contains(&new_rel) {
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
        self.rename_open_refs(old_rel, &new_rel);
        self.deleted_open.remove(old_rel);
        // Rewrite inbound links across the vault.
        let mut rewritten = 0usize;
        let sources: Vec<(String, String)> = self
            .index
            .entries
            .values()
            .filter_map(|e| e.content.clone().map(|c| (e.rel_path.clone(), c)))
            .collect();
        for (rel, content) in sources {
            if let Some(new_content) =
                index::rewrite_links_for_rename(&self.index, &rel, &content, old_rel, &new_rel)
            {
                if self.rel_is_dirty(&rel) {
                    // Buffer wins; rewrite it and let autosave persist.
                    for ((_, r), e) in self.editors.iter_mut() {
                        if r == &rel {
                            e.text = new_content.clone();
                        }
                    }
                    self.index.upsert_content(&rel, &new_content);
                } else if vaultfs::atomic_write(
                    &self.index.root,
                    &rel,
                    new_content.as_bytes(),
                )
                .is_ok()
                {
                    self.record_self_write(&rel, &new_content);
                    self.index.upsert_content(&rel, &new_content);
                    self.refresh_editors(&rel, &new_content);
                }
                rewritten += 1;
            }
        }
        self.status_msg = format!(
            "已重命名为 {new_title}，更新 {rewritten} 篇笔记中的链接"
        );
    }

    /// Banner for external-change conflicts / deletions of open notes.
    fn render_conflict_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let rel = self.active_rel()?;
        let t = self.theme();
        let (message, actions): (String, Vec<(&'static str, bool)>) =
            if self.conflicts.contains_key(&rel) {
                (
                    format!("「{}」被外部修改，你有未保存的修改。", index::title_of(&rel)),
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
                    .cursor_pointer()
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
        self.active_rel()
            .and_then(|rel| self.index.note(&rel))
    }

    fn set_focus(&mut self, leaf_id: u64) {
        if self.focused_leaf != leaf_id {
            self.focused_leaf = leaf_id;
        }
    }

    /// Open a note in the focused leaf (file tree / quick switcher / links).
    fn open_note(&mut self, rel_path: &str) {
        if let Some(leaf) = self.layout.leaf_mut(self.focused_leaf) {
            leaf.open(rel_path);
        }
        // Linked tabs (关联标签页): leaves linked to the focused leaf
        // follow it to the same note.
        let focused = self.focused_leaf;
        let mut ids = Vec::new();
        self.layout.leaf_ids(&mut ids);
        for id in ids {
            if id != focused
                && self.layout.leaf(id).and_then(|l| l.linked) == Some(focused)
            {
                if let Some(leaf) = self.layout.leaf_mut(id) {
                    leaf.open(rel_path);
                }
            }
        }
        if self.settings.default_mode == DefaultMode::Editing {
            self.set_mode(self.focused_leaf, EditorMode::LivePreview);
        }
        self.persist_workspace();
    }

    fn close_tab(&mut self, leaf_id: u64, index: usize) {
        let mut emptied = false;
        if let Some(leaf) = self.layout.leaf_mut(leaf_id) {
            if index < leaf.tabs.len() && leaf.tabs.len() > 1 {
                leaf.tabs.remove(index);
                if leaf.active >= leaf.tabs.len() {
                    leaf.active = leaf.tabs.len() - 1;
                }
            } else if leaf.tabs.len() == 1 {
                emptied = true;
            }
        }
        if emptied {
            // Closing the last tab of a split closes the split (Obsidian
            // behaviour); the very last leaf keeps its tab.
            self.set_focus(leaf_id);
            self.close_focused_split();
            return;
        }
        self.persist_workspace();
    }

    fn split_focused(&mut self, dir: SplitDir, tab: Option<String>) {
        let tab = tab.or_else(|| self.active_rel());
        let mut next = self.next_id;
        if let Some(new_leaf) = self
            .layout
            .split_leaf(self.focused_leaf, dir, tab, &mut next)
        {
            self.next_id = next;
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
            CommandAction::OpenGraph => {
                if let Some(leaf) = self.layout.leaf_mut(self.focused_leaf) {
                    leaf.graph = true;
                }
                self.status_msg = "图谱视图（占位渲染）".into();
                self.persist_workspace();
            }
            CommandAction::NewNote => {
                let folder = self.settings.new_note_folder.trim().trim_matches('/');
                let prefix = if folder.is_empty() {
                    String::new()
                } else {
                    format!("{folder}/")
                };
                let mut n = 1;
                let mut rel = format!("{prefix}未命名.md");
                while self.index.entries.contains_key(&rel) {
                    n += 1;
                    rel = format!("{prefix}未命名 {n}.md");
                }
                let title = index::title_of(&rel);
                let content = format!("# {title}\n\n");
                match vaultfs::atomic_write(&self.index.root, &rel, content.as_bytes()) {
                    Ok(()) => {
                        self.record_self_write(&rel, &content);
                        self.index.upsert_content(&rel, &content);
                        self.open_note(&rel);
                        self.status_msg = format!("已新建 {rel}");
                    }
                    Err(err) => self.status_msg = err,
                }
            }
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
            CommandAction::ToggleLeftSidebar => { self.left_visible = !self.left_visible; self.persist_workspace(); }
            CommandAction::ToggleRightSidebar => { self.right_visible = !self.right_visible; self.persist_workspace(); }
            CommandAction::ToggleEditMode => self.toggle_edit(),
            CommandAction::OpenQuickSwitcher => {
                self.palette_open = true;
                self.palette_mode = PaletteMode::Notes;
                self.palette_query.clear();
                self.palette_index = 0;
            }
            CommandAction::SplitRight => self.split_focused(SplitDir::Vertical, None),
            CommandAction::SplitDown => self.split_focused(SplitDir::Horizontal, None),
            CommandAction::CloseSplit => self.close_focused_split(),
            CommandAction::OpenSettings => {
                self.settings_open = true;
                self.editing_field = None;
            }
            CommandAction::NewBase => self.new_base(),
            CommandAction::OpenAssets => {
                self.left_visible = true;
                self.left_view = LeftView::Assets;
            }
            CommandAction::ImportCsv => self.open_csv_import(cx),
            CommandAction::OpenAi => self.open_ai_sidebar(None),
            CommandAction::OpenReviewCenter => self.open_review_center(),
            CommandAction::OpenMcpSettings => {
                self.settings_open = true;
                self.settings_page = SettingsPage::Mcp;
            }
            CommandAction::GeneratePlugin => {
                self.open_generate(mcp_ui::GenerateKind::Plugin)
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
            CommandAction::PluginCommand { plugin_id, command_id } => {
                self.run_plugin_command(&plugin_id, &command_id, cx);
            }
            CommandAction::OpenPluginView { plugin_id, view_id } => {
                self.open_plugin_view(&plugin_id, &view_id);
            }
        }
        cx.notify();
    }

    fn mode_of(&self, leaf_id: u64) -> EditorMode {
        self.leaf_modes.get(&leaf_id).copied().unwrap_or(
            if self.settings.default_mode == DefaultMode::Editing {
                EditorMode::LivePreview
            } else {
                EditorMode::Reading
            },
        )
    }

    fn set_mode(&mut self, leaf_id: u64, mode: EditorMode) {
        if mode == EditorMode::Reading {
            self.save_leaf(leaf_id);
        }
        self.leaf_modes.insert(leaf_id, mode);
        if let Some(leaf) = self.layout.leaf_mut(leaf_id) {
            if mode != EditorMode::Reading {
                leaf.graph = false;
            }
        }
    }

    fn toggle_edit(&mut self) {
        let next = match self.mode_of(self.focused_leaf) {
            EditorMode::Reading => EditorMode::LivePreview,
            _ => EditorMode::Reading,
        };
        self.set_mode(self.focused_leaf, next);
    }

    fn ensure_editor(&mut self, leaf_id: u64, rel: &str) {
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
            self.editors
                .insert((leaf_id, rel.to_string()), EditorState::new(content));
        }
    }

    fn focused_editor(&mut self) -> Option<(&mut EditorState, String)> {
        let rel = self.active_rel()?;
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
        let Some(ed) = self.editors.get(&(leaf, rel.clone())) else { return };
        let text = ed.text.clone();
        let composing = ed.is_composing();
        for ((l, r), other) in self.editors.iter_mut() {
            if *r == rel && *l != leaf {
                other.text = text.clone();
                other.anchor = other.anchor.min(text.len());
                other.head = other.head.min(text.len());
                while other.anchor > 0 && !text.is_char_boundary(other.anchor) {
                    other.anchor -= 1;
                }
                while other.head > 0 && !text.is_char_boundary(other.head) {
                    other.head -= 1;
                }
            }
        }
        self.blink_on = true;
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
        // A pending external-change conflict (or external deletion)
        // blocks autosave: the banner choice decides what lands on
        // disk, never a silent overwrite/recreate.
        if self.conflicts.contains_key(rel) || self.deleted_open.contains(rel) {
            return;
        }
        let Some(text) = self
            .editors
            .iter()
            .find(|((_, r), e)| r == rel && e.dirty)
            .map(|(_, e)| e.text.clone())
        else {
            return;
        };
        match vaultfs::atomic_write(&self.index.root, rel, text.as_bytes()) {
            Ok(()) => {
                self.record_self_write(rel, &text);
                self.index.upsert_content(rel, &text);
                self.deleted_open.remove(rel);
                for ((_, r), e) in self.editors.iter_mut() {
                    if r == rel {
                        e.dirty = false;
                    }
                }
                self.status_msg = format!("已保存 {rel}");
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
        for line in &layout.lines {
            if offset >= line.src_start && offset <= line.src_end {
                let rel = offset - line.src_start;
                let display = line
                    .map
                    .iter()
                    .position(|&s| s >= rel)
                    .unwrap_or_else(|| line.wrapped.text.len());
                let pos = line
                    .wrapped
                    .position_for_index(display, px(line.lh))?;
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
        let mut chosen = layout.lines.last()?;
        for line in &layout.lines {
            let h = line.rows as f32 * line.lh;
            if local_y < line.y + h {
                chosen = line;
                break;
            }
        }
        let within_y = (local_y - chosen.y).max(0.);
        let idx = match chosen.wrapped.closest_index_for_position(
            point(px(local_x.max(0.)), px(within_y)),
            px(chosen.lh),
        ) {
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
        let Some((ed, _)) = self.focused_editor() else { return };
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
                daily: self.settings.core_daily_enabled,
            },
            &manifests,
        );
    }

    fn settings_type(&mut self, ch: &str) {
        match self.editing_field {
            Some(TextField::NewNoteFolder) => self.settings.new_note_folder.push_str(ch),
            Some(TextField::AttachmentFolder) => {
                self.settings.attachment_folder.push_str(ch)
            }
            Some(TextField::HotkeySearch) => self.hotkey_query.push_str(ch),
            Some(TextField::AiBaseUrl) => { self.ai.config.base_url.push_str(ch); self.ai_save_config(); }
            Some(TextField::AiModel) => { self.ai.config.model.push_str(ch); self.ai_save_config(); }
            Some(TextField::AiApiKey) => { self.ai.config.api_key.push_str(ch); self.ai_save_config(); }
            Some(TextField::AiEmbedding) => { self.ai.config.embedding_model.push_str(ch); self.ai_save_config(); }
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
            Some(TextField::ThemeImportPath) => {
                self.market.theme_import_path.push_str(ch)
            }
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
            Some(TextField::AiBaseUrl) => { self.ai.config.base_url.pop(); self.ai_save_config(); }
            Some(TextField::AiModel) => { self.ai.config.model.pop(); self.ai_save_config(); }
            Some(TextField::AiApiKey) => { self.ai.config.api_key.pop(); self.ai_save_config(); }
            Some(TextField::AiEmbedding) => { self.ai.config.embedding_model.pop(); self.ai_save_config(); }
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
            Some(TextField::McpClientName) => { self.mcp.draft_name.pop(); }
            Some(TextField::McpClientCommand) => { self.mcp.draft_command.pop(); }
            Some(TextField::McpClientArgs) => { self.mcp.draft_args.pop(); }
            Some(TextField::McpClientUrl) => { self.mcp.draft_url.pop(); }
            Some(TextField::McpClientToken) => { self.mcp.draft_token.pop(); }
            Some(TextField::MarketSearch) => { self.market.query.pop(); }
            Some(TextField::RegistryUrl) => {
                self.settings.market_registry_url.pop();
                self.persist_settings();
            }
            Some(TextField::ThemeImportPath) => {
                self.market.theme_import_path.pop();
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
                self.left_width = settings::clamp_sidebar(start_w + (x - start_x));
            }
            Drag::RightSidebar { start_x, start_w } => {
                self.right_width = settings::clamp_sidebar(start_w - (x - start_x));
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
                _ => self.persist_workspace(),
            }
            cx.notify();
        }
    }


    // ---------- context menus (tab / file tree / editor) ----------

    fn open_menu(&mut self, x: f32, y: f32, items: Vec<menu::MenuItem>, actions: HashMap<String, MenuAction>) {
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
        let Some(leaf) = self.layout.leaf(leaf_id).cloned() else { return };
        let Some(rel) = leaf.tabs.get(idx).cloned() else { return };
        let is_plugin = parse_plugin_tab(&rel).is_some();
        let pinned = leaf.is_pinned(&rel);
        let linked = leaf.linked.is_some();
        let mode = self.mode_of(leaf_id);
        let bookmarked = self.bookmarks.iter().any(|b| b == &rel);
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        let mut reg = |id: &str, action: MenuAction| {
            a.insert(id.to_string(), action);
        };
        reg("close", MenuAction::TabClose { leaf: leaf_id, idx });
        reg("close-others", MenuAction::TabCloseOthers { leaf: leaf_id, idx });
        reg("close-right", MenuAction::TabCloseRight { leaf: leaf_id, idx });
        reg("close-all", MenuAction::TabCloseAll { leaf: leaf_id });
        reg("pin", MenuAction::TabPin { leaf: leaf_id, idx });
        reg("link", MenuAction::TabLink { leaf: leaf_id });
        reg("reading", MenuAction::TabMode { leaf: leaf_id, mode: EditorMode::Reading });
        reg("source", MenuAction::TabMode { leaf: leaf_id, mode: EditorMode::Source });
        reg("find", MenuAction::TabFind { leaf: leaf_id });
        reg("split-right", MenuAction::TabSplit { leaf: leaf_id, idx, dir: SplitDir::Vertical });
        reg("split-down", MenuAction::TabSplit { leaf: leaf_id, idx, dir: SplitDir::Horizontal });
        reg("rename", MenuAction::TabRename { leaf: leaf_id, idx });
        reg("bookmark", MenuAction::TabBookmark { idx_rel: rel.clone() });
        reg("merge", MenuAction::TabMerge { source: rel.clone() });
        reg("add-property", MenuAction::TabAddProperty { leaf: leaf_id, idx });
        reg("copy-rel", MenuAction::CopyPath { rel: rel.clone(), kind: CopyKind::Relative });
        reg("copy-abs", MenuAction::CopyPath { rel: rel.clone(), kind: CopyKind::Absolute });
        reg("copy-wiki", MenuAction::CopyPath { rel: rel.clone(), kind: CopyKind::Wikilink });
        reg("reveal-tree", MenuAction::RevealInTree { rel: rel.clone() });
        reg("open-outline", MenuAction::OpenRightView { view: RightView::Outline });
        reg("open-links", MenuAction::OpenRightView { view: RightView::Links });
        reg("open-tags", MenuAction::OpenRightView { view: RightView::Tags });
        reg("open-default", MenuAction::OpenDefault { rel: rel.clone() });
        reg("reveal-os", MenuAction::RevealOs { rel: rel.clone() });
        reg("delete", MenuAction::DeleteNote { rel: rel.clone() });
        use menu::MenuItem as M;
        let note_only = |item: M| if is_plugin { item.disabled() } else { item };
        let items = vec![
            M::new("close", "关闭").shortcut("⌘W"),
            M::new("close-others", "关闭其他标签页"),
            M::new("close-right", "关闭右侧所有标签页"),
            M::new("close-all", "全部关闭"),
            M::new("pin", if pinned { "取消锁定" } else { "锁定" }).sep().checked(pinned),
            note_only(M::new("link", if linked { "取消关联标签页" } else { "关联标签页…" })).checked(linked),
            note_only(M::new("reading", "阅读")).checked(mode == EditorMode::Reading),
            note_only(M::new("source", "源码")).checked(mode == EditorMode::Source),
            note_only(M::new("find", "在笔记中查找")).shortcut("⌘F"),
            M::new("move-window", "移动至新窗口").sep().disabled(),
            M::new("split-right", "左右分屏"),
            M::new("split-down", "上下分屏"),
            note_only(M::new("rename", "重命名")).sep(),
            note_only(M::new("bookmark", if bookmarked { "取消收藏" } else { "收藏" })).checked(bookmarked),
            note_only(M::new("merge", "将该文件合并到…")),
            note_only(M::new("add-property", "增加笔记属性")),
            M::new("export-pdf", "导出为 PDF").disabled(),
            M::new("history", "打开版本历史").sep().disabled(),
            M::new("copy-path", "复制路径").submenu(vec![
                M::new("copy-rel", "相对路径"),
                M::new("copy-abs", "绝对路径"),
                M::new("copy-wiki", "Wikilink"),
            ]),
            note_only(M::new("reveal-tree", "在文件列表中显示当前文件")),
            M::new("open-views", "打开当前笔记的…").submenu(vec![
                M::new("open-outline", "大纲"),
                M::new("open-links", "链接（反链/出链）"),
                M::new("open-tags", "标签"),
            ]),
            note_only(M::new("open-default", "使用默认应用打开")).sep(),
            note_only(M::new("reveal-os", reveal_os_label())),
            note_only(M::new("delete", "删除文件")).sep().danger(),
        ];
        self.open_menu(x, y, items, a);
    }

    fn file_context_menu(&mut self, rel: String, is_dir: bool, x: f32, y: f32) {
        let mut a: HashMap<String, MenuAction> = HashMap::new();
        use menu::MenuItem as M;
        let items = if is_dir {
            a.insert("new-note".into(), MenuAction::FolderNewNote { dir: rel.clone() });
            a.insert("new-folder".into(), MenuAction::FolderNewFolder { dir: rel.clone() });
            a.insert("copy-rel".into(), MenuAction::CopyPath { rel: rel.clone(), kind: CopyKind::Relative });
            a.insert("copy-abs".into(), MenuAction::CopyPath { rel: rel.clone(), kind: CopyKind::Absolute });
            a.insert("reveal-os".into(), MenuAction::RevealOs { rel: rel.clone() });
            vec![
                M::new("new-note", "新建笔记"),
                M::new("new-folder", "新建文件夹"),
                M::new("copy-path", "复制路径").sep().submenu(vec![
                    M::new("copy-rel", "相对路径"),
                    M::new("copy-abs", "绝对路径"),
                ]),
                M::new("reveal-os", reveal_os_label()),
            ]
        } else {
            a.insert("open".into(), MenuAction::FileOpen { rel: rel.clone() });
            a.insert("open-new".into(), MenuAction::FileOpenNewTab { rel: rel.clone() });
            a.insert("split-right".into(), MenuAction::FileSplit { rel: rel.clone(), dir: SplitDir::Vertical });
            a.insert("split-down".into(), MenuAction::FileSplit { rel: rel.clone(), dir: SplitDir::Horizontal });
            a.insert("rename".into(), MenuAction::FileRename { rel: rel.clone() });
            a.insert("copy-rel".into(), MenuAction::CopyPath { rel: rel.clone(), kind: CopyKind::Relative });
            a.insert("copy-abs".into(), MenuAction::CopyPath { rel: rel.clone(), kind: CopyKind::Absolute });
            a.insert("copy-wiki".into(), MenuAction::CopyPath { rel: rel.clone(), kind: CopyKind::Wikilink });
            a.insert("delete".into(), MenuAction::DeleteNote { rel: rel.clone() });
            vec![
                M::new("open", "打开"),
                M::new("open-new", "在新标签页打开"),
                M::new("split-right", "左右分屏打开").sep(),
                M::new("split-down", "上下分屏打开"),
                M::new("rename", "重命名").sep(),
                M::new("copy-path", "复制路径").submenu(vec![
                    M::new("copy-rel", "相对路径"),
                    M::new("copy-abs", "绝对路径"),
                    M::new("copy-wiki", "Wikilink"),
                ]),
                M::new("delete", "删除").sep().danger(),
            ]
        };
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
            ("ai-rewrite", MenuAction::AiInline { action: "rewrite".into() }),
            ("ai-continue", MenuAction::AiInline { action: "continue".into() }),
            ("ai-summarize", MenuAction::AiInline { action: "summarize".into() }),
            ("ai-translate", MenuAction::AiInline { action: "translate".into() }),
        ] {
            a.insert(id.to_string(), action);
        }
        let items = vec![
            M::new("cut", "剪切").shortcut("⌘X"),
            M::new("copy", "复制").shortcut("⌘C"),
            M::new("paste", "粘贴").shortcut("⌘V"),
            M::new("select-all", "全选").sep().shortcut("⌘A"),
            M::new("bold", "粗体").sep().shortcut("⌘B"),
            M::new("italic", "斜体").shortcut("⌘I"),
            M::new("insert-link", "插入链接"),
            M::new("ai", "AI").sep().submenu(vec![
                M::new("ai-rewrite", "AI 改写"),
                M::new("ai-continue", "AI 续写"),
                M::new("ai-summarize", "AI 总结"),
                M::new("ai-translate", "AI 翻译"),
            ]),
        ];
        self.open_menu(x, y, items, a);
    }

    fn save_bookmarks(&self) {
        if let Ok(json) = serde_json::to_string_pretty(&self.bookmarks) {
            let _ = vaultfs::atomic_write(&self.index.root, ".obnote/bookmarks.json", json.as_bytes());
        }
    }

    fn after_tabs_changed(&mut self, leaf_id: u64) {
        // Leaf emptied by a bulk close: collapse the split if possible.
        let empty = self.layout.leaf(leaf_id).map(|l| l.tabs.is_empty()).unwrap_or(false);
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
        let Some(leaf) = self.layout.leaf(leaf_id).cloned() else { return };
        let Some(rel) = leaf.tabs.get(idx).cloned() else { return };
        if leaf.tabs.len() <= 1 {
            self.set_focus(leaf_id);
            self.split_focused(dir, Some(rel));
            return;
        }
        let mut next = self.next_id;
        let Some(new_leaf) = self.layout.split_leaf(leaf_id, dir, Some(rel.clone()), &mut next) else {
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
            self.editors.insert((new_leaf, rel), ed);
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
                self.deleted_open.remove(rel);
                self.conflicts.remove(rel);
                self.status_msg = format!("已移入 .trash：{rel}");
                self.persist_workspace();
            }
            Err(err) => self.status_msg = err,
        }
    }

    fn merge_notes(&mut self, source: &str, target: &str) {
        if source == target {
            return;
        }
        self.save_rel(source);
        self.save_rel(target);
        let src_text = self.index.note(source).and_then(|e| e.content.clone()).unwrap_or_default();
        let tgt_text = self.index.note(target).and_then(|e| e.content.clone()).unwrap_or_default();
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
        let Some(rel) = self.layout.leaf(leaf_id).and_then(|l| l.tabs.get(idx).cloned()) else {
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
        if let Some(ed) = self.editors.get_mut(&(leaf_id, rel.clone())) {
            let text = ed.text.clone();
            let (new_text, caret) = insert_property(&text);
            ed.text = new_text;
            ed.anchor = caret;
            ed.head = caret;
            ed.dirty = true;
        }
        self.status_msg = "已增加属性，输入属性名与值".into();
    }

    fn run_menu_action(&mut self, action: MenuAction, cx: &mut Context<Self>) {
        match action {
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
            MenuAction::TabLink { leaf } => {
                let mut ids = Vec::new();
                self.layout.leaf_ids(&mut ids);
                if let Some(l) = self.layout.leaf_mut(leaf) {
                    if l.linked.take().is_some() {
                        self.status_msg = "已取消关联标签页".into();
                    } else if let Some(other) = ids.iter().find(|id| **id != leaf) {
                        l.linked = Some(*other);
                        self.status_msg = "已关联标签页：在另一分屏打开的笔记会同步到此分屏".into();
                    } else {
                        self.status_msg = "只有一个分屏，先左右分屏再关联".into();
                    }
                }
                self.persist_workspace();
            }
            MenuAction::TabMode { leaf, mode } => {
                self.set_focus(leaf);
                self.set_mode(leaf, mode);
            }
            MenuAction::TabFind { leaf } => {
                self.set_focus(leaf);
                if self.mode_of(leaf) == EditorMode::Reading {
                    self.set_mode(leaf, EditorMode::LivePreview);
                }
                self.find = Some(FindState { leaf, query: String::new(), current: 0 });
            }
            MenuAction::TabSplit { leaf, idx, dir } => self.split_tab(leaf, idx, dir),
            MenuAction::TabRename { leaf, idx } => {
                if let Some(rel) = self.layout.leaf(leaf).and_then(|l| l.tabs.get(idx).cloned()) {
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
                self.left_visible = true;
                self.left_view = LeftView::Files;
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
                self.open_note(&rel);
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
                let _ = open_with_system(&path, false);
                self.status_msg = format!("已用默认应用打开 {rel}");
            }
            MenuAction::RevealOs { rel } => {
                let path = self.index.root.join(&rel);
                let _ = open_with_system(&path, true);
            }
            MenuAction::DeleteNote { rel } => {
                self.confirm = Some(ConfirmState {
                    title: "删除文件？".into(),
                    body: format!("「{}」将移入 Vault 的 .trash 文件夹，可手动恢复。", index::title_of(&rel)),
                    confirm_label: "移入 .trash".into(),
                    action: ConfirmAction::DeleteNote(rel),
                });
            }
            MenuAction::FileOpen { rel } => self.open_note(&rel),
            MenuAction::FileOpenNewTab { rel } => {
                // Force a fresh tab even if already open elsewhere.
                let leaf_id = self.focused_leaf;
                if let Some(l) = self.layout.leaf_mut(leaf_id) {
                    if let Some(pos) = l.tabs.iter().position(|t| t == &rel) {
                        l.active = pos;
                    } else {
                        l.tabs.push(rel);
                        l.active = l.tabs.len() - 1;
                    }
                    l.graph = false;
                }
                self.persist_workspace();
            }
            MenuAction::FileSplit { rel, dir } => {
                self.split_focused(dir, Some(rel));
            }
            MenuAction::FileRename { rel } => {
                self.rename_target = Some(rel.clone());
                self.palette_mode = PaletteMode::Rename;
                self.palette_query = index::title_of(&rel);
                self.palette_index = 0;
                self.palette_open = true;
            }
            MenuAction::FolderNewNote { dir } => {
                let mut n = 1;
                let mut rel = format!("{dir}/未命名.md");
                while self.index.entries.contains_key(&rel) {
                    n += 1;
                    rel = format!("{dir}/未命名 {n}.md");
                }
                let content = format!("# {}\n\n", index::title_of(&rel));
                match vaultfs::atomic_write(&self.index.root, &rel, content.as_bytes()) {
                    Ok(()) => {
                        self.record_self_write(&rel, &content);
                        self.index.upsert_content(&rel, &content);
                        self.open_note(&rel);
                    }
                    Err(err) => self.status_msg = err,
                }
            }
            MenuAction::FolderNewFolder { dir } => {
                let mut n = 1;
                let mut rel = format!("{dir}/未命名文件夹");
                while self.index.root.join(&rel).exists() {
                    n += 1;
                    rel = format!("{dir}/未命名文件夹 {n}");
                }
                match vaultfs::create_dir(&self.index.root, &rel) {
                    Ok(()) => {
                        self.index.add_dir(&rel);
                        self.status_msg = format!("已新建文件夹 {rel}");
                    }
                    Err(err) => self.status_msg = err,
                }
            }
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
            MenuAction::PropDelete { rel, key } => {
                match self.delete_property(&rel, &key) {
                    Ok(()) => self.status_msg = format!("已删除属性 {key}"),
                    Err(e) => self.status_msg = e,
                }
            }
        }
        cx.notify();
    }

    fn run_confirm(&mut self, cx: &mut Context<Self>) {
        if let Some(confirm) = self.confirm.take() {
            match confirm.action {
                ConfirmAction::DeleteNote(rel) => self.delete_note(&rel),
                ConfirmAction::DeleteAsset(rel) => self.delete_asset(&rel),
                ConfirmAction::Merge { source, target } => self.merge_notes(&source, &target),
            }
        }
        cx.notify();
    }

    /// Jump to find match `dir` (+1/-1) in the find leaf's editor.
    fn find_jump(&mut self, dir: i32) {
        let Some(find) = &self.find else { return };
        let (leaf, query, current) = (find.leaf, find.query.clone(), find.current);
        let Some(rel) = self.layout.leaf(leaf).and_then(|l| l.active_tab().map(|s| s.to_string())) else {
            return;
        };
        self.ensure_editor(leaf, &rel);
        let matches = self
            .editors
            .get(&(leaf, rel.clone()))
            .map(|ed| find_matches(&ed.text, &query))
            .unwrap_or_default();
        if matches.is_empty() {
            return;
        }
        let next = (current as i32 + dir).rem_euclid(matches.len() as i32) as usize;
        if let Some(find) = &mut self.find {
            find.current = next;
        }
        let range = matches[next].clone();
        if let Some(ed) = self.editors.get_mut(&(leaf, rel)) {
            ed.anchor = range.start;
            ed.head = range.end;
        }
        self.blink_on = true;
    }


    fn menu_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(menu) = &mut self.context_menu else { return };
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
                    if menu.items.get(sel).map(|i| !i.submenu.is_empty()).unwrap_or(false) {
                        menu.submenu = Some(sel);
                        menu.sub_selected = menu::move_selection(
                            &menu.items[sel].submenu,
                            None,
                            1,
                        );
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
                        if menu.items.get(sel).map(|i| !i.submenu.is_empty()).unwrap_or(false) {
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
                let n = self.layout.leaf(*leaf_id).map(|l| l.tabs.len()).unwrap_or(0);
                let rel_x = x - bx - 6.;
                let insert = ((rel_x / (tab_w + 2.)).round() as i32)
                    .clamp(0, n as i32) as usize;
                return Some(TabDrop::Reorder { leaf: *leaf_id, insert });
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
                    return Some(TabDrop::Split { leaf: *leaf_id, dir, before });
                }
                // Centre of a leaf: move the tab into it (append).
                let n = self.layout.leaf(*leaf_id).map(|l| l.tabs.len()).unwrap_or(0);
                return Some(TabDrop::Reorder { leaf: *leaf_id, insert: n });
            }
        }
        None
    }

    fn on_tab_drag_move(&mut self, x: f32, y: f32) -> bool {
        let Some(drag) = &mut self.tab_drag else { return false };
        drag.x = x;
        drag.y = y;
        if !drag.active
            && ((x - drag.start_x).abs() > 5. || (y - drag.start_y).abs() > 5.)
        {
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
        let Some(drag) = self.tab_drag.take() else { return };
        if !drag.active {
            return;
        }
        self.suppress_tab_click = true;
        let Some(target) = drag.target else {
            cx.notify();
            return;
        };
        match target {
            TabDrop::Reorder { leaf: target_leaf, insert } => {
                if target_leaf == drag.leaf {
                    let to = if insert > drag.idx { insert - 1 } else { insert };
                    if let Some(l) = self.layout.leaf_mut(drag.leaf) {
                        l.move_tab(drag.idx, to.min(l.tabs.len().saturating_sub(1)));
                    }
                } else {
                    // Move across leaves.
                    if let Some(l) = self.layout.leaf_mut(drag.leaf) {
                        l.tabs.retain(|t| t != &drag.rel);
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
                        l.active = l.tabs.iter().position(|t| t == &drag.rel).unwrap_or(0);
                        l.graph = false;
                    }
                    self.focused_leaf = target_leaf;
                    self.after_tabs_changed(drag.leaf);
                }
            }
            TabDrop::Split { leaf: target_leaf, dir, before } => {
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
                    self.focused_leaf = new_leaf;
                }
            }
        }
        self.persist_workspace();
        cx.notify();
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
        let rel = self.layout.leaf(leaf_id).and_then(|l| l.active_tab().map(|s| s.to_string()))?;
        let text = self
            .editors
            .get(&(leaf_id, rel.clone()))
            .map(|e| e.text.clone())
            .or_else(|| self.index.note(&rel).and_then(|e| e.content.clone()))
            .unwrap_or_default();
        let total = find_matches(&text, &find.query).len();
        let label = if find.query.is_empty() {
            String::new()
        } else if total == 0 {
            "无结果".to_string()
        } else {
            format!("{} / {}", find.current + 1, total)
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(12.))
                .py(px(6.))
                .flex_none()
                .bg(c(t.bg_secondary))
                .border_b_1()
                .border_color(c(t.border))
                .child(icon("search", 14., c(t.text_faint)))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(6.))
                        .bg(c(t.bg_primary))
                        .border_1()
                        .border_color(c(t.accent))
                        .text_size(px(13.))
                        .text_color(c(if find.query.is_empty() { t.text_faint } else { t.text }))
                        .child(if find.query.is_empty() {
                            "在笔记中查找…".to_string()
                        } else {
                            find.query.clone()
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(px(12.))
                        .text_color(c(t.text_muted))
                        .child(label),
                )
                .child(
                    icon_button(&t, "find-prev", "chevron-up", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.find_jump(-1);
                            cx.notify();
                        },
                    )),
                )
                .child(
                    icon_button(&t, "find-next", "chevron-down", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.find_jump(1);
                            cx.notify();
                        },
                    )),
                )
                .child(
                    icon_button(&t, "find-close", "x", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.find = None;
                            cx.notify();
                        },
                    )),
                )
                .into_any_element(),
        )
    }

    fn palette_items(&self) -> Vec<(String, String, PalettePick)> {
        let q = self.palette_query.to_lowercase();
        match self.palette_mode {
            PaletteMode::Commands => self
                .registry
                .commands
                .iter()
                .filter(|c| q.is_empty() || c.title.to_lowercase().contains(&q))
                .map(|c| {
                    (
                        c.title.clone(),
                        c.hint.clone(),
                        PalettePick::Action(c.action.clone()),
                    )
                })
                .collect(),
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
                        PalettePick::MergeTarget(n.rel_path.clone()),
                    )
                })
                .collect(),
            PaletteMode::Notes => self
                .index
                .entries
                .values()
                .filter(|n| q.is_empty() || n.title.to_lowercase().contains(&q))
                .map(|n| {
                    (
                        n.title.clone(),
                        n.rel_path.clone(),
                        PalettePick::Note(n.rel_path.clone()),
                    )
                })
                .collect(),
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let secondary = ks.modifiers.control || ks.modifiers.platform;
        if secondary && ks.key == "p" {
            self.palette_open = !self.palette_open;
            self.palette_mode = PaletteMode::Commands;
            self.palette_query.clear();
            self.palette_index = 0;
            cx.notify();
            return;
        }
        if secondary && ks.key == "\\" {
            self.left_visible = !self.left_visible;
            cx.notify();
            return;
        }
        if secondary && ks.key == "o" {
            self.run_action(CommandAction::OpenQuickSwitcher, cx);
            return;
        }
        if secondary && ks.modifiers.shift && ks.key == "a" {
            self.open_ai_sidebar(None);
            cx.notify();
            return;
        }
        if secondary && ks.key == "," {
            self.settings_open = !self.settings_open;
            self.editing_field = None;
            cx.notify();
            return;
        }
        if secondary && ks.modifiers.alt {
            match ks.key.as_str() {
                "\\" => {
                    self.split_focused(SplitDir::Vertical, None);
                    cx.notify();
                    return;
                }
                "-" => {
                    self.split_focused(SplitDir::Horizontal, None);
                    cx.notify();
                    return;
                }
                "w" => {
                    self.close_focused_split();
                    cx.notify();
                    return;
                }
                _ => {}
            }
        }
        if self.context_menu.is_some() {
            self.menu_key(ks.key.as_str(), cx);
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
                "escape" => self.ai.input_focused = false,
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
        if secondary && ks.key == "f" {
            let leaf = self.focused_leaf;
            self.run_menu_action(MenuAction::TabFind { leaf }, cx);
            return;
        }
        if !self.palette_open && !self.settings_open && self.data_key(ks, cx) {
            return;
        }
        if self.find.is_some() && !self.palette_open && !self.settings_open {
            match ks.key.as_str() {
                "escape" => self.find = None,
                "enter" => self.find_jump(if ks.modifiers.shift { -1 } else { 1 }),
                "backspace" => {
                    if let Some(find) = &mut self.find {
                        find.query.pop();
                        find.current = 0;
                    }
                }
                _ => {
                    if let Some(ch) = &ks.key_char {
                        if !secondary {
                            if let Some(find) = &mut self.find {
                                find.query.push_str(ch);
                                find.current = 0;
                            }
                            self.find_jump(0);
                        }
                    }
                }
            }
            cx.notify();
            return;
        }
        if self.plugin_input.focused_event.is_some()
            && !self.palette_open
            && self.approval_pending.is_none()
        {
            match ks.key.as_str() {
                "escape" => {
                    self.plugin_input.focused_event = None;
                    self.plugin_input_target = None;
                }
                "backspace" => {
                    self.plugin_input.buffer.pop();
                }
                "enter" => {
                    if let (Some(event), Some((pid, vid))) = (
                        self.plugin_input.focused_event.take(),
                        self.plugin_input_target.take(),
                    ) {
                        let value = std::mem::take(&mut self.plugin_input.buffer);
                        self.plugin_event(
                            &pid,
                            &vid,
                            &event,
                            serde_json::json!({"value": value}),
                            cx,
                        );
                    }
                }
                _ => {
                    if let Some(ch) = &ks.key_char {
                        if !secondary {
                            self.plugin_input.buffer.push_str(ch);
                        }
                    }
                }
            }
            cx.notify();
            return;
        }
        if self.approval_pending.is_some() && ks.key == "escape" {
            self.approval_pending = None;
            cx.notify();
            return;
        }
        if self.settings_open {
            match ks.key.as_str() {
                "escape" => {
                    if self.editing_field.take().is_none() {
                        self.settings_open = false;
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
                "escape" => self.palette_open = false,
                "down" => {
                    let len = self.palette_items().len();
                    if len > 0 {
                        self.palette_index = (self.palette_index + 1) % len;
                    }
                }
                "up" => {
                    let len = self.palette_items().len();
                    if len > 0 {
                        self.palette_index = (self.palette_index + len - 1) % len;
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
                    if let Some((_, _, pick)) = items.get(self.palette_index).cloned() {
                        self.palette_open = false;
                        match pick {
                            PalettePick::Action(a) => self.run_action(a, cx),
                            PalettePick::Note(rel) => self.open_note(&rel),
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
                }
                _ => {
                    if let Some(ch) = &ks.key_char {
                        if !secondary {
                            self.palette_query.push_str(ch);
                            self.palette_index = 0;
                        }
                    }
                }
            }
            cx.notify();
            return;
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
            let shift = ks.modifiers.shift;
            let alt = ks.modifiers.alt;
            let mut edited = false;
            let mut moved = false;
            match ks.key.as_str() {
                "escape" => {
                    self.set_mode(self.focused_leaf, EditorMode::Reading);
                }
                "s" if secondary => {
                    self.save_all_dirty();
                    self.status_msg = "已保存".into();
                }
                "z" if secondary && shift => {
                    if let Some((ed, _)) = self.focused_editor() { ed.redo(); }
                    edited = true;
                }
                "z" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() { ed.undo(); }
                    edited = true;
                }
                "y" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() { ed.redo(); }
                    edited = true;
                }
                "a" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() { ed.select_all(); }
                    moved = true;
                }
                "b" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() { ed.wrap_selection("**"); }
                    edited = true;
                }
                "i" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() { ed.wrap_selection("*"); }
                    edited = true;
                }
                "c" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        let text = ed.selected_text().to_string();
                        if !text.is_empty() {
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                        }
                    }
                }
                "x" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() {
                        let text = ed.selected_text().to_string();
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
                    if let Some((ed, _)) = self.focused_editor() { ed.move_word_left(shift); }
                    moved = true;
                }
                "right" if secondary || alt => {
                    if let Some((ed, _)) = self.focused_editor() { ed.move_word_right(shift); }
                    moved = true;
                }
                "left" => {
                    if let Some((ed, _)) = self.focused_editor() { ed.move_left(shift); }
                    moved = true;
                }
                "right" => {
                    if let Some((ed, _)) = self.focused_editor() { ed.move_right(shift); }
                    moved = true;
                }
                "up" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() { ed.move_doc_start(shift); }
                    moved = true;
                }
                "down" if secondary => {
                    if let Some((ed, _)) = self.focused_editor() { ed.move_doc_end(shift); }
                    moved = true;
                }
                "up" => { self.move_visual(-1, shift); moved = true; }
                "down" => { self.move_visual(1, shift); moved = true; }
                "pageup" => { self.move_visual(-20, shift); moved = true; }
                "pagedown" => { self.move_visual(20, shift); moved = true; }
                "home" => {
                    if let Some((ed, _)) = self.focused_editor() { ed.move_line_start(shift); }
                    moved = true;
                }
                "end" => {
                    if let Some((ed, _)) = self.focused_editor() { ed.move_line_end(shift); }
                    moved = true;
                }
                "backspace" if secondary || alt => {
                    if let Some((ed, _)) = self.focused_editor() {
                        let head = ed.head;
                        let target = editor::word_left(&ed.text.clone(), head);
                        ed.anchor = target;
                        ed.insert_text("");
                    }
                    edited = true;
                }
                "backspace" => {
                    if let Some((ed, _)) = self.focused_editor() { ed.backspace(); }
                    edited = true;
                }
                "delete" => {
                    if let Some((ed, _)) = self.focused_editor() { ed.delete_forward(); }
                    edited = true;
                }
                "enter" => {
                    if let Some((ed, _)) = self.focused_editor() { ed.insert_newline(); }
                    edited = true;
                }
                "tab" if shift => {
                    if let Some((ed, _)) = self.focused_editor() { ed.outdent(); }
                    edited = true;
                }
                "tab" => {
                    if let Some((ed, _)) = self.focused_editor() { ed.indent(); }
                    edited = true;
                }
                _ => {}
            }
            if !matches!(ks.key.as_str(), "up" | "down" | "pageup" | "pagedown") {
                self.goal_x = None;
            }
            if edited {
                self.after_edit(cx);
            } else {
                if moved {
                    self.blink_on = true;
                }
                cx.notify();
            }
            return;
        }
        if self.left_view == LeftView::Search && self.left_visible {
            if ks.key == "backspace" {
                self.search_query.pop();
            } else if let Some(ch) = &ks.key_char {
                if !secondary {
                    self.search_query.push_str(ch);
                }
            }
            cx.notify();
        }
    }
}

#[derive(Clone)]
enum PalettePick {
    Action(CommandAction),
    Note(String),
    MergeTarget(String),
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

fn icon_button(t: &Theme, id: impl Into<SharedString>, name: &str, active: bool) -> Stateful<Div> {
    div()
        .id(id.into())
        .size(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor_pointer()
        .when(active, |d| d.bg(c(t.bg_active)))
        .hover(|s| s.bg(c(t.bg_hover)))
        .child(icon(name, 18., c(if active { t.text } else { t.text_muted })))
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

        let core_items: [(&str, &str, CommandAction); 2] = [
            ("ribbon-switcher", "search", CommandAction::OpenQuickSwitcher),
            ("ribbon-palette", "command", CommandAction::OpenQuickSwitcher),
        ];
        for (id, name, action) in core_items {
            let is_palette = id == "ribbon-palette";
            ribbon = ribbon.child(
                icon_button(&self.theme(), id, name, self.graph_open() && name == "graph").on_click(
                    cx.listener(move |this, _, _, cx| {
                        if is_palette {
                            this.palette_open = true;
                            this.palette_mode = PaletteMode::Commands;
                            this.palette_query.clear();
                            this.palette_index = 0;
                            cx.notify();
                        } else {
                            this.run_action(action.clone(), cx);
                        }
                    }),
                ),
            );
        }
        for item in self.registry.ribbon.clone() {
            let action = item.action.clone();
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
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.run_action(action.clone(), cx)
                })),
            );
        }

        // Sidebar toggles live in the topbar (Obsidian placement), not here.
        ribbon
            .child(div().flex_1())
            .child(
                icon_button(&self.theme(), "ribbon-settings", "settings", self.settings_open)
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
        for node in nodes {
            let indent = 8. + depth as f32 * 16.;
            if node.is_dir {
                let collapsed = self.collapsed_dirs.contains(&node.rel_path);
                let rel = node.rel_path.clone();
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
                        .cursor_pointer()
                        .hover(|s| s.bg(c(self.theme().bg_hover)))
                        .child(icon(
                            if collapsed {
                                "chevron-right"
                            } else {
                                "chevron-down"
                            },
                            14.,
                            c(self.theme().text_faint),
                        ))
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(c(self.theme().text_muted))
                                .font_weight(FontWeight::MEDIUM)
                                .child(node.name.clone()),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener({
                                let rel = rel.clone();
                                move |this, event: &MouseDownEvent, _, cx| {
                                    this.file_context_menu(
                                        rel.clone(),
                                        true,
                                        f32::from(event.position.x),
                                        f32::from(event.position.y),
                                    );
                                    cx.notify();
                                }
                            }),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.collapsed_dirs.remove(&rel) {
                                this.collapsed_dirs.insert(rel.clone());
                            }
                            cx.notify();
                        })),
                );
                if !collapsed {
                    out.extend(self.render_tree_nodes(&node.children, depth + 1, cx));
                }
            } else {
                let is_note = node.rel_path.ends_with(".md");
                let is_base = node.rel_path.ends_with(".base");
                if !is_note && !is_base && !self.settings.show_attachments {
                    continue;
                }
                let is_active =
                    active.as_deref() == Some(node.rel_path.as_str()) && !self.graph_open();
                let rel = node.rel_path.clone();
                let title = if is_note {
                    node.name.trim_end_matches(".md").to_string()
                } else if is_base {
                    node.name.trim_end_matches(".base").to_string()
                } else {
                    node.name.clone()
                };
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
                        .cursor_pointer()
                        .when(is_active, |d| d.bg(c(self.theme().bg_active)))
                        .hover(|s| s.bg(c(self.theme().bg_hover)))
                        .when(!is_note, |d| {
                            d.child(icon(
                                if is_base {
                                    "table"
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
                                c(self.theme().text_faint),
                            ))
                        })
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(c(if is_active { self.theme().text } else { self.theme().text_muted }))
                                .child(title),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener({
                                let rel = rel.clone();
                                move |this, event: &MouseDownEvent, _, cx| {
                                    this.file_context_menu(
                                        rel.clone(),
                                        false,
                                        f32::from(event.position.x),
                                        f32::from(event.position.y),
                                    );
                                    cx.notify();
                                }
                            }),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_note(&rel);
                            cx.notify();
                        })),
                );
            }
        }
        out
    }

    fn new_folder(&mut self) {
        let mut n = 1;
        let mut name = "未命名文件夹".to_string();
        while self.index.root.join(&name).exists() {
            n += 1;
            name = format!("未命名文件夹 {n}");
        }
        match vaultfs::create_dir(&self.index.root, &name) {
            Ok(()) => {
                self.index.add_dir(&name);
                self.status_msg = format!("已新建文件夹 {name}");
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
                icon_button(&t, "tool-new-note", "square-pen", false).on_click(
                    cx.listener(|this, _, _, cx| this.run_action(CommandAction::NewNote, cx)),
                ),
            )
            .child(
                icon_button(&t, "tool-new-folder", "folder-plus", false).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.new_folder();
                        cx.notify();
                    }),
                ),
            )
            .child(
                icon_button(&t, "tool-sort", "arrow-down-up", self.sort_by_mtime).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.sort_by_mtime = !this.sort_by_mtime;
                        this.status_msg = if this.sort_by_mtime {
                            "按修改时间排序".into()
                        } else {
                            "按名称排序".into()
                        };
                        cx.notify();
                    }),
                ),
            )
            .child(
                icon_button(&t, "tool-collapse", "fold", false).on_click(cx.listener(
                    |this, _, _, cx| {
                        let mut dirs = Vec::new();
                        collect_dirs(&this.index.tree, &mut dirs);
                        if dirs.iter().all(|d| this.collapsed_dirs.contains(d)) {
                            this.collapsed_dirs.clear();
                        } else {
                            this.collapsed_dirs.extend(dirs);
                        }
                        cx.notify();
                    },
                )),
            );

        let body = match self.left_view {
            LeftView::Files => div()
                .id("file-tree")
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .px(px(4.))
                .pb(px(12.))
                .children(self.render_tree_nodes(
                    &sort_tree(&self.index.tree, self.sort_by_mtime, &self.index),
                    0,
                    cx,
                ))
                .into_any_element(),
            LeftView::Search => {
                // Title + full-text search over the resident index
                // (zero disk reads), with hit snippets.
                let mut results = Vec::new();
                if self.search_query.trim().is_empty() {
                    for note in self.index.entries.values() {
                        let rel = note.rel_path.clone();
                        results.push(
                            div()
                                .id(SharedString::from(format!("search-{rel}")))
                                .px(px(10.))
                                .py(px(6.))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .hover(|s| s.bg(c(self.theme().bg_hover)))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .text_color(c(self.theme().text))
                                        .child(note.title.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(c(self.theme().text_faint))
                                        .child(note.rel_path.clone()),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_note(&rel);
                                    cx.notify();
                                })),
                        );
                    }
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
                    for hit in hits {
                        let rel = hit.rel_path.clone();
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
                                .cursor_pointer()
                                .hover(|s| s.bg(c(self.theme().bg_hover)))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .text_color(c(self.theme().text))
                                        .child(hit.title.clone()),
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
                                            .child(hit.snippet.clone()),
                                    )
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_note(&rel);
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
                                .text_size(px(13.))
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
                            .mx(px(10.))
                            .mb(px(8.))
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .bg(c(self.theme().bg_primary))
                            .border_1()
                            .border_color(c(self.theme().border))
                            .text_size(px(13.))
                            .text_color(c(if self.search_query.is_empty() {
                                self.theme().text_faint
                            } else {
                                self.theme().text
                            }))
                            .child(if self.search_query.is_empty() {
                                "搜索…（直接打字）".to_string()
                            } else {
                                self.search_query.clone()
                            }),
                    )
                    .child(
                        div()
                            .id("search-results")
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .px(px(4.))
                            .children(results),
                    )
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
                            .text_size(px(13.))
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
                            .cursor_pointer()
                            .hover(|s| s.bg(c(self.theme().bg_hover)))
                            .child(icon("bookmark", 14., c(self.theme().accent)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .truncate()
                                    .text_size(px(13.))
                                    .text_color(c(self.theme().text))
                                    .child(title),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_note(&rel2);
                                cx.notify();
                            })),
                    );
                }
                div()
                    .id("bookmarks")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .px(px(4.))
                    .children(items)
                    .into_any_element()
            }
        };

        div()
            .w(px(self.left_width))
            .flex_none()
            .flex()
            .flex_col()
            .bg(c(self.theme().bg_secondary))
            .border_r_1()
            .border_color(c(self.theme().border))
            .when(self.left_view == LeftView::Files, |d| d.child(tool_row))
            .when(self.left_view != LeftView::Files, |d| {
                d.child(div().h(px(8.)).flex_none())
            })
            .child(body)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .h(px(40.))
                    .border_t_1()
                    .border_color(c(self.theme().border))
                    .child(icon("vault", 16., c(self.theme().text_muted)))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(c(self.theme().text))
                            .font_weight(FontWeight::MEDIUM)
                            .child(self.index.name.clone()),
                    )
                    .child(div().flex_1())
                    .child(
                        icon_button(&self.theme(), "left-settings", "settings", self.settings_open)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings_open = true;
                                this.editing_field = None;
                                cx.notify();
                            })),
                    ),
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
            (avail / n as f32).clamp(44., 200.)
        };
        self.tab_bar_rects
            .borrow_mut()
            .insert(leaf_id, (origin_x, origin_y, width, tab_w));
        let active_idx = if leaf.graph { Some(leaf.tabs.len()) } else if leaf.tabs.is_empty() { None } else { Some(leaf.active) };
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
            .pl(px(6.))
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

        for (i, rel) in leaf.tabs.iter().enumerate() {
            let (title, tab_icon) = if let Some((pid, vid)) = parse_plugin_tab(rel) {
                (
                    self.registry
                        .view(&pid, &vid)
                        .map(|v| v.title.clone())
                        .unwrap_or_else(|| vid.clone()),
                    self.registry
                        .view(&pid, &vid)
                        .map(|v| {
                            if v.icon.is_empty() {
                                "puzzle".to_string()
                            } else {
                                v.icon.clone()
                            }
                        })
                        .unwrap_or_else(|| "puzzle".to_string()),
                )
            } else {
                (
                    self.index
                        .entries
                        .get(rel)
                        .map(|n| n.title.clone())
                        .unwrap_or_else(|| index::title_of(rel)),
                    if rel.ends_with(".base") {
                        "table".to_string()
                    } else if rel.ends_with(".canvas") {
                        "graph".to_string()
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
                bar = bar.child(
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
                .cursor_pointer()
                .when(dragging_this, |d| d.opacity(0.35));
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
                    c(if is_active && focused { t.accent } else { t.text_faint }),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(px(13.))
                        .text_color(c(if is_active && focused {
                            t.text
                        } else {
                            t.text_muted
                        }))
                        .child(title),
                )
                .when(pinned, |d| {
                    d.child(icon("lock", 11., c(t.text_faint)))
                })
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
                        .on_click(cx.listener(move |this, _, _, cx| {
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
                    if let Some(l) = this.layout.leaf_mut(leaf_id) {
                        l.active = i;
                        l.graph = false;
                    }
                    this.context_menu = None;
                    this.persist_workspace();
                    cx.notify();
                }));
            bar = bar.child(tab);
        }
        if leaf.graph {
            bar = bar.child(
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
                    .child(icon("graph", 14., c(if focused { t.accent } else { t.text_faint })))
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
            div()
                .id(SharedString::from(format!("tab-new-{leaf_id}")))
                .size(px(24.))
                .flex_none()
                .mb(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(c(t.bg_hover)))
                .child(icon("plus", 16., c(t.text_muted)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_focus(leaf_id);
                    this.run_action(CommandAction::NewNote, cx);
                })),
        )
        .child(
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
        )
        .child(
            div()
                .id(SharedString::from(format!("tab-list-{leaf_id}")))
                .size(px(24.))
                .flex_none()
                .mb(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .cursor_pointer()

                .hover(|s| s.bg(c(t.bg_hover)))
                .child(icon("chevron-down", 16., c(t.text_muted)))
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    let pos = event.position();
                    this.tab_list_menu(leaf_id, f32::from(pos.x), f32::from(pos.y));
                    cx.notify();
                })),
        )
    }

    /// Second header row inside a leaf (Obsidian view header):
    /// back/forward (disabled, no history yet), breadcrumb title,
    /// reading/editing toggle and the "…" menu.
    fn render_view_header(&self, leaf: &Leaf, cx: &mut Context<Self>) -> Div {
        let t = self.theme();
        let leaf_id = leaf.id;
        let _focused = leaf_id == self.focused_leaf;
        let crumb = if leaf.graph {
            "图谱".to_string()
        } else if let Some((pid, vid)) =
            leaf.active_tab().and_then(|rel| parse_plugin_tab(rel))
        {
            self.registry
                .view(&pid, &vid)
                .map(|v| v.title.clone())
                .unwrap_or(vid)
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
        let nav_btn = |id: &'static str, name: &'static str| {
            div()
                .id(id)
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .child(icon(name, 16., c(t.text_faint)))
        };
        div()
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(10.))
            .h(px(40.))
            .flex_none()
            .child(nav_btn("nav-back", "arrow-left"))
            .child(nav_btn("nav-forward", "arrow-right"))
            .child(
                div()
                    .ml(px(6.))
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_size(px(13.))
                    .text_color(c(t.text_muted))
                    .child(crumb),
            )
            .child(
                icon_button(
                    &t,
                    format!("view-mode-{leaf_id}"),
                    match self.mode_of(leaf_id) {
                        EditorMode::Reading => "book-open",
                        EditorMode::LivePreview => "pen",
                        EditorMode::Source => "type",
                    },
                    self.mode_of(leaf_id) != EditorMode::Reading,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_focus(leaf_id);
                    this.toggle_edit();
                    cx.notify();
                })),
            )
            .child(
                icon_button(&t, format!("view-more-{leaf_id}"), "ellipsis", false)
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        let pos = event.position();
                        this.set_focus(leaf_id);
                        this.more_context_menu(leaf_id, f32::from(pos.x), f32::from(pos.y));
                        cx.notify();
                    })),
            )
    }

    fn render_block(&self, block: &Block, cx: &mut Context<Self>) -> Div {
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
                                    .text_size(px(13.))
                                    .text_color(c(self.theme().text_muted))
                                    .child(k.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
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
            Block::Heading { level, spans } => {
                let scale = fs / 16.;
                let (size, mt, mb) = match level {
                    1 => (28. * scale, 6., 14.),
                    2 => (22. * scale, 26., 10.),
                    3 => (18. * scale, 20., 8.),
                    _ => (15. * scale, 16., 6.),
                };
                div()
                    .mt(px(mt))
                    .mb(px(mb))
                    .text_size(px(size))
                    .line_height(px(size * 1.35))
                    .font_weight(FontWeight::BOLD)
                    .text_color(c(self.theme().text))
                    .child(styled_spans(spans, &self.theme()))
            }
            Block::Paragraph(spans) => div()
                .mb(px(14.))
                .text_size(px(fs))
                .line_height(px(fs * 1.625))
                .text_color(c(self.theme().text))
                .child(styled_spans(spans, &self.theme())),
            Block::ListItem {
                indent,
                ordered,
                checked,
                spans,
            } => {
                let marker = match (checked, ordered) {
                    (Some(true), _) => div()
                        .size(px(16.))
                        .flex_none()
                        .mt(px(4.))
                        .rounded(px(4.))
                        .bg(c(self.theme().accent_deep))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("check", 11., c(0xffffff))),
                    (Some(false), _) => div()
                        .size(px(16.))
                        .flex_none()
                        .mt(px(4.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(c(self.theme().text_faint)),
                    (None, Some(num)) => div()
                        .flex_none()
                        .w(px(20.))
                        .text_size(px(15.))
                        .text_color(c(self.theme().text_muted))
                        .child(num.clone()),
                    (None, None) => div()
                        .flex_none()
                        .w(px(20.))
                        .flex()
                        .justify_center()
                        .pt(px(10.))
                        .child(div().size(px(5.)).rounded_full().bg(c(self.theme().text_muted))),
                };
                div()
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
                            .child(styled_spans(spans, &self.theme())),
                    )
            }
            Block::Quote(spans) => div()
                .flex()
                .mb(px(14.))
                .child(div().w(px(3.)).flex_none().rounded_full().bg(c(self.theme().accent_deep)))
                .child(
                    div()
                        .flex_1()
                        .pl(px(14.))
                        .text_size(px(fs - 1.))
                        .line_height(px(fs * 1.56))
                        .text_color(c(self.theme().text_muted))
                        .child(styled_spans(spans, &self.theme())),
                ),
            Block::Callout { kind, title, body } => {
                let accent = match kind.as_str() {
                    "warning" | "caution" => 0xe8a13a,
                    "quote" => self.theme().accent,
                    _ => 0x4aa8e0,
                };
                let mut inner = vec![div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(icon("sparkles", 15., c(accent)))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(accent))
                            .child(title.clone()),
                    )];
                for line in body {
                    inner.push(
                        div()
                            .text_size(px(15.))
                            .line_height(px(24.))
                            .text_color(c(self.theme().text))
                            .child(styled_spans(line, &self.theme())),
                    );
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
                    let handler =
                        self.plugin_event_handler(&pid, &format!("__codeblock:{lang}"), cx);
                    return div()
                        .mb(px(16.))
                        .child(schema_ui::render_schema(
                            &schema,
                            &self.schema_theme(),
                            &self.plugin_input,
                            &handler,
                        ));
                }
                div()
                .mb(px(16.))
                .rounded(px(8.))
                .bg(c(self.theme().code_bg))
                .border_1()
                .border_color(c(self.theme().border))
                .child(
                    div()
                        .px(px(14.))
                        .pt(px(8.))
                        .text_size(px(11.))
                        .text_color(c(self.theme().text_faint))
                        .child(lang.clone()),
                )
                .child(
                    div()
                        .px(px(14.))
                        .pb(px(12.))
                        .pt(px(4.))
                        .font_family(FONT_MONO)
                        .text_size(px(13.))
                        .line_height(px(20.))
                        .text_color(c(self.theme().code_fg))
                        .child(text.clone()),
                )
            }
            Block::Table { headers, rows } => {
                let header_row = div().flex().bg(c(self.theme().bg_secondary)).children(
                    headers.iter().map(|h| {
                        div()
                            .flex_1()
                            .px(px(12.))
                            .py(px(8.))
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(self.theme().text))
                            .child(h.clone())
                    }),
                );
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
                                    .text_size(px(13.))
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
                .text_size(px(13.))
                .text_color(c(self.theme().text_faint))
                .child(format!("嵌入：{target}")),
            Block::Image { src, .. } => div()
                .mb(px(14.))
                .text_size(px(13.))
                .text_color(c(self.theme().text_faint))
                .child(format!("图片：{src}")),
        }
    }


    /// The text editor surface (Live Preview / source). Lines are shaped
    /// with GPUI's text system (soft wrap at readable width); shaped
    /// lines are cached by content hash so typing only reshapes the
    /// edited line. The layout cache feeds mouse hit-testing and IME
    /// candidate-window bounds.
    fn render_editor(
        &mut self,
        leaf: &Leaf,
        rect: (f32, f32, f32, f32),
        top: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let leaf_id = leaf.id;
        let focused = leaf_id == self.focused_leaf;
        let mode = self.mode_of(leaf_id);
        let rel = leaf.active_tab().unwrap_or_default().to_string();
        self.ensure_editor(leaf_id, &rel);
        let (text, anchor, head, marked) = {
            let ed = &self.editors[&(leaf_id, rel.clone())];
            (ed.text.clone(), ed.anchor, ed.head, ed.marked.clone())
        };
        let sel = anchor.min(head)..anchor.max(head);
        let fs = if mode == EditorMode::Source {
            (self.settings.editor_font_size - 1.).max(12.)
        } else {
            self.settings.editor_font_size
        };
        let font_family = if mode == EditorMode::Source { FONT_MONO } else { FONT };
        let inner_w = if self.settings.readable_line_length {
            self.settings.line_width.min((rect.2 - 48.).max(200.))
        } else {
            (rect.2 - 48.).max(200.)
        };
        let content_x = rect.0 + (rect.2 - inner_w) / 2.;
        let content_y = rect.1 + if top { 0. } else { 32. } + 40. + 16.;

        let caret_line = text[..head.min(text.len())].matches('\n').count();
        let find_ranges: Vec<Range<usize>> = match &self.find {
            Some(find) if find.leaf == leaf_id && !find.query.is_empty() => {
                find_matches(&text, &find.query)
            }
            _ => Vec::new(),
        };
        let find_current = self.find.as_ref().map(|f| f.current).unwrap_or(usize::MAX);
        // Live Preview code-block widgets: fenced blocks whose language a
        // loaded plugin handles render as Schema when the caret is
        // outside the block (Obsidian behaviour).
        let lines: Vec<&str> = text.split('\n').collect();
        let mut fence_blocks: HashMap<usize, (usize, String, String)> = HashMap::new();
        if mode == EditorMode::LivePreview {
            self.fill_code_block_cache(&text);
            let mut i = 0;
            while i < lines.len() {
                let trimmed = lines[i].trim_start();
                if let Some(rest) = trimmed.strip_prefix("```") {
                    let lang = rest.trim().to_string();
                    if self.registry.code_block_plugin(&lang).is_some() {
                        let mut j = i + 1;
                        let mut source = String::new();
                        while j < lines.len() && !lines[j].trim_start().starts_with("```") {
                            if !source.is_empty() {
                                source.push('\n');
                            }
                            source.push_str(lines[j]);
                            j += 1;
                        }
                        if j < lines.len() {
                            fence_blocks.insert(i, (j, lang, source));
                            i = j;
                        }
                    }
                }
                i += 1;
            }
        }
        let mut line_els: Vec<Div> = Vec::new();
        let mut infos: Vec<LineLayoutInfo> = Vec::new();
        let mut y = 0f32;
        let mut src_start = 0usize;
        let mut idx = 0usize;
        while idx < lines.len() {
            let line = lines[idx];
            if let Some((end_idx, lang, source)) = fence_blocks.get(&idx).cloned() {
                if caret_line < idx || caret_line > end_idx {
                    if let Some((pid, schema)) = self.code_block_schema(&lang, &source) {
                        let handler = self
                            .plugin_event_handler(&pid, &format!("__codeblock:{lang}"), cx);
                        let lh = fs * 1.45;
                        let widget_rows = 8usize;
                        line_els.push(
                            div()
                                .w(px(inner_w))
                                .h(px(widget_rows as f32 * lh))
                                .overflow_hidden()
                                .child(schema_ui::render_schema(
                                    &schema,
                                    &self.schema_theme(),
                                    &self.plugin_input,
                                    &handler,
                                )),
                        );
                        // Layout infos for every covered source line so
                        // caret/mouse mapping below the widget stays sane
                        // (height is an estimate; see README limits).
                        let mut covered_start = src_start;
                        for covered in idx..=end_idx {
                            let covered_len = lines[covered].len();
                            infos.push(LineLayoutInfo {
                                src_start: covered_start,
                                src_end: covered_start + covered_len,
                                map: (0..=covered_len).collect(),
                                wrapped: Arc::new(WrappedLine::default()),
                                y,
                                rows: if covered == idx { widget_rows } else { 0 },
                                lh,
                            });
                            covered_start += covered_len + 1;
                        }
                        y += widget_rows as f32 * lh;
                        src_start = covered_start;
                        idx = end_idx + 1;
                        continue;
                    }
                }
            }
            let src_end = src_start + line.len();
            let hide = mode == EditorMode::LivePreview && idx != caret_line;
            let display = display_line(line, hide);
            // Selection / marked ranges in display coordinates.
            let to_display = |src: usize| -> usize {
                let rel_off = src.saturating_sub(src_start).min(line.len());
                display.source_to_display(rel_off)
            };
            let sel_disp = if sel.start < src_end + 1 && sel.end > src_start {
                Some(to_display(sel.start.max(src_start))..to_display(sel.end.min(src_end)))
            } else {
                None
            };
            let marked_disp = marked.as_ref().and_then(|m| {
                if m.start < src_end + 1 && m.end > src_start {
                    Some(to_display(m.start.max(src_start))..to_display(m.end.min(src_end)))
                } else {
                    None
                }
            });

            // Live Preview headings render larger (Obsidian behaviour).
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
            let lh_line = fs_line * 1.45;
            // Highlights for StyledText + runs for shaping (same spans).
            let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
            let mut runs: Vec<TextRun> = Vec::new();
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
            if display.text.is_empty() {
                runs.push(TextRun {
                    len: 1,
                    font: gpui::font(font_family),
                    color: c(t.text),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                });
            }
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
                let mut font: Font = gpui::font(font_family);
                if bold {
                    font = font.bold();
                }
                if italic {
                    font = font.italic();
                }
                runs.push(TextRun {
                    len: range.len(),
                    font,
                    color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                });
            }
            // Merge selection background / marked underline into the
            // span highlights by segmenting at every boundary (GPUI
            // highlights must not overlap).
            {
                let mut bounds: Vec<usize> = vec![0, display.text.len()];
                for (range, _) in &display.spans {
                    bounds.push(range.start);
                    bounds.push(range.end);
                }
                if let Some(sd) = &sel_disp {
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
                    if let Some(sd) = &sel_disp {
                        if a >= sd.start && b <= sd.end && sd.start < sd.end {
                            style.background_color =
                                Some(rgb(t.accent_deep).opacity(0.45).into());
                            styled = true;
                        }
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

            // Shape (cached by content + width + font size).
            let shape_text = if display.text.is_empty() {
                " ".to_string()
            } else {
                display.text.clone()
            };
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            std::hash::Hasher::write(&mut hasher, shape_text.as_bytes());
            std::hash::Hasher::write_u32(&mut hasher, inner_w as u32);
            std::hash::Hasher::write_u32(&mut hasher, (fs_line * 10.) as u32);
            std::hash::Hasher::write_u8(&mut hasher, hide as u8);
            let key = std::hash::Hasher::finish(&hasher);
            let wrapped = {
                let mut cache = self.editor_shape_cache.borrow_mut();
                if cache.len() > 4000 {
                    cache.clear();
                }
                cache
                    .entry(key)
                    .or_insert_with(|| {
                        let lines = window
                            .text_system()
                            .shape_text(
                                shape_text.into(),
                                px(fs_line),
                                &runs,
                                Some(px(inner_w)),
                                None,
                            )
                            .unwrap_or_default();
                        Arc::new(lines.into_iter().next().unwrap_or_default())
                    })
                    .clone()
            };
            let rows = wrapped.wrap_boundaries.len() + 1;

            let mut line_el = div()
                .relative()
                .w(px(inner_w))
                .h(px(rows as f32 * lh_line))
                .text_size(px(fs_line))
                .line_height(px(lh_line))
                .font_family(font_family)
                .text_color(c(t.text));
            if idx == caret_line && focused {
                line_el = line_el.bg(rgb(t.bg_hover).opacity(0.45));
            }
            if !display.text.is_empty() {
                line_el = line_el.child(
                    StyledText::new(display.text.clone()).with_highlights(highlights),
                );
            }
            // Caret
            if focused && self.blink_on && head >= src_start && head <= src_end {
                let disp = to_display(head);
                if let Some(pos) = wrapped.position_for_index(disp, px(lh_line)) {
                    line_el = line_el.child(
                        div()
                            .absolute()
                            .left(px(f32::from(pos.x)))
                            .top(px(f32::from(pos.y) + 2.))
                            .w(px(2.))
                            .h(px(lh_line - 4.))
                            .rounded(px(1.))
                            .bg(c(t.accent)),
                    );
                }
            }
            line_els.push(line_el);
            infos.push(LineLayoutInfo {
                src_start,
                src_end,
                map: display.map.clone(),
                wrapped,
                y,
                rows,
                lh: lh_line,
            });
            y += rows as f32 * lh_line;
            src_start = src_end + 1;
            idx += 1;
        }
        self.editor_layouts.borrow_mut().insert(
            leaf_id,
            EditorLayout {
                content_x,
                content_y,
                lines: infos,
            },
        );

        // Keep the caret in view.
        let handle = self
            .editor_scrolls
            .entry(leaf_id)
            .or_insert_with(ScrollHandle::new)
            .clone();
        if focused {
            if let Some((_, cy, lh)) = self.caret_point(leaf_id, head) {
                let view_top = content_y;
                let view_bottom = rect.1 + rect.3 - 8.;
                let offset_y = f32::from(handle.offset().y);
                if cy < view_top {
                    handle.set_offset(point(px(0.), px(offset_y + (view_top - cy))));
                } else if cy + lh > view_bottom {
                    handle.set_offset(point(px(0.), px(offset_y - (cy + lh - view_bottom))));
                }
            }
        }

        let entity = cx.entity();
        let focus = self.focus.clone();
        div()
            .id(SharedString::from(format!("editor-{leaf_id}")))
            .relative()
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .track_scroll(&handle)
            .cursor(CursorStyle::IBeam)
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
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.set_focus(leaf_id);
                    let x = f32::from(event.position.x);
                    let y = f32::from(event.position.y);
                    if let Some(offset) = this.offset_for_point(leaf_id, x, y) {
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
                        this.blink_on = true;
                        this.goal_x = None;
                    }
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if this.editor_drag == Some(leaf_id) && event.pressed_button == Some(MouseButton::Left) {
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
                    .w(px(inner_w))
                    .mx_auto()
                    .py(px(16.))
                    .flex()
                    .flex_col()
                    .children(line_els),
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
            })
            .into_any_element()
    }

    /// Render one leaf (tab group + content). `rect` is its window-space
    /// rectangle, used to position split-divider drags precisely.
    fn render_leaf(&mut self, leaf: &Leaf, rect: (f32, f32, f32, f32), top: bool, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let leaf_id = leaf.id;
        let _focused = leaf_id == self.focused_leaf;
        let mode = self.mode_of(leaf_id);
        let plugin_tab = leaf.active_tab().and_then(|rel| parse_plugin_tab(rel));
        let content = if leaf.graph {
            self.render_graph(cx).into_any_element()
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
                        .max_w(px(760.))
                        .mx_auto()
                        .px(px(24.))
                        .py(px(16.))
                        .child(match schema {
                            Some(schema) => schema_ui::render_schema(
                                &schema,
                                &self.schema_theme(),
                                &self.plugin_input,
                                &handler,
                            ),
                            None => div()
                                .text_size(px(13.))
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
                    div()
                        .flex_1()
                        .min_h(px(0.))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .w_full()
                                .when(self.settings.readable_line_length, |d| {
                                    d.max_w(px(self.settings.line_width + 48.)).mx_auto()
                                })
                                .px(px(24.))
                                .pt(px(12.))
                                .flex_none()
                                .child(panel),
                        )
                        .child(editor)
                        .into_any_element()
                } else {
                    editor
                }
            } else {
                editor
            }
        } else if let Some(text) = leaf.active_tab().and_then(|rel| {
            self.index
                .note(rel)
                .and_then(|n| n.content.clone())
                .or_else(|| {
                    self.editors
                        .get(&(leaf_id, rel.to_string()))
                        .map(|e| e.text.clone())
                })
                .or_else(|| std::fs::read_to_string(self.index.root.join(rel)).ok())
        }) {
            self.fill_code_block_cache(&text);
            let blocks = markdown::parse(&text);
            let active_rel = leaf.active_tab().map(|r| r.to_string());
            let mut rendered: Vec<AnyElement> = Vec::new();
            for block in &blocks {
                match block {
                    Block::Properties(_) => {
                        if let Some(rel) = &active_rel {
                            rendered.push(
                                self.render_properties_panel(rel, cx).into_any_element(),
                            );
                        }
                    }
                    Block::Embed { target, width } => {
                        rendered.push(
                            self.render_embed(target, *width, active_rel.as_deref(), cx)
                                .into_any_element(),
                        );
                    }
                    Block::Image { alt: _, src } => {
                        rendered.push(
                            self.render_embed(src, None, active_rel.as_deref(), cx)
                                .into_any_element(),
                        );
                    }
                    other => rendered.push(self.render_block(other, cx).into_any_element()),
                }
            }
            // Notes without frontmatter still get the add-property entry.
            if !blocks.iter().any(|b| matches!(b, Block::Properties(_))) {
                if let Some(rel) = &active_rel {
                    rendered.insert(
                        0,
                        self.render_properties_panel(rel, cx).into_any_element(),
                    );
                }
            }
            div()
                .id(SharedString::from(format!("editor-reading-{leaf_id}")))
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .child(
                    div()
                        .w_full()
                        .when(self.settings.readable_line_length, |d| {
                            d.max_w(px(self.settings.line_width + 48.)).mx_auto()
                        })
                        .px(px(24.))
                        .py(px(16.))
                        .children(rendered),
                )
                .into_any_element()
        } else {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(c(self.theme().text_faint))
                .child("未打开笔记")
                .into_any_element()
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
            .when(!top, |d| d.child(self.render_tabs(leaf, rect.0, rect.1, rect.2, cx)))
            .child(self.render_view_header(leaf, cx))
            .children(self.render_find_bar(leaf_id, cx))
            .child(content)
    }

    /// Recursive workspace tree. `rect` = (x, y, w, h) in window space.
    fn render_node(&mut self, node: &Node, rect: (f32, f32, f32, f32), top: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match node {
            Node::Leaf(leaf) => self.render_leaf(leaf, rect, top, window, cx).into_any_element(),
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
                            .child(
                                div()
                                    .w(px(aw))
                                    .h_full()
                                    .flex_none()
                                    .child(self.render_node(a, (x, y, aw, h), top, window, cx)),
                            )
                            .child(divider)
                            .child(
                                div()
                                    .w(px(bw))
                                    .h_full()
                                    .flex_none()
                                    .child(self.render_node(b, (x + aw + 5., y, bw, h), top, window, cx)),
                            )
                            .into_any_element()
                    }
                    SplitDir::Horizontal => {
                        let ah = ((h - 5.) * ratio).max(100.);
                        let bh = (h - 5. - ah).max(100.);
                        div()
                            .size_full()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .h(px(ah))
                                    .w_full()
                                    .flex_none()
                                    .child(self.render_node(a, (x, y, w, ah), top, window, cx)),
                            )
                            .child(divider)
                            .child(
                                div()
                                    .h(px(bh))
                                    .w_full()
                                    .flex_none()
                                    .child(self.render_node(b, (x, y + ah + 5., w, bh), false, window, cx)),
                            )
                            .into_any_element()
                    }
                }
            }
        }
    }

    /// Sidebar resize handle: 5px grab strip over the 1px border,
    /// hover/drag accent line, double-click resets to default width.
    fn render_resize_handle(&self, left: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme();
        let dragging = matches!(
            self.drag,
            Some(Drag::LeftSidebar { .. }) if left
        ) || matches!(self.drag, Some(Drag::RightSidebar { .. }) if !left);
        div()
            .id(if left { "resize-left" } else { "resize-right" })
            .group(if left {
                "resize-left-group"
            } else {
                "resize-right-group"
            })
            .relative()
            .w(px(5.))
            .flex_none()
            .ml(px(-3.))
            .mr(px(-2.))
            .flex()
            .justify_center()
            .cursor(CursorStyle::ResizeLeftRight)
            .child(
                div()
                    .w(px(if dragging { 2. } else { 1. }))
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

    fn render_graph(&mut self, cx: &mut Context<Self>) -> Stateful<Div> {
        let count = self.index.len();
        let n = count.max(1) as f32;
        let mut canvas = div()
            .id("graph")
            .relative()
            .flex_1()
            .min_h(px(0.))
            .overflow_hidden()
            .bg(c(self.theme().bg_primary));
        // Degree from the lazily built graph adjacency + backlinks.
        let degrees: HashMap<String, usize> = self
            .index
            .graph_adjacency()
            .iter()
            .map(|(rel, targets)| (rel.clone(), targets.len()))
            .collect();
        for (i, note) in self.index.entries.values().enumerate() {
            let angle = i as f32 / n * std::f32::consts::TAU;
            let radius = if i == 0 { 0. } else { 34. };
            let x = 50. + radius * angle.cos();
            let y = 50. + radius * 1.15 * angle.sin();
            let links = degrees.get(&note.rel_path).copied().unwrap_or(0)
                + self.index.backlinks(&note.rel_path).len();
            let dot = 10. + links as f32 * 2.5;
            let rel = note.rel_path.clone();
            canvas = canvas.child(
                div()
                    .id(SharedString::from(format!("graph-node-{rel}")))
                    .absolute()
                    .left(gpui::relative(x / 100.))
                    .top(gpui::relative(y / 100.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(5.))
                    .cursor_pointer()
                    .child(
                        div()
                            .size(px(dot))
                            .rounded_full()
                            .bg(c(self.theme().accent))
                            .border_2()
                            .border_color(c(self.theme().bg_primary)),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(self.theme().text_muted))
                            .child(note.title.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_note(&rel);
                        cx.notify();
                    })),
            );
        }
        canvas.child(
            div()
                .absolute()
                .left(px(16.))
                .bottom(px(14.))
                .text_size(px(12.))
                .text_color(c(self.theme().text_faint))
                .child(format!("图谱（S0 占位）：{count} 篇笔记，点击节点打开")),
        )
    }

    fn render_right(&self, cx: &mut Context<Self>) -> Div {
        if let Some((pid, vid)) = self.plugin_sidebar.clone() {
            let t = self.theme();
            let title = self
                .registry
                .view(&pid, &vid)
                .map(|v| v.title.clone())
                .unwrap_or_else(|| vid.clone());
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
                .border_l_1()
                .border_color(c(t.border))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(14.))
                        .pt(px(12.))
                        .pb(px(8.))
                        .child(icon("puzzle", 14., c(t.accent)))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(t.text_muted))
                                .child(title),
                        )
                        .child(
                            icon_button(&t, "plugin-sidebar-close", "x", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.plugin_sidebar = None;
                                    cx.notify();
                                }),
                            ),
                        ),
                )
                .child(
                    div()
                        .id("plugin-sidebar-scroll")
                        .flex_1()
                        .min_h(px(0.))
                        .overflow_y_scroll()
                        .px(px(14.))
                        .pb(px(16.))
                        .child(match schema {
                            Some(schema) => schema_ui::render_schema(
                                &schema,
                                &self.schema_theme(),
                                &self.plugin_input,
                                &handler,
                            ),
                            None => div()
                                .text_size(px(13.))
                                .text_color(c(t.text_faint))
                                .child("插件视图未加载"),
                        }),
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
            .px(px(14.))
            .pt(px(12.))
            .pb(px(16.))
            .flex()
            .flex_col()
            .gap(px(18.));

        let mut outline = div().flex().flex_col().gap(px(1.)).child(section_title(&self.theme(), "大纲"));
        if let Some(note) = self.active_note() {
            for heading in &note.headings {
                outline = outline.child(
                    div()
                        .pl(px((heading.level.saturating_sub(1)) as f32 * 14. + 6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .text_size(px(13.))
                        .text_color(c(if heading.level == 1 { self.theme().text } else { self.theme().text_muted }))
                        .child(heading.text.clone()),
                );
            }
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
                        .text_size(px(13.))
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
                        .cursor_pointer()
                        .hover(|s| s.bg(c(self.theme().bg_hover)))
                        .child(icon("link", 13., c(self.theme().accent)))
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(c(self.theme().text_muted))
                                .child(title),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_note(&rel);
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
                for (rel, title) in self.index.outgoing(&note.rel_path.clone()) {
                    outgoing = outgoing.child(
                        div()
                            .id(SharedString::from(format!("outlink-{rel}")))
                            .flex().items_center().gap(px(7.))
                            .px(px(6.)).py(px(4.)).rounded(px(4.)).cursor_pointer()
                            .hover(|s| s.bg(c(self.theme().bg_hover)))
                            .child(icon("link", 13., c(self.theme().accent)))
                            .child(div().text_size(px(13.)).text_color(c(self.theme().text_muted)).child(title))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_note(&rel);
                                cx.notify();
                            })),
                    );
                }
            }
            scroll = scroll.child(backlinks).child(outgoing);
        }

        let mut chips = div().flex().flex_wrap().gap(px(6.));
        for (tag, count) in self.index.tag_counts().iter() {
            chips = chips.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .px(px(8.))
                    .py(px(3.))
                    .rounded_full()
                    .bg(rgb(self.theme().accent_deep).opacity(0.16))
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
                    ),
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
            .border_l_1()
            .border_color(c(self.theme().border))
            .child(scroll)
    }

    /// Leaves touching the top edge, with their topbar segment widths.
    /// Vertical splits share the topbar; a horizontal split's lower
    /// leaf keeps its own tab bar inside the content area.
    fn top_leaves(node: &Node, width: f32, out: &mut Vec<(Leaf, f32)>) {
        match node {
            Node::Leaf(leaf) => out.push((leaf.clone(), width)),
            Node::Split { dir, ratio, a, b, .. } => match dir {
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
    fn render_topbar(&self, win_w: f32, cx: &mut Context<Self>) -> Div {
        let t = self.theme();
        // macOS: transparent titlebar, traffic lights sit inside our
        // 32px topbar at x=12 (group ~52px wide) -> reserve 72px.
        // Other platforms keep native decorations, no reserve.
        let traffic_pad = if cfg!(target_os = "macos") { 72. } else { 0. };
        let ribbon_w = if self.settings.show_ribbon { 44. } else { 0. };

        let left_seg_w = if self.left_visible {
            ribbon_w + self.left_width
        } else {
            traffic_pad + 44.
        };
        let right_seg_w = if self.right_visible {
            self.right_width
        } else {
            44.
        };
        let center_w = (win_w - left_seg_w - right_seg_w).max(200.);

        // --- left segment ---
        let mut left_seg = div()
            .w(px(left_seg_w))
            .flex_none()
            .h_full()
            .border_b_1()
            .border_color(c(t.border))
            .flex()
            .items_center()
            .gap(px(2.))
            .pr(px(6.));
        if self.left_visible {
            left_seg = left_seg.pl(px(ribbon_w.max(traffic_pad) + 4.));
            let tabs: [(&str, &str, LeftView); 4] = [
                ("top-left-files", "folder", LeftView::Files),
                ("top-left-search", "search", LeftView::Search),
                ("top-left-bookmarks", "bookmark", LeftView::Bookmarks),
                ("top-left-assets", "paperclip", LeftView::Assets),
            ];
            for (id, name, view) in tabs {
                left_seg = left_seg.child(
                    icon_button(&t, id, name, self.left_view == view).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.left_view = view;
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
            icon_button(&t, "toggle-left", "panel-left", self.left_visible).on_click(
                cx.listener(|this, _, _, cx| {
                    this.left_visible = !this.left_visible;
                    this.persist_workspace();
                    cx.notify();
                }),
            ),
        );

        // --- center: top leaves' tab bars ---
        let mut leaves = Vec::new();
        Self::top_leaves(&self.layout, center_w, &mut leaves);
        let mut center = div().flex_1().min_w(px(0.)).h_full().flex();
        let mut center_x = left_seg_w;
        for (i, (leaf, w)) in leaves.iter().enumerate() {
            if i > 0 {
                center = center.child(
                    div().w(px(5.)).flex_none().flex().justify_center().child(
                        div().w(px(1.)).h_full().bg(c(t.border)),
                    ),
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
            .h_full()
            .border_b_1()
            .border_color(c(t.border))
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(6.));
        if self.right_visible {
            let tabs: [(&str, &str, RightView); 5] = [
                ("top-right-outline", "list", RightView::Outline),
                ("top-right-links", "link", RightView::Links),
                ("top-right-tags", "tag", RightView::Tags),
                ("top-right-ai", "sparkles", RightView::Ai),
                ("top-right-review", "square-check", RightView::Review),
            ];
            for (id, name, view) in tabs {
                right_seg = right_seg.child(
                    icon_button(&t, id, name, self.right_view == view).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.right_view = view;
                            cx.notify();
                        },
                    )),
                );
            }
            right_seg = right_seg.child(div().flex_1());
        }
        right_seg = right_seg.child(
            icon_button(&t, "toggle-right", "panel-right", self.right_visible).on_click(
                cx.listener(|this, _, _, cx| {
                    this.right_visible = !this.right_visible;
                    this.persist_workspace();
                    cx.notify();
                }),
            ),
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
        let Some(leaf) = self.layout.leaf(leaf_id).cloned() else { return };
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
            actions.insert(id.clone(), MenuAction::TabListPick { leaf: leaf_id, idx: i });
            items.push(
                menu::MenuItem::new(&id, &title)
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
            a.insert(id.into(), MenuAction::MoreMode { leaf: leaf_id, mode });
        }
        a.insert("split-right".into(), MenuAction::MoreSplit { leaf: leaf_id, dir: SplitDir::Vertical });
        a.insert("split-down".into(), MenuAction::MoreSplit { leaf: leaf_id, dir: SplitDir::Horizontal });
        a.insert("close-split".into(), MenuAction::MoreCloseSplit { leaf: leaf_id });
        a.insert("rename".into(), MenuAction::MoreRename { leaf: leaf_id });
        a.insert("close-tab".into(), MenuAction::MoreCloseTab { leaf: leaf_id });
        a.insert("settings".into(), MenuAction::MoreSettings);
        let mode = self.mode_of(leaf_id);
        let items = vec![
            M::new("reading", "阅读模式").checked(mode == EditorMode::Reading),
            M::new("live", "实时预览").checked(mode == EditorMode::LivePreview),
            M::new("source", "源码模式").checked(mode == EditorMode::Source),
            M::new("split-right", "左右分屏").sep(),
            M::new("split-down", "上下分屏"),
            M::new("close-split", "关闭当前分屏"),
            M::new("rename", "重命名笔记…").sep(),
            M::new("close-tab", "关闭标签页"),
            M::new("settings", "打开设置").sep(),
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
        let menu_w = 248.;
        let menu_h = menu::menu_height(&open.items);
        let (mx, my) = menu::place_menu(open.x, open.y, menu_w, menu_h, win_w, win_h);

        let render_items = |items: &[menu::MenuItem],
                            selected: Option<usize>,
                            submenu_of: Option<usize>,
                            in_submenu: bool,
                            cx: &mut Context<Self>| {
            let mut col = div().flex().flex_col().p(px(6.));
            let mut y = 6f32;
            for (i, item) in items.iter().enumerate() {
                if item.separator_before {
                    col = col.child(
                        div()
                            .h(px(1.))
                            .my(px(4.))
                            .mx(px(8.))
                            .bg(c(t.border)),
                    );
                    y += 9.;
                }
                let item_y = y;
                y += 30.;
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
                    .when(!disabled, |d| d.cursor_pointer())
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
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(14.))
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
                let _ = item_y;
                col = col.child(row);
            }
            col
        };

        let mut root = div()
            .id("menu-scrim")
            .absolute()
            .inset_0()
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
                div()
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
                    // Item y inside the parent menu.
                    let mut item_y = my + 6.;
                    for (i, item) in open.items.iter().enumerate() {
                        if item.separator_before {
                            item_y += 9.;
                        }
                        if i == sub_idx {
                            break;
                        }
                        item_y += 28.;
                    }
                    let sub_w = 208.;
                    let sub_h = menu::menu_height(&parent.submenu);
                    let (sx, sy) =
                        menu::place_submenu(mx, menu_w, item_y - 6., sub_w, sub_h, win_w, win_h);
                    root = root.child(
                        div()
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
            div()
                .id("confirm-scrim")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(0x000000).opacity(t.scrim))
                .child(
                    div()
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
                                .text_size(px(13.))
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
                                        .cursor_pointer()
                                        .bg(c(t.bg_hover))
                                        .text_size(px(13.))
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
                                        .cursor_pointer()
                                        .bg(c(0xc93a32))
                                        .text_size(px(13.))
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

    fn render_status_bar(&self) -> Div {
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
            .child(div().child(if self.index.ready {
                format!("{} 篇笔记", self.index.len())
            } else {
                format!("{} 篇笔记 · 索引中…", self.index.len())
            }));
        if !self.status_msg.is_empty() {
            bar = bar.child(div().text_color(c(self.theme().accent)).child(self.status_msg.clone()));
        }
        bar = bar.child(div().flex_1());
        for item in &self.registry.status {
            let text = self
                .plugin_status
                .get(&item.plugin_id)
                .cloned()
                .unwrap_or_else(|| item.text.clone());
            bar = bar.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(icon("sparkles", 12., c(self.theme().accent)))
                    .child(text),
            );
        }
        bar.child(div().child(format!("{words} 字"))).child(
            div().child({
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
            }),
        )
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
            "daily" => {
                self.settings.core_daily_enabled = !self.settings.core_daily_enabled;
                self.rebuild_registry();
            }
            "hot-reload" => {
                self.settings.plugin_dev_hot_reload =
                    !self.settings.plugin_dev_hot_reload;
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
            .cursor_pointer()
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
                    .cursor_pointer()
                    .when(selected, |d| d.bg(c(t.bg_active)))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .text_size(px(13.))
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
                            "mode-reading" => {
                                this.settings.default_mode = DefaultMode::Reading
                            }
                            "mode-editing" => {
                                this.settings.default_mode = DefaultMode::Editing
                            }
                            "link-wiki" => this.settings.link_format = LinkFormat::Wikilink,
                            "link-md" => this.settings.link_format = LinkFormat::Markdown,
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
                    .cursor_pointer()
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
                    .text_size(px(13.))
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
            .cursor_pointer()
            .text_size(px(13.))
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
                    "默认打开模式",
                    "从文件树或快速切换打开笔记时进入的模式。",
                    self.segmented(
                        vec![
                            (
                                "阅读",
                                s.default_mode == DefaultMode::Reading,
                                "mode-reading",
                            ),
                            (
                                "编辑",
                                s.default_mode == DefaultMode::Editing,
                                "mode-editing",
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
                            .cursor_pointer()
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
                let shortcut = |action: &CommandAction| match action {
                    CommandAction::OpenQuickSwitcher => "Ctrl/Cmd+O",
                    CommandAction::ToggleLeftSidebar => "Ctrl/Cmd+\\",
                    CommandAction::SplitRight => "Ctrl/Cmd+Alt+\\",
                    CommandAction::SplitDown => "Ctrl/Cmd+Alt+-",
                    CommandAction::CloseSplit => "Ctrl/Cmd+Alt+W",
                    CommandAction::OpenSettings => "Ctrl/Cmd+,",
                    _ => "—",
                };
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
                // Command palette itself is a fixed binding.
                let mut rows: Vec<(String, String)> =
                    vec![("打开命令面板".into(), "Ctrl/Cmd+P".into())];
                for cmd in &self.registry.commands {
                    rows.push((cmd.title.clone(), shortcut(&cmd.action).to_string()));
                }
                for (title, keys) in rows {
                    if !q.is_empty() && !title.to_lowercase().contains(&q) {
                        continue;
                    }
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
                                    .text_size(px(13.))
                                    .text_color(c(t.text))
                                    .child(title),
                            )
                            .child(
                                div()
                                    .px(px(8.))
                                    .py(px(3.))
                                    .rounded(px(5.))
                                    .bg(c(t.bg_primary_alt))
                                    .border_1()
                                    .border_color(c(t.border))
                                    .text_size(px(12.))
                                    .text_color(c(t.text_muted))
                                    .child(keys),
                            ),
                    );
                }
                (
                    "快捷键".into(),
                    body.child(list).child(
                        div()
                            .pt(px(12.))
                            .text_size(px(12.))
                            .text_color(c(t.text_faint))
                            .child("当前为只读列表，改键功能尚未实现。"),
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
                    "日记",
                    "Ribbon 日记入口与「打开今日日记」命令。",
                    self.toggle_control("daily", s.core_daily_enabled, cx)
                        .into_any_element(),
                ))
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
                            "文件浏览器、搜索、命令面板等核心功能始终启用。核心插件与第三方 WASM 插件走同一贡献注册表；第三方插件在「第三方插件」页管理（受限模式 + 权限审批 + 沙箱）。",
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
                        .text_size(px(13.))
                        .text_color(c(t.text_muted))
                        .child(format!("版本 {}", env!("CARGO_PKG_VERSION")))
                        .into_any_element(),
                ))
                .child(self.setting_row(
                    "GPUI",
                    "Zed 的 GPU 渲染 UI 框架（Apache 2.0）。",
                    div()
                        .text_size(px(13.))
                        .text_color(c(t.text_muted))
                        .child("0.3.0")
                        .into_any_element(),
                ))
                .child(self.setting_row(
                    "仓库",
                    "github.com/levenzsh-cloud/obnote",
                    div()
                        .text_size(px(13.))
                        .text_color(c(t.accent))
                        .child("levenzsh-cloud/obnote")
                        .into_any_element(),
                ))
                .child(self.setting_row(
                    "配置目录",
                    "设置与布局保存在 Vault 的 .obnote/ 下（settings.json / workspace.json）。",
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
            .cursor_pointer()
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
            .px(px(12.))
            .py(px(5.))
            .rounded(px(6.))
            .cursor_pointer()
            .text_size(px(13.))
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
        page = page.child(self.setting_row(
            "注册表 URL",
            "市场 catalog JSON 地址。留空则只用内置示例目录。",
            self.text_field_control(
                TextField::RegistryUrl,
                &self.settings.market_registry_url.clone(),
                "https://…/registry.json",
                cx,
            )
            .into_any_element(),
        ));
        page = page.child(self.setting_row(
            "开发者热重载",
            "监听已启用插件目录变化并自动重载；改坏时保留旧版运行并报错。插件日志见本页底部。",
            self.toggle_control(
                "hot-reload",
                self.settings.plugin_dev_hot_reload,
                cx,
            )
            .into_any_element(),
        ));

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
                            .text_size(px(13.))
                            .line_height(px(20.))
                            .text_color(c(t.text_faint))
                            .child(
                                "把插件放进 Vault 的 .obnote/plugins/<id>/（WASM：manifest.json + main.wasm；声明式：manifest.json + plugin.json），或先安装内置示例插件、或用 AI 生成一个。",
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
                None => (entry.folder.clone(), String::new(), String::new(), Vec::new()),
            };
            let unapproved = entry.manifest.as_ref().map(|m| {
                plugin_host::unapproved_permissions(m, trust.approvals.get(&pid))
            });
            let status = if broken {
                ("无法加载", 0xe06a5a)
            } else if loaded {
                ("运行中", 0x4caf7d)
            } else if !trust.trusted {
                ("受限模式未运行", 0xe8a13a)
            } else if enabled && unapproved.as_ref().map(|u| !u.is_empty()).unwrap_or(false) {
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
            if !permissions.is_empty() {
                let mut chips = div().flex().flex_wrap().gap(px(6.)).items_center().child(
                    div()
                        .text_size(px(11.))
                        .text_color(c(t.text_faint))
                        .child("权限"),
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
            }
            // Actions row.
            let mut actions = div().flex().gap(px(8.)).items_center();
            if enabled
                && !loaded
                && unapproved.as_ref().map(|u| !u.is_empty()).unwrap_or(false)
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
                            .child("卸载并如何处理插件数据？"),
                    )
                    .child(self.small_button(
                        format!("plugin-uninstall-keep-{pid}"),
                        "保留数据卸载",
                        true,
                        cx,
                        move |this, _cx| this.uninstall_plugin(&pid_keep, true),
                    ))
                    .child(self.small_button(
                        format!("plugin-uninstall-delete-{pid}"),
                        "删除数据卸载",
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
                                schema,
                                &self.schema_theme(),
                                &self.plugin_input,
                                &handler,
                            )),
                    );
                }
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
            page = page.child(
                div().py(px(14.)).child(self.small_button(
                    "install-example".into(),
                    "安装示例插件（字数统计）",
                    false,
                    cx,
                    |this, _cx| {
                        this.install_example_plugin();
                        this.reload_plugins();
                    },
                )),
            );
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
                    .text_size(px(13.))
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
                                            .text_size(px(13.))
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
        let pid_approve = pid.clone();
        let modal = div()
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
                        .text_size(px(13.))
                        .line_height(px(19.))
                        .text_color(c(t.text_muted))
                        .child(manifest.description.clone()),
                )
            })
            .child(
                div()
                    .text_size(px(13.))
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
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(0x000000).opacity(t.scrim))
                .child(modal)
                .into_any_element(),
        )
    }

    fn render_settings(&self, win_w: f32, win_h: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme();
        let modal_w = (win_w - 80.).min(900.).max(560.);
        let modal_h = (win_h - 80.).min(640.).max(420.);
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
                .cursor_pointer()
                .when(selected, |d| d.bg(c(t.bg_active)))
                .hover(|s| s.bg(c(t.bg_hover)))
                .child(icon(
                    icon_name,
                    16.,
                    c(if selected { t.accent } else { t.text_muted }),
                ))
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(c(if selected { t.text } else { t.text_muted }))
                        .child(label),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings_page = page;
                    this.editing_field = None;
                    if page == SettingsPage::CommunityPlugins {
                        this.reload_plugins();
                        let loaded: Vec<String> =
                            this.loaded_plugins.keys().cloned().collect();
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
            .border_r_1()
            .border_color(c(t.border))
            .child(nav_header("选项"))
            .child(nav_item("编辑器", "type", SettingsPage::Editor, cx))
            .child(nav_item("文件与链接", "link", SettingsPage::FilesLinks, cx))
            .child(nav_item("外观", "palette", SettingsPage::Appearance, cx))
            .child(nav_item("快捷键", "keyboard", SettingsPage::Hotkeys, cx))
            .child(nav_item("AI", "sparkles", SettingsPage::Ai, cx))
            .child(nav_item("MCP", "puzzle", SettingsPage::Mcp, cx))
            .child(nav_header("插件"))
            .child(nav_item("核心插件", "sliders", SettingsPage::CorePlugins, cx))
            .child(nav_item(
                "第三方插件",
                "puzzle",
                SettingsPage::CommunityPlugins,
                cx,
            ))
            .child(div().flex_1())
            .child(nav_item("关于", "info", SettingsPage::About, cx));

        let (title, content) = self.settings_page_content(modal_w, win_w, cx);
        let right = div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .px(px(32.))
                    .pt(px(24.))
                    .pb(px(4.))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text))
                            .child(title),
                    )
                    .child(
                        icon_button(&t, "settings-close", "x", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.settings_open = false;
                                this.editing_field = None;
                                this.persist_settings();
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(
                div()
                    .id("settings-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .px(px(32.))
                    .pb(px(28.))
                    .child(content),
            );

        div()
            .id("settings-scrim")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(0x000000).opacity(t.scrim))
            .on_click(cx.listener(|this, _, _, cx| {
                this.settings_open = false;
                this.editing_field = None;
                this.persist_settings();
                cx.notify();
            }))
            .child(
                div()
                    .id("settings-modal")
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
                    .child(right),
            )
    }

    fn render_palette(&self, cx: &mut Context<Self>) -> Div {
        let items = self.palette_items();
        let placeholder = match self.palette_mode {
            PaletteMode::Commands => "输入命令…",
            PaletteMode::Notes => "输入笔记名…",
            PaletteMode::Rename => "输入新名称，回车确认…",
            PaletteMode::Merge => "选择合并目标笔记…",
        };
        let mut list = div().flex().flex_col().py(px(6.));
        for (i, (title, hint, pick)) in items.iter().enumerate() {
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
                    .cursor_pointer()
                    .when(selected, |d| d.bg(rgb(self.theme().accent_deep).opacity(0.30)))
                    .hover(|s| s.bg(c(self.theme().bg_hover)))
                    .child(icon(
                        match self.palette_mode {
                            PaletteMode::Commands => "command",
                            PaletteMode::Notes | PaletteMode::Rename | PaletteMode::Merge => "file",
                        },
                        15.,
                        c(if selected { self.theme().accent } else { self.theme().text_faint }),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(14.))
                            .text_color(c(self.theme().text))
                            .child(title.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(self.theme().text_faint))
                            .child(hint.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.palette_open = false;
                        match pick.clone() {
                            PalettePick::Action(a) => this.run_action(a, cx),
                            PalettePick::Note(rel) => {
                                this.open_note(&rel);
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
                    .text_size(px(13.))
                    .text_color(c(self.theme().text_faint))
                    .child(if self.palette_mode == PaletteMode::Rename {
                        "回车确认重命名，全库双链将自动更新"
                    } else {
                        "无匹配结果"
                    }),
            );
        }

        div()
            .absolute()
            .inset_0()
            .flex()
            .justify_center()
            .items_start()
            .bg(rgb(0x000000).opacity(self.theme().scrim))
            .child(
                div()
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
                    .child(list)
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
        if self.ai_input_active() {
            return true;
        }
        !self.palette_open
            && !self.settings_open
            && self.find.is_none()
            && self.context_menu.is_none()
            && self.confirm.is_none()
            && !self.graph_open()
            && self.mode_of(self.focused_leaf) != EditorMode::Reading
    }

    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        if self.ai_input_active() {
            let text = self.ai.input.text_for_utf16_range(range.clone())?;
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
        if self.ai_input_active() {
            let ed = &self.ai.input;
            let sel = ed.selection();
            return Some(UTF16Selection {
                range: ed.byte_to_utf16(sel.start)..ed.byte_to_utf16(sel.end),
                reversed: ed.anchor > ed.head,
            });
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
        if self.ai_input_active() {
            let ed = &self.ai.input;
            return ed
                .marked
                .as_ref()
                .map(|m| ed.byte_to_utf16(m.start)..ed.byte_to_utf16(m.end));
        }
        let rel = self.active_rel()?;
        let ed = self.editors.get(&(self.focused_leaf, rel))?;
        ed.marked
            .as_ref()
            .map(|m| ed.byte_to_utf16(m.start)..ed.byte_to_utf16(m.end))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.ai_input_active() {
            self.ai.input.unmark();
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
        if self.ai_input_active() {
            let byte_range = range.map(|r| {
                self.ai.input.utf16_to_byte(r.start)..self.ai.input.utf16_to_byte(r.end)
            });
            self.ai.input.commit_text(byte_range, text);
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
        if self.ai_input_active() {
            let byte_range = range.map(|r| {
                self.ai.input.utf16_to_byte(r.start)..self.ai.input.utf16_to_byte(r.end)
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
                self.ai.input.cancel_marked();
            } else {
                self.ai.input.set_marked(byte_range, new_text, selected);
            }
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
        if self.ai_input_active() {
            let (x, y, w, h) = *self.ai.input_rect.borrow();
            return Some(Bounds {
                origin: point(px(x), px(y)),
                size: size(px(w.max(2.)), px(h.max(18.))),
            });
        }
        let rel = self.active_rel()?;
        let ed = self.editors.get(&(self.focused_leaf, rel))?;
        let start = ed.utf16_to_byte(range_utf16.start);
        let end = ed.utf16_to_byte(range_utf16.end);
        let (x1, y, lh) = self.caret_point(self.focused_leaf, start)?;
        let (x2, _, _) = self.caret_point(self.focused_leaf, end).unwrap_or((x1, y, lh));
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
        if self.ai_input_active() {
            return Some(self.ai.input.byte_to_utf16(self.ai.input.head));
        }
        let offset = self.offset_for_point(
            self.focused_leaf,
            f32::from(point.x),
            f32::from(point.y),
        )?;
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
        if self.ai_input_active() {
            self.ai.input.anchor = self.ai.input.utf16_to_byte(range_utf16.start);
            self.ai.input.head = self.ai.input.utf16_to_byte(range_utf16.end);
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

    fn text_length_utf16(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<usize> {
        if self.ai_input_active() {
            return Some(self.ai.input.byte_to_utf16(self.ai.input.text.len()));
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
    fn install_example_plugin(&mut self) {
        let manifest = include_str!("../examples/plugins/word-stats/manifest.json");
        // The example wasm ships as base64 text in the repo; decode to
        // real bytes so the installed plugin dir holds a true main.wasm.
        let wasm = match plugin_host::decode_base64(include_str!(
            "../examples/plugins/word-stats/main.wasm.b64"
        )) {
            Ok(bytes) => bytes,
            Err(e) => {
                self.status_msg = format!("安装示例插件失败：内置 wasm 解码错误：{e}");
                return;
            }
        };
        let base = ".obnote/plugins/word-stats";
        let a = vaultfs::atomic_write(
            &self.index.root,
            &format!("{base}/manifest.json"),
            manifest.as_bytes(),
        );
        let b = vaultfs::atomic_write(&self.index.root, &format!("{base}/main.wasm"), &wasm);
        match (a, b) {
            (Ok(()), Ok(())) => {
                self.status_msg = "示例插件已安装（未启用）".into();
                self.discovered_plugins = plugin_host::discover(&self.index.root);
            }
            (Err(e), _) | (_, Err(e)) => self.status_msg = format!("安装示例插件失败：{e}"),
        }
    }

    /// (Re)discover plugins and load those that pass trust + enablement +
    /// approval. Everything else stays unloaded with a visible reason.
    fn reload_plugins(&mut self) {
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
            let Some(manifest) = &entry.manifest else { continue };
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
            match plugin_host::load_plugin(
                self.plugin_host.as_ref(),
                &self.index.root,
                entry,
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
    }

    fn set_plugin_enabled(&mut self, plugin_id: &str, enabled: bool) {
        if enabled {
            if !self.settings.enabled_plugins.iter().any(|id| id == plugin_id) {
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
                if !plugin_host::unapproved_permissions(
                    &manifest,
                    trust.approvals.get(plugin_id),
                )
                .is_empty()
                {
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
            self.trust_store
                .approve(&root, plugin_id, &manifest.permissions);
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
                self.status_msg = format!(
                    "插件 {plugin_id} 已卸载{}",
                    if keep_data { "（数据已保留）" } else { "" }
                )
            }
            Err(err) => self.status_msg = err,
        }
        self.uninstall_pending = None;
        self.reload_plugins();
        self.snapshot_plugin_mtimes();
    }

    fn host_context(&self) -> HostContext {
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
        HostContext {
            notes,
            contents,
            active,
            data_notes: self.note_data_all(),
            ai_config: Some(self.ai.config.clone()),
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
                    if self.index.entries.contains_key(&path) {
                        self.status_msg = format!("插件新建失败：{path} 已存在");
                    } else {
                        match vaultfs::atomic_write(
                            &self.index.root,
                            &path,
                            content.as_bytes(),
                        ) {
                            Ok(()) => {
                                self.record_self_write(&path, &content);
                                self.index.upsert_content(&path, &content);
                                self.status_msg = format!("插件已新建 {path}");
                            }
                            Err(err) => self.status_msg = format!("插件新建失败：{err}"),
                        }
                    }
                }
                Effect::UpdateNote { path, content } => {
                    match vaultfs::atomic_write(&self.index.root, &path, content.as_bytes())
                    {
                        Ok(()) => {
                            self.record_self_write(&path, &content);
                            self.index.upsert_content(&path, &content);
                            if self.is_open(&path) && !self.rel_is_dirty(&path) {
                                self.refresh_editors(&path, &content);
                            } else if self.is_open(&path) {
                                self.conflicts.insert(path.clone(), content);
                            }
                            self.status_msg = format!("插件已更新 {path}");
                        }
                        Err(err) => self.status_msg = format!("插件更新失败：{err}"),
                    }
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
        let ctx = self.host_context();
        match plugin.call_json(export, &payload, ctx) {
            Ok((value, effects)) => {
                self.loaded_plugins.insert(plugin_id.to_string(), plugin);
                self.apply_plugin_effects(plugin_id, effects, cx);
                Some(value)
            }
            Err(err) => {
                self.plugin_errors.insert(plugin_id.to_string(), err.clone());
                self.status_msg = format!("插件 {plugin_id} 出错已停用：{err}");
                self.code_block_cache.borrow_mut().clear();
                self.rebuild_registry();
                None
            }
        }
    }

    fn run_plugin_command(
        &mut self,
        plugin_id: &str,
        command_id: &str,
        cx: &mut Context<Self>,
    ) {
        if !self.loaded_plugins.contains_key(plugin_id) {
            self.status_msg = format!("插件 {plugin_id} 未加载（受限模式/未启用/待审批）");
            return;
        }
        if let Some(response) = self.call_plugin(
            plugin_id,
            "obnote_on_command",
            serde_json::json!({"commandId": command_id}),
            cx,
        ) {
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
                            if vaultfs::atomic_write(
                                &self.index.root,
                                &path,
                                content.as_bytes(),
                            )
                            .is_ok()
                            {
                                self.record_self_write(&path, &content);
                                self.index.upsert_content(&path, &content);
                            }
                        }
                        Effect::InsertText(_) => {
                            self.status_msg =
                                "插件在渲染期间请求插入文本，已忽略".into();
                        }
                    }
                }
                Some(value)
            }
            Err(err) => {
                self.plugin_errors.insert(plugin_id.to_string(), err.clone());
                self.status_msg = format!("插件 {plugin_id} 出错已停用：{err}");
                self.rebuild_registry();
                None
            }
        }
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
                if let Some(leaf) = self.layout.leaf_mut(self.focused_leaf) {
                    leaf.open(&tab);
                    leaf.graph = false;
                }
            }
        }
        self.persist_workspace();
    }

    fn refresh_plugin_settings(&mut self, plugin_id: &str) {
        if let Some(schema) = self.call_plugin_no_cx(
            plugin_id,
            "obnote_on_view_render",
            serde_json::json!({"viewId": "__settings"}),
        ) {
            self.plugin_settings_cache
                .insert(plugin_id.to_string(), schema);
        }
    }

    fn plugin_event(
        &mut self,
        plugin_id: &str,
        view_id: &str,
        event: &str,
        payload: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        if event == "__focus_input" {
            self.plugin_input.focused_event = payload
                .get("event")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            self.plugin_input.buffer = payload
                .get("value")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            self.plugin_input_target = Some((plugin_id.to_string(), view_id.to_string()));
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
    fn fill_code_block_cache(&mut self, text: &str) {
        if self.registry.code_blocks.is_empty() {
            return;
        }
        for block in markdown::parse(text) {
            if let Block::Code { lang, text: source } = block {
                let Some(plugin_id) = self
                    .registry
                    .code_block_plugin(&lang)
                    .map(|s| s.to_string())
                else {
                    continue;
                };
                let key = (
                    plugin_id.clone(),
                    lang.clone(),
                    vaultfs::content_hash(source.as_bytes()),
                );
                if self.code_block_cache.borrow().contains_key(&key) {
                    continue;
                }
                if let Some(schema) = self.call_plugin_no_cx(
                    &plugin_id,
                    "obnote_on_code_block",
                    serde_json::json!({"language": lang, "source": source}),
                ) {
                    self.code_block_cache.borrow_mut().insert(key, schema);
                }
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
        if !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
        let win = window.bounds().size;
        let win_w = f32::from(win.width);
        let win_h = f32::from(win.height);
        let ribbon_w = if self.settings.show_ribbon { 44. } else { 0. };
        let left_w = if self.left_visible { self.left_width } else { 0. };
        let right_w = if self.right_visible { self.right_width } else { 0. };
        let status_h = if self.settings.show_status_bar { 26. } else { 0. };
        let center_rect = (
            ribbon_w + left_w,
            32.,
            (win_w - ribbon_w - left_w - right_w).max(200.),
            (win_h - status_h - 32.).max(200.),
        );
        let layout = self.layout.clone();
        div()
            .id("root")
            .relative()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.on_key(event, cx);
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.tab_drag.is_some() {
                    let x = f32::from(event.position.x);
                    let y = f32::from(event.position.y);
                    if this.on_tab_drag_move(x, y) {
                        cx.notify();
                    }
                }
                this.on_drag_move(event, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.editor_drag = None;
                    this.on_tab_drag_end(cx);
                    this.on_drag_end(cx);
                }),
            )
            .size_full()
            .flex()
            .flex_col()
            .bg(c(self.theme().bg_primary))
            .font_family(FONT)
            .text_color(c(self.theme().text))
            .child(self.render_topbar(win_w, cx))
            .children(self.render_conflict_banner(cx))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .when(self.settings.show_ribbon, |d| d.child(self.render_ribbon(cx)))
                    .when(self.left_visible, |d| {
                        d.child(self.render_left(cx))
                            .child(self.render_resize_handle(true, cx))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .child(self.render_node(&layout, center_rect, true, window, cx)),
                    )
                    .when(self.right_visible, |d| {
                        d.child(self.render_resize_handle(false, cx))
                            .child(self.render_right(cx))
                    }),
            )
            .when(self.settings.show_status_bar, |d| {
                d.child(self.render_status_bar())
            })
            .children(self.render_menus(win_w, win_h, cx))
            .children(self.render_confirm(cx))
            .children(self.render_tab_drag_ghost())
            .when(self.palette_open, |d| d.child(self.render_palette(cx)))
            .when(self.settings_open, |d| {
                d.child(self.render_settings(win_w, win_h, cx))
            })
            .children(self.render_approval_modal(cx))
            .children(self.render_market_overlay(cx))
            .children(self.render_install_confirm(cx))
            .children(self.render_csv_dialog(win_w, win_h, cx))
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
    let vault_path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let local = PathBuf::from("sample-vault");
            if local.is_dir() {
                local
            } else {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("sample-vault")
            }
        });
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
    fn insert_property_creates_and_appends() {
        let (out, caret) = insert_property("# 标题\n");
        assert!(out.starts_with("---\n属性: \n---\n"));
        assert_eq!(&out[..caret], "---\n属性: ");
        let (out, _) = insert_property("---\ntags: [a]\n---\n正文");
        assert!(out.contains("tags: [a]\n属性: \n---"));
    }
}

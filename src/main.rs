//! obnote — S0 spike: a pure-Rust GPUI desktop notes app with an
//! Obsidian-style layout (ribbon / sidedocks / tabbed workspace / status
//! bar / command palette) over a folder of Markdown files.
//!
//! Run: `cargo run -- [vault-path]` (defaults to ./sample-vault).
//! Set OBNOTE_DEMO=palette to start with the command palette open
//! (used for screenshot verification).

mod editor;
mod icons;
mod index;
mod markdown;
mod plugin;
mod plugin_host;
mod schema_ui;
mod settings;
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
use plugin_host::{DiscoveredPlugin, Effect, HostContext, LoadedPlugin, PluginHost, TrustStore};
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
}

impl Theme {
    fn dark(accent: u32) -> Theme {
        Theme {
            bg_primary: 0x1e1e1e,
            bg_primary_alt: 0x1a1a1a,
            bg_secondary: 0x262626,
            header_bg: 0x262626,
            bg_hover: 0x2e2e2e,
            bg_active: 0x363636,
            border: 0x333333,
            text: 0xdadada,
            text_muted: 0x9a9a9a,
            text_faint: 0x6e6e6e,
            accent,
            accent_deep: 0x7c3aed,
            modal_bg: 0x2a2a2a,
            modal_border: 0x404040,
            code_bg: 0x161616,
            code_fg: 0xb8e0b0,
            inline_code_bg: 0x2d2d2d,
            inline_code_fg: 0xe8b4f0,
            scrim: 0.45,
        }
    }

    fn light(accent: u32) -> Theme {
        Theme {
            bg_primary: 0xffffff,
            bg_primary_alt: 0xf2f2f2,
            bg_secondary: 0xf6f6f6,
            header_bg: 0xf2f2f2,
            bg_hover: 0xececec,
            bg_active: 0xe2e2e2,
            border: 0xdedede,
            text: 0x2e3338,
            text_muted: 0x6f6f6f,
            text_faint: 0xa3a3a3,
            accent,
            accent_deep: 0x7c3aed,
            modal_bg: 0xffffff,
            modal_border: 0xd8d8d8,
            code_bg: 0xf6f6f6,
            code_fg: 0x3a7d44,
            inline_code_bg: 0xf0f0f0,
            inline_code_fg: 0xb04a8a,
            scrim: 0.25,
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
}

#[derive(Clone, Copy, PartialEq)]
enum RightView {
    Outline,
    Links,
    Tags,
}

#[derive(Clone, Copy, PartialEq)]
enum PaletteMode {
    Commands,
    Notes,
    Rename,
}

#[derive(Clone, Copy, PartialEq)]
enum SettingsPage {
    Editor,
    FilesLinks,
    Appearance,
    Hotkeys,
    CorePlugins,
    CommunityPlugins,
    About,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum TextField {
    NewNoteFolder,
    AttachmentFolder,
    HotkeySearch,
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
    /// Open tab-list dropdown: (leaf id, anchor x, anchor y).
    tab_menu: Option<(u64, f32, f32)>,
    /// Open view-header "…" menu: (leaf id, anchor x, anchor y).
    more_menu: Option<(u64, f32, f32)>,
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
    loaded_plugins: HashMap<String, LoadedPlugin>,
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
    focus: FocusHandle,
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
        layout.retain_tabs(&|t| index.contains(t));
        let focused_leaf = if layout.leaf(ws.focused_leaf).is_some() {
            ws.focused_leaf
        } else {
            layout.first_leaf_id()
        };
        let next_id = layout.max_id() + 1;

        let demo = std::env::var("OBNOTE_DEMO").unwrap_or_default();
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
            tab_menu: None,
            more_menu: None,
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
            focus: cx.focus_handle(),
        };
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
        if !demo.starts_with("plugin-") {
            view.reload_plugins();
        }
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
        match self.settings.theme {
            ThemeKind::Dark => Theme::dark(self.settings.accent),
            ThemeKind::Light => Theme::light(self.settings.accent),
        }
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
                    if this.poll_external() {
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
    fn poll_external(&mut self) -> bool {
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
            }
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
            .map(|p| p.manifest.clone())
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
        if ks.key == "escape" && (self.tab_menu.is_some() || self.more_menu.is_some()) {
            self.tab_menu = None;
            self.more_menu = None;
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
                    if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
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
                let is_active =
                    active.as_deref() == Some(node.rel_path.as_str()) && !self.graph_open();
                let rel = node.rel_path.clone();
                let title = node.name.trim_end_matches(".md").to_string();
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
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(c(if is_active { self.theme().text } else { self.theme().text_muted }))
                                .child(title),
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
            LeftView::Bookmarks => {
                let mut items = Vec::new();
                for note in self.index.entries.values() {
                    if note.title.contains("欢迎") {
                        let rel = note.rel_path.clone();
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
                                        .text_size(px(13.))
                                        .text_color(c(self.theme().text))
                                        .child(note.title.clone()),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_note(&rel);
                                    cx.notify();
                                })),
                        );
                    }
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

    /// Tab bar, Obsidian style: the active tab is editor-colored with
    /// rounded top corners and merges into the editor below (it covers
    /// the header's bottom border); inactive tabs are transparent with
    /// muted text and a hover pill. A "+" new-tab button follows the
    /// tabs and a chevron at the right end lists all tabs.
    fn render_tabs(&self, leaf: &Leaf, cx: &mut Context<Self>) -> Div {
        let focused = leaf.id == self.focused_leaf;
        let t = self.theme();
        let leaf_id = leaf.id;
        let mut bar = div()
            .flex()
            .items_end()
            .gap(px(2.))
            .pl(px(6.))
            .pr(px(4.))
            .h(px(32.))
            .flex_none()
            .overflow_hidden();

        let tab_el = |title: String,
                      icon_name: String,
                      is_active: bool,
                      index: Option<usize>,
                      cx: &mut Context<Self>| {
            let group = format!("tab-group-{leaf_id}-{}", index.map(|i| i.to_string()).unwrap_or_else(|| "graph".into()));
            let mut tab = div()
                .id(SharedString::from(format!("tab-{leaf_id}-{group}")))
                .group(group.clone())
                .flex()
                .items_center()
                .gap(px(5.))
                .w(px(120.))
                .flex_none()
                .pl(px(9.))
                .pr(px(4.))
                .cursor_pointer();
            if is_active {
                // Flat connected tab (measured stock Obsidian): editor
                // background, no outline, bottom merges into the editor.
                tab = tab
                    .h(px(28.))
                    .mb(px(-1.))
                    .rounded_t(px(6.))
                    .bg(c(t.bg_primary));
            } else {
                tab = tab
                    .h(px(26.))
                    .mb(px(3.))
                    .rounded(px(6.))
                    .hover(|s| s.bg(c(t.bg_hover)));
            }
            tab.child(icon(
                &icon_name,
                14.,
                c(if is_active && focused { t.accent } else { t.text_faint }),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_size(px(12.))
                    .text_color(c(if is_active && focused {
                        t.text
                    } else if is_active {
                        t.text_muted
                    } else {
                        t.text_muted
                    }))
                    .child(title),
            )
            .when_some(index, |d, i| {
                d.child(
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
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_focus(leaf_id);
                    if let Some(l) = this.layout.leaf_mut(leaf_id) {
                        l.active = i;
                        l.graph = false;
                    }
                    this.tab_menu = None;
                    this.persist_workspace();
                    cx.notify();
                }))
            })
        };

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
                    "file".to_string(),
                )
            };
            let is_active = i == leaf.active && !leaf.graph;
            bar = bar.child(tab_el(title, tab_icon, is_active, Some(i), cx));
        }
        if leaf.graph {
            bar = bar.child(tab_el("图谱".into(), "graph".into(), true, None, cx));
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
        .child(div().flex_1().min_w(px(4.)))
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
                .when(self.tab_menu.map(|m| m.0) == Some(leaf_id), |d| {
                    d.bg(c(t.bg_active))
                })
                .hover(|s| s.bg(c(t.bg_hover)))
                .child(icon("chevron-down", 16., c(t.text_muted)))
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    let pos = event.position();
                    this.tab_menu = if this.tab_menu.map(|m| m.0) == Some(leaf_id) {
                        None
                    } else {
                        Some((leaf_id, f32::from(pos.x), f32::from(pos.y)))
                    };
                    this.more_menu = None;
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
                icon_button(&t, format!("view-more-{leaf_id}"), "ellipsis", self.more_menu.map(|m| m.0) == Some(leaf_id))
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        let pos = event.position();
                        this.set_focus(leaf_id);
                        this.more_menu = if this.more_menu.map(|m| m.0) == Some(leaf_id) {
                            None
                        } else {
                            Some((leaf_id, f32::from(pos.x), f32::from(pos.y)))
                        };
                        this.tab_menu = None;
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
        } else if mode != EditorMode::Reading && leaf.active_tab().is_some() {
            self.render_editor(leaf, rect, top, window, cx)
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
                        .children(blocks.iter().map(|b| self.render_block(b, cx))),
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
            .when(!top, |d| d.child(self.render_tabs(leaf, cx)))
            .child(self.render_view_header(leaf, cx))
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
            .flex()
            .items_center()
            .gap(px(2.))
            .pr(px(6.));
        if self.left_visible {
            left_seg = left_seg.pl(px(ribbon_w.max(traffic_pad) + 4.));
            let tabs: [(&str, &str, LeftView); 3] = [
                ("top-left-files", "folder", LeftView::Files),
                ("top-left-search", "search", LeftView::Search),
                ("top-left-bookmarks", "bookmark", LeftView::Bookmarks),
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
        for (i, (leaf, w)) in leaves.iter().enumerate() {
            if i > 0 {
                center = center.child(
                    div().w(px(5.)).flex_none().flex().justify_center().child(
                        div().w(px(1.)).h_full().bg(c(t.border)),
                    ),
                );
            }
            center = center.child(
                div()
                    .w(px(*w))
                    .flex_none()
                    .h_full()
                    .child(self.render_tabs(leaf, cx)),
            );
        }

        // --- right segment ---
        let mut right_seg = div()
            .w(px(right_seg_w))
            .flex_none()
            .h_full()
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(6.));
        if self.right_visible {
            let tabs: [(&str, &str, RightView); 3] = [
                ("top-right-outline", "list", RightView::Outline),
                ("top-right-links", "link", RightView::Links),
                ("top-right-tags", "tag", RightView::Tags),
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
            .border_b_1()
            .border_color(c(t.border))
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

    /// Dropdown overlays for the tab-list chevron and the view-header
    /// "…" menu, anchored at the click point, with a click-away scrim.
    fn render_menus(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme();
        let (leaf_id, ax, ay, is_tab_menu) = match (self.tab_menu, self.more_menu) {
            (Some((id, x, y)), _) => (id, x, y, true),
            (_, Some((id, x, y))) => (id, x, y, false),
            _ => return None,
        };
        let leaf = self.layout.leaf(leaf_id)?.clone();
        let menu_w = 248.;
        let left = (ax - menu_w + 28.).max(8.);
        let top = ay + 20.;

        let item = |id: String, label: String, active: bool| {
            div()
                .id(SharedString::from(id))
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(6.))
                .cursor_pointer()
                .when(active, |d| d.bg(c(t.bg_active)))
                .hover(|s| s.bg(c(t.bg_hover)))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(px(13.))
                        .text_color(c(t.text))
                        .child(label),
                )
        };

        let mut menu = div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(menu_w))
            .p(px(6.))
            .flex()
            .flex_col()
            .gap(px(1.))
            .rounded(px(10.))
            .bg(c(t.modal_bg))
            .border_1()
            .border_color(c(t.modal_border))
            .shadow_lg();

        if is_tab_menu {
            for (i, rel) in leaf.tabs.iter().enumerate() {
                let title = self
                    .index
                    .entries
                    .get(rel)
                    .map(|n| n.title.clone())
                    .unwrap_or_else(|| index::title_of(rel));
                menu = menu.child(
                    item(
                        format!("tab-menu-{leaf_id}-{i}"),
                        title,
                        i == leaf.active && !leaf.graph,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_focus(leaf_id);
                        if let Some(l) = this.layout.leaf_mut(leaf_id) {
                            l.active = i;
                            l.graph = false;
                        }
                        this.tab_menu = None;
                        this.persist_workspace();
                        cx.notify();
                    })),
                );
            }
        } else {
            for (label, mode) in [
                ("阅读模式", EditorMode::Reading),
                ("实时预览", EditorMode::LivePreview),
                ("源码模式", EditorMode::Source),
            ] {
                menu = menu.child(
                    item(
                        format!("more-{leaf_id}-mode-{label}"),
                        label.to_string(),
                        self.mode_of(leaf_id) == mode,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.more_menu = None;
                        this.set_focus(leaf_id);
                        this.set_mode(leaf_id, mode);
                        cx.notify();
                    })),
                );
            }
            let actions: [(&str, CommandAction); 4] = [
                ("向右分屏", CommandAction::SplitRight),
                ("向下分屏", CommandAction::SplitDown),
                ("关闭当前分屏", CommandAction::CloseSplit),
                ("打开设置", CommandAction::OpenSettings),
            ];
            for (label, action) in actions {
                menu = menu.child(
                    item(format!("more-{leaf_id}-{label}"), label.to_string(), false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.more_menu = None;
                            this.set_focus(leaf_id);
                            this.run_action(action.clone(), cx);
                        }),
                    ),
                );
            }
            if let Some(rel) = leaf.active_tab().map(|r| r.to_string()) {
                menu = menu.child(
                    item(format!("more-{leaf_id}-rename"), "重命名笔记…".into(), false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.more_menu = None;
                            this.set_focus(leaf_id);
                            this.rename_target = Some(rel.clone());
                            this.palette_mode = PaletteMode::Rename;
                            this.palette_query = index::title_of(&rel);
                            this.palette_index = 0;
                            this.palette_open = true;
                            cx.notify();
                        }),
                    ),
                );
            }
            let active_idx = leaf.active;
            menu = menu.child(
                item(format!("more-{leaf_id}-close-tab"), "关闭标签页".into(), false).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.more_menu = None;
                        this.set_focus(leaf_id);
                        this.close_tab(leaf_id, active_idx);
                        cx.notify();
                    }),
                ),
            );
        }

        Some(
            div()
                .id("menu-scrim")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        this.tab_menu = None;
                        this.more_menu = None;
                        cx.notify();
                    }),
                )
                .child(menu)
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
                            "theme-dark" => this.settings.theme = ThemeKind::Dark,
                            "theme-light" => this.settings.theme = ThemeKind::Light,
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
                                this.persist_settings();
                                cx.notify();
                            })),
                    );
                }
                (
                    "外观".into(),
                    body.child(self.setting_row(
                        "主题",
                        "深色或浅色界面，立即生效。",
                        self.segmented(
                            vec![
                                ("深色", s.theme == ThemeKind::Dark, "theme-dark"),
                                ("浅色", s.theme == ThemeKind::Light, "theme-light"),
                            ],
                            cx,
                        )
                        .into_any_element(),
                    ))
                    .child(self.setting_row(
                        "强调色",
                        "双链、标签、选中态等高亮颜色。",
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
                    "粘贴或拖入附件时的存放位置（附件导入尚未实现，先保存配置）。",
                    self.text_field_control(
                        TextField::AttachmentFolder,
                        &s.attachment_folder,
                        "附件",
                        cx,
                    )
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
                                "把插件放进 Vault 的 .obnote/plugins/<id>/（manifest.json + main.wasm），或先安装内置示例插件体验完整链路。",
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
                        "v{}{}",
                        m.version,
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
            if self.uninstall_pending.as_deref() == Some(pid.as_str()) {
                let pid_confirm = pid.clone();
                actions = actions
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(0xe06a5a))
                            .child("确认删除插件目录？"),
                    )
                    .child(self.small_button(
                        format!("plugin-uninstall-confirm-{pid}"),
                        "确认卸载",
                        true,
                        cx,
                        move |this, _cx| this.uninstall_plugin(&pid_confirm),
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
                            PaletteMode::Notes | PaletteMode::Rename => "file",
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
impl EntityInputHandler for AppView {
    fn accepts_text_input(&self, _window: &mut Window, _cx: &mut Context<Self>) -> bool {
        !self.palette_open
            && !self.settings_open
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
        let rel = self.active_rel()?;
        let ed = self.editors.get(&(self.focused_leaf, rel))?;
        ed.marked
            .as_ref()
            .map(|m| ed.byte_to_utf16(m.start)..ed.byte_to_utf16(m.end))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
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
            match &self.plugin_host {
                Some(host) => match host.load(&self.index.root, entry) {
                    Ok(plugin) => {
                        self.loaded_plugins.insert(manifest.id.clone(), plugin);
                    }
                    Err(err) => {
                        self.plugin_errors.insert(manifest.id.clone(), err);
                    }
                },
                None => {
                    self.plugin_errors
                        .insert(manifest.id.clone(), "WASM 运行时初始化失败".into());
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

    fn uninstall_plugin(&mut self, plugin_id: &str) {
        self.settings.enabled_plugins.retain(|id| id != plugin_id);
        self.persist_settings();
        let dir = plugin_host::plugins_dir(&self.index.root).join(plugin_id);
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => self.status_msg = format!("插件 {plugin_id} 已卸载"),
            Err(err) => self.status_msg = format!("卸载失败：{err}"),
        }
        self.uninstall_pending = None;
        self.reload_plugins();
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
                            eprintln!("obnote: plugin {plugin_id}: {message}")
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
                this.on_drag_move(event, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.editor_drag = None;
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
            .children(self.render_menus(cx))
            .when(self.palette_open, |d| d.child(self.render_palette(cx)))
            .when(self.settings_open, |d| {
                d.child(self.render_settings(win_w, win_h, cx))
            })
            .children(self.render_approval_modal(cx))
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

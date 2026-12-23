//! obnote — S0 spike: a pure-Rust GPUI desktop notes app with an
//! Obsidian-style layout (ribbon / sidedocks / tabbed workspace / status
//! bar / command palette) over a folder of Markdown files.
//!
//! Run: `cargo run -- [vault-path]` (defaults to ./sample-vault).
//! Set OBNOTE_DEMO=palette to start with the command palette open
//! (used for screenshot verification).

mod icons;
mod markdown;
mod plugin;
mod settings;
mod vault;
mod workspace;

use std::collections::HashSet;
use std::path::PathBuf;

use gpui::{
    div, prelude::*, px, rgb, size, AnyElement, App, Bounds, ClickEvent, Context, CursorStyle,
    Div, FocusHandle, FontStyle, FontWeight, HighlightStyle, Hsla, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, SharedString, Stateful, StyledText, Window,
    WindowBounds, WindowOptions,
};
use gpui_platform::application;

use icons::icon;
use markdown::{Block, Span};
use plugin::{CommandAction, PluginOptions, Registry};
use settings::{DefaultMode, LinkFormat, Settings, ThemeKind, WorkspaceState};
use workspace::{Leaf, Node, SplitDir};
use vault::{TreeNode, Vault};

/// Design tokens mirroring Obsidian's default themes. Every color in the
/// UI comes from here; accent is user-configurable in settings.
#[derive(Clone, Copy)]
struct Theme {
    bg_primary: u32,
    bg_primary_alt: u32,
    bg_secondary: u32,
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
enum PaletteMode {
    Commands,
    Notes,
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

struct AppView {
    vault: Vault,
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
    search_query: String,
    palette_open: bool,
    palette_mode: PaletteMode,
    palette_query: String,
    palette_index: usize,
    settings_open: bool,
    settings_page: SettingsPage,
    hotkey_query: String,
    editing_field: Option<TextField>,
    drag: Option<Drag>,
    edit_mode: bool,
    edit_rel: String,
    edit_buffer: String,
    edit_dirty: bool,
    status_msg: String,
    focus: FocusHandle,
}

impl AppView {
    fn new(vault: Vault, cx: &mut Context<Self>) -> Self {
        let settings = Settings::load(&vault.root);
        let ws = WorkspaceState::load(&vault.root);
        let registry = plugin::build_registry_with(PluginOptions {
            inspiration: settings.inspiration_enabled,
            graph: settings.core_graph_enabled,
            daily: settings.core_daily_enabled,
        });

        let mut layout = ws.layout.clone().unwrap_or_else(|| {
            let mut tabs: Vec<String> = Vec::new();
            for candidate in [
                "欢迎使用 obnote.md",
                "项目/GPUI 复刻计划.md",
                "知识库/双链与图谱.md",
            ] {
                if vault.notes.contains_key(candidate) {
                    tabs.push(candidate.to_string());
                }
            }
            if tabs.is_empty() {
                if let Some(first) = vault.notes.keys().next() {
                    tabs.push(first.clone());
                }
            }
            Node::Leaf(Leaf::new(1, tabs))
        });
        layout.retain_tabs(&|t| vault.notes.contains_key(t));
        let focused_leaf = if layout.leaf(ws.focused_leaf).is_some() {
            ws.focused_leaf
        } else {
            layout.first_leaf_id()
        };
        let next_id = layout.max_id() + 1;

        let demo = std::env::var("OBNOTE_DEMO").unwrap_or_default();
        let mut view = AppView {
            vault,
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
            search_query: String::new(),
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
            edit_mode: false,
            edit_rel: String::new(),
            edit_buffer: String::new(),
            edit_dirty: false,
            status_msg: String::new(),
            focus: cx.focus_handle(),
        };
        if demo == "split" {
            // Screenshot state: a right split showing the second note.
            let tab = view
                .vault
                .notes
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
        view
    }

    fn theme(&self) -> Theme {
        match self.settings.theme {
            ThemeKind::Dark => Theme::dark(self.settings.accent),
            ThemeKind::Light => Theme::light(self.settings.accent),
        }
    }

    fn persist_settings(&self) {
        self.settings.save(&self.vault.root);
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
        .save(&self.vault.root);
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

    fn active_note(&self) -> Option<&vault::Note> {
        self.active_rel()
            .and_then(|rel| self.vault.notes.get(&rel))
    }

    fn set_focus(&mut self, leaf_id: u64) {
        if self.focused_leaf != leaf_id {
            self.focused_leaf = leaf_id;
            self.edit_mode = false;
            self.edit_dirty = false;
        }
    }

    /// Open a note in the focused leaf (file tree / quick switcher / links).
    fn open_note(&mut self, rel_path: &str) {
        if let Some(leaf) = self.layout.leaf_mut(self.focused_leaf) {
            leaf.open(rel_path);
        }
        self.edit_mode = false;
        self.edit_dirty = false;
        if self.settings.default_mode == DefaultMode::Editing {
            self.enter_edit();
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
        self.edit_mode = false;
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
            self.edit_mode = false;
            self.persist_workspace();
        }
    }

    fn close_focused_split(&mut self) {
        if self.layout.close_leaf(self.focused_leaf) {
            self.focused_leaf = self.layout.first_leaf_id();
            self.edit_mode = false;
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
                self.edit_mode = false;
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
                while self.vault.notes.contains_key(&rel) {
                    n += 1;
                    rel = format!("{prefix}未命名 {n}.md");
                }
                let path = self.vault.root.join(&rel);
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let title = rel
                    .rsplit('/')
                    .next()
                    .unwrap_or(&rel)
                    .trim_end_matches(".md")
                    .to_string();
                let content = format!("# {title}\n\n");
                if std::fs::write(&path, &content).is_ok() {
                    let root = self.vault.root.clone();
                    self.vault = Vault::load(&root);
                    self.open_note(&rel);
                    self.status_msg = format!("已新建 {rel}");
                }
            }
            CommandAction::OpenDailyNote => {
                if let Some(rel) = self
                    .vault
                    .notes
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
                    let addition = addition.as_str();
                    if let Some(n) = self.vault.notes.get_mut(&rel) {
                        n.content.push_str(addition);
                    }
                    self.status_msg = "灵感卡片已插入当前笔记（未保存）".into();
                }
            }
        }
        cx.notify();
    }

    fn enter_edit(&mut self) {
        let note = self
            .active_note()
            .map(|n| (n.rel_path.clone(), n.content.clone()));
        if let Some((rel, content)) = note {
            self.edit_rel = rel;
            self.edit_buffer = content;
            self.edit_dirty = false;
            self.edit_mode = true;
            if let Some(leaf) = self.layout.leaf_mut(self.focused_leaf) {
                leaf.graph = false;
            }
        }
    }

    fn toggle_edit(&mut self) {
        if self.edit_mode {
            self.edit_mode = false;
        } else {
            self.enter_edit();
        }
    }

    fn save_edit(&mut self) {
        if self.edit_rel.is_empty() {
            return;
        }
        let rel = self.edit_rel.clone();
        let path = self.vault.root.join(&rel);
        if std::fs::write(&path, &self.edit_buffer).is_ok() {
            if let Some(n) = self.vault.notes.get_mut(&rel) {
                n.content = self.edit_buffer.clone();
            }
            self.edit_dirty = false;
            self.status_msg = format!("已保存 {rel}");
        }
    }

    fn rebuild_registry(&mut self) {
        self.registry = plugin::build_registry_with(PluginOptions {
            inspiration: self.settings.inspiration_enabled,
            graph: self.settings.core_graph_enabled,
            daily: self.settings.core_daily_enabled,
        });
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
                        c.title.to_string(),
                        c.hint.to_string(),
                        PalettePick::Action(c.action),
                    )
                })
                .collect(),
            PaletteMode::Notes => self
                .vault
                .notes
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
        if self.edit_mode {
            if secondary && ks.key == "s" {
                self.save_edit();
            } else if ks.key == "escape" {
                self.edit_mode = false;
            } else if ks.key == "backspace" {
                self.edit_buffer.pop();
                self.edit_dirty = true;
            } else if ks.key == "enter" {
                self.edit_buffer.push('\n');
                self.edit_dirty = true;
            } else if ks.key == "tab" {
                self.edit_buffer.push_str("  ");
                self.edit_dirty = true;
            } else if let Some(ch) = &ks.key_char {
                if !secondary {
                    self.edit_buffer.push_str(ch);
                    self.edit_dirty = true;
                }
            }
            cx.notify();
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

fn icon_button(t: &Theme, id: impl Into<SharedString>, name: &'static str, active: bool) -> Stateful<Div> {
    div()
        .id(id.into())
        .size(px(32.))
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
            .bg(c(self.theme().bg_primary_alt))
            .border_r_1()
            .border_color(c(self.theme().border));

        let core_items: [(&str, &str, CommandAction); 4] = [
            ("ribbon-switcher", "search", CommandAction::OpenQuickSwitcher),
            ("ribbon-graph", "graph", CommandAction::OpenGraph),
            ("ribbon-daily", "calendar", CommandAction::OpenDailyNote),
            ("ribbon-palette", "command", CommandAction::OpenQuickSwitcher),
        ];
        for (id, name, action) in core_items {
            if name == "graph" && !self.settings.core_graph_enabled {
                continue;
            }
            if name == "calendar" && !self.settings.core_daily_enabled {
                continue;
            }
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
                            this.run_action(action, cx);
                        }
                    }),
                ),
            );
        }
        for item in self.registry.ribbon.clone() {
            let action = item.action;
            ribbon = ribbon.child(
                icon_button(&self.theme(), format!("ribbon-{}", item.plugin_id), item.icon, false).on_click(
                    cx.listener(move |this, _, _, cx| this.run_action(action, cx)),
                ),
            );
        }

        ribbon
            .child(div().flex_1())
            .child(
                icon_button(&self.theme(), "ribbon-left", "panel-left", self.left_visible).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.left_visible = !this.left_visible;
                        this.persist_workspace();
                        cx.notify();
                    }),
                ),
            )
            .child(
                icon_button(&self.theme(), "ribbon-right", "panel-right", self.right_visible).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.right_visible = !this.right_visible;
                        this.persist_workspace();
                        cx.notify();
                    }),
                ),
            )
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

    fn render_left(&self, cx: &mut Context<Self>) -> Div {
        let tabs: [(&str, &str, LeftView); 3] = [
            ("left-files", "folder", LeftView::Files),
            ("left-search", "search", LeftView::Search),
            ("left-bookmarks", "bookmark", LeftView::Bookmarks),
        ];
        let mut header = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(8.))
            .h(px(40.))
            .flex_none();
        for (id, name, view) in tabs {
            header = header.child(icon_button(&self.theme(), id, name, self.left_view == view).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.left_view = view;
                    cx.notify();
                }),
            ));
        }
        header = header.child(div().flex_1()).child(
            icon_button(&self.theme(), "left-new", "plus", false).on_click(cx.listener(|this, _, _, cx| {
                this.run_action(CommandAction::NewNote, cx);
            })),
        );

        let body = match self.left_view {
            LeftView::Files => div()
                .id("file-tree")
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .px(px(4.))
                .pb(px(12.))
                .children(self.render_tree_nodes(&self.vault.tree.clone(), 0, cx))
                .into_any_element(),
            LeftView::Search => {
                let q = self.search_query.to_lowercase();
                let mut results = Vec::new();
                for note in self.vault.notes.values() {
                    let hits = if q.is_empty() {
                        0
                    } else {
                        note.content.to_lowercase().matches(&q).count()
                    };
                    if q.is_empty() || hits > 0 || note.title.to_lowercase().contains(&q) {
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
                                        .child(if q.is_empty() {
                                            note.rel_path.clone()
                                        } else {
                                            format!("{} · {hits} 处匹配", note.rel_path)
                                        }),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_note(&rel);
                                    cx.notify();
                                })),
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
                for note in self.vault.notes.values() {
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
            .child(header)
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
                            .child(self.vault.name.clone()),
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

    fn render_tabs(&self, leaf: &Leaf, cx: &mut Context<Self>) -> Div {
        let focused = leaf.id == self.focused_leaf;
        let t = self.theme();
        let mut bar = div()
            .flex()
            .items_end()
            .gap(px(2.))
            .px(px(8.))
            .pt(px(6.))
            .h(px(40.))
            .flex_none()
            .overflow_hidden()
            .bg(c(if focused {
                t.bg_primary_alt
            } else {
                t.bg_secondary
            }))
            .border_b_1()
            .border_color(c(t.border));
        for (i, rel) in leaf.tabs.iter().enumerate() {
            let title = self
                .vault
                .notes
                .get(rel)
                .map(|n| n.title.clone())
                .unwrap_or_else(|| rel.clone());
            let is_active = i == leaf.active && !leaf.graph;
            let leaf_id = leaf.id;
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("tab-{leaf_id}-{i}-{rel}")))
                    .group(format!("tab-group-{leaf_id}-{i}"))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded_t(px(6.))
                    .cursor_pointer()
                    .when(is_active, |d| d.bg(c(t.bg_primary)))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .child(icon(
                        "file",
                        14.,
                        c(if is_active && focused {
                            t.accent
                        } else {
                            t.text_faint
                        }),
                    ))
                    .child(
                        div()
                            .text_size(px(self.settings.ui_font_size))
                            .text_color(c(if is_active && focused {
                                t.text
                            } else if is_active {
                                t.text_muted
                            } else {
                                t.text_faint
                            }))
                            .child(title),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("tab-close-{leaf_id}-{i}")))
                            .size(px(16.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .opacity(if is_active { 1. } else { 0. })
                            .group_hover(format!("tab-group-{leaf_id}-{i}"), |s| s.opacity(1.))
                            .hover(|s| s.bg(c(t.bg_active)))
                            .child(icon("x", 11., c(t.text_faint)))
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
                        this.edit_mode = false;
                        this.persist_workspace();
                        cx.notify();
                    })),
            );
        }
        if leaf.graph {
            bar = bar.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded_t(px(6.))
                    .bg(c(t.bg_primary))
                    .child(icon("graph", 14., c(t.accent)))
                    .child(
                        div()
                            .text_size(px(self.settings.ui_font_size))
                            .text_color(c(t.text))
                            .child("图谱"),
                    ),
            );
        }
        let leaf_id = leaf.id;
        bar.child(div().flex_1())
            .when(focused, |d| {
                d.child(
                    icon_button(
                        &t,
                        format!("split-right-{leaf_id}"),
                        "columns",
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_focus(leaf_id);
                        this.split_focused(SplitDir::Vertical, None);
                        cx.notify();
                    })),
                )
                .child(
                    icon_button(&t, format!("split-down-{leaf_id}"), "rows", false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.set_focus(leaf_id);
                            this.split_focused(SplitDir::Horizontal, None);
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    icon_button(
                        &t,
                        "toggle-edit",
                        if self.edit_mode { "eye" } else { "pen" },
                        self.edit_mode,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_edit();
                        cx.notify();
                    })),
                )
            })
    }

    fn render_block(&self, block: &Block) -> Div {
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
            Block::Code { lang, text } => div()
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
                ),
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

    /// Render one leaf (tab group + content). `rect` is its window-space
    /// rectangle, used to position split-divider drags precisely.
    fn render_leaf(&self, leaf: &Leaf, cx: &mut Context<Self>) -> Stateful<Div> {
        let leaf_id = leaf.id;
        let focused = leaf_id == self.focused_leaf;
        let content = if leaf.graph {
            self.render_graph(cx).into_any_element()
        } else if focused && self.edit_mode {
            div()
                .id(SharedString::from(format!("editor-source-{leaf_id}")))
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
                        .py(px(28.))
                        .font_family(FONT_MONO)
                        .text_size(px(14.))
                        .line_height(px(23.))
                        .text_color(c(self.theme().text))
                        .child(format!("{} ▌", self.edit_buffer)),
                )
                .into_any_element()
        } else if let Some(note) = leaf
            .active_tab()
            .and_then(|rel| self.vault.notes.get(rel))
        {
            let blocks = markdown::parse(&note.content);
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
                        .py(px(28.))
                        .children(blocks.iter().map(|b| self.render_block(b))),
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
            .child(self.render_tabs(leaf, cx))
            .child(content)
    }

    /// Recursive workspace tree. `rect` = (x, y, w, h) in window space.
    fn render_node(&self, node: &Node, rect: (f32, f32, f32, f32), cx: &mut Context<Self>) -> AnyElement {
        match node {
            Node::Leaf(leaf) => self.render_leaf(leaf, cx).into_any_element(),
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
                                    .child(self.render_node(a, (x, y, aw, h), cx)),
                            )
                            .child(divider)
                            .child(
                                div()
                                    .w(px(bw))
                                    .h_full()
                                    .flex_none()
                                    .child(self.render_node(b, (x + aw + 5., y, bw, h), cx)),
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
                                    .child(self.render_node(a, (x, y, w, ah), cx)),
                            )
                            .child(divider)
                            .child(
                                div()
                                    .h(px(bh))
                                    .w_full()
                                    .flex_none()
                                    .child(self.render_node(b, (x, y + ah + 5., w, bh), cx)),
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

    fn render_graph(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let count = self.vault.notes.len();
        let n = count.max(1) as f32;
        let mut canvas = div()
            .id("graph")
            .relative()
            .flex_1()
            .min_h(px(0.))
            .overflow_hidden()
            .bg(c(self.theme().bg_primary));
        for (i, note) in self.vault.notes.values().enumerate() {
            let angle = i as f32 / n * std::f32::consts::TAU;
            let radius = if i == 0 { 0. } else { 34. };
            let x = 50. + radius * angle.cos();
            let y = 50. + radius * 1.15 * angle.sin();
            let links = vault::extract_links(&note.content).len();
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
        let header = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(8.))
            .h(px(40.))
            .flex_none()
            .child(icon_button(&self.theme(), "right-outline", "list", true))
            .child(icon_button(&self.theme(), "right-links", "link", false))
            .child(icon_button(&self.theme(), "right-tags", "tag", false));

        let mut scroll = div()
            .id("right-scroll")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .px(px(14.))
            .pb(px(16.))
            .flex()
            .flex_col()
            .gap(px(18.));

        let mut outline = div().flex().flex_col().gap(px(1.)).child(section_title(&self.theme(), "大纲"));
        if let Some(note) = self.active_note() {
            for heading in vault::extract_headings(&note.content) {
                outline = outline.child(
                    div()
                        .pl(px((heading.level.saturating_sub(1)) as f32 * 14. + 6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .text_size(px(13.))
                        .text_color(c(if heading.level == 1 { self.theme().text } else { self.theme().text_muted }))
                        .child(heading.text),
                );
            }
        }
        scroll = scroll.child(outline);

        let mut backlinks = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .child(section_title(&self.theme(), "反向链接"));
        if let Some(note) = self.active_note() {
            let links = self.vault.backlinks(&note.rel_path.clone());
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
        scroll = scroll.child(backlinks);

        let mut chips = div().flex().flex_wrap().gap(px(6.));
        for (tag, count) in self.vault.tag_counts() {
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
        scroll = scroll.child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(section_title(&self.theme(), "标签"))
                .child(chips),
        );

        div()
            .w(px(self.right_width))
            .flex_none()
            .flex()
            .flex_col()
            .bg(c(self.theme().bg_secondary))
            .border_l_1()
            .border_color(c(self.theme().border))
            .child(header)
            .child(scroll)
    }

    fn render_status_bar(&self) -> Div {
        let words = self
            .active_note()
            .map(|n| vault::word_count(&n.content))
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
            .child(div().child(format!("{} 篇笔记", self.vault.notes.len())));
        if !self.status_msg.is_empty() {
            bar = bar.child(div().text_color(c(self.theme().accent)).child(self.status_msg.clone()));
        }
        bar = bar.child(div().flex_1());
        for item in &self.registry.status {
            bar = bar.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(icon("sparkles", 12., c(self.theme().accent)))
                    .child(item.text.clone()),
            );
        }
        bar.child(div().child(format!("{words} 字"))).child(
            div().child(if self.edit_mode {
                if self.edit_dirty {
                    "编辑中 · 未保存 (Ctrl+S)"
                } else {
                    "编辑中"
                }
            } else {
                "阅读模式"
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
                let shortcut = |action: CommandAction| match action {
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
                    rows.push((cmd.title.to_string(), shortcut(cmd.action).to_string()));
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
                            "文件浏览器、搜索、命令面板等核心功能始终启用。插件目前是编译期 Rust 注册表，WASM 沙箱与市场在后续切片。",
                        ),
                ),
            ),
            SettingsPage::CommunityPlugins => (
                "第三方插件".into(),
                body.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(12.))
                        .py(px(64.))
                        .child(icon("puzzle", 40., c(t.text_faint)))
                        .child(
                            div()
                                .text_size(px(15.))
                                .text_color(c(t.text_muted))
                                .child("尚未安装第三方插件"),
                        )
                        .child(
                            div()
                                .max_w(px(420.))
                                .text_size(px(13.))
                                .line_height(px(20.))
                                .text_color(c(t.text_faint))
                                .child(
                                    "插件沙箱（WASM 运行时、权限审批与市场）尚未实现。当前注册表形状即未来宿主契约，示例插件见「核心插件」页。",
                                ),
                        ),
                ),
            ),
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
                            PaletteMode::Notes => "file",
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
                    .child("无匹配结果"),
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
            0.,
            (win_w - ribbon_w - left_w - right_w).max(200.),
            (win_h - status_h).max(200.),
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
                    this.on_drag_end(cx);
                }),
            )
            .size_full()
            .flex()
            .flex_col()
            .bg(c(self.theme().bg_primary))
            .font_family(FONT)
            .text_color(c(self.theme().text))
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
                            .child(self.render_node(&layout, center_rect, cx)),
                    )
                    .when(self.right_visible, |d| {
                        d.child(self.render_resize_handle(false, cx))
                            .child(self.render_right(cx))
                    }),
            )
            .when(self.settings.show_status_bar, |d| {
                d.child(self.render_status_bar())
            })
            .when(self.palette_open, |d| d.child(self.render_palette(cx)))
            .when(self.settings_open, |d| {
                d.child(self.render_settings(win_w, win_h, cx))
            })
    }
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
    let vault = Vault::load(&vault_path);
    eprintln!(
        "obnote: vault={} notes={}",
        vault.root.display(),
        vault.notes.len()
    );

    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("obnote".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |_, cx| cx.new(|cx| AppView::new(vault, cx)),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

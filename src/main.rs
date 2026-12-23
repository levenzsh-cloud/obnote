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
mod vault;

use std::collections::HashSet;
use std::path::PathBuf;

use gpui::{
    div, prelude::*, px, rgb, size, App, Bounds, Context, Div, FocusHandle, FontStyle,
    FontWeight, HighlightStyle, Hsla, KeyDownEvent, SharedString, Stateful, StyledText, Window,
    WindowBounds, WindowOptions,
};
use gpui_platform::application;

use icons::icon;
use markdown::{Block, Span};
use plugin::{CommandAction, Registry};
use vault::{TreeNode, Vault};

// Obsidian default dark theme tokens (approximate, for layout parity).
const BG_PRIMARY: u32 = 0x1e1e1e;
const BG_PRIMARY_ALT: u32 = 0x1a1a1a;
const BG_SECONDARY: u32 = 0x262626;
const BG_HOVER: u32 = 0x2e2e2e;
const BG_ACTIVE: u32 = 0x363636;
const BORDER: u32 = 0x333333;
const TEXT: u32 = 0xdadada;
const TEXT_MUTED: u32 = 0x9a9a9a;
const TEXT_FAINT: u32 = 0x6e6e6e;
const ACCENT: u32 = 0xa882ff;
const ACCENT_DEEP: u32 = 0x7c3aed;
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

struct AppView {
    vault: Vault,
    registry: Registry,
    open_tabs: Vec<String>,
    active_tab: usize,
    graph_open: bool,
    collapsed_dirs: HashSet<String>,
    left_visible: bool,
    right_visible: bool,
    left_view: LeftView,
    search_query: String,
    palette_open: bool,
    palette_mode: PaletteMode,
    palette_query: String,
    palette_index: usize,
    edit_mode: bool,
    edit_buffer: String,
    edit_dirty: bool,
    status_msg: String,
    focus: FocusHandle,
}

impl AppView {
    fn new(vault: Vault, cx: &mut Context<Self>) -> Self {
        let registry = plugin::build_registry();
        let mut open_tabs: Vec<String> = Vec::new();
        for candidate in [
            "欢迎使用 obnote.md",
            "项目/GPUI 复刻计划.md",
            "知识库/双链与图谱.md",
        ] {
            if vault.notes.contains_key(candidate) {
                open_tabs.push(candidate.to_string());
            }
        }
        if open_tabs.is_empty() {
            if let Some(first) = vault.notes.keys().next() {
                open_tabs.push(first.clone());
            }
        }
        let demo_palette = std::env::var("OBNOTE_DEMO").as_deref() == Ok("palette");
        AppView {
            vault,
            registry,
            open_tabs,
            active_tab: 0,
            graph_open: false,
            collapsed_dirs: HashSet::new(),
            left_visible: true,
            right_visible: true,
            left_view: LeftView::Files,
            search_query: String::new(),
            palette_open: demo_palette,
            palette_mode: PaletteMode::Commands,
            palette_query: String::new(),
            palette_index: 0,
            edit_mode: false,
            edit_buffer: String::new(),
            edit_dirty: false,
            status_msg: String::new(),
            focus: cx.focus_handle(),
        }
    }

    fn active_note(&self) -> Option<&vault::Note> {
        self.open_tabs
            .get(self.active_tab)
            .and_then(|p| self.vault.notes.get(p))
    }

    fn open_note(&mut self, rel_path: &str) {
        if let Some(pos) = self.open_tabs.iter().position(|p| p == rel_path) {
            self.active_tab = pos;
        } else {
            self.open_tabs.push(rel_path.to_string());
            self.active_tab = self.open_tabs.len() - 1;
        }
        self.graph_open = false;
        self.edit_mode = false;
        self.edit_dirty = false;
    }

    fn close_tab(&mut self, index: usize) {
        if index >= self.open_tabs.len() || self.open_tabs.len() == 1 {
            return;
        }
        self.open_tabs.remove(index);
        if self.active_tab >= self.open_tabs.len() {
            self.active_tab = self.open_tabs.len() - 1;
        }
    }

    fn run_action(&mut self, action: CommandAction, cx: &mut Context<Self>) {
        match action {
            CommandAction::OpenGraph => {
                self.graph_open = true;
                self.status_msg = "图谱视图（S0 占位渲染）".into();
            }
            CommandAction::NewNote => {
                let mut n = 1;
                let mut rel = "未命名.md".to_string();
                while self.vault.notes.contains_key(&rel) {
                    n += 1;
                    rel = format!("未命名 {n}.md");
                }
                let path = self.vault.root.join(&rel);
                let title = rel.trim_end_matches(".md").to_string();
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
            CommandAction::ToggleLeftSidebar => self.left_visible = !self.left_visible,
            CommandAction::ToggleRightSidebar => self.right_visible = !self.right_visible,
            CommandAction::ToggleEditMode => self.toggle_edit(),
            CommandAction::OpenQuickSwitcher => {
                self.palette_open = true;
                self.palette_mode = PaletteMode::Notes;
                self.palette_query.clear();
                self.palette_index = 0;
            }
            CommandAction::InsertInspiration => {
                if let Some(note) = self.active_note() {
                    let rel = note.rel_path.clone();
                    let addition =
                        "\n> [!quote] 灵感卡片\n> 把想法先写下来，结构会自己浮现。\n";
                    if let Some(n) = self.vault.notes.get_mut(&rel) {
                        n.content.push_str(addition);
                    }
                    self.status_msg = "灵感卡片已插入当前笔记（未保存）".into();
                }
            }
        }
        cx.notify();
    }

    fn toggle_edit(&mut self) {
        if self.edit_mode {
            self.edit_mode = false;
        } else if let Some(note) = self.active_note() {
            self.edit_buffer = note.content.clone();
            self.edit_dirty = false;
            self.edit_mode = true;
            self.graph_open = false;
        }
    }

    fn save_edit(&mut self) {
        let Some(note) = self.active_note() else { return };
        let rel = note.rel_path.clone();
        let path = self.vault.root.join(&rel);
        if std::fs::write(&path, &self.edit_buffer).is_ok() {
            if let Some(n) = self.vault.notes.get_mut(&rel) {
                n.content = self.edit_buffer.clone();
            }
            self.edit_dirty = false;
            self.status_msg = format!("已保存 {rel}");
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

fn icon_button(id: impl Into<SharedString>, name: &'static str, active: bool) -> Stateful<Div> {
    div()
        .id(id.into())
        .size(px(32.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor_pointer()
        .when(active, |d| d.bg(c(BG_ACTIVE)))
        .hover(|s| s.bg(c(BG_HOVER)))
        .child(icon(name, 18., c(if active { TEXT } else { TEXT_MUTED })))
}

/// Render inline spans as one flowing StyledText with highlight ranges.
fn styled_spans(spans: &[Span]) -> StyledText {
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
            style.color = Some(c(ACCENT));
            styled = true;
        }
        if span.tag {
            style.color = Some(c(ACCENT));
            style.background_color = Some(rgb(ACCENT_DEEP).opacity(0.18).into());
            styled = true;
        }
        if span.code {
            style.color = Some(c(0xe8b4f0));
            style.background_color = Some(c(0x2d2d2d));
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
            .bg(c(BG_PRIMARY_ALT))
            .border_r_1()
            .border_color(c(BORDER));

        let core_items: [(&str, &str, CommandAction); 4] = [
            ("ribbon-switcher", "search", CommandAction::OpenQuickSwitcher),
            ("ribbon-graph", "graph", CommandAction::OpenGraph),
            ("ribbon-daily", "calendar", CommandAction::OpenDailyNote),
            ("ribbon-palette", "command", CommandAction::OpenQuickSwitcher),
        ];
        for (id, name, action) in core_items {
            let is_palette = id == "ribbon-palette";
            ribbon = ribbon.child(
                icon_button(id, name, self.graph_open && name == "graph").on_click(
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
                icon_button(format!("ribbon-{}", item.plugin_id), item.icon, false).on_click(
                    cx.listener(move |this, _, _, cx| this.run_action(action, cx)),
                ),
            );
        }

        ribbon
            .child(div().flex_1())
            .child(
                icon_button("ribbon-left", "panel-left", self.left_visible).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.left_visible = !this.left_visible;
                        cx.notify();
                    }),
                ),
            )
            .child(
                icon_button("ribbon-right", "panel-right", self.right_visible).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.right_visible = !this.right_visible;
                        cx.notify();
                    }),
                ),
            )
            .child(icon_button("ribbon-settings", "settings", false))
    }

    fn render_tree_nodes(
        &self,
        nodes: &[TreeNode],
        depth: usize,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let mut out = Vec::new();
        let active = self.open_tabs.get(self.active_tab).cloned();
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
                        .hover(|s| s.bg(c(BG_HOVER)))
                        .child(icon(
                            if collapsed {
                                "chevron-right"
                            } else {
                                "chevron-down"
                            },
                            14.,
                            c(TEXT_FAINT),
                        ))
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(c(TEXT_MUTED))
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
                    active.as_deref() == Some(node.rel_path.as_str()) && !self.graph_open;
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
                        .when(is_active, |d| d.bg(c(BG_ACTIVE)))
                        .hover(|s| s.bg(c(BG_HOVER)))
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(c(if is_active { TEXT } else { TEXT_MUTED }))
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
            header = header.child(icon_button(id, name, self.left_view == view).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.left_view = view;
                    cx.notify();
                }),
            ));
        }
        header = header.child(div().flex_1()).child(
            icon_button("left-new", "plus", false).on_click(cx.listener(|this, _, _, cx| {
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
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .text_color(c(TEXT))
                                        .child(note.title.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(c(TEXT_FAINT))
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
                            .bg(c(BG_PRIMARY))
                            .border_1()
                            .border_color(c(BORDER))
                            .text_size(px(13.))
                            .text_color(c(if self.search_query.is_empty() {
                                TEXT_FAINT
                            } else {
                                TEXT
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
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .child(icon("bookmark", 14., c(ACCENT)))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .text_color(c(TEXT))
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
            .w(px(260.))
            .flex_none()
            .flex()
            .flex_col()
            .bg(c(BG_SECONDARY))
            .border_r_1()
            .border_color(c(BORDER))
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
                    .border_color(c(BORDER))
                    .child(icon("vault", 16., c(TEXT_MUTED)))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(c(TEXT))
                            .font_weight(FontWeight::MEDIUM)
                            .child(self.vault.name.clone()),
                    )
                    .child(div().flex_1())
                    .child(icon_button("left-settings", "settings", false)),
            )
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> Div {
        let mut bar = div()
            .flex()
            .items_end()
            .gap(px(2.))
            .px(px(8.))
            .pt(px(6.))
            .h(px(40.))
            .flex_none()
            .bg(c(BG_PRIMARY_ALT))
            .border_b_1()
            .border_color(c(BORDER));
        for (i, rel) in self.open_tabs.iter().enumerate() {
            let title = self
                .vault
                .notes
                .get(rel)
                .map(|n| n.title.clone())
                .unwrap_or_else(|| rel.clone());
            let is_active = i == self.active_tab && !self.graph_open;
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("tab-{i}-{rel}")))
                    .group(format!("tab-group-{i}"))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded_t(px(6.))
                    .cursor_pointer()
                    .when(is_active, |d| d.bg(c(BG_PRIMARY)))
                    .hover(|s| s.bg(c(BG_HOVER)))
                    .child(icon(
                        "file",
                        14.,
                        c(if is_active { ACCENT } else { TEXT_FAINT }),
                    ))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(c(if is_active { TEXT } else { TEXT_MUTED }))
                            .child(title),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("tab-close-{i}")))
                            .size(px(16.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .opacity(if is_active { 1. } else { 0. })
                            .group_hover(format!("tab-group-{i}"), |s| s.opacity(1.))
                            .hover(|s| s.bg(c(BG_ACTIVE)))
                            .child(icon("x", 11., c(TEXT_FAINT)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.close_tab(i);
                                cx.notify();
                            })),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active_tab = i;
                        this.graph_open = false;
                        this.edit_mode = false;
                        cx.notify();
                    })),
            );
        }
        if self.graph_open {
            bar = bar.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded_t(px(6.))
                    .bg(c(BG_PRIMARY))
                    .child(icon("graph", 14., c(ACCENT)))
                    .child(div().text_size(px(13.)).text_color(c(TEXT)).child("图谱")),
            );
        }
        bar.child(div().flex_1())
            .child(
                icon_button(
                    "toggle-edit",
                    if self.edit_mode { "eye" } else { "pen" },
                    self.edit_mode,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_edit();
                    cx.notify();
                })),
            )
            .child(icon_button("tab-more", "list", false))
    }

    fn render_block(&self, block: &Block) -> Div {
        match block {
            Block::Properties(props) => {
                let mut rows = vec![div()
                    .text_size(px(12.))
                    .text_color(c(TEXT_FAINT))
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
                                    .text_color(c(TEXT_MUTED))
                                    .child(k.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(c(TEXT))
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
                    .border_color(c(BORDER))
                    .children(rows)
            }
            Block::Heading { level, spans } => {
                let (size, mt, mb) = match level {
                    1 => (28., 6., 14.),
                    2 => (22., 26., 10.),
                    3 => (18., 20., 8.),
                    _ => (15., 16., 6.),
                };
                div()
                    .mt(px(mt))
                    .mb(px(mb))
                    .text_size(px(size))
                    .line_height(px(size * 1.35))
                    .font_weight(FontWeight::BOLD)
                    .text_color(c(TEXT))
                    .child(styled_spans(spans))
            }
            Block::Paragraph(spans) => div()
                .mb(px(14.))
                .text_size(px(16.))
                .line_height(px(26.))
                .text_color(c(TEXT))
                .child(styled_spans(spans)),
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
                        .bg(c(ACCENT_DEEP))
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
                        .border_color(c(TEXT_FAINT)),
                    (None, Some(num)) => div()
                        .flex_none()
                        .w(px(20.))
                        .text_size(px(15.))
                        .text_color(c(TEXT_MUTED))
                        .child(num.clone()),
                    (None, None) => div()
                        .flex_none()
                        .w(px(20.))
                        .flex()
                        .justify_center()
                        .pt(px(10.))
                        .child(div().size(px(5.)).rounded_full().bg(c(TEXT_MUTED))),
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
                            .text_size(px(16.))
                            .line_height(px(25.))
                            .text_color(c(if *checked == Some(true) {
                                TEXT_FAINT
                            } else {
                                TEXT
                            }))
                            .child(styled_spans(spans)),
                    )
            }
            Block::Quote(spans) => div()
                .flex()
                .mb(px(14.))
                .child(div().w(px(3.)).flex_none().rounded_full().bg(c(ACCENT_DEEP)))
                .child(
                    div()
                        .flex_1()
                        .pl(px(14.))
                        .text_size(px(15.))
                        .line_height(px(25.))
                        .text_color(c(TEXT_MUTED))
                        .child(styled_spans(spans)),
                ),
            Block::Callout { kind, title, body } => {
                let accent = match kind.as_str() {
                    "warning" | "caution" => 0xe8a13a,
                    "quote" => ACCENT,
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
                            .text_color(c(TEXT))
                            .child(styled_spans(line)),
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
                .bg(c(0x161616))
                .border_1()
                .border_color(c(BORDER))
                .child(
                    div()
                        .px(px(14.))
                        .pt(px(8.))
                        .text_size(px(11.))
                        .text_color(c(TEXT_FAINT))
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
                        .text_color(c(0xb8e0b0))
                        .child(text.clone()),
                ),
            Block::Table { headers, rows } => {
                let header_row = div().flex().bg(c(BG_SECONDARY)).children(
                    headers.iter().map(|h| {
                        div()
                            .flex_1()
                            .px(px(12.))
                            .py(px(8.))
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT))
                            .child(h.clone())
                    }),
                );
                let mut table = div()
                    .mb(px(16.))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(c(BORDER))
                    .child(header_row);
                for row in rows {
                    table = table.child(
                        div()
                            .flex()
                            .border_t_1()
                            .border_color(c(BORDER))
                            .children(row.iter().map(|cell| {
                                div()
                                    .flex_1()
                                    .px(px(12.))
                                    .py(px(7.))
                                    .text_size(px(13.))
                                    .text_color(c(TEXT_MUTED))
                                    .child(cell.clone())
                            })),
                    );
                }
                table
            }
            Block::Rule => div().my(px(18.)).h(px(1.)).bg(c(BORDER)),
        }
    }

    fn render_center(&self, cx: &mut Context<Self>) -> Div {
        let content = if self.graph_open {
            self.render_graph(cx).into_any_element()
        } else if self.edit_mode {
            div()
                .id("editor-source")
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .child(
                    div()
                        .max_w(px(724.))
                        .mx_auto()
                        .px(px(24.))
                        .py(px(28.))
                        .font_family(FONT_MONO)
                        .text_size(px(14.))
                        .line_height(px(23.))
                        .text_color(c(TEXT))
                        .child(format!("{} ▌", self.edit_buffer)),
                )
                .into_any_element()
        } else if let Some(note) = self.active_note() {
            let blocks = markdown::parse(&note.content);
            div()
                .id("editor-reading")
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .child(
                    div()
                        .max_w(px(724.))
                        .mx_auto()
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
                .text_color(c(TEXT_FAINT))
                .child("未打开笔记")
                .into_any_element()
        };

        div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .bg(c(BG_PRIMARY))
            .child(self.render_tabs(cx))
            .child(content)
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
            .bg(c(BG_PRIMARY));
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
                            .bg(c(ACCENT))
                            .border_2()
                            .border_color(c(BG_PRIMARY)),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(TEXT_MUTED))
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
                .text_color(c(TEXT_FAINT))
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
            .child(icon_button("right-outline", "list", true))
            .child(icon_button("right-links", "link", false))
            .child(icon_button("right-tags", "tag", false));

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

        let mut outline = div().flex().flex_col().gap(px(1.)).child(section_title("大纲"));
        if let Some(note) = self.active_note() {
            for heading in vault::extract_headings(&note.content) {
                outline = outline.child(
                    div()
                        .pl(px((heading.level.saturating_sub(1)) as f32 * 14. + 6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .text_size(px(13.))
                        .text_color(c(if heading.level == 1 { TEXT } else { TEXT_MUTED }))
                        .child(heading.text),
                );
            }
        }
        scroll = scroll.child(outline);

        let mut backlinks = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .child(section_title("反向链接"));
        if let Some(note) = self.active_note() {
            let links = self.vault.backlinks(&note.rel_path.clone());
            if links.is_empty() {
                backlinks = backlinks.child(
                    div()
                        .px(px(6.))
                        .py(px(2.))
                        .text_size(px(13.))
                        .text_color(c(TEXT_FAINT))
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
                        .hover(|s| s.bg(c(BG_HOVER)))
                        .child(icon("link", 13., c(ACCENT)))
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(c(TEXT_MUTED))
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
                    .bg(rgb(ACCENT_DEEP).opacity(0.16))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(ACCENT))
                            .child(format!("#{tag}")),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(c(TEXT_FAINT))
                            .child(count.to_string()),
                    ),
            );
        }
        scroll = scroll.child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(section_title("标签"))
                .child(chips),
        );

        div()
            .w(px(280.))
            .flex_none()
            .flex()
            .flex_col()
            .bg(c(BG_SECONDARY))
            .border_l_1()
            .border_color(c(BORDER))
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
            .bg(c(BG_PRIMARY_ALT))
            .border_t_1()
            .border_color(c(BORDER))
            .text_size(px(12.))
            .text_color(c(TEXT_MUTED))
            .child(div().child(format!("{} 篇笔记", self.vault.notes.len())));
        if !self.status_msg.is_empty() {
            bar = bar.child(div().text_color(c(ACCENT)).child(self.status_msg.clone()));
        }
        bar = bar.child(div().flex_1());
        for item in &self.registry.status {
            bar = bar.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(icon("sparkles", 12., c(ACCENT)))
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
                    .when(selected, |d| d.bg(rgb(ACCENT_DEEP).opacity(0.30)))
                    .hover(|s| s.bg(c(BG_HOVER)))
                    .child(icon(
                        match self.palette_mode {
                            PaletteMode::Commands => "command",
                            PaletteMode::Notes => "file",
                        },
                        15.,
                        c(if selected { ACCENT } else { TEXT_FAINT }),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(14.))
                            .text_color(c(TEXT))
                            .child(title.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(TEXT_FAINT))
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
                    .text_color(c(TEXT_FAINT))
                    .child("无匹配结果"),
            );
        }

        div()
            .absolute()
            .inset_0()
            .flex()
            .justify_center()
            .items_start()
            .bg(rgb(0x000000).opacity(0.45))
            .child(
                div()
                    .mt(px(90.))
                    .w(px(560.))
                    .flex()
                    .flex_col()
                    .rounded(px(12.))
                    .bg(c(0x2a2a2a))
                    .border_1()
                    .border_color(c(0x404040))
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
                            .border_color(c(BORDER))
                            .child(icon("search", 17., c(TEXT_MUTED)))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(15.))
                                    .text_color(c(if self.palette_query.is_empty() {
                                        TEXT_FAINT
                                    } else {
                                        TEXT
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
                                    .bg(c(BG_ACTIVE))
                                    .text_size(px(11.))
                                    .text_color(c(TEXT_MUTED))
                                    .child("esc"),
                            ),
                    )
                    .child(list)
                    .child(
                        div()
                            .px(px(16.))
                            .py(px(8.))
                            .border_t_1()
                            .border_color(c(BORDER))
                            .text_size(px(11.))
                            .text_color(c(TEXT_FAINT))
                            .child("↑↓ 选择 · Enter 执行 · 命令来自核心与插件注册表"),
                    ),
            )
    }
}

fn section_title(text: &str) -> Div {
    div()
        .pb(px(6.))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c(TEXT_FAINT))
        .child(text.to_string())
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
        div()
            .id("root")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.on_key(event, cx);
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(c(BG_PRIMARY))
            .font_family(FONT)
            .text_color(c(TEXT))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .child(self.render_ribbon(cx))
                    .when(self.left_visible, |d| d.child(self.render_left(cx)))
                    .child(self.render_center(cx))
                    .when(self.right_visible, |d| d.child(self.render_right(cx))),
            )
            .child(self.render_status_bar())
            .when(self.palette_open, |d| d.child(self.render_palette(cx)))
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

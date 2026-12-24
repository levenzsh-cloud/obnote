//! Declarative Schema UI renderer for plugin views/settings/code blocks.
//!
//! Plugins return JSON trees; the host renders them with native GPUI
//! components and theme tokens, so plugin UI follows dark/light themes
//! and can never run arbitrary UI code. Interactions call back into the
//! plugin via `on_event` (see docs/plugin-sdk.md for the node table).
//! Unknown nodes degrade to a placeholder instead of crashing.

use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use gpui::{
    div, img, point, prelude::*, px, rgb, App, Context, Div, FontWeight, Render, ScrollHandle,
    SharedString, Stateful, Window,
};
use serde_json::{json, Value};

/// Theme tokens the renderer needs (mirrors the app Theme).
#[derive(Clone)]
pub struct SchemaTheme {
    pub bg_primary: u32,
    pub bg_secondary: u32,
    pub bg_hover: u32,
    pub bg_active: u32,
    pub border: u32,
    pub text: u32,
    pub text_muted: u32,
    pub text_faint: u32,
    pub accent: u32,
    pub accent_deep: u32,
    /// Code block / inline code colors (Markdown node).
    pub code_bg: u32,
    pub code_fg: u32,
    pub inline_code_bg: u32,
    pub inline_code_fg: u32,
    /// Tooltip pill colors (mirror the app modal tokens).
    pub modal_bg: u32,
    pub modal_border: u32,
    /// Interface font size (外观 slider) for 13px-at-default text.
    pub ui_font_size: f32,
    /// Vault root for resolving `image` node srcs (vault-relative
    /// paths). `None` renders image nodes as placeholders.
    pub vault_root: Option<PathBuf>,
}

struct SchemaTooltip {
    text: String,
    bg: u32,
    fg: u32,
    border: u32,
}

impl Render for SchemaTooltip {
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

/// Obsidian-style tooltip (500ms) for plugin sidebar controls:
/// every interactive schema node shows its `tooltip` field, or
/// falls back to its label/hint so plugin UI is never mute.
pub(crate) fn with_tooltip(el: Stateful<Div>, t: &SchemaTheme, text: &str) -> Stateful<Div> {
    if text.is_empty() {
        return el;
    }
    let (text, bg, fg, border) = (text.to_string(), t.modal_bg, t.text, t.modal_border);
    el.tooltip(move |_, cx| {
        cx.new(|_| SchemaTooltip {
            text: text.clone(),
            bg,
            fg,
            border,
        })
        .into()
    })
    .tooltip_show_delay(std::time::Duration::from_millis(500))
}

pub(crate) fn tooltip_of(node: &Value, fallback: &str) -> String {
    let tip = s(node, "tooltip");
    if tip.is_empty() {
        fallback.to_string()
    } else {
        tip.to_string()
    }
}

/// (event_id, payload) sink; the app routes it to the owning plugin.
/// Input focus is reported as event `__focus_input` with
/// `{event, value}` so the app owns the editing buffer.
pub type EventHandler = Rc<dyn Fn(String, Value, &mut Window, &mut App)>;

/// Which schema text node owns the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SchemaInputMode {
    #[default]
    Input,
    Textarea,
    /// Inline edit: Enter commits, Esc cancels (eventCancel).
    Editable,
    /// Chat composer: Enter submits and keeps focus with a
    /// cleared buffer, Shift+Enter inserts a newline.
    Composer,
}

/// App-owned text-input state for schema `input`/`textarea`/
/// `editable` nodes. The buffer is a real `editor::EditorState`
/// so selection, undo and IME composition (marked text) are the
/// editor kernel's, routed through `EntityInputHandler` in the
/// app layer exactly like the note editor and AI input.
pub struct SchemaInputState {
    /// Event id of the focused input node, if any.
    pub focused_event: Option<String>,
    /// Editable only: event fired on Esc cancel.
    pub cancel_event: Option<String>,
    pub editor: crate::editor::EditorState,
    pub mode: SchemaInputMode,
    /// Value at focus time (editable no-change commit check).
    pub original: String,
}

impl Default for SchemaInputState {
    fn default() -> Self {
        SchemaInputState {
            focused_event: None,
            cancel_event: None,
            editor: crate::editor::EditorState::new(String::new()),
            mode: SchemaInputMode::Input,
            original: String::new(),
        }
    }
}

impl SchemaInputState {
    pub fn is_focused(&self) -> bool {
        self.focused_event.is_some()
    }

    /// Focus a node: fresh editor seeded with its value, caret at
    /// the end (editable selects nothing; typing appends/replaces
    /// via selection keys, Obsidian inline-edit behaviour).
    pub fn focus(
        &mut self,
        event: String,
        cancel_event: Option<String>,
        value: String,
        mode: SchemaInputMode,
    ) {
        self.original = value.clone();
        self.editor = crate::editor::EditorState::new(value);
        let end = self.editor.text.len();
        self.editor.anchor = end;
        self.editor.head = end;
        self.focused_event = Some(event);
        self.cancel_event = cancel_event;
        self.mode = mode;
    }

    pub fn blur(&mut self) {
        self.focused_event = None;
        self.cancel_event = None;
    }

    /// Render-only copy for closures that outlive the render call
    /// (VirtualList rows are built during GPUI layout). Undo
    /// stacks are not carried; the snapshot never edits.
    pub fn snapshot(&self) -> SchemaInputState {
        let mut editor = crate::editor::EditorState::new(self.editor.text.clone());
        editor.anchor = self.editor.anchor;
        editor.head = self.editor.head;
        editor.extra = self.editor.extra.clone();
        editor.marked = self.editor.marked.clone();
        editor.dirty = self.editor.dirty;
        SchemaInputState {
            focused_event: self.focused_event.clone(),
            cancel_event: self.cancel_event.clone(),
            editor,
            mode: self.mode,
            original: self.original.clone(),
        }
    }
}

pub(crate) fn c(hex: u32) -> gpui::Hsla {
    rgb(hex).into()
}

pub(crate) fn s<'a>(node: &'a Value, key: &str) -> &'a str {
    node.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

fn children(node: &Value) -> Vec<Value> {
    node.get("children")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
}

pub(crate) fn disabled_of(node: &Value) -> bool {
    node.get("disabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// Cross-axis alignment from `style.align`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Align {
    Start,
    Center,
    End,
    Stretch,
}

/// Restricted `style` subset a node may carry (TSX plugins map JSX
/// props onto these). Every field optional; invalid values are
/// dropped during parsing, numbers clamped, so a hostile or buggy
/// plugin can never break layout or crash the renderer.
#[derive(Clone, Default)]
struct NodeStyle {
    gap: Option<f32>,
    padding: Option<f32>,
    font_size: Option<f32>,
    color: Option<u32>,
    weight: Option<FontWeight>,
    align: Option<Align>,
    // Layout extension (calendar slice): enough for equal-width
    // columns, right-aligned bubbles and fixed cells, still a
    // clamped subset — no arbitrary CSS.
    /// >0 → flex_1 (share remaining space); 0 → flex_none.
    flex: Option<f32>,
    width: Option<f32>,
    height: Option<f32>,
    background: Option<u32>,
    radius: Option<f32>,
    border: bool,
    align_self: Option<Align>,
    justify: Option<Justify>,
    text_align: Option<TextAlign>,
    /// `style.overflow: "scroll"` — own vertical scroll area
    /// (chat message list inside a fixed-height column).
    overflow_scroll: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Justify {
    Start,
    Center,
    End,
    Between,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TextAlign {
    Left,
    Center,
    Right,
}

/// Numeric style value (JSON number, or numeric string like "12"
/// / "12px" from JSX props), clamped to `lo..=hi`. Non-finite or
/// unparsable values are ignored.
pub(crate) fn clamp_num(value: Option<&Value>, lo: f32, hi: f32) -> Option<f32> {
    let raw = match value? {
        Value::Number(n) => n.as_f64()? as f32,
        Value::String(text) => text.trim().trim_end_matches("px").trim().parse().ok()?,
        _ => return None,
    };
    raw.is_finite().then(|| raw.clamp(lo, hi))
}

/// `style.color`: theme token name or `#rrggbb`.
fn parse_color(value: &Value, t: &SchemaTheme) -> Option<u32> {
    let text = value.as_str()?.trim();
    match text {
        "accent" => Some(t.accent),
        "muted" => Some(t.text_muted),
        "faint" => Some(t.text_faint),
        "text" => Some(t.text),
        _ => {
            let hex = text.strip_prefix('#')?;
            (hex.len() == 6)
                .then(|| u32::from_str_radix(hex, 16).ok())
                .flatten()
        }
    }
}

fn parse_weight(value: &Value) -> Option<FontWeight> {
    match value.as_str()?.trim() {
        "bold" => Some(FontWeight::BOLD),
        "semibold" => Some(FontWeight::SEMIBOLD),
        "normal" => Some(FontWeight::NORMAL),
        _ => None,
    }
}

fn parse_align(value: &Value) -> Option<Align> {
    match value.as_str()?.trim() {
        "start" => Some(Align::Start),
        "center" => Some(Align::Center),
        "end" => Some(Align::End),
        "stretch" => Some(Align::Stretch),
        _ => None,
    }
}

/// `style.background`: surface token name or `#rrggbb`.
fn parse_background(value: &Value, t: &SchemaTheme) -> Option<u32> {
    match value.as_str()?.trim() {
        "primary" => Some(t.bg_primary),
        "secondary" => Some(t.bg_secondary),
        "hover" => Some(t.bg_hover),
        "active" => Some(t.bg_active),
        "accent" => Some(t.accent_deep),
        _ => parse_color(value, t),
    }
}

fn style_of(node: &Value, t: &SchemaTheme) -> NodeStyle {
    let Some(style) = node.get("style").filter(|v| v.is_object()) else {
        return NodeStyle::default();
    };
    NodeStyle {
        gap: clamp_num(style.get("gap"), 0., 64.),
        padding: clamp_num(style.get("padding"), 0., 64.),
        font_size: clamp_num(style.get("fontSize"), 10., 32.),
        color: style.get("color").and_then(|v| parse_color(v, t)),
        weight: style.get("weight").and_then(parse_weight),
        align: style.get("align").and_then(parse_align),
        flex: clamp_num(style.get("flex"), 0., 8.),
        width: clamp_num(style.get("width"), 0., 1600.),
        height: clamp_num(style.get("height"), 0., 1600.),
        background: style.get("background").and_then(|v| parse_background(v, t)),
        radius: clamp_num(style.get("radius"), 0., 32.),
        border: style
            .get("border")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        align_self: style.get("alignSelf").and_then(parse_align),
        justify: style.get("justify").and_then(|v| match v.as_str()?.trim() {
            "start" => Some(Justify::Start),
            "center" => Some(Justify::Center),
            "end" => Some(Justify::End),
            "between" => Some(Justify::Between),
            _ => None,
        }),
        text_align: style
            .get("textAlign")
            .and_then(|v| match v.as_str()?.trim() {
                "left" => Some(TextAlign::Left),
                "center" => Some(TextAlign::Center),
                "right" => Some(TextAlign::Right),
                _ => None,
            }),
        overflow_scroll: matches!(
            style
                .get("overflow")
                .and_then(|v| v.as_str())
                .map(|s| s.trim()),
            Some("scroll") | Some("auto")
        ),
    }
}

thread_local! {
    /// Scroll handles for `style.overflow: "scroll"` nodes, keyed
    /// by plugin/view/path (renderer is stateless; same pattern
    /// as the drag session). Handles survive re-renders so the
    /// scroll position is stable while streaming updates land.
    static SCROLL_HANDLES: std::cell::RefCell<
        std::collections::HashMap<String, (ScrollHandle, u64)>,
    > = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// Wrap a node in its own vertical scroll area. `pinBottom`
/// (number prop): when it changes, scroll to the bottom — chat
/// plugins bump it on send / stream chunks. The plugin controls
/// the policy; the host only owns the handle.
fn apply_overflow_scroll(
    rendered: Div,
    style: &NodeStyle,
    node: &Value,
    scope: SchemaScope,
    path: &str,
) -> Div {
    let key = format!("{}/{}/{}", scope.plugin, scope.view, path);
    let pin = node.get("pinBottom").and_then(|v| v.as_u64());
    let handle = SCROLL_HANDLES.with(|handles| {
        let mut handles = handles.borrow_mut();
        let entry = handles
            .entry(key)
            .or_insert_with(|| (ScrollHandle::new(), 0));
        if let Some(pin) = pin {
            if pin != entry.1 {
                entry.1 = pin;
                // GPUI clamps to the real max offset in layout.
                entry.0.set_offset(point(px(0.), px(-1_000_000.)));
            }
        }
        entry.0.clone()
    });
    div()
        .flex()
        .flex_col()
        .min_h(px(0.))
        .when(style.flex.map(|f| f > 0.).unwrap_or(false), |d| d.flex_1())
        .child(
            rendered
                .id(SharedString::from(format!("schema-scroll-{path}")))
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .track_scroll(&handle),
        )
}

/// Box/layout part of the style subset, applied to every node's
/// root element after rendering: flex share, fixed size,
/// background, radius, border, self alignment, main-axis
/// distribution and text alignment.
fn apply_box_style(el: Div, style: &NodeStyle, t: &SchemaTheme) -> Div {
    let el = el
        .when_some(style.flex, |d, flex| {
            if flex > 0. {
                d.flex_1().min_w(px(0.))
            } else {
                d.flex_none()
            }
        })
        .when_some(style.width, |d, w| d.w(px(w)))
        .when_some(style.height, |d, h| d.h(px(h)))
        .when_some(style.background, |d, bg| d.bg(c(bg)))
        .when_some(style.radius, |d, r| d.rounded(px(r)))
        .when(style.border, |d| d.border_1().border_color(c(t.border)));
    let el = match style.align_self {
        Some(Align::Start) => el.self_start(),
        Some(Align::Center) => el.self_center(),
        Some(Align::End) => el.self_end(),
        Some(Align::Stretch) => el.self_stretch(),
        None => el,
    };
    let el = match style.justify {
        Some(Justify::Start) => el.justify_start(),
        Some(Justify::Center) => el.justify_center(),
        Some(Justify::End) => el.justify_end(),
        Some(Justify::Between) => el.justify_between(),
        None => el,
    };
    match style.text_align {
        Some(TextAlign::Left) => el.text_left(),
        Some(TextAlign::Center) => el.text_center(),
        Some(TextAlign::Right) => el.text_right(),
        None => el,
    }
}

/// Container style (column/row/card): gap/padding override the node
/// defaults, align sets the cross axis. Without `style.align` a row
/// keeps its historical `items_center`; a column keeps the flex
/// default (stretch).
fn apply_container_style(el: Div, style: &NodeStyle, column: bool) -> Div {
    let el = el
        .when_some(style.gap, |d, gap| d.gap(px(gap)))
        .when_some(style.padding, |d, padding| d.p(px(padding)));
    match style.align {
        Some(Align::Start) => el.items_start(),
        Some(Align::Center) => el.items_center(),
        Some(Align::End) => el.items_end(),
        Some(Align::Stretch) => el.items_stretch(),
        None if column => el,
        None => el.items_center(),
    }
}

/// Text style (text/heading): fontSize/color/weight override the
/// node defaults when present.
fn apply_text_style(el: Div, style: &NodeStyle) -> Div {
    el.when_some(style.font_size, |d, size| d.text_size(px(size)))
        .when_some(style.color, |d, color| d.text_color(c(color)))
        .when_some(style.weight, |d, weight| d.font_weight(weight))
}

pub(crate) fn is_remote_src(src: &str) -> bool {
    src.starts_with("http://") || src.starts_with("https://")
}

/// Resolve a vault-relative image src inside the vault root.
/// Absolute paths, `..` escapes and symlink components are
/// rejected (plugin-supplied srcs are untrusted); the file must
/// exist. Returns `None` to degrade to a placeholder.
pub(crate) fn resolve_vault_image(root: Option<&Path>, src: &str) -> Option<PathBuf> {
    let root = root?;
    let rel = Path::new(src.trim().trim_start_matches("./"));
    let mut path = root.to_path_buf();
    let mut parts = 0;
    for component in rel.components() {
        match component {
            Component::Normal(part) => {
                path.push(part);
                parts += 1;
                if std::fs::symlink_metadata(&path)
                    .map(|meta| meta.file_type().is_symlink())
                    .unwrap_or(false)
                {
                    return None;
                }
            }
            Component::CurDir => {}
            _ => return None,
        }
    }
    (parts > 0 && path.is_file()).then_some(path)
}

/// Optional `image.width`, clamped so a plugin cannot blow up the
/// sidebar; absent/invalid means natural size (capped by max_w_full).
fn image_width(node: &Value) -> Option<f32> {
    clamp_num(node.get("width"), 16., 1200.)
}

/// Placeholder for remote/missing/unresolvable images: alt text (or
/// a generic label) plus the src, so the node is never mute. No
/// network loading happens here by design.
fn image_placeholder(t: &SchemaTheme, alt: &str, detail: &str, width: Option<f32>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(8.))
        .bg(c(t.bg_secondary))
        .border_1()
        .border_color(c(t.border))
        .when_some(width, |d, w| d.w(px(w)).max_w_full())
        .child(
            div()
                .text_size(px(12.))
                .text_color(c(t.text_muted))
                .child(if alt.is_empty() {
                    "图片".to_string()
                } else {
                    alt.to_string()
                }),
        )
        .when(!detail.is_empty(), |d| {
            d.child(
                div()
                    .text_size(px(11.))
                    .text_color(c(t.text_faint))
                    .child(detail.to_string()),
            )
        })
}

const MAX_DEPTH: usize = 32;
const MAX_CHILDREN: usize = 200;

/// Which plugin view a schema tree belongs to. Drag payloads
/// only flow back to this plugin (see schema_drag).
#[derive(Clone, Copy)]
pub struct SchemaScope<'a> {
    pub plugin: &'a str,
    pub view: &'a str,
}

pub fn render_schema(
    node: &Value,
    theme: &SchemaTheme,
    input: &SchemaInputState,
    handler: &EventHandler,
    scope: SchemaScope,
) -> Div {
    render_node(node, theme, input, handler, scope, "root", 0)
}

pub(crate) fn render_node(
    node: &Value,
    t: &SchemaTheme,
    input: &SchemaInputState,
    handler: &EventHandler,
    scope: SchemaScope,
    path: &str,
    depth: usize,
) -> Div {
    if depth > MAX_DEPTH {
        return placeholder(t, "嵌套过深");
    }
    let kind = s(node, "type");
    let render_kids = |node: &Value, column: bool| -> Div {
        let mut container = div().flex().gap(px(8.));
        if column {
            container = container.flex_col();
        } else {
            container = container.flex_wrap();
        }
        container = apply_container_style(container, &style_of(node, t), column);
        for (i, child) in children(node).into_iter().take(MAX_CHILDREN).enumerate() {
            container = container.child(render_node(
                &child,
                t,
                input,
                handler,
                scope,
                &format!("{path}-{i}"),
                depth + 1,
            ));
        }
        container
    };
    let rendered = match kind {
        "calendar" => crate::schema_calendar::render_calendar(node, t, handler, scope, path),
        "menu" => crate::schema_popover::render_menu_trigger(node, t, handler, path),
        "date-picker" => crate::schema_popover::render_date_picker_trigger(node, t, handler, path),
        "editable" => crate::schema_popover::render_editable(node, t, input, handler, path),
        "markdown" => crate::schema_markdown::render_markdown(node, t, handler, scope, path),
        "composer" => crate::schema_popover::render_composer(node, t, input, handler, path),
        "virtual-list" => {
            crate::schema_virtual::render_virtual_list(node, t, input, handler, scope, path, depth)
        }
        "column" => render_kids(node, true),
        "row" => render_kids(node, false),
        "card" => {
            let mut card = div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(12.))
                .rounded(px(8.))
                .bg(c(t.bg_secondary))
                .border_1()
                .border_color(c(t.border));
            card = apply_container_style(card, &style_of(node, t), true);
            if !s(node, "title").is_empty() {
                card = card.child(
                    div()
                        .text_size(px(t.ui_font_size))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(t.text))
                        .child(s(node, "title").to_string()),
                );
            }
            for (i, child) in children(node).into_iter().take(MAX_CHILDREN).enumerate() {
                card = card.child(render_node(
                    &child,
                    t,
                    input,
                    handler,
                    scope,
                    &format!("{path}-{i}"),
                    depth + 1,
                ));
            }
            card
        }
        "heading" => {
            let level = node.get("level").and_then(|v| v.as_u64()).unwrap_or(2);
            let size = match level {
                1 => 20.,
                2 => 16.,
                _ => 14.,
            };
            apply_text_style(
                div()
                    .text_size(px(size))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(t.text)),
                &style_of(node, t),
            )
            .child(text_of(node))
        }
        "text" => {
            let muted = node.get("muted").and_then(|v| v.as_bool()).unwrap_or(false);
            // `size` sets the base size; style.fontSize wins over it.
            // Line height only grows for an explicitly sized node, so
            // default text keeps its historical 19px leading.
            let style = style_of(node, t);
            let explicit = style
                .font_size
                .or_else(|| clamp_num(node.get("size"), 10., 32.));
            let size = explicit.unwrap_or(t.ui_font_size);
            let line_height = explicit.map_or(19., |size| (size * 1.45).max(19.));
            apply_text_style(
                div()
                    .text_size(px(size))
                    .line_height(px(line_height))
                    .text_color(c(if muted { t.text_muted } else { t.text })),
                &style,
            )
            .child(text_of(node))
        }
        "badge" => div().flex().child(
            div()
                .px(px(8.))
                .py(px(2.))
                .rounded_full()
                .bg(rgb(t.accent_deep).opacity(0.16))
                .text_size(px(11.))
                .text_color(c(t.accent))
                .child(text_of(node)),
        ),
        "divider" => div().h(px(1.)).my(px(2.)).bg(c(t.border)),
        "progress" => {
            let raw = node.get("value").and_then(|v| v.as_f64()).unwrap_or(0.);
            let frac = if raw > 1. { raw / 100. } else { raw }.clamp(0., 1.) as f32;
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .when(!s(node, "label").is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(t.text_muted))
                            .child(s(node, "label").to_string()),
                    )
                })
                .child(
                    div()
                        .h(px(6.))
                        .rounded_full()
                        .bg(c(t.bg_active))
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(frac))
                                .rounded_full()
                                .bg(c(t.accent_deep)),
                        ),
                )
        }
        "button" => {
            let primary = s(node, "variant") == "primary";
            let disabled = disabled_of(node);
            let event = s(node, "event").to_string();
            let payload = node.get("payload").cloned().unwrap_or_else(|| json!({}));
            let handler = handler.clone();
            let tip = tooltip_of(node, s(node, "label"));
            div().flex().child(with_tooltip(
                div()
                    .id(SharedString::from(format!("schema-{path}")))
                    .px(px(12.))
                    .py(px(5.))
                    .rounded(px(6.))
                    .text_size(px(t.ui_font_size))
                    .when(primary, |d| d.bg(c(t.accent_deep)).text_color(c(0xffffff)))
                    .when(!primary, |d| {
                        d.bg(c(t.bg_hover))
                            .border_1()
                            .border_color(c(t.border))
                            .text_color(c(t.text))
                    })
                    .when(disabled, |d| d.opacity(0.45))
                    .when(!disabled, |d| d.hover(|st| st.opacity(0.85)))
                    .child(if s(node, "label").is_empty() {
                        text_of(node)
                    } else {
                        s(node, "label").to_string()
                    })
                    .on_click(move |_, window, cx| {
                        if !disabled && !event.is_empty() {
                            handler(event.clone(), payload.clone(), window, cx);
                        }
                    }),
                t,
                &tip,
            ))
        }
        "toggle" => {
            let checked = node
                .get("checked")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let disabled = disabled_of(node);
            let event = s(node, "event").to_string();
            let handler = handler.clone();
            let tip = tooltip_of(node, s(node, "label"));
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .when(disabled, |d| d.opacity(0.45))
                .child(with_tooltip(
                    div()
                        .id(SharedString::from(format!("schema-{path}")))
                        .w(px(36.))
                        .h(px(20.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .px(px(2.))
                        .bg(c(if checked { t.accent_deep } else { t.bg_active }))
                        .when(checked, |d| d.justify_end())
                        .child(div().size(px(16.)).rounded_full().bg(c(0xffffff)))
                        .on_click(move |_, window, cx| {
                            if !disabled && !event.is_empty() {
                                handler(event.clone(), json!({"value": !checked}), window, cx);
                            }
                        }),
                    t,
                    &tip,
                ))
                .when(!s(node, "label").is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(t.ui_font_size))
                            .text_color(c(t.text))
                            .child(s(node, "label").to_string()),
                    )
                })
        }
        "image" => {
            let src = s(node, "src").trim().to_string();
            let alt = s(node, "alt").to_string();
            let width = image_width(node);
            if src.is_empty() {
                image_placeholder(t, &alt, "无图片地址", width)
            } else if is_remote_src(&src) {
                // No remote-image precedent in the app; never fetch
                // plugin-supplied URLs from the renderer.
                image_placeholder(t, &alt, &src, width)
            } else {
                match resolve_vault_image(t.vault_root.as_deref(), &src) {
                    Some(path) => div().flex().child(
                        img(path)
                            .when_some(width, |el, w| el.w(px(w)))
                            .max_w_full()
                            .rounded(px(8.)),
                    ),
                    None => image_placeholder(t, &alt, &src, width),
                }
            }
        }
        "checkbox" => {
            let checked = node
                .get("checked")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let disabled = disabled_of(node);
            let event = s(node, "event").to_string();
            // Payload passes through with `value` set to the new
            // checked state (same contract as toggle, plus payload).
            let mut payload = node.get("payload").cloned().unwrap_or_else(|| json!({}));
            match &mut payload {
                Value::Object(map) => {
                    map.insert("value".to_string(), json!(!checked));
                }
                _ => payload = json!({"value": !checked}),
            }
            let handler = handler.clone();
            let tip = tooltip_of(node, s(node, "label"));
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .when(disabled, |d| d.opacity(0.45))
                .child(with_tooltip(
                    div()
                        .id(SharedString::from(format!("schema-{path}")))
                        .size(px(16.))
                        .rounded(px(4.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(checked, |d| d.bg(c(t.accent_deep)))
                        .when(!checked, |d| {
                            d.bg(c(t.bg_primary)).border_1().border_color(c(t.border))
                        })
                        .when(!disabled, |d| d.hover(|st| st.opacity(0.85)))
                        .when(checked, |d| {
                            d.child(div().text_size(px(11.)).text_color(c(0xffffff)).child("✓"))
                        })
                        .on_click(move |_, window, cx| {
                            if !disabled && !event.is_empty() {
                                handler(event.clone(), payload.clone(), window, cx);
                            }
                        }),
                    t,
                    &tip,
                ))
                .when(!s(node, "label").is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(t.ui_font_size))
                            .text_color(c(t.text))
                            .child(s(node, "label").to_string()),
                    )
                })
        }
        "input" | "textarea" => {
            let event = s(node, "event").to_string();
            let disabled = disabled_of(node);
            let focused = !disabled
                && input.focused_event.as_deref() == Some(event.as_str())
                && !event.is_empty();
            let value = s(node, "value").to_string();
            let placeholder = s(node, "placeholder").to_string();
            let tip = tooltip_of(
                node,
                if s(node, "label").is_empty() {
                    &placeholder
                } else {
                    s(node, "label")
                },
            );
            let handler = handler.clone();
            let multiline = kind == "textarea";
            let mode = if multiline { "textarea" } else { "input" };
            // Focused: the editor kernel buffer (selection / IME
            // marked text / caret). Unfocused: the node's value.
            let body = if focused {
                crate::schema_popover::render_editor_text(
                    &input.editor,
                    t,
                    &placeholder,
                    t.ui_font_size,
                )
            } else {
                div()
                    .text_size(px(t.ui_font_size))
                    .line_height(px(19.))
                    .text_color(c(if value.is_empty() {
                        t.text_faint
                    } else {
                        t.text
                    }))
                    .child(if value.is_empty() {
                        placeholder.clone()
                    } else {
                        value.clone()
                    })
            };
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .when(disabled, |d| d.opacity(0.45))
                .when(!s(node, "label").is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(t.text_muted))
                            .child(s(node, "label").to_string()),
                    )
                })
                .child(with_tooltip(
                    div()
                        .id(SharedString::from(format!("schema-{path}")))
                        .px(px(10.))
                        .py(px(6.))
                        .when(multiline, |d| d.min_h(px(64.)))
                        .rounded(px(6.))
                        .when(!disabled, |d| d.cursor_text())
                        .bg(c(t.bg_primary))
                        .border_1()
                        .border_color(c(if focused { t.accent } else { t.border }))
                        .child(body)
                        .on_click(move |click, window, cx| {
                            if !disabled && !event.is_empty() {
                                handler(
                                    "__focus_input".to_string(),
                                    json!({
                                        "event": event,
                                        "value": value,
                                        "mode": mode,
                                        "x": f32::from(click.position().x),
                                        "y": f32::from(click.position().y),
                                    }),
                                    window,
                                    cx,
                                );
                            }
                        }),
                    t,
                    &tip,
                ))
        }
        "select" => {
            let event = s(node, "event").to_string();
            let disabled = disabled_of(node);
            let current = s(node, "value").to_string();
            let options = node
                .get("options")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let mut row = div()
                .flex()
                .flex_wrap()
                .gap(px(6.))
                .items_center()
                .when(disabled, |d| d.opacity(0.45));
            if !s(node, "label").is_empty() {
                row = row.child(
                    div()
                        .text_size(px(12.))
                        .text_color(c(t.text_muted))
                        .child(s(node, "label").to_string()),
                );
            }
            for (i, option) in options.into_iter().take(24).enumerate() {
                let (value, label) = match &option {
                    Value::String(text) => (text.clone(), text.clone()),
                    _ => (
                        s(&option, "value").to_string(),
                        if s(&option, "label").is_empty() {
                            s(&option, "value").to_string()
                        } else {
                            s(&option, "label").to_string()
                        },
                    ),
                };
                let selected = value == current;
                let handler = handler.clone();
                let event = event.clone();
                let tip = tooltip_of(&option, &label);
                row = row.child(with_tooltip(
                    div()
                        .id(SharedString::from(format!("schema-{path}-{i}")))
                        .px(px(10.))
                        .py(px(4.))
                        .rounded(px(6.))
                        .text_size(px(12.))
                        .when(selected, |d| d.bg(c(t.accent_deep)).text_color(c(0xffffff)))
                        .when(!selected, |d| {
                            d.bg(c(t.bg_hover)).text_color(c(t.text_muted))
                        })
                        .child(label)
                        .on_click(move |_, window, cx| {
                            if !disabled && !event.is_empty() {
                                handler(event.clone(), json!({"value": value}), window, cx);
                            }
                        }),
                    t,
                    &tip,
                ));
            }
            row
        }
        "list" => {
            let items = node
                .get("items")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let mut list = div().flex().flex_col().gap(px(2.));
            for (i, item) in items.into_iter().take(MAX_CHILDREN).enumerate() {
                match &item {
                    Value::String(text) => {
                        list = list.child(
                            div()
                                .px(px(8.))
                                .py(px(4.))
                                .text_size(px(t.ui_font_size))
                                .text_color(c(t.text))
                                .child(text.clone()),
                        );
                    }
                    Value::Object(_) if item.get("type").is_some() => {
                        list = list.child(render_node(
                            &item,
                            t,
                            input,
                            handler,
                            scope,
                            &format!("{path}-{i}"),
                            depth + 1,
                        ));
                    }
                    Value::Object(_) => {
                        let event = s(&item, "event").to_string();
                        let payload = item.get("payload").cloned().unwrap_or_else(|| json!({}));
                        let handler = handler.clone();
                        let clickable = !event.is_empty();
                        let tip = tooltip_of(
                            &item,
                            if s(&item, "hint").is_empty() {
                                s(&item, "label")
                            } else {
                                s(&item, "hint")
                            },
                        );
                        list = list.child(with_tooltip(
                            div()
                                .id(SharedString::from(format!("schema-{path}-{i}")))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .px(px(8.))
                                .py(px(5.))
                                .rounded(px(6.))
                                .when(clickable, |d| d.hover(|st| st.bg(c(t.bg_hover))))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .text_size(px(t.ui_font_size))
                                        .text_color(c(t.text))
                                        .child(if s(&item, "label").is_empty() {
                                            text_of(&item)
                                        } else {
                                            s(&item, "label").to_string()
                                        }),
                                )
                                .when(!s(&item, "hint").is_empty(), |d| {
                                    d.child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(c(t.text_faint))
                                            .child(s(&item, "hint").to_string()),
                                    )
                                })
                                .on_click(move |_, window, cx| {
                                    if clickable {
                                        handler(event.clone(), payload.clone(), window, cx);
                                    }
                                }),
                            t,
                            &tip,
                        ));
                    }
                    _ => {}
                }
            }
            list
        }
        "table" => {
            let columns: Vec<String> = node
                .get("columns")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .map(|v| v.as_str().unwrap_or("").to_string())
                        .collect()
                })
                .unwrap_or_default();
            let rows = node
                .get("rows")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let mut table = div()
                .flex()
                .flex_col()
                .rounded(px(8.))
                .overflow_hidden()
                .border_1()
                .border_color(c(t.border));
            if !columns.is_empty() {
                table = table.child(div().flex().bg(c(t.bg_secondary)).children(
                    columns.iter().map(|col| {
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .px(px(10.))
                            .py(px(6.))
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text))
                            .child(col.clone())
                    }),
                ));
            }
            for row in rows.into_iter().take(MAX_CHILDREN) {
                let cells: Vec<String> = row
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|v| match v {
                                Value::String(text) => text.clone(),
                                other => other.to_string(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                table = table.child(
                    div()
                        .flex()
                        .border_t_1()
                        .border_color(c(t.border))
                        .children(cells.iter().map(|cell| {
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .px(px(10.))
                                .py(px(6.))
                                .text_size(px(12.))
                                .text_color(c(t.text_muted))
                                .child(cell.clone())
                        })),
                );
            }
            table
        }
        "" => placeholder(t, "空节点"),
        other => placeholder(t, &format!("未知节点类型 {other}")),
    };
    let style = style_of(node, t);
    let rendered = apply_box_style(rendered, &style, t);
    let rendered = if style.overflow_scroll {
        apply_overflow_scroll(rendered, &style, node, scope, path)
    } else {
        rendered
    };
    apply_drag(node, rendered, t, handler, scope, path)
}

/// Generic drag wiring: any node may declare `draggable`
/// (+ `dragPayload` / `dragLabel` / `eventDragStart` /
/// `eventDragEnd`) and/or `dropTarget` (+ `dropPayload` /
/// `eventDragOver` / `eventDrop`). The node is wrapped in a
/// stateful shell so GPUI drag primitives can attach; payloads
/// over the size cap disable drag for that node only.
fn apply_drag(
    node: &Value,
    rendered: Div,
    t: &SchemaTheme,
    handler: &EventHandler,
    scope: SchemaScope,
    path: &str,
) -> Div {
    let draggable = node
        .get("draggable")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let drop_target = node
        .get("dropTarget")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !draggable && !drop_target {
        return rendered;
    }
    let mut shell = div()
        .id(crate::schema_drag::drag_id(path))
        .flex()
        .flex_col()
        .child(rendered);
    if draggable {
        if let Some(payload) = crate::schema_drag::checked_payload(node, "dragPayload") {
            let label = {
                let label = s(node, "dragLabel");
                if label.is_empty() {
                    text_of(node)
                } else {
                    label.to_string()
                }
            };
            shell = crate::schema_drag::make_draggable(
                shell,
                crate::schema_drag::SchemaDrag::generic(scope.plugin, payload, label),
                crate::schema_drag::DragEvents {
                    view_id: scope.view.to_string(),
                    start_event: s(node, "eventDragStart").to_string(),
                    end_event: s(node, "eventDragEnd").to_string(),
                    handler: handler.clone(),
                },
                t,
            );
        }
    }
    if drop_target {
        if let Some(target) = crate::schema_drag::checked_payload(node, "dropPayload") {
            shell = crate::schema_drag::make_drop_target(
                shell,
                crate::schema_drag::DropSpec {
                    owner: scope.plugin.to_string(),
                    hover: crate::schema_drag::DragHover {
                        key: format!("node:{path}"),
                        day: None,
                        minutes: None,
                        all_day_zone: false,
                    },
                    drop_event: s(node, "eventDrop").to_string(),
                    over_event: s(node, "eventDragOver").to_string(),
                    target_payload: target,
                    handler: handler.clone(),
                },
                t,
                None,
            );
        }
    }
    div().flex().flex_col().min_w(px(0.)).child(shell)
}

fn text_of(node: &Value) -> String {
    for key in ["text", "value", "label", "title"] {
        if let Some(text) = node.get(key).and_then(|v| v.as_str()) {
            if !text.is_empty() {
                return text.to_string();
            }
        }
    }
    String::new()
}

fn placeholder(t: &SchemaTheme, message: &str) -> Div {
    div()
        .px(px(10.))
        .py(px(6.))
        .rounded(px(6.))
        .border_1()
        .border_color(c(t.border))
        .text_size(px(12.))
        .text_color(c(t.text_faint))
        .child(format!("插件 UI：{message}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme() -> SchemaTheme {
        SchemaTheme {
            bg_primary: 0x111111,
            bg_secondary: 0x222222,
            bg_hover: 0x333333,
            bg_active: 0x444444,
            border: 0x555555,
            text: 0xeeeeee,
            text_muted: 0xaaaaaa,
            text_faint: 0x777777,
            accent: 0x7c5cff,
            accent_deep: 0x5a3fd4,
            code_bg: 0x181818,
            code_fg: 0xdddddd,
            inline_code_bg: 0x2a2a2a,
            inline_code_fg: 0xffaa88,
            modal_bg: 0x1a1a1a,
            modal_border: 0x666666,
            ui_font_size: 13.,
            vault_root: None,
        }
    }

    #[test]
    fn style_numbers_clamp_and_tolerate_strings() {
        let t = theme();
        let style = style_of(
            &json!({"style": {"gap": 999, "padding": -4, "fontSize": "18px"}}),
            &t,
        );
        assert_eq!(style.gap, Some(64.));
        assert_eq!(style.padding, Some(0.));
        assert_eq!(style.font_size, Some(18.));
        let style = style_of(&json!({"style": {"fontSize": 4}}), &t);
        assert_eq!(style.font_size, Some(10.));
    }

    #[test]
    fn style_invalid_values_are_ignored() {
        let t = theme();
        let style = style_of(
            &json!({"style": {
                "gap": "wide", "color": "red", "weight": "heavy", "align": "middle"
            }}),
            &t,
        );
        assert_eq!(style.gap, None);
        assert_eq!(style.color, None);
        assert!(style.weight.is_none());
        assert_eq!(style.align, None);
        // No style object at all: everything unset.
        let style = style_of(&json!({"type": "text"}), &t);
        assert_eq!(style.gap, None);
        assert_eq!(style.font_size, None);
    }

    #[test]
    fn style_color_tokens_and_hex() {
        let t = theme();
        assert_eq!(parse_color(&json!("accent"), &t), Some(t.accent));
        assert_eq!(parse_color(&json!("muted"), &t), Some(t.text_muted));
        assert_eq!(parse_color(&json!("faint"), &t), Some(t.text_faint));
        assert_eq!(parse_color(&json!("text"), &t), Some(t.text));
        assert_eq!(parse_color(&json!("#ff8800"), &t), Some(0xff8800));
        assert_eq!(parse_color(&json!("#fff"), &t), None);
        assert_eq!(parse_color(&json!("#zzzzzz"), &t), None);
        assert_eq!(parse_color(&json!(42), &t), None);
    }

    #[test]
    fn style_weight_and_align_tokens() {
        assert_eq!(
            parse_weight(&json!("bold")).map(|w| w.0),
            Some(FontWeight::BOLD.0)
        );
        assert_eq!(
            parse_weight(&json!("semibold")).map(|w| w.0),
            Some(FontWeight::SEMIBOLD.0)
        );
        assert_eq!(
            parse_weight(&json!("normal")).map(|w| w.0),
            Some(FontWeight::NORMAL.0)
        );
        assert_eq!(parse_align(&json!("start")), Some(Align::Start));
        assert_eq!(parse_align(&json!("stretch")), Some(Align::Stretch));
        assert_eq!(parse_align(&json!("baseline")), None);
    }

    #[test]
    fn image_src_classification_and_width_clamp() {
        assert!(is_remote_src("https://example.com/a.png"));
        assert!(is_remote_src("http://example.com/a.png"));
        assert!(!is_remote_src("attachments/a.png"));
        assert_eq!(image_width(&json!({"width": 320})), Some(320.));
        assert_eq!(image_width(&json!({"width": 99999})), Some(1200.));
        assert_eq!(image_width(&json!({"width": "wide"})), None);
        assert_eq!(image_width(&json!({})), None);
    }

    #[test]
    fn vault_image_resolution_is_confined() {
        // No root: placeholder path.
        assert_eq!(resolve_vault_image(None, "a.png"), None);
        let root =
            std::env::temp_dir().join(format!("obnote-schema-ui-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("attachments")).unwrap();
        std::fs::write(root.join("attachments/a.png"), b"png").unwrap();
        assert_eq!(
            resolve_vault_image(Some(&root), "attachments/a.png"),
            Some(root.join("attachments/a.png"))
        );
        assert_eq!(
            resolve_vault_image(Some(&root), "./attachments/a.png"),
            Some(root.join("attachments/a.png"))
        );
        // Escapes, absolute paths and missing files degrade.
        assert_eq!(resolve_vault_image(Some(&root), "../a.png"), None);
        assert_eq!(resolve_vault_image(Some(&root), "/etc/passwd"), None);
        assert_eq!(
            resolve_vault_image(Some(&root), "attachments/nope.png"),
            None
        );
        assert_eq!(resolve_vault_image(Some(&root), ""), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn disabled_flag_parsing() {
        assert!(disabled_of(&json!({"disabled": true})));
        assert!(!disabled_of(&json!({"disabled": false})));
        assert!(!disabled_of(&json!({})));
        assert!(!disabled_of(&json!({"disabled": "yes"})));
    }
}

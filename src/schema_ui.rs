//! Declarative Schema UI renderer for plugin views/settings/code blocks.
//!
//! Plugins return JSON trees; the host renders them with native GPUI
//! components and theme tokens, so plugin UI follows dark/light themes
//! and can never run arbitrary UI code. Interactions call back into the
//! plugin via `on_event` (see docs/plugin-sdk.md for the node table).
//! Unknown nodes degrade to a placeholder instead of crashing.

use std::rc::Rc;

use gpui::{
    div, prelude::*, px, rgb, App, Context, Div, FontWeight, Render, SharedString,
    Stateful, Window,
};
use serde_json::{json, Value};

/// Theme tokens the renderer needs (mirrors the app Theme).
#[derive(Clone, Copy)]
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
    /// Tooltip pill colors (mirror the app modal tokens).
    pub modal_bg: u32,
    pub modal_border: u32,
    /// Interface font size (外观 slider) for 13px-at-default text.
    pub ui_font_size: f32,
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
fn with_tooltip(el: Stateful<Div>, t: &SchemaTheme, text: &str) -> Stateful<Div> {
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

fn tooltip_of(node: &Value, fallback: &str) -> String {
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

/// App-owned text-input state for schema `input`/`textarea` nodes.
#[derive(Debug, Clone, Default)]
pub struct SchemaInputState {
    /// Event id of the focused input node, if any.
    pub focused_event: Option<String>,
    pub buffer: String,
}

fn c(hex: u32) -> gpui::Hsla {
    rgb(hex).into()
}

fn s<'a>(node: &'a Value, key: &str) -> &'a str {
    node.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

fn children(node: &Value) -> Vec<Value> {
    node.get("children")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
}

const MAX_DEPTH: usize = 32;
const MAX_CHILDREN: usize = 200;

pub fn render_schema(
    node: &Value,
    theme: &SchemaTheme,
    input: &SchemaInputState,
    handler: &EventHandler,
) -> Div {
    render_node(node, theme, input, handler, "root", 0)
}

fn render_node(
    node: &Value,
    t: &SchemaTheme,
    input: &SchemaInputState,
    handler: &EventHandler,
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
            container = container.items_center().flex_wrap();
        }
        for (i, child) in children(node).into_iter().take(MAX_CHILDREN).enumerate() {
            container = container.child(render_node(
                &child,
                t,
                input,
                handler,
                &format!("{path}-{i}"),
                depth + 1,
            ));
        }
        container
    };
    match kind {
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
            div()
                .text_size(px(size))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(t.text))
                .child(text_of(node))
        }
        "text" => {
            let muted = node.get("muted").and_then(|v| v.as_bool()).unwrap_or(false);
            div()
                .text_size(px(t.ui_font_size))
                .line_height(px(19.))
                .text_color(c(if muted { t.text_muted } else { t.text }))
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
                    .when(primary, |d| {
                        d.bg(c(t.accent_deep)).text_color(c(0xffffff))
                    })
                    .when(!primary, |d| {
                        d.bg(c(t.bg_hover))
                            .border_1()
                            .border_color(c(t.border))
                            .text_color(c(t.text))
                    })
                    .hover(|st| st.opacity(0.85))
                    .child(if s(node, "label").is_empty() {
                        text_of(node)
                    } else {
                        s(node, "label").to_string()
                    })
                    .on_click(move |_, window, cx| {
                        if !event.is_empty() {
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
            let event = s(node, "event").to_string();
            let handler = handler.clone();
            let tip = tooltip_of(node, s(node, "label"));
            div()
                .flex()
                .items_center()
                .gap(px(8.))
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
                            if !event.is_empty() {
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
        "input" | "textarea" => {
            let event = s(node, "event").to_string();
            let focused = input.focused_event.as_deref() == Some(event.as_str())
                && !event.is_empty();
            let value = if focused {
                input.buffer.clone()
            } else {
                s(node, "value").to_string()
            };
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
                .child(with_tooltip(
                    div()
                        .id(SharedString::from(format!("schema-{path}")))
                        .px(px(10.))
                        .py(px(6.))
                        .when(multiline, |d| d.min_h(px(64.)))
                        .rounded(px(6.))
                        .cursor_text()
                        .bg(c(t.bg_primary))
                        .border_1()
                        .border_color(c(if focused { t.accent } else { t.border }))
                        .text_size(px(t.ui_font_size))
                        .line_height(px(19.))
                        .text_color(c(if value.is_empty() {
                            t.text_faint
                        } else {
                            t.text
                        }))
                        .child(if value.is_empty() {
                            placeholder
                        } else if focused {
                            format!("{value}▏")
                        } else {
                            value.clone()
                        })
                        .on_click(move |_, window, cx| {
                            if !event.is_empty() {
                                handler(
                                    "__focus_input".to_string(),
                                    json!({"event": event, "value": value}),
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
            let current = s(node, "value").to_string();
            let options = node
                .get("options")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let mut row = div().flex().flex_wrap().gap(px(6.)).items_center();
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
                        .when(selected, |d| {
                            d.bg(c(t.accent_deep)).text_color(c(0xffffff))
                        })
                        .when(!selected, |d| {
                            d.bg(c(t.bg_hover)).text_color(c(t.text_muted))
                        })
                        .child(label)
                        .on_click(move |_, window, cx| {
                            if !event.is_empty() {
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
                                .when(clickable, |d| {
                                    d.hover(|st| st.bg(c(t.bg_hover)))
                                })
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
                table = table.child(
                    div().flex().bg(c(t.bg_secondary)).children(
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
                    ),
                );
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
    }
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

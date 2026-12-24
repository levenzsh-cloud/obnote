//! Host popover components for plugin Schema UI: `menu`,
//! `date-picker` and `editable` nodes.
//!
//! Like the Calendar node, plugins only feed data; the host draws
//! the trigger and owns the floating layer so every plugin menu /
//! date panel looks and behaves the same (Obsidian density, theme
//! tokens, keyboard navigation, click-outside / Esc dismissal).
//!
//! - `menu`: trigger button; clicking asks the app (internal
//!   `__open_menu` event with the click anchor) to open the real
//!   host context menu — placement, submenu, keyboard and the
//!   occlude click-dispatch rules are the host menu's, not a
//!   second implementation. Choosing an item fires the node's
//!   `event` with `{id, payload}`.
//! - `date-picker`: trigger showing the current value; clicking
//!   asks the app (`__open_date_picker`) to open the month panel
//!   rendered here ([`render_date_picker_overlay`]) as a root
//!   overlay. Picking a day fires `event` with `{value}`;
//!   clearing fires `{value: null}`.
//! - `editable`: inline text that turns into an editor on click.
//!   Editing state lives in [`SchemaInputState`] (an
//!   `editor::EditorState`, so IME composition, selection and
//!   undo are the editor kernel's); Enter commits via `event`
//!   `{value}`, Esc cancels via `eventCancel`.
//!
//! Overlay click-dispatch rule (2026-12-24 menu mouse-dead
//! lesson): the scrim occludes and closes on mouse-down, the
//! panel occludes *and* stops mouse-down propagation, and item
//! handlers hang on the items themselves — never on a layer the
//! scrim can pre-empt. A structural guard test pins this shape.

use gpui::{div, prelude::*, px, rgb, Div, FontWeight, MouseButton, SharedString, Stateful};
use serde_json::{json, Value};

use crate::editor::EditorState;
use crate::icons::icon;
use crate::menu;
use crate::schema_calendar::{add_months, civil_from_days, format_day, month_grid, parse_day};
use crate::schema_ui::{
    c, disabled_of, s, tooltip_of, with_tooltip, EventHandler, SchemaInputState, SchemaTheme,
};

const WEEKDAY_ZH: [&str; 7] = ["日", "一", "二", "三", "四", "五", "六"];

// ---------------------------------------------------------------------------
// Menu items (pure parsing; untrusted plugin JSON in, host model out)
// ---------------------------------------------------------------------------

/// One plugin-declared menu item, validated and capped.
#[derive(Clone, Debug, PartialEq)]
pub struct SchemaMenuItem {
    pub id: String,
    pub label: String,
    pub icon: Option<String>,
    pub shortcut: Option<String>,
    pub checked: bool,
    pub disabled: bool,
    pub danger: bool,
    pub separator_before: bool,
    /// Plugin-owned JSON handed back on choose (size-capped).
    pub payload: Value,
}

const MAX_MENU_ITEMS: usize = 64;
const MAX_PAYLOAD_BYTES: usize = 16 * 1024;

fn capped_text(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

fn capped_payload(value: Option<&Value>) -> Value {
    match value {
        Some(v)
            if serde_json::to_string(v)
                .map(|s| s.len())
                .unwrap_or(usize::MAX)
                <= MAX_PAYLOAD_BYTES =>
        {
            v.clone()
        }
        _ => json!({}),
    }
}

/// Parse a `menu` node's `items`. Accepts strings (`"打开"`),
/// objects (`{id, label, icon?, shortcut?, checked?, disabled?,
/// danger?, separatorBefore?, payload?}`) and `{separator: true}`
/// dividers (folded into the next item's `separator_before`, the
/// host menu model). Unknown icons drop to no icon; empty labels
/// and overflow items are skipped, never a crash.
pub fn parse_menu_items(items: &Value) -> Vec<SchemaMenuItem> {
    let mut out = Vec::new();
    let mut pending_separator = false;
    let Some(list) = items.as_array() else {
        return out;
    };
    for item in list.iter().take(MAX_MENU_ITEMS * 2) {
        if out.len() >= MAX_MENU_ITEMS {
            break;
        }
        match item {
            Value::String(label) if !label.trim().is_empty() => {
                out.push(SchemaMenuItem {
                    id: label.clone(),
                    label: capped_text(label, 120),
                    icon: None,
                    shortcut: None,
                    checked: false,
                    disabled: false,
                    danger: false,
                    separator_before: pending_separator,
                    payload: json!({}),
                });
                pending_separator = false;
            }
            Value::Object(_) => {
                if item
                    .get("separator")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                {
                    pending_separator = true;
                    continue;
                }
                let label = ["label", "title", "text"]
                    .iter()
                    .map(|k| s(item, k))
                    .find(|v| !v.trim().is_empty())
                    .unwrap_or("");
                if label.is_empty() {
                    continue;
                }
                let id = {
                    let raw = s(item, "id");
                    if raw.is_empty() {
                        label.to_string()
                    } else {
                        raw.to_string()
                    }
                };
                let icon_name = s(item, "icon");
                out.push(SchemaMenuItem {
                    id: capped_text(&id, 120),
                    label: capped_text(label, 120),
                    icon: crate::icons::icon_paths(icon_name).map(|_| icon_name.to_string()),
                    shortcut: {
                        let raw = s(item, "shortcut");
                        (!raw.is_empty()).then(|| capped_text(raw, 32))
                    },
                    checked: item
                        .get("checked")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                    disabled: disabled_of(item),
                    danger: item
                        .get("danger")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                    separator_before: pending_separator
                        || item
                            .get("separatorBefore")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false),
                    payload: capped_payload(item.get("payload")),
                });
                pending_separator = false;
            }
            _ => {}
        }
    }
    out
}

/// Host menu model for the parsed items (ids are made unique by
/// index prefix at the app layer when actions are registered;
/// here the plugin-facing id is kept verbatim).
pub fn to_host_menu_items(items: &[SchemaMenuItem]) -> Vec<menu::MenuItem> {
    items
        .iter()
        .map(|item| {
            let mut host = menu::MenuItem::new(&item.id, &item.label)
                .checked(item.checked)
                .disabled_if(item.disabled)
                .danger_if(item.danger)
                .sep_if(item.separator_before);
            if let Some(name) = &item.icon {
                host = host.icon(name);
            }
            if let Some(shortcut) = &item.shortcut {
                host = host.shortcut(shortcut);
            }
            host
        })
        .collect()
}

/// `menu` trigger: icon-only ghost button by default (row menus),
/// or a labelled pill when `label` is set. Click reports the
/// anchor point so the app opens the host menu there.
pub fn render_menu_trigger(
    node: &Value,
    t: &SchemaTheme,
    handler: &EventHandler,
    path: &str,
) -> Div {
    let disabled = disabled_of(node);
    let event = s(node, "event").to_string();
    let items = node.get("items").cloned().unwrap_or_else(|| json!([]));
    let label = s(node, "label").to_string();
    let icon_name = {
        let raw = s(node, "icon");
        if crate::icons::icon_paths(raw).is_some() {
            raw.to_string()
        } else {
            "ellipsis".to_string()
        }
    };
    let tip = tooltip_of(node, if label.is_empty() { "菜单" } else { &label });
    let handler = handler.clone();
    let mut trigger = div()
        .id(SharedString::from(format!("schema-{path}")))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .rounded(px(6.))
        .text_size(px(t.ui_font_size))
        .text_color(c(t.text_muted))
        .when(disabled, |d| d.opacity(0.45))
        .when(!disabled, |d| {
            d.cursor_pointer()
                .hover(|st| st.bg(c(t.bg_hover)).text_color(c(t.text)))
        });
    if label.is_empty() {
        trigger = trigger
            .size(px(26.))
            .flex_none()
            .child(icon(&icon_name, 16., c(t.text_muted)));
    } else {
        trigger = trigger
            .px(px(10.))
            .py(px(4.))
            .bg(c(t.bg_hover))
            .border_1()
            .border_color(c(t.border))
            .text_color(c(t.text))
            .child(label)
            .child(icon("chevron-down", 13., c(t.text_faint)));
    }
    div().flex().child(with_tooltip(
        trigger.on_click(move |click, window, cx| {
            if !disabled && !event.is_empty() {
                handler(
                    "__open_menu".to_string(),
                    json!({
                        "event": event,
                        "items": items,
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

// ---------------------------------------------------------------------------
// DatePicker (state machine + trigger + overlay panel)
// ---------------------------------------------------------------------------

/// Month-panel state. Days are day numbers (schema_calendar civil
/// math); `month` is any day inside the displayed month,
/// `focused` is the keyboard cursor.
#[derive(Clone, Debug, PartialEq)]
pub struct DatePickerState {
    pub value: Option<i64>,
    pub today: Option<i64>,
    pub month: i64,
    pub focused: i64,
    pub week_start: u32,
}

/// One grid cell with its display flags.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DateCell {
    pub day: i64,
    pub in_month: bool,
    pub is_today: bool,
    pub is_value: bool,
    pub is_focused: bool,
}

impl DatePickerState {
    pub fn new(value: Option<i64>, today: Option<i64>, week_start: u32) -> Self {
        let anchor = value.or(today).unwrap_or(0);
        DatePickerState {
            value,
            today,
            month: anchor,
            focused: anchor,
            week_start: if week_start == 0 { 0 } else { 1 },
        }
    }

    pub fn title(&self) -> String {
        let (y, m, _) = civil_from_days(self.month);
        format!("{y} 年 {m} 月")
    }

    pub fn cells(&self) -> Vec<DateCell> {
        let (y, m, _) = civil_from_days(self.month);
        month_grid(self.month, self.week_start)
            .into_iter()
            .map(|day| {
                let (cy, cm, _) = civil_from_days(day);
                DateCell {
                    day,
                    in_month: cy == y && cm == m,
                    is_today: self.today == Some(day),
                    is_value: self.value == Some(day),
                    is_focused: self.focused == day,
                }
            })
            .collect()
    }

    /// Keyboard cursor move; crossing a month edge follows with
    /// the displayed month so the cursor is always visible.
    pub fn move_focus(&mut self, delta_days: i64) {
        self.focused += delta_days;
        let (fy, fm, _) = civil_from_days(self.focused);
        let (my, mm, _) = civil_from_days(self.month);
        if (fy, fm) != (my, mm) {
            self.month = self.focused;
        }
    }

    pub fn shift_month(&mut self, delta: i64) {
        self.month = add_months(self.month, delta);
        // Keep the cursor inside the displayed month.
        let (my, mm, _) = civil_from_days(self.month);
        let (fy, fm, fd) = civil_from_days(self.focused);
        if (fy, fm) != (my, mm) {
            self.focused = crate::schema_calendar::days_from_civil(my, mm, fd.min(28));
        }
    }

    pub fn focus_today(&mut self) {
        if let Some(today) = self.today {
            self.focused = today;
            self.month = today;
        }
    }
}

/// `date-picker` trigger: calendar icon + value (or placeholder)
/// + chevron, pill shaped like other schema inputs.
pub fn render_date_picker_trigger(
    node: &Value,
    t: &SchemaTheme,
    handler: &EventHandler,
    path: &str,
) -> Div {
    let disabled = disabled_of(node);
    let event = s(node, "event").to_string();
    let value = s(node, "value").to_string();
    let placeholder = {
        let raw = s(node, "placeholder");
        if raw.is_empty() {
            "选择日期".to_string()
        } else {
            raw.to_string()
        }
    };
    let today = s(node, "today").to_string();
    let week_start = node.get("weekStart").and_then(|v| v.as_u64()).unwrap_or(1);
    let allow_clear = node
        .get("allowClear")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let clear_label = {
        let raw = s(node, "clearLabel");
        if raw.is_empty() {
            "清除".to_string()
        } else {
            raw.to_string()
        }
    };
    let today_label = {
        let raw = s(node, "todayLabel");
        if raw.is_empty() {
            "今天".to_string()
        } else {
            raw.to_string()
        }
    };
    let tip = tooltip_of(node, &placeholder);
    let handler = handler.clone();
    let shown = if value.is_empty() {
        placeholder.clone()
    } else {
        value.clone()
    };
    div().flex().child(with_tooltip(
        div()
            .id(SharedString::from(format!("schema-{path}")))
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(9.))
            .py(px(4.))
            .rounded(px(6.))
            .bg(c(t.bg_primary))
            .border_1()
            .border_color(c(t.border))
            .text_size(px(t.ui_font_size))
            .when(disabled, |d| d.opacity(0.45))
            .when(!disabled, |d| {
                d.cursor_pointer().hover(|st| st.bg(c(t.bg_hover)))
            })
            .child(icon("calendar", 14., c(t.text_muted)))
            .child(
                div()
                    .text_color(c(if value.is_empty() {
                        t.text_faint
                    } else {
                        t.text
                    }))
                    .child(shown),
            )
            .child(icon("chevron-down", 13., c(t.text_faint)))
            .on_click(move |click, window, cx| {
                if !disabled && !event.is_empty() {
                    handler(
                        "__open_date_picker".to_string(),
                        json!({
                            "event": event,
                            "value": value,
                            "today": today,
                            "weekStart": week_start,
                            "allowClear": allow_clear,
                            "clearLabel": clear_label,
                            "todayLabel": today_label,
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

pub const DATE_PICKER_W: f32 = 252.;
pub const DATE_PICKER_H: f32 = 316.;

/// Root overlay for an open date picker: occluding scrim (click
/// closes) + occluding panel that stops mouse-down propagation,
/// anchored at the trigger click point and flipped/clamped into
/// the window by the host menu placement rule.
#[allow(clippy::too_many_arguments)]
pub fn render_date_picker_overlay(
    state: &DatePickerState,
    t: &SchemaTheme,
    anchor_x: f32,
    anchor_y: f32,
    win_w: f32,
    win_h: f32,
    allow_clear: bool,
    clear_label: &str,
    today_label: &str,
    handler: &EventHandler,
) -> Stateful<Div> {
    let (mx, my) = menu::place_menu(
        anchor_x,
        anchor_y + 8.,
        DATE_PICKER_W,
        DATE_PICKER_H,
        win_w,
        win_h,
    );
    let fire = |handler: &EventHandler, event: &'static str, payload: Value| {
        let handler = handler.clone();
        move |_: &gpui::ClickEvent, window: &mut gpui::Window, cx: &mut gpui::App| {
            handler(event.to_string(), payload.clone(), window, cx);
        }
    };
    let nav_btn = |label: &'static str, id: &str| {
        div()
            .id(SharedString::from(id.to_string()))
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .text_size(px(14.))
            .text_color(c(t.text_muted))
            .cursor_pointer()
            .hover(|st| st.bg(c(t.bg_hover)).text_color(c(t.text)))
            .child(label)
    };
    let mut panel = div()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .absolute()
        .left(px(mx))
        .top(px(my))
        .w(px(DATE_PICKER_W))
        .rounded(px(10.))
        .bg(c(t.modal_bg))
        .border_1()
        .border_color(c(t.modal_border))
        .shadow_lg()
        .p(px(10.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(nav_btn("‹", "dp-prev").on_click(fire(
                    handler,
                    "__datepicker_nav",
                    json!({"delta": -1}),
                )))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(t.text))
                        .child(state.title()),
                )
                .child(nav_btn("›", "dp-next").on_click(fire(
                    handler,
                    "__datepicker_nav",
                    json!({"delta": 1}),
                ))),
        );
    // Weekday header.
    let mut header = div().flex();
    for i in 0..7 {
        let wd = (state.week_start as usize + i) % 7;
        header = header.child(
            div()
                .flex_1()
                .text_center()
                .py(px(2.))
                .text_size(px(11.))
                .text_color(c(t.text_faint))
                .child(WEEKDAY_ZH[wd]),
        );
    }
    panel = panel.child(header);
    // Six week rows.
    let cells = state.cells();
    for week in 0..6 {
        let mut row = div().flex();
        for cell in &cells[week * 7..week * 7 + 7] {
            let (_, _, day_of_month) = civil_from_days(cell.day);
            let date = format_day(cell.day);
            row = row.child(
                div()
                    .id(SharedString::from(format!("dp-{date}")))
                    .flex_1()
                    .h(px(30.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .text_size(px(12.))
                    .cursor_pointer()
                    .when(cell.is_value, |d| {
                        d.bg(c(t.accent_deep))
                            .text_color(c(0xffffff))
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!cell.is_value && cell.is_today, |d| {
                        d.text_color(c(t.accent))
                            .font_weight(FontWeight::SEMIBOLD)
                            .border_1()
                            .border_color(c(t.accent))
                    })
                    .when(!cell.is_value && !cell.is_today, |d| {
                        d.text_color(c(if cell.in_month { t.text } else { t.text_faint }))
                            .hover(|st| st.bg(c(t.bg_hover)))
                    })
                    .when(cell.is_focused && !cell.is_value, |d| d.bg(c(t.bg_hover)))
                    .child(day_of_month.to_string())
                    .on_click(fire(handler, "__datepicker_select", json!({"date": date}))),
            );
        }
        panel = panel.child(row);
    }
    // Footer: today shortcut + clear.
    let footer_btn = |label: String, id: &str| {
        div()
            .id(SharedString::from(id.to_string()))
            .px(px(10.))
            .py(px(4.))
            .rounded(px(6.))
            .text_size(px(12.))
            .text_color(c(t.text_muted))
            .cursor_pointer()
            .hover(|st| st.bg(c(t.bg_hover)).text_color(c(t.text)))
            .child(label)
    };
    let mut footer = div()
        .flex()
        .items_center()
        .justify_between()
        .pt(px(4.))
        .border_t_1()
        .border_color(c(t.border))
        .child(
            footer_btn(today_label.to_string(), "dp-today").on_click(fire(
                handler,
                "__datepicker_today",
                json!({}),
            )),
        );
    if allow_clear {
        footer = footer.child(
            footer_btn(clear_label.to_string(), "dp-clear").on_click(fire(
                handler,
                "__datepicker_clear",
                json!({}),
            )),
        );
    }
    panel = panel.child(footer);

    let close = handler.clone();
    let close_right = handler.clone();
    div()
        .id("plugin-datepicker-scrim")
        .absolute()
        .inset_0()
        .occlude()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            close("__datepicker_close".to_string(), json!({}), window, cx);
        })
        .on_mouse_down(MouseButton::Right, move |_, window, cx| {
            close_right("__datepicker_close".to_string(), json!({}), window, cx);
        })
        .child(panel)
}

// ---------------------------------------------------------------------------
// Editable + editor text rendering (shared with input/textarea)
// ---------------------------------------------------------------------------

/// Render an in-progress edit: selection highlight, IME marked
/// text underlined, caret at the head. Plain text (no selection /
/// composition) renders as one wrapping string with the caret
/// spliced in, so long values wrap like normal text.
pub fn render_editor_text(
    editor: &EditorState,
    t: &SchemaTheme,
    placeholder: &str,
    font_size: f32,
) -> Div {
    let text = &editor.text;
    if text.is_empty() {
        return div()
            .flex()
            .items_center()
            .child(div().text_color(c(t.accent)).child("▏"))
            .when(!placeholder.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(font_size))
                        .text_color(c(t.text_faint))
                        .child(placeholder.to_string()),
                )
            });
    }
    let sel = editor.selection();
    if sel.is_empty() && editor.marked.is_none() {
        let head = editor.head.min(text.len());
        let shown = format!("{}▏{}", &text[..head], &text[head..]);
        return div()
            .text_size(px(font_size))
            .line_height(px(font_size * 1.45))
            .text_color(c(t.text))
            .child(shown);
    }
    // Segmented render: split at selection / marked boundaries.
    let mut points = vec![0, text.len(), sel.start, sel.end];
    if let Some(marked) = &editor.marked {
        points.push(marked.start);
        points.push(marked.end);
    }
    points.sort_unstable();
    points.dedup();
    let mut row = div().flex().flex_wrap().items_center();
    for pair in points.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        if start >= end || end > text.len() {
            continue;
        }
        let in_sel = start >= sel.start && end <= sel.end && !sel.is_empty();
        let in_marked = editor
            .marked
            .as_ref()
            .map(|m| start >= m.start && end <= m.end)
            .unwrap_or(false);
        row = row.child(
            div()
                .text_size(px(font_size))
                .line_height(px(font_size * 1.45))
                .text_color(c(t.text))
                .when(in_sel, |d| d.bg(rgb(t.accent_deep).opacity(0.35)))
                .when(in_marked, |d| d.border_b_1().border_color(c(t.accent)))
                .child(text[start..end].to_string()),
        );
    }
    row
}

/// `editable` node: click to edit in place. While this node's
/// event owns the schema input state it renders as an editor;
/// otherwise as plain text with a hover affordance.
pub fn render_editable(
    node: &Value,
    t: &SchemaTheme,
    input: &SchemaInputState,
    handler: &EventHandler,
    path: &str,
) -> Div {
    let disabled = disabled_of(node);
    let event = s(node, "event").to_string();
    let cancel_event = s(node, "eventCancel").to_string();
    let value = s(node, "value").to_string();
    let placeholder = s(node, "placeholder").to_string();
    let muted = node.get("muted").and_then(|v| v.as_bool()).unwrap_or(false);
    let focused =
        !disabled && !event.is_empty() && input.focused_event.as_deref() == Some(event.as_str());
    if focused {
        return div()
            .flex()
            .flex_1()
            .min_w(px(0.))
            .px(px(6.))
            .py(px(2.))
            .rounded(px(5.))
            .bg(c(t.bg_primary))
            .border_1()
            .border_color(c(t.accent))
            .cursor_text()
            .child(render_editor_text(
                &input.editor,
                t,
                &placeholder,
                t.ui_font_size,
            ));
    }
    let tip = tooltip_of(node, "点击编辑");
    let handler = handler.clone();
    let group = format!("schema-editable-{path}");
    div().flex().flex_1().min_w(px(0.)).child(with_tooltip(
        div()
            .id(SharedString::from(format!("schema-{path}")))
            .group(group.clone())
            .flex()
            .flex_1()
            .min_w(px(0.))
            .items_center()
            .gap(px(6.))
            .px(px(6.))
            .py(px(2.))
            .rounded(px(5.))
            .when(disabled, |d| d.opacity(0.45))
            .when(!disabled, |d| {
                d.cursor_text().hover(|st| st.bg(c(t.bg_hover)))
            })
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .text_size(px(t.ui_font_size))
                    .line_height(px(19.))
                    .text_color(c(if value.is_empty() {
                        t.text_faint
                    } else if muted {
                        t.text_muted
                    } else {
                        t.text
                    }))
                    .child(if value.is_empty() {
                        placeholder.clone()
                    } else {
                        value.clone()
                    }),
            )
            .when(!disabled, |d| {
                d.child(
                    div()
                        .flex_none()
                        .opacity(0.)
                        .group_hover(group, |st| st.opacity(1.))
                        .child(icon("pen-line", 12., c(t.text_faint))),
                )
            })
            .on_click(move |click, window, cx| {
                if !disabled && !event.is_empty() {
                    handler(
                        "__focus_input".to_string(),
                        json!({
                            "event": event,
                            "cancelEvent": cancel_event,
                            "value": value,
                            "mode": "editable",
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

// ---------------------------------------------------------------------------
// Composer (chat input): multiline editor + chips + send/stop
// ---------------------------------------------------------------------------

/// Visible rows for the composer editor: explicit newlines grow
/// the box up to `max_rows`, then it scrolls internally.
pub fn composer_rows(text: &str, max_rows: usize) -> usize {
    let lines = text.matches('\n').count() + 1;
    lines.clamp(1, max_rows.max(1))
}

/// Send-button state machine: busy → stop; empty / over-limit /
/// disabled → inert send; otherwise active send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposerAction {
    Send,
    Stop,
    Inert,
}

pub fn composer_action(
    busy: bool,
    disabled: bool,
    char_count: usize,
    max_length: Option<usize>,
) -> ComposerAction {
    if busy {
        return ComposerAction::Stop;
    }
    if disabled || char_count == 0 || max_length.map(|m| char_count > m).unwrap_or(false) {
        return ComposerAction::Inert;
    }
    ComposerAction::Send
}

/// `composer` node: chat-grade input. The editor buffer lives in
/// [`SchemaInputState`] (mode Composer: Enter submits + clears +
/// keeps focus, Shift+Enter newline, IME/selection/undo from the
/// editor kernel). Chips are data (`{id,label,icon?}`) with a
/// remove affordance; the attach button and send/stop button are
/// host-drawn so every plugin chat feels the same. `onSubmit` may
/// fire while `busy` (Enter during streaming): the host clears
/// the buffer either way, the plugin decides to queue or drop.
pub fn render_composer(
    node: &Value,
    t: &SchemaTheme,
    input: &SchemaInputState,
    handler: &EventHandler,
    path: &str,
) -> Div {
    let disabled = disabled_of(node);
    let busy = node.get("busy").and_then(|v| v.as_bool()).unwrap_or(false);
    let event = s(node, "event").to_string();
    let event_stop = s(node, "eventStop").to_string();
    let event_attach = s(node, "eventAttach").to_string();
    let event_chip = s(node, "eventChipRemove").to_string();
    let value = s(node, "value").to_string();
    let placeholder = s(node, "placeholder").to_string();
    let hint = s(node, "hint").to_string();
    let attach_label = s(node, "attachLabel").to_string();
    let max_length = node
        .get("maxLength")
        .and_then(|v| v.as_u64())
        .map(|m| (m as usize).clamp(1, 100_000));
    let max_rows = node
        .get("maxRows")
        .and_then(|v| v.as_u64())
        .map(|m| (m as usize).clamp(1, 16))
        .unwrap_or(8);
    let focused =
        !disabled && !event.is_empty() && input.focused_event.as_deref() == Some(event.as_str());
    let text_now = if focused {
        input.editor.text.clone()
    } else {
        value.clone()
    };
    let char_count = text_now.chars().count();
    let over = max_length.map(|m| char_count > m).unwrap_or(false);
    let action = composer_action(busy, disabled, char_count, max_length);
    let rows = composer_rows(&text_now, max_rows);
    let line_h = 20.;
    let editor_h = (rows as f32) * line_h + 4.;

    let chips: Vec<(String, String, String)> = node
        .get("chips")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .take(12)
                .map(|chip| {
                    (
                        s(chip, "id").to_string(),
                        s(chip, "label").to_string(),
                        s(chip, "icon").to_string(),
                    )
                })
                .filter(|(_, label, _)| !label.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let body = if focused {
        render_editor_text(&input.editor, t, &placeholder, t.ui_font_size + 1.)
    } else {
        div()
            .text_size(px(t.ui_font_size + 1.))
            .line_height(px(line_h))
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

    let focus_handler = handler.clone();
    let focus_event = event.clone();
    let focus_value = value.clone();
    let mut box_el = div()
        .id(SharedString::from(format!("schema-composer-{path}")))
        .flex()
        .flex_col()
        .gap(px(6.))
        .px(px(12.))
        .pt(px(10.))
        .pb(px(8.))
        .rounded(px(14.))
        .bg(c(t.bg_primary))
        .border_1()
        .border_color(c(if focused { t.accent } else { t.border }))
        .when(disabled, |d| d.opacity(0.5))
        .when(!disabled, |d| d.cursor_text())
        .on_click(move |click, window, cx| {
            if !disabled && !focus_event.is_empty() {
                focus_handler(
                    "__focus_input".to_string(),
                    json!({
                        "event": focus_event,
                        "value": focus_value,
                        "mode": "composer",
                        "x": f32::from(click.position().x),
                        "y": f32::from(click.position().y),
                    }),
                    window,
                    cx,
                );
            }
        });

    if !chips.is_empty() {
        let mut chip_row = div().flex().flex_wrap().gap(px(6.));
        for (i, (id, label, icon_name)) in chips.into_iter().enumerate() {
            let handler = handler.clone();
            let event_chip = event_chip.clone();
            chip_row = chip_row.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .px(px(8.))
                    .py(px(3.))
                    .rounded_full()
                    .bg(rgb(t.accent_deep).opacity(0.14))
                    .border_1()
                    .border_color(c(t.border))
                    .when(!icon_name.is_empty(), |d| {
                        d.child(icon(&icon_name, 12., c(t.accent)))
                    })
                    .child(div().text_size(px(12.)).text_color(c(t.text)).child(label))
                    .when(!event_chip.is_empty() && !disabled, |d| {
                        d.child(
                            div()
                                .id(SharedString::from(format!(
                                    "schema-composer-chip-{path}-{i}"
                                )))
                                .flex()
                                .cursor_pointer()
                                .hover(|st| st.opacity(0.7))
                                .child(icon("x", 11., c(t.text_muted)))
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    handler(event_chip.clone(), json!({"id": id}), window, cx);
                                }),
                        )
                    }),
            );
        }
        box_el = box_el.child(chip_row);
    }

    box_el = box_el.child(
        div()
            .id(SharedString::from(format!("schema-composer-scroll-{path}")))
            .h(px(editor_h))
            .when(rows >= max_rows, |d| d.overflow_y_scroll())
            .child(body),
    );

    // Footer: attach + hint left, char count + send/stop right.
    let mut footer = div().flex().items_center().gap(px(8.));
    if !event_attach.is_empty() {
        let handler = handler.clone();
        let tip = if attach_label.is_empty() {
            "添加上下文".to_string()
        } else {
            attach_label.clone()
        };
        footer = footer.child(with_tooltip(
            div()
                .id(SharedString::from(format!("schema-composer-attach-{path}")))
                .flex()
                .items_center()
                .gap(px(5.))
                .px(px(8.))
                .py(px(4.))
                .rounded(px(7.))
                .when(!disabled, |d| {
                    d.cursor_pointer().hover(|st| st.bg(c(t.bg_hover)))
                })
                .child(icon("paperclip", 14., c(t.text_muted)))
                .when(!attach_label.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(t.text_muted))
                            .child(attach_label.clone()),
                    )
                })
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    if !disabled {
                        handler(event_attach.clone(), json!({}), window, cx);
                    }
                }),
            t,
            &tip,
        ));
    }
    footer = footer.child(
        div()
            .flex_1()
            .min_w(px(0.))
            .text_size(px(11.))
            .text_color(c(t.text_faint))
            .child(hint),
    );
    if let Some(max) = max_length {
        footer = footer.child(
            div()
                .text_size(px(11.))
                .text_color(c(if over { 0xe5534b } else { t.text_faint }))
                .child(format!("{char_count}/{max}")),
        );
    } else if char_count > 0 {
        footer = footer.child(
            div()
                .text_size(px(11.))
                .text_color(c(t.text_faint))
                .child(format!("{char_count} 字")),
        );
    }
    let send_handler = handler.clone();
    let send_event = event.clone();
    let stop_event = event_stop.clone();
    let send_text = text_now.clone();
    let send_tip = match action {
        ComposerAction::Stop => "停止生成",
        _ => "发送（Enter）",
    };
    footer = footer.child(with_tooltip(
        div()
            .id(SharedString::from(format!("schema-composer-send-{path}")))
            .size(px(30.))
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .when(action == ComposerAction::Inert, |d| {
                d.bg(c(t.bg_active)).opacity(0.55)
            })
            .when(action != ComposerAction::Inert, |d| {
                d.bg(c(t.accent_deep))
                    .cursor_pointer()
                    .hover(|st| st.opacity(0.85))
            })
            .child(match action {
                ComposerAction::Stop => div().size(px(11.)).rounded(px(2.)).bg(c(0xffffff)),
                _ => div().child(icon(
                    "arrow-up",
                    16.,
                    c(if action == ComposerAction::Inert {
                        t.text_faint
                    } else {
                        0xffffff
                    }),
                )),
            })
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                match action {
                    ComposerAction::Stop => {
                        if !stop_event.is_empty() {
                            send_handler(stop_event.clone(), json!({}), window, cx);
                        }
                    }
                    ComposerAction::Send => {
                        if !send_event.is_empty() {
                            send_handler(
                                "__composer_submit".to_string(),
                                json!({"event": send_event, "value": send_text}),
                                window,
                                cx,
                            );
                        }
                    }
                    ComposerAction::Inert => {}
                }
            }),
        t,
        send_tip,
    ));
    div().flex().flex_col().child(box_el.child(footer))
}

/// Parse a date-picker value/today pair into state (app layer).
pub fn date_picker_state(value: &str, today: &str, week_start: u32) -> DatePickerState {
    DatePickerState::new(
        parse_day(value).map(|(d, _)| d),
        parse_day(today).map(|(d, _)| d),
        week_start,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_items_parse_and_cap() {
        let items = parse_menu_items(&json!([
            {"id": "open", "label": "打开笔记", "icon": "file"},
            {"separator": true},
            {"id": "del", "label": "删除", "danger": true, "icon": concat!("no-such-", "icon")},
            "纯文本",
            {"label": ""},
            {"id": "off", "label": "禁用", "disabled": true, "checked": true},
        ]));
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].icon.as_deref(), Some("file"));
        assert!(items[1].separator_before && items[1].danger);
        assert_eq!(items[1].icon, None, "unknown icon drops");
        assert_eq!(items[2].id, "纯文本");
        assert!(items[3].disabled && items[3].checked);
        // Host model mirrors flags.
        let host = to_host_menu_items(&items);
        assert!(host[1].danger && host[1].separator_before);
        assert!(!host[3].is_actionable());
        // Non-array / garbage degrade to empty.
        assert!(parse_menu_items(&json!({"x": 1})).is_empty());
        assert!(parse_menu_items(&json!([1, null, true])).is_empty());
    }

    #[test]
    fn menu_payload_size_capped() {
        let big = "x".repeat(MAX_PAYLOAD_BYTES + 1);
        let items = parse_menu_items(&json!([
            {"id": "a", "label": "A", "payload": {"task": "t1"}},
            {"id": "b", "label": "B", "payload": big},
        ]));
        assert_eq!(items[0].payload, json!({"task": "t1"}));
        assert_eq!(items[1].payload, json!({}));
    }

    #[test]
    fn date_picker_state_machine() {
        // 2026-12-24 is a Thursday; week starts Monday.
        let today = parse_day("2026-12-24").unwrap().0;
        let mut state = DatePickerState::new(Some(today), Some(today), 1);
        assert_eq!(state.title(), "2026 年 12 月");
        let cells = state.cells();
        assert_eq!(cells.len(), 42);
        // First cell is Monday 2026-11-30.
        assert_eq!(format_day(cells[0].day), "2026-11-30");
        assert!(!cells[0].in_month);
        let today_cell = cells.iter().find(|c| c.is_today).unwrap();
        assert!(today_cell.is_value && today_cell.is_focused);
        // Keyboard: +7 days crosses into January, month follows.
        state.move_focus(7);
        assert_eq!(format_day(state.focused), "2026-12-31");
        state.move_focus(1);
        assert_eq!(format_day(state.focused), "2027-01-01");
        assert_eq!(state.title(), "2027 年 1 月");
        // Month shift keeps cursor in the displayed month.
        state.shift_month(-1);
        assert_eq!(state.title(), "2026 年 12 月");
        assert_eq!(format_day(state.focused), "2026-12-01");
        // Today shortcut returns.
        state.focus_today();
        assert_eq!(state.focused, today);
        assert_eq!(state.title(), "2026 年 12 月");
        // Sunday week start shifts the grid by one.
        let sunday = DatePickerState::new(Some(today), Some(today), 0);
        assert_eq!(format_day(sunday.cells()[0].day), "2026-11-29");
        // No value/today still yields a grid (epoch month).
        let empty = DatePickerState::new(None, None, 1);
        assert_eq!(empty.cells().len(), 42);
    }

    #[test]
    fn composer_rows_and_action_state_machine() {
        assert_eq!(composer_rows("", 8), 1);
        assert_eq!(composer_rows("a\nb\nc", 8), 3);
        assert_eq!(composer_rows(&"x\n".repeat(20), 8), 8);
        assert_eq!(composer_rows("a\nb", 1), 1);
        assert_eq!(composer_action(true, false, 0, None), ComposerAction::Stop);
        assert_eq!(composer_action(true, true, 5, None), ComposerAction::Stop);
        assert_eq!(
            composer_action(false, false, 0, None),
            ComposerAction::Inert
        );
        assert_eq!(composer_action(false, true, 5, None), ComposerAction::Inert);
        assert_eq!(
            composer_action(false, false, 11, Some(10)),
            ComposerAction::Inert
        );
        assert_eq!(
            composer_action(false, false, 10, Some(10)),
            ComposerAction::Send
        );
        assert_eq!(composer_action(false, false, 1, None), ComposerAction::Send);
    }

    #[test]
    fn overlay_occludes_scrim_and_panel() {
        // Structural guard (menu mouse-dead lesson): scrim and
        // panel both occlude, panel stops mouse-down propagation,
        // close hangs on the scrim, select hangs on cells.
        let src = include_str!("schema_popover.rs");
        let start = src.find("pub fn render_date_picker_overlay").unwrap();
        let body = &src[start..];
        assert!(body.matches(".occlude()").count() >= 2);
        assert!(body.contains("plugin-datepicker-scrim"));
        assert!(body.matches("stop_propagation").count() >= 2);
        assert!(body.contains("\"__datepicker_close\""));
        assert!(body.contains("\"__datepicker_select\""));
    }
}

//! Host `calendar` Schema node: month/week/day grids drawn natively
//! (like noura's host calendar node). Plugins only feed entries;
//! layout, cross-day bars, today/selected highlighting and
//! navigation chrome live here so every calendar plugin looks and
//! behaves the same and follows the theme.
//!
//! Node shape (see docs/plugin-sdk.md):
//! ```json
//! { "type": "calendar", "view": "month", "anchor": "2026-12-24",
//!   "today": "2026-12-24", "selected": "2026-12-24", "weekStart": 1,
//!   "entries": [{ "id": "a", "title": "发布", "start": "2026-12-24",
//!                 "end": "2026-12-26", "color": "#7c5cff" }],
//!   "eventSelect": "…", "eventOpen": "…", "eventNavigate": "…",
//!   "eventView": "…", "eventDouble": "…" }
//! ```
//! Dates are local wall-clock `YYYY-MM-DD` (optionally `THH:mm`);
//! no timezone conversion happens here — the plugin decides which
//! local day an entry belongs to.

use gpui::{div, prelude::*, px, rgb, Div, FontWeight, SharedString};
use serde_json::{json, Value};

use crate::schema_drag::{CalendarDrag, DragEvents, DragHover, DragKind, DropSpec, SchemaDrag};
use crate::schema_ui::{c, s, EventHandler, SchemaScope, SchemaTheme};

// ---------------------------------------------------------------------------
// Civil date math (Howard Hinnant's algorithms, public domain formulas)
// ---------------------------------------------------------------------------

/// Days since 1970-01-01 for a civil date. Valid for any year the
/// parser accepts (0001..=9999); out-of-range month/day are the
/// caller's problem (see `parse_day` validation).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = ((m + 9) % 12) as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Inverse of `days_from_civil`: (year, month, day).
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Weekday of a day number: 0 = Sunday .. 6 = Saturday.
/// 1970-01-01 (day 0) was a Thursday.
pub fn weekday(days: i64) -> u32 {
    (days + 4).rem_euclid(7) as u32
}

fn days_in_month(y: i64, m: u32) -> u32 {
    let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    (days_from_civil(ny, nm, 1) - days_from_civil(y, m, 1)) as u32
}

/// Parse `YYYY-MM-DD` optionally followed by `T`/` ` + `HH:mm`
/// (seconds and a trailing `Z`/offset are tolerated and ignored —
/// wall-clock semantics, documented in the SDK). Returns
/// (day number, minutes of day if a time was present).
/// Invalid dates (2026-02-30, month 13) return None.
pub fn parse_day(text: &str) -> Option<(i64, Option<u32>)> {
    let text = text.trim();
    let bytes = text.as_bytes();
    if bytes.len() < 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let num = |a: usize, b: usize| -> Option<i64> {
        let part = text.get(a..b)?;
        if part.bytes().all(|c| c.is_ascii_digit()) {
            part.parse().ok()
        } else {
            None
        }
    };
    let (y, m, d) = (num(0, 4)?, num(5, 7)? as u32, num(8, 10)? as u32);
    if !(1..=12).contains(&m) || d == 0 || d > days_in_month(y, m) {
        return None;
    }
    let days = days_from_civil(y, m, d);
    let rest = text[10..].trim_start_matches(['T', ' ']);
    if rest.is_empty() {
        return Some((days, None));
    }
    let rb = rest.as_bytes();
    if rb.len() < 5 || rb[2] != b':' {
        return Some((days, None));
    }
    let hh: u32 = rest.get(0..2)?.parse().ok()?;
    let mm: u32 = rest.get(3..5)?.parse().ok()?;
    if hh > 23 || mm > 59 {
        return Some((days, None));
    }
    Some((days, Some(hh * 60 + mm)))
}

pub fn format_day(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// First day of the week containing `days`, for weekStart 0 (Sun)
/// or 1 (Mon); other values clamp to Monday.
pub fn week_start_day(days: i64, week_start: u32) -> i64 {
    let ws = if week_start == 0 { 0 } else { 1 };
    let back = (weekday(days) + 7 - ws) % 7;
    days - back as i64
}

/// The 42 cells (6 weeks) of the month grid containing `anchor`.
pub fn month_grid(anchor: i64, week_start: u32) -> Vec<i64> {
    let (y, m, _) = civil_from_days(anchor);
    let first = days_from_civil(y, m, 1);
    let start = week_start_day(first, week_start);
    (0..42).map(|i| start + i).collect()
}

/// Shift an anchor by whole months (day clamped to month length).
pub fn add_months(anchor: i64, delta: i64) -> i64 {
    let (y, m, d) = civil_from_days(anchor);
    let total = y * 12 + (m as i64 - 1) + delta;
    let (ny, nm) = (total.div_euclid(12), total.rem_euclid(12) as u32 + 1);
    days_from_civil(ny, nm, d.min(days_in_month(ny, nm)))
}

// ---------------------------------------------------------------------------
// Entries and lane layout
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct CalEntry {
    pub id: String,
    pub title: String,
    pub start: i64,
    pub start_min: Option<u32>,
    pub end: i64,
    pub end_min: Option<u32>,
    pub color: Option<u32>,
    pub all_day: bool,
    /// Entry opt-out for drag rescheduling (`draggable: false`,
    /// e.g. daily notes whose identity is their date).
    pub draggable: bool,
    /// Whether the plugin supplied an explicit `end`.
    pub had_end: bool,
}

const MAX_ENTRIES: usize = 5000;

fn parse_color(text: &str) -> Option<u32> {
    let hex = text.trim().strip_prefix('#')?;
    (hex.len() == 6)
        .then(|| u32::from_str_radix(hex, 16).ok())
        .flatten()
}

pub fn parse_entries(node: &Value) -> Vec<CalEntry> {
    let mut out = Vec::new();
    let Some(items) = node.get("entries").and_then(|v| v.as_array()) else {
        return out;
    };
    for item in items.iter().take(MAX_ENTRIES) {
        let Some((start, start_min)) = parse_day(s(item, "start")) else {
            continue;
        };
        let had_end = parse_day(s(item, "end")).is_some();
        let (end, end_min) = parse_day(s(item, "end")).unwrap_or((start, start_min));
        let (end, end_min) = if end < start {
            (start, start_min)
        } else {
            (end, end_min)
        };
        let all_day = item
            .get("allDay")
            .and_then(|v| v.as_bool())
            .unwrap_or(start_min.is_none());
        out.push(CalEntry {
            id: s(item, "id").to_string(),
            title: {
                let t = s(item, "title");
                if t.is_empty() { "（无标题）" } else { t }.to_string()
            },
            start,
            start_min,
            end,
            end_min,
            color: parse_color(s(item, "color")),
            all_day,
            draggable: item
                .get("draggable")
                .and_then(|v| v.as_bool())
                .unwrap_or(true),
            had_end,
        });
    }
    // Stable order: earlier start first, longer spans first, title.
    out.sort_by(|a, b| {
        a.start
            .cmp(&b.start)
            .then(b.end.cmp(&a.end))
            .then(a.title.cmp(&b.title))
    });
    out
}

/// One entry's segment inside a single week row, with its lane so
/// cross-day bars line up across the seven cells.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub entry: usize,
    pub lane: usize,
    pub from_col: usize,
    pub to_col: usize,
    /// True when the entry starts inside this week (title shown).
    pub starts_here: bool,
    pub ends_here: bool,
}

/// Assign lanes for entries intersecting the week starting at
/// `week_first` (7 days). Greedy: each entry takes the lowest lane
/// free across its columns in this week.
pub fn week_segments(entries: &[CalEntry], week_first: i64) -> Vec<Segment> {
    let week_last = week_first + 6;
    let mut lanes: Vec<[bool; 7]> = Vec::new();
    let mut out = Vec::new();
    for (idx, e) in entries.iter().enumerate() {
        if e.end < week_first || e.start > week_last {
            continue;
        }
        let from_col = (e.start.max(week_first) - week_first) as usize;
        let to_col = (e.end.min(week_last) - week_first) as usize;
        let lane = match lanes
            .iter()
            .position(|occ| (from_col..=to_col).all(|c| !occ[c]))
        {
            Some(l) => l,
            None => {
                lanes.push([false; 7]);
                lanes.len() - 1
            }
        };
        for c in from_col..=to_col {
            lanes[lane][c] = true;
        }
        out.push(Segment {
            entry: idx,
            lane,
            from_col,
            to_col,
            starts_here: e.start >= week_first,
            ends_here: e.end <= week_last,
        });
    }
    out
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

const WEEKDAY_ZH: [&str; 7] = ["日", "一", "二", "三", "四", "五", "六"];
const MAX_LANES_MONTH: usize = 3;
const HOUR_PX: f32 = 36.;

struct Cal {
    view: String,
    anchor: i64,
    today: Option<i64>,
    selected: Option<i64>,
    week_start: u32,
    entries: Vec<CalEntry>,
    /// Drag rescheduling: plugin/view scope + drop event id
    /// (empty = dragging disabled) + hour snap minutes.
    owner: String,
    view_id: String,
    event_drop: String,
    snap_minutes: u32,
}

impl Cal {
    fn drag_enabled(&self) -> bool {
        !self.event_drop.is_empty()
    }
}

fn fire(
    handler: &EventHandler,
    event: &str,
    payload: Value,
) -> impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) {
    let handler = handler.clone();
    let event = event.to_string();
    move |event_click, window, cx| {
        if !event.is_empty() {
            let mut payload = payload.clone();
            if let Some(obj) = payload.as_object_mut() {
                let m = event_click.modifiers();
                obj.insert(
                    "modifiers".into(),
                    json!({"control": m.control, "platform": m.platform, "shift": m.shift, "alt": m.alt}),
                );
            }
            handler(event.clone(), payload, window, cx);
        }
    }
}

pub fn render_calendar(
    node: &Value,
    t: &SchemaTheme,
    handler: &EventHandler,
    scope: SchemaScope,
    path: &str,
) -> Div {
    let anchor = parse_day(s(node, "anchor"))
        .map(|(d, _)| d)
        .unwrap_or_else(|| days_from_civil(2026, 1, 1));
    let cal = Cal {
        view: match s(node, "view") {
            "week" => "week".into(),
            "day" => "day".into(),
            _ => "month".into(),
        },
        anchor,
        today: parse_day(s(node, "today")).map(|(d, _)| d),
        selected: parse_day(s(node, "selected")).map(|(d, _)| d),
        week_start: node
            .get("weekStart")
            .and_then(|v| v.as_u64())
            .map(|v| v as u32)
            .unwrap_or(1),
        entries: parse_entries(node),
        owner: scope.plugin.to_string(),
        view_id: scope.view.to_string(),
        event_drop: s(node, "eventDrop").to_string(),
        snap_minutes: node
            .get("snapMinutes")
            .and_then(|v| v.as_u64())
            .map(|v| (v as u32).clamp(5, 120))
            .unwrap_or(30),
    };
    let mut root = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(header(node, t, handler, path, &cal));
    root = match cal.view.as_str() {
        "week" => root.child(week_view(node, t, handler, path, &cal, 7)),
        "day" => root.child(week_view(node, t, handler, path, &cal, 1)),
        _ => root.child(month_view(node, t, handler, path, &cal)),
    };
    root
}

fn nav_target(cal: &Cal, dir: i64) -> i64 {
    match cal.view.as_str() {
        "week" => cal.anchor + 7 * dir,
        "day" => cal.anchor + dir,
        _ => add_months(cal.anchor, dir),
    }
}

fn header(node: &Value, t: &SchemaTheme, handler: &EventHandler, path: &str, cal: &Cal) -> Div {
    let (y, m, d) = civil_from_days(cal.anchor);
    let title = match cal.view.as_str() {
        "week" => {
            let first = week_start_day(cal.anchor, cal.week_start);
            let (fy, fm, fd) = civil_from_days(first);
            let (ly, lm, ld) = civil_from_days(first + 6);
            if fy == ly && fm == lm {
                format!("{fy} 年 {fm} 月 {fd}–{ld} 日")
            } else {
                format!("{fy}-{fm:02}-{fd:02} – {ly}-{lm:02}-{ld:02}")
            }
        }
        "day" => format!(
            "{y} 年 {m} 月 {d} 日 · 周{}",
            WEEKDAY_ZH[weekday(cal.anchor) as usize]
        ),
        _ => format!("{y} 年 {m} 月"),
    };
    let ev_nav = s(node, "eventNavigate");
    let ev_view = s(node, "eventView");
    let btn = |label: &str, id: String| {
        div()
            .id(SharedString::from(id))
            .px(px(8.))
            .py(px(3.))
            .rounded(px(6.))
            .text_size(px(12.))
            .text_color(c(t.text_muted))
            .hover(|st| st.bg(c(t.bg_hover)).text_color(c(t.text)))
            .child(label.to_string())
    };
    let mut row = div()
        .flex()
        .items_center()
        .gap(px(4.))
        .child(btn("‹", format!("cal-{path}-prev")).on_click(fire(
            handler,
            ev_nav,
            json!({"anchor": format_day(nav_target(cal, -1))}),
        )))
        .child(
            div()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(t.text))
                .child(title),
        )
        .child(btn("›", format!("cal-{path}-next")).on_click(fire(
            handler,
            ev_nav,
            json!({"anchor": format_day(nav_target(cal, 1))}),
        )));
    if let Some(today) = cal.today {
        row = row.child(btn("今天", format!("cal-{path}-today")).on_click(fire(
            handler,
            ev_nav,
            json!({"anchor": format_day(today)}),
        )));
    }
    row = row.child(div().flex_1());
    // View switcher: segmented 月 / 周 / 日.
    let mut seg = div()
        .flex()
        .rounded(px(6.))
        .bg(c(t.bg_hover))
        .p(px(2.))
        .gap(px(2.));
    for (value, label) in [("month", "月"), ("week", "周"), ("day", "日")] {
        let active = cal.view == value;
        seg = seg.child(
            div()
                .id(SharedString::from(format!("cal-{path}-view-{value}")))
                .px(px(10.))
                .py(px(2.))
                .rounded(px(4.))
                .text_size(px(12.))
                .when(active, |d| {
                    d.bg(c(t.bg_primary))
                        .text_color(c(t.text))
                        .font_weight(FontWeight::SEMIBOLD)
                        .shadow_sm()
                })
                .when(!active, |d| d.text_color(c(t.text_muted)))
                .child(label)
                .on_click(fire(handler, ev_view, json!({"view": value}))),
        );
    }
    row.child(seg)
}

fn weekday_header(t: &SchemaTheme, week_start: u32, cols: usize, first: i64) -> Div {
    let mut row = div().flex();
    if cols == 7 {
        for i in 0..7 {
            let wd = (week_start as usize + i) % 7;
            row = row.child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .py(px(4.))
                    .text_center()
                    .text_size(px(11.))
                    .text_color(c(t.text_faint))
                    .child(format!("周{}", WEEKDAY_ZH[wd])),
            );
        }
    } else {
        row = row.child(
            div()
                .flex_1()
                .py(px(4.))
                .text_center()
                .text_size(px(11.))
                .text_color(c(t.text_faint))
                .child(format!("周{}", WEEKDAY_ZH[weekday(first) as usize])),
        );
    }
    row
}

/// Format a day (+ optional minutes) the way entries arrive:
/// `YYYY-MM-DD` for all-day, `YYYY-MM-DDTHH:mm` for timed.
fn format_moment(day: i64, minutes: Option<u32>) -> String {
    match minutes {
        Some(min) => format!("{}T{:02}:{:02}", format_day(day), min / 60, min % 60),
        None => format_day(day),
    }
}

/// Pure drop computation: given the dragged entry snapshot and
/// the target zone, produce the `onEventDrop` payload
/// `{entryId, from:{start,end,allDay}, to:{start,end,allDay}}`.
/// The host never writes data — the plugin decides writeback.
///
/// - Month / all-day strip target: whole span translates by
///   whole days, becomes all-day (time stripped).
/// - Hour-axis target: start snaps to the hovered minute,
///   duration preserved (cross-day spans shift whole); an
///   all-day entry becomes a 1-hour timed entry.
/// - No-op drops (same start, same all-day-ness) return `None`.
pub fn drop_result(
    drag: &CalendarDrag,
    target_day: i64,
    target_minutes: Option<u32>,
) -> Option<Value> {
    let from = json!({
        "start": format_moment(drag.start, if drag.all_day { None } else { drag.start_min }),
        "end": format_moment(drag.end, if drag.all_day { None } else { drag.end_min }),
        "allDay": drag.all_day,
        "hadEnd": drag.had_end,
    });
    let to = match target_minutes {
        None => {
            // All-day zone.
            if drag.all_day && target_day == drag.start {
                return None;
            }
            let span = drag.end - drag.start;
            json!({
                "start": format_day(target_day),
                "end": format_day(target_day + span),
                "allDay": true,
            })
        }
        Some(minutes) => {
            let new_start = target_day * 1440 + minutes as i64;
            let duration = if drag.all_day {
                60
            } else {
                let old_start = drag.start * 1440 + drag.start_min.unwrap_or(0) as i64;
                let old_end = drag.end * 1440 + drag.end_min.unwrap_or(0) as i64;
                (old_end - old_start).max(0)
            };
            if !drag.all_day {
                let old_start = drag.start * 1440 + drag.start_min.unwrap_or(0) as i64;
                if new_start == old_start {
                    return None;
                }
            }
            let new_end = new_start + duration;
            json!({
                "start": format_moment(new_start.div_euclid(1440), Some(new_start.rem_euclid(1440) as u32)),
                "end": format_moment(new_end.div_euclid(1440), Some(new_end.rem_euclid(1440) as u32)),
                "allDay": false,
            })
        }
    };
    Some(json!({"entryId": drag.entry_id, "from": from, "to": to}))
}

/// Drag value for an entry, when dragging is enabled for it.
fn entry_drag(cal: &Cal, entry: &CalEntry) -> Option<SchemaDrag> {
    if !cal.drag_enabled() || !entry.draggable {
        return None;
    }
    Some(SchemaDrag {
        owner: cal.owner.clone(),
        payload: json!({"entryId": entry.id}),
        label: entry.title.clone(),
        kind: DragKind::Calendar(CalendarDrag {
            entry_id: entry.id.clone(),
            title: entry.title.clone(),
            start: entry.start,
            start_min: entry.start_min,
            end: entry.end,
            end_min: entry.end_min,
            all_day: entry.all_day,
            had_end: entry.had_end,
            color: entry.color,
        }),
    })
}

fn drag_events(cal: &Cal, node: &Value, handler: &EventHandler) -> DragEvents {
    DragEvents {
        view_id: cal.view_id.clone(),
        start_event: s(node, "eventDragStart").to_string(),
        end_event: s(node, "eventDragEnd").to_string(),
        handler: handler.clone(),
    }
}

/// Is this entry the one currently being dragged (dim source)?
fn is_drag_source(entry: &CalEntry) -> bool {
    crate::schema_drag::current()
        .map(|(drag, _)| match &drag.kind {
            DragKind::Calendar(cal) => cal.entry_id == entry.id,
            DragKind::Generic => false,
        })
        .unwrap_or(false)
}

/// Drop preview chip drawn inside the hovered month/strip cell.
fn drop_preview_chip(t: &SchemaTheme, day: i64) -> Option<Div> {
    let (drag, hover) = crate::schema_drag::current()?;
    let hover = hover?;
    if hover.day != Some(day) || !hover.all_day_zone {
        return None;
    }
    let DragKind::Calendar(cal) = &drag.kind else {
        return None;
    };
    let color = cal.color.unwrap_or(t.accent_deep);
    Some(
        div()
            .h(px(18.))
            .px(px(5.))
            .flex()
            .items_center()
            .overflow_hidden()
            .rounded(px(4.))
            .bg(rgb(color).opacity(0.35))
            .border_1()
            .border_color(c(color))
            .text_size(px(11.))
            .text_color(c(t.text))
            .child(cal.title.clone()),
    )
}

/// Is the pointer hovering this day cell during a calendar drag?
fn is_drop_hover_day(day: i64) -> bool {
    crate::schema_drag::current()
        .map(|(drag, hover)| {
            matches!(drag.kind, DragKind::Calendar(_))
                && hover
                    .map(|h| h.day == Some(day) && h.all_day_zone)
                    .unwrap_or(false)
        })
        .unwrap_or(false)
}

/// Wire a day cell (month / all-day strip) as an all-day drop
/// target.
fn day_drop_target(
    cell: gpui::Stateful<Div>,
    node: &Value,
    t: &SchemaTheme,
    handler: &EventHandler,
    path: &str,
    cal: &Cal,
    day: i64,
    zone: &str,
) -> gpui::Stateful<Div> {
    if !cal.drag_enabled() {
        return cell;
    }
    let _ = node;
    crate::schema_drag::make_drop_target(
        cell,
        DropSpec {
            owner: cal.owner.clone(),
            hover: DragHover {
                key: format!("cal:{path}:{zone}:{day}"),
                day: Some(day),
                minutes: None,
                all_day_zone: true,
            },
            drop_event: cal.event_drop.clone(),
            over_event: String::new(),
            target_payload: json!({}),
            handler: handler.clone(),
        },
        t,
        Some(std::rc::Rc::new(move |drag, _hover| match &drag.kind {
            DragKind::Calendar(cal_drag) => drop_result(cal_drag, day, None),
            DragKind::Generic => undated_drop(drag, day, None),
        })),
    )
}

/// 无日期条目拖入（.base 日历侧栏）：generic drag payload 带
/// `__baseUndated: <id>` 时，落点合成 from=null 的 drop payload，
/// 由宿主写 dateField 排期。其他 generic drag 不受影响。
fn undated_drop(drag: &SchemaDrag, day: i64, minutes: Option<u32>) -> Option<Value> {
    let id = drag.payload.get("__baseUndated")?.as_str()?;
    let start = format_moment(day, minutes);
    Some(json!({
        "entryId": id,
        "from": null,
        "to": {"start": start, "end": start, "allDay": minutes.is_none()},
    }))
}

fn entry_open_click(
    handler: &EventHandler,
    event: &str,
    entry_id: &str,
) -> impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) {
    let handler = handler.clone();
    let event = event.to_string();
    let entry_id = entry_id.to_string();
    move |event_click, window, cx| {
        cx.stop_propagation();
        if !event.is_empty() {
            let m = event_click.modifiers();
            handler(
                event.clone(),
                json!({"entryId": entry_id, "modifiers": {"control": m.control, "platform": m.platform, "shift": m.shift, "alt": m.alt}}),
                window,
                cx,
            );
        }
    }
}

fn entry_chip(
    node: &Value,
    t: &SchemaTheme,
    handler: &EventHandler,
    path: &str,
    cal: &Cal,
    entry: &CalEntry,
    seg: &Segment,
    col: usize,
) -> gpui::Stateful<Div> {
    let color = entry.color.unwrap_or(t.accent_deep);
    let show_title = col == seg.from_col;
    let round_l = col == seg.from_col && seg.starts_here;
    let round_r = col == seg.to_col && seg.ends_here;
    let chip = div()
        .id(SharedString::from(format!(
            "cal-{path}-e-{}-{col}",
            entry.id
        )))
        .h(px(18.))
        .px(px(5.))
        .flex()
        .items_center()
        .overflow_hidden()
        .bg(rgb(color).opacity(0.18))
        .when(round_l, |d| {
            d.rounded_l(px(4.)).border_l_2().border_color(c(color))
        })
        .when(round_r, |d| d.rounded_r(px(4.)))
        .text_size(px(11.))
        .text_color(c(t.text))
        .hover(|st| st.bg(rgb(color).opacity(0.3)))
        .child(if show_title {
            entry.title.clone()
        } else {
            String::new()
        })
        .when(is_drag_source(entry), |d| d.opacity(0.4))
        .on_click(entry_open_click(handler, s(node, "eventOpen"), &entry.id));
    match entry_drag(cal, entry) {
        Some(drag) => {
            crate::schema_drag::make_draggable(chip, drag, drag_events(cal, node, handler), t)
        }
        None => chip,
    }
}

fn month_view(node: &Value, t: &SchemaTheme, handler: &EventHandler, path: &str, cal: &Cal) -> Div {
    let grid = month_grid(cal.anchor, cal.week_start);
    let anchor_month = civil_from_days(cal.anchor).1;
    let mut root = div()
        .flex()
        .flex_col()
        .rounded(px(8.))
        .border_1()
        .border_color(c(t.border))
        .overflow_hidden()
        .child(weekday_header(t, cal.week_start, 7, grid[0]));
    for week in 0..6 {
        let week_first = grid[week * 7];
        let segments = week_segments(&cal.entries, week_first);
        let lane_count = segments.iter().map(|s| s.lane + 1).max().unwrap_or(0);
        let shown_lanes = lane_count.min(MAX_LANES_MONTH);
        let mut row = div().flex().border_t_1().border_color(c(t.border));
        for col in 0..7 {
            let day = week_first + col as i64;
            let (_, month, dnum) = civil_from_days(day);
            let in_month = month == anchor_month;
            let is_today = cal.today == Some(day);
            let is_selected = cal.selected == Some(day);
            let hidden = segments
                .iter()
                .filter(|s| s.lane >= MAX_LANES_MONTH && s.from_col <= col && col <= s.to_col)
                .count();
            let ev_select = s(node, "eventSelect").to_string();
            let ev_double = s(node, "eventDouble").to_string();
            let handler2 = handler.clone();
            let date_str = format_day(day);
            let mut cell = div()
                .id(SharedString::from(format!("cal-{path}-d-{day}")))
                .flex_1()
                .min_w(px(0.))
                .min_h(px(70.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .p(px(4.))
                .when(col > 0, |d| d.border_l_1().border_color(c(t.border)))
                .when(is_selected, |d| d.bg(rgb(t.accent_deep).opacity(0.08)))
                .when(is_drop_hover_day(day), |d| {
                    d.bg(rgb(t.accent_deep).opacity(0.14))
                })
                .when(!in_month, |d| d.opacity(0.45))
                .hover(|st| st.bg(c(t.bg_hover)))
                .child(
                    div().flex().child(
                        div()
                            .min_w(px(20.))
                            .h(px(20.))
                            .px(px(4.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.))
                            .when(is_today, |d| {
                                d.bg(c(t.accent_deep))
                                    .text_color(c(0xffffff))
                                    .font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(!is_today && is_selected, |d| {
                                d.text_color(c(t.accent)).font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(!is_today && !is_selected, |d| d.text_color(c(t.text_muted)))
                            .child(dnum.to_string()),
                    ),
                );
            for lane in 0..shown_lanes {
                match segments
                    .iter()
                    .find(|s| s.lane == lane && s.from_col <= col && col <= s.to_col)
                {
                    Some(seg) => {
                        cell = cell.child(entry_chip(
                            node,
                            t,
                            handler,
                            path,
                            cal,
                            &cal.entries[seg.entry],
                            seg,
                            col,
                        ));
                    }
                    None => cell = cell.child(div().h(px(18.))),
                }
            }
            if hidden > 0 {
                cell = cell.child(
                    div()
                        .px(px(5.))
                        .text_size(px(11.))
                        .text_color(c(t.text_faint))
                        .child(format!("+{hidden} 更多")),
                );
            }
            if let Some(preview) = drop_preview_chip(t, day) {
                cell = cell.child(preview);
            }
            cell = day_drop_target(cell, node, t, handler, path, cal, day, "day");
            cell = cell.on_click(move |event, window, cx| {
                if event.click_count() >= 2 && !ev_double.is_empty() {
                    handler2(ev_double.clone(), json!({"date": date_str}), window, cx);
                } else if !ev_select.is_empty() {
                    handler2(ev_select.clone(), json!({"date": date_str}), window, cx);
                }
            });
            row = row.child(cell);
        }
        root = root.child(row);
    }
    root
}

/// Snapped ghost block on the hovered hour column, with the
/// target time label.
fn hour_drop_preview(t: &SchemaTheme, day: i64) -> Option<Div> {
    let (drag, hover) = crate::schema_drag::current()?;
    let hover = hover?;
    if hover.day != Some(day) || hover.all_day_zone {
        return None;
    }
    let minutes = hover.minutes?;
    let DragKind::Calendar(cal) = &drag.kind else {
        return None;
    };
    let duration = if cal.all_day {
        60
    } else {
        let start = cal.start * 1440 + cal.start_min.unwrap_or(0) as i64;
        let end = cal.end * 1440 + cal.end_min.unwrap_or(0) as i64;
        (end - start).clamp(15, 1440) as u32
    };
    let color = cal.color.unwrap_or(t.accent_deep);
    Some(
        div()
            .absolute()
            .top(px(HOUR_PX * minutes as f32 / 60.))
            .left(px(2.))
            .right(px(2.))
            .h(px((HOUR_PX * duration as f32 / 60.).max(20.)))
            .px(px(5.))
            .py(px(2.))
            .rounded(px(4.))
            .overflow_hidden()
            .bg(rgb(color).opacity(0.35))
            .border_1()
            .border_color(c(color))
            .text_size(px(11.))
            .text_color(c(t.text))
            .truncate()
            .child(format!(
                "{:02}:{:02} {}",
                minutes / 60,
                minutes % 60,
                cal.title
            )),
    )
}

/// Week (7 cols) or day (1 col): all-day strip + hour axis with
/// timed entry blocks positioned by start/duration.
fn week_view(
    node: &Value,
    t: &SchemaTheme,
    handler: &EventHandler,
    path: &str,
    cal: &Cal,
    cols: usize,
) -> Div {
    let first = if cols == 7 {
        week_start_day(cal.anchor, cal.week_start)
    } else {
        cal.anchor
    };
    let days: Vec<i64> = (0..cols as i64).map(|i| first + i).collect();
    // All-day / multi-day entries go to the strip; timed single-day
    // entries go on the hour axis.
    let strip: Vec<CalEntry> = cal
        .entries
        .iter()
        .filter(|e| e.all_day || e.end > e.start)
        .cloned()
        .collect();
    let segments = week_segments(&strip, first);
    let lane_count = segments.iter().map(|s| s.lane + 1).max().unwrap_or(0);

    let mut root = div()
        .flex()
        .flex_col()
        .rounded(px(8.))
        .border_1()
        .border_color(c(t.border))
        .overflow_hidden()
        .child(
            div().flex().child(div().w(px(44.)).flex_none()).child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .child(weekday_header(t, cal.week_start, cols, first)),
            ),
        )
        .child(
            // Day numbers row
            div()
                .flex()
                .child(div().w(px(44.)).flex_none())
                .children(days.iter().map(|day| {
                    let is_today = cal.today == Some(*day);
                    let is_selected = cal.selected == Some(*day);
                    let ev_select = s(node, "eventSelect").to_string();
                    let handler2 = handler.clone();
                    let date_str = format_day(*day);
                    div()
                        .id(SharedString::from(format!("cal-{path}-wd-{day}")))
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .justify_center()
                        .py(px(2.))
                        .child(
                            div()
                                .min_w(px(22.))
                                .h(px(22.))
                                .px(px(4.))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(13.))
                                .when(is_today, |d| {
                                    d.bg(c(t.accent_deep))
                                        .text_color(c(0xffffff))
                                        .font_weight(FontWeight::SEMIBOLD)
                                })
                                .when(!is_today && is_selected, |d| {
                                    d.text_color(c(t.accent)).font_weight(FontWeight::SEMIBOLD)
                                })
                                .when(!is_today && !is_selected, |d| d.text_color(c(t.text)))
                                .child(civil_from_days(*day).2.to_string()),
                        )
                        .on_click(move |_, window, cx| {
                            if !ev_select.is_empty() {
                                handler2(ev_select.clone(), json!({"date": date_str}), window, cx);
                            }
                        })
                })),
        );
    // The strip doubles as the all-day drop zone, so it stays
    // visible (one lane) while drag rescheduling is enabled.
    if lane_count > 0 || cal.drag_enabled() {
        let mut strip_row = div().flex().border_t_1().border_color(c(t.border)).child(
            div()
                .w(px(44.))
                .flex_none()
                .py(px(4.))
                .text_center()
                .text_size(px(10.))
                .text_color(c(t.text_faint))
                .child("全天"),
        );
        for (col, day) in days.iter().enumerate() {
            let mut cell = div()
                .id(SharedString::from(format!("cal-{path}-strip-{day}")))
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .p(px(3.))
                .when(col > 0, |d| d.border_l_1().border_color(c(t.border)));
            for lane in 0..lane_count.max(1).min(4) {
                match segments
                    .iter()
                    .find(|s| s.lane == lane && s.from_col <= col && col <= s.to_col)
                {
                    Some(seg) => {
                        cell = cell.child(entry_chip(
                            node,
                            t,
                            handler,
                            path,
                            cal,
                            &strip[seg.entry],
                            seg,
                            col,
                        ));
                    }
                    None => cell = cell.child(div().h(px(18.))),
                }
            }
            if let Some(preview) = drop_preview_chip(t, *day) {
                cell = cell.child(preview);
            }
            cell = day_drop_target(cell, node, t, handler, path, cal, *day, "strip");
            strip_row = strip_row.child(cell);
        }
        root = root.child(strip_row);
    }
    // Hour axis
    let mut axis = div().flex().border_t_1().border_color(c(t.border));
    let mut gutter = div().w(px(44.)).flex_none().flex().flex_col();
    for hour in 0..24 {
        gutter = gutter.child(
            div()
                .h(px(HOUR_PX))
                .pr(px(6.))
                .text_right()
                .text_size(px(10.))
                .text_color(c(t.text_faint))
                .child(format!("{hour:02}:00")),
        );
    }
    axis = axis.child(gutter);
    for (col, day) in days.iter().enumerate() {
        let mut column = div()
            .id(SharedString::from(format!("cal-{path}-col-{day}")))
            .flex_1()
            .min_w(px(0.))
            .relative()
            .h(px(HOUR_PX * 24.))
            .when(col > 0, |d| d.border_l_1().border_color(c(t.border)));
        for hour in 0..24 {
            column = column.child(
                div()
                    .absolute()
                    .top(px(HOUR_PX * hour as f32))
                    .left(px(0.))
                    .right(px(0.))
                    .h(px(HOUR_PX))
                    .when(hour > 0, |d| d.border_t_1().border_color(c(t.border))),
            );
        }
        // Now-line on today.
        if cal.today == Some(*day) {
            if let Some(now_min) = node.get("nowMinutes").and_then(|v| v.as_u64()) {
                let top = HOUR_PX * (now_min.min(1439) as f32) / 60.;
                column = column.child(
                    div()
                        .absolute()
                        .top(px(top))
                        .left(px(0.))
                        .right(px(0.))
                        .h(px(2.))
                        .bg(c(0xe5484d)),
                );
            }
        }
        for entry in cal
            .entries
            .iter()
            .filter(|e| !e.all_day && e.start == *day && e.end == *day && e.start_min.is_some())
        {
            let start = entry.start_min.unwrap_or(0) as f32;
            let end = entry
                .end_min
                .map(|m| m as f32)
                .filter(|m| *m > start)
                .unwrap_or(start + 60.);
            let color = entry.color.unwrap_or(t.accent_deep);
            let top = HOUR_PX * start / 60.;
            let height = (HOUR_PX * (end - start) / 60.).max(20.);
            let block = div()
                .id(SharedString::from(format!("cal-{path}-t-{}", entry.id)))
                .absolute()
                .top(px(top))
                .left(px(2.))
                .right(px(2.))
                .h(px(height))
                .px(px(5.))
                .py(px(2.))
                .rounded(px(4.))
                .overflow_hidden()
                .bg(rgb(color).opacity(0.2))
                .border_l_2()
                .border_color(c(color))
                .text_size(px(11.))
                .text_color(c(t.text))
                .hover(|st| st.bg(rgb(color).opacity(0.32)))
                .child(format!(
                    "{:02}:{:02} {}",
                    (start / 60.) as u32,
                    (start % 60.) as u32,
                    entry.title
                ))
                .when(is_drag_source(entry), |d| d.opacity(0.4))
                .on_click(entry_open_click(handler, s(node, "eventOpen"), &entry.id));
            let block = match entry_drag(cal, entry) {
                Some(drag) => crate::schema_drag::make_draggable(
                    block,
                    drag,
                    drag_events(cal, node, handler),
                    t,
                ),
                None => block,
            };
            column = column.child(block);
        }
        // Drop preview on the hour axis: snapped ghost block.
        if let Some(preview) = hour_drop_preview(t, *day) {
            column = column.child(preview);
        }
        {
            let ev_double = s(node, "eventDouble").to_string();
            let ev_select = s(node, "eventSelect").to_string();
            let handler2 = handler.clone();
            let date_str = format_day(*day);
            column = column.on_click(move |event, window, cx| {
                if event.click_count() >= 2 && !ev_double.is_empty() {
                    handler2(ev_double.clone(), json!({"date": date_str}), window, cx);
                } else if !ev_select.is_empty() {
                    handler2(ev_select.clone(), json!({"date": date_str}), window, cx);
                }
            });
        }
        if cal.drag_enabled() {
            let target_day = *day;
            column = crate::schema_drag::make_drop_target(
                column,
                DropSpec {
                    owner: cal.owner.clone(),
                    hover: DragHover {
                        key: format!("cal:{path}:hour:{day}:snap:{}", cal.snap_minutes),
                        day: Some(*day),
                        minutes: None,
                        all_day_zone: false,
                    },
                    drop_event: cal.event_drop.clone(),
                    over_event: String::new(),
                    target_payload: json!({}),
                    handler: handler.clone(),
                },
                t,
                Some(std::rc::Rc::new(move |drag, hover| match &drag.kind {
                    DragKind::Calendar(cal_drag) => {
                        let minutes = hover.and_then(|h| h.minutes).unwrap_or(0);
                        drop_result(cal_drag, target_day, Some(minutes))
                    }
                    DragKind::Generic => {
                        let minutes = hover.and_then(|h| h.minutes).unwrap_or(0);
                        undated_drop(drag, target_day, Some(minutes))
                    }
                })),
            );
        }
        axis = axis.child(column);
    }
    root.child(axis)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_roundtrip_and_known_weekdays() {
        // 1970-01-01 Thursday, 2000-01-01 Saturday, 2024-02-29 Thursday.
        assert_eq!(weekday(days_from_civil(1970, 1, 1)), 4);
        assert_eq!(weekday(days_from_civil(2000, 1, 1)), 6);
        assert_eq!(weekday(days_from_civil(2024, 2, 29)), 4);
        for (y, m, d) in [(2026, 12, 24), (2026, 2, 28), (2024, 2, 29), (1999, 12, 31)] {
            assert_eq!(civil_from_days(days_from_civil(y, m, d)), (y, m, d));
        }
    }

    #[test]
    fn parse_day_validates_and_keeps_wall_clock() {
        assert_eq!(
            parse_day("2026-12-24"),
            Some((days_from_civil(2026, 12, 24), None))
        );
        assert_eq!(
            parse_day("2026-12-24T09:30"),
            Some((days_from_civil(2026, 12, 24), Some(570)))
        );
        // Offset suffix ignored: wall-clock day, no UTC shift.
        assert_eq!(
            parse_day("2026-12-24T23:30:00+08:00"),
            Some((days_from_civil(2026, 12, 24), Some(1410)))
        );
        assert_eq!(parse_day("2026-02-30"), None);
        assert_eq!(parse_day("2026-13-01"), None);
        assert_eq!(parse_day("2026/12/24"), None);
        assert_eq!(parse_day(""), None);
        assert_eq!(format_day(days_from_civil(2026, 1, 5)), "2026-01-05");
    }

    #[test]
    fn month_grid_month_boundary_and_week_start() {
        // Dec 2026: Dec 1 is a Tuesday.
        let anchor = days_from_civil(2026, 12, 24);
        let mon = month_grid(anchor, 1);
        assert_eq!(mon.len(), 42);
        assert_eq!(format_day(mon[0]), "2026-11-30");
        assert_eq!(format_day(mon[41]), "2027-01-10");
        let sun = month_grid(anchor, 0);
        assert_eq!(format_day(sun[0]), "2026-11-29");
        // Feb 2026 starts on Sunday: Monday-start grid begins Jan 26.
        let feb = month_grid(days_from_civil(2026, 2, 10), 1);
        assert_eq!(format_day(feb[0]), "2026-01-26");
        assert_eq!(
            add_months(days_from_civil(2026, 1, 31), 1),
            days_from_civil(2026, 2, 28)
        );
        assert_eq!(
            add_months(days_from_civil(2026, 12, 15), 1),
            days_from_civil(2027, 1, 15)
        );
    }

    fn entry(id: &str, start: &str, end: &str) -> CalEntry {
        parse_entries(&json!({"entries": [
            {"id": id, "title": id, "start": start, "end": end}
        ]}))
        .pop()
        .unwrap()
    }

    #[test]
    fn week_segments_cross_day_lanes() {
        // Week of Mon 2026-12-21 .. Sun 2026-12-27.
        let week_first = days_from_civil(2026, 12, 21);
        let entries = vec![
            entry("a", "2026-12-23", "2026-12-25"), // Wed–Fri
            entry("b", "2026-12-24", "2026-12-24"), // Thu, overlaps a
            entry("c", "2026-12-19", "2026-12-22"), // starts before week
            entry("d", "2027-01-05", "2027-01-05"), // outside
        ];
        let segs = week_segments(&entries, week_first);
        assert_eq!(segs.len(), 3);
        let by_id = |id: &str| {
            segs.iter()
                .find(|s| entries[s.entry].id == id)
                .unwrap()
                .clone()
        };
        let a = by_id("a");
        assert_eq!(
            (a.from_col, a.to_col, a.starts_here, a.ends_here),
            (2, 4, true, true)
        );
        let b = by_id("b");
        assert_ne!(b.lane, a.lane, "overlapping entries need distinct lanes");
        let c = by_id("c");
        assert_eq!((c.from_col, c.to_col, c.starts_here), (0, 1, false));
    }

    #[test]
    fn parse_entries_skips_bad_and_caps() {
        let node = json!({"entries": [
            {"id": "ok", "title": "好", "start": "2026-12-24T09:00", "end": "2026-12-24T10:00"},
            {"id": "bad", "title": "坏", "start": "not-a-date"},
            {"id": "rev", "title": "逆", "start": "2026-12-25", "end": "2026-12-24"}
        ]});
        let entries = parse_entries(&node);
        assert_eq!(entries.len(), 2);
        let ok = entries.iter().find(|e| e.id == "ok").unwrap();
        assert!(!ok.all_day);
        assert_eq!(ok.start_min, Some(540));
        let rev = entries.iter().find(|e| e.id == "rev").unwrap();
        assert_eq!(rev.end, rev.start);
    }

    fn drag_of(start: &str, end: Option<&str>, all_day: bool) -> CalendarDrag {
        let (s, smin) = parse_day(start).unwrap();
        let (e, emin) = end.map(|v| parse_day(v).unwrap()).unwrap_or((s, smin));
        CalendarDrag {
            entry_id: "e1".into(),
            title: "条目".into(),
            start: s,
            start_min: smin,
            end: e,
            end_min: emin,
            all_day,
            had_end: end.is_some(),
            color: None,
        }
    }

    #[test]
    fn drop_month_translates_cross_day_span() {
        // 24→26 cross-day bar dropped on 28: whole span shifts.
        let drag = drag_of("2026-12-24", Some("2026-12-26"), true);
        let out = drop_result(&drag, days_from_civil(2026, 12, 28), None).unwrap();
        assert_eq!(out["to"]["start"], "2026-12-28");
        assert_eq!(out["to"]["end"], "2026-12-30");
        assert_eq!(out["to"]["allDay"], true);
        assert_eq!(out["from"]["start"], "2026-12-24");
        // Same day is a no-op.
        assert!(drop_result(&drag, days_from_civil(2026, 12, 24), None).is_none());
    }

    #[test]
    fn drop_hour_preserves_duration_and_time() {
        let drag = drag_of("2026-12-24T09:30", Some("2026-12-24T11:00"), false);
        let out = drop_result(&drag, days_from_civil(2026, 12, 25), Some(14 * 60)).unwrap();
        assert_eq!(out["to"]["start"], "2026-12-25T14:00");
        assert_eq!(out["to"]["end"], "2026-12-25T15:30");
        assert_eq!(out["to"]["allDay"], false);
        // Same slot is a no-op.
        assert!(drop_result(&drag, days_from_civil(2026, 12, 24), Some(570)).is_none());
    }

    #[test]
    fn drop_converts_between_all_day_and_timed() {
        // Timed → month cell strips the time, keeps the span.
        let drag = drag_of("2026-12-24T09:30", Some("2026-12-25T11:00"), false);
        let out = drop_result(&drag, days_from_civil(2026, 12, 24), None).unwrap();
        assert_eq!(out["to"]["start"], "2026-12-24");
        assert_eq!(out["to"]["end"], "2026-12-25");
        assert_eq!(out["to"]["allDay"], true);
        // All-day → hour axis becomes a 1-hour timed entry,
        // crossing midnight rolls the end day.
        let drag = drag_of("2026-12-24", None, true);
        let out = drop_result(&drag, days_from_civil(2026, 12, 24), Some(23 * 60 + 30)).unwrap();
        assert_eq!(out["to"]["start"], "2026-12-24T23:30");
        assert_eq!(out["to"]["end"], "2026-12-25T00:30");
    }

    #[test]
    fn drop_cross_day_timed_shifts_whole_span() {
        let drag = drag_of("2026-12-24T22:00", Some("2026-12-26T01:00"), false);
        let out = drop_result(&drag, days_from_civil(2026, 12, 27), Some(8 * 60)).unwrap();
        assert_eq!(out["to"]["start"], "2026-12-27T08:00");
        assert_eq!(out["to"]["end"], "2026-12-28T11:00");
    }
}

//! Host drag-and-drop surface for plugin Schema UI.
//!
//! Any Schema node may declare `draggable` (with a JSON
//! `dragPayload`) or `dropTarget` (with a JSON `dropPayload`);
//! the Calendar node wires its entries/cells into the same
//! machinery. Built on GPUI's native drag primitives (2px move
//! threshold, ghost view, drag-over styles, click suppression),
//! so a plain click / double-click / scroll never turns into a
//! drag by accident.
//!
//! Safety: the payload is a plugin-owned JSON value capped at
//! [`MAX_PAYLOAD_BYTES`]; it only ever flows back to the *same*
//! plugin (owner check on every target), never across plugins
//! and never into the system clipboard / platform drag. No
//! `external_drag_payload` is registered, so dragging out of the
//! window cancels instead of handing data to the OS.
//!
//! Session state lives in a thread-local (GPUI is
//! single-threaded): the schema renderer is stateless, so the
//! in-flight drag (hover target, dropped/cancelled flags, the
//! `onDragEnd` routing) is tracked here. `AppView`'s 120ms poll
//! drains finished sessions and fires `onDragEnd`; Esc is wired
//! in the root key handler (`stop_active_drag` + cancel flag).

use std::cell::RefCell;

use gpui::{
    div, prelude::*, px, rgb, App, Context, Div, Entity, Point, Render, SharedString, Stateful,
    Window,
};
use serde_json::{json, Value};

use crate::schema_ui::{c, EventHandler, SchemaTheme};

/// Serialized payload cap: drag data is an id/small record, not a
/// document channel.
pub const MAX_PAYLOAD_BYTES: usize = 16 * 1024;

/// What kind of drag this is. Generic node drags carry only the
/// plugin payload; calendar entry drags carry the entry snapshot
/// the host needs to compute the drop result.
#[derive(Clone, Debug)]
pub enum DragKind {
    Generic,
    Calendar(CalendarDrag),
}

/// Snapshot of a calendar entry being dragged (host-computed
/// drop: the plugin only receives `{entryId, from, to}`).
#[derive(Clone, Debug)]
pub struct CalendarDrag {
    pub entry_id: String,
    pub title: String,
    /// Day numbers (see schema_calendar civil math).
    pub start: i64,
    pub start_min: Option<u32>,
    pub end: i64,
    pub end_min: Option<u32>,
    pub all_day: bool,
    pub had_end: bool,
    pub color: Option<u32>,
}

/// The GPUI drag value. `owner` is the plugin id; targets refuse
/// drags from any other plugin.
#[derive(Clone, Debug)]
pub struct SchemaDrag {
    pub owner: String,
    pub payload: Value,
    pub label: String,
    pub kind: DragKind,
}

impl SchemaDrag {
    pub fn generic(owner: &str, payload: Value, label: String) -> Self {
        SchemaDrag {
            owner: owner.to_string(),
            payload,
            label,
            kind: DragKind::Generic,
        }
    }
}

/// Event routing for one drag session: which plugin view gets
/// `onDragStart` / `onDragEnd`, and under which event ids.
#[derive(Clone)]
pub struct DragEvents {
    pub view_id: String,
    pub start_event: String,
    pub end_event: String,
    pub handler: EventHandler,
}

/// Where the pointer currently hovers during a drag. Calendar
/// rendering reads this to draw the drop preview (target cell
/// highlight / snapped time block); generic targets use it to
/// fire `onDragOver` once per target change.
#[derive(Clone, Debug, PartialEq)]
pub struct DragHover {
    /// Stable identity of the hovered target (node path / date /
    /// date+snapped-minutes). `onDragOver` fires on change only.
    pub key: String,
    /// Calendar: hovered day number.
    pub day: Option<i64>,
    /// Calendar hour axis: snapped minutes of day.
    pub minutes: Option<u32>,
    /// Calendar: hover is over the all-day strip / month cell
    /// (drop converts to all-day) vs the hour axis.
    pub all_day_zone: bool,
}

struct Session {
    drag: SchemaDrag,
    events: DragEvents,
    hover: Option<DragHover>,
    dropped: bool,
    cancelled: bool,
    /// Demo staging (screenshot): no real GPUI drag behind it,
    /// poll must not end it.
    staged: bool,
}

/// A finished session waiting for `AppView`'s poll to fire
/// `onDragEnd` through the normal plugin-event path.
pub struct EndedDrag {
    pub owner: String,
    pub view_id: String,
    pub event: String,
    pub payload: Value,
}

thread_local! {
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
}

fn payload_ok(payload: &Value) -> bool {
    serde_json::to_string(payload)
        .map(|s| s.len() <= MAX_PAYLOAD_BYTES)
        .unwrap_or(false)
}

/// Validate a node-declared payload: absent → `{}`; oversized →
/// `None` (drag/drop silently disabled for that node, the node
/// itself still renders and clicks).
pub fn checked_payload(node: &Value, key: &str) -> Option<Value> {
    match node.get(key) {
        None => Some(json!({})),
        Some(value) if payload_ok(value) => Some(value.clone()),
        Some(_) => None,
    }
}

/// Begin tracking a session (called from the ghost constructor,
/// i.e. exactly when GPUI promotes the press to a drag) and fire
/// `onDragStart`. Returns the session id.
fn begin_session(drag: &SchemaDrag, events: &DragEvents, window: &mut Window, cx: &mut App) {
    SESSION.with(|slot| {
        *slot.borrow_mut() = Some(Session {
            drag: drag.clone(),
            events: events.clone(),
            hover: None,
            dropped: false,
            cancelled: false,
            staged: false,
        });
    });
    if !events.start_event.is_empty() {
        (events.handler)(
            events.start_event.clone(),
            json!({"payload": drag.payload}),
            window,
            cx,
        );
    }
}

/// Current session snapshot for rendering (calendar preview /
/// source dimming). `None` when no drag is in flight.
pub fn current() -> Option<(SchemaDrag, Option<DragHover>)> {
    SESSION.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|s| (s.drag.clone(), s.hover.clone()))
    })
}

pub fn is_active() -> bool {
    SESSION.with(|slot| slot.borrow().is_some())
}

/// Esc path: mark cancelled; the root key handler stops the
/// GPUI drag, the poll then fires `onDragEnd {cancelled: true}`.
pub fn mark_cancelled() {
    SESSION.with(|slot| {
        if let Some(session) = slot.borrow_mut().as_mut() {
            session.cancelled = true;
        }
    });
}

fn mark_dropped() {
    SESSION.with(|slot| {
        if let Some(session) = slot.borrow_mut().as_mut() {
            session.dropped = true;
        }
    });
}

/// Update hover; returns true when the hover key changed (the
/// caller fires `onDragOver` then, not on every pixel).
fn set_hover(hover: Option<DragHover>) -> bool {
    SESSION.with(|slot| {
        let mut slot = slot.borrow_mut();
        let Some(session) = slot.as_mut() else {
            return false;
        };
        let changed = session.hover.as_ref().map(|h| &h.key) != hover.as_ref().map(|h| &h.key);
        session.hover = hover;
        changed
    })
}

/// Clear hover when the pointer leaves the target that set it
/// (hover keys may carry an `@minutes` suffix on the base key).
fn clear_hover_if(base_key: &str) {
    SESSION.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some(session) = slot.as_mut() {
            let mine = session
                .hover
                .as_ref()
                .map(|h| h.key == base_key || h.key.starts_with(&format!("{base_key}@")))
                .unwrap_or(false);
            if mine {
                session.hover = None;
            }
        }
    });
}

pub fn hover() -> Option<DragHover> {
    SESSION.with(|slot| slot.borrow().as_ref().and_then(|s| s.hover.clone()))
}

/// Poll drain: if a session exists but GPUI no longer has an
/// active drag (dropped, Esc-cancelled, released outside a
/// target, dragged out of the window), finish it and return the
/// `onDragEnd` routing. Staged demo sessions are left alone.
pub fn take_ended(has_active_drag: bool) -> Option<EndedDrag> {
    if has_active_drag {
        return None;
    }
    SESSION.with(|slot| {
        let mut slot = slot.borrow_mut();
        let session = slot.as_ref()?;
        if session.staged {
            return None;
        }
        let session = slot.take().unwrap();
        if session.events.end_event.is_empty() {
            return None;
        }
        Some(EndedDrag {
            owner: session.drag.owner.clone(),
            view_id: session.events.view_id.clone(),
            event: session.events.end_event.clone(),
            payload: json!({
                "payload": session.drag.payload,
                "dropped": session.dropped,
                "cancelled": session.cancelled && !session.dropped,
            }),
        })
    })
}

/// Screenshot staging: pretend `drag` is in flight hovering
/// `hover`, so calendar rendering draws the drop preview +
/// ghost chip without a real pointer drag.
pub fn stage_demo(drag: SchemaDrag, hover: DragHover, handler: EventHandler) {
    SESSION.with(|slot| {
        *slot.borrow_mut() = Some(Session {
            drag,
            events: DragEvents {
                view_id: String::new(),
                start_event: String::new(),
                end_event: String::new(),
                handler,
            },
            hover: Some(hover),
            dropped: false,
            cancelled: false,
            staged: true,
        });
    });
}

// ---------------------------------------------------------------------------
// Ghost view (follows the pointer, drawn by GPUI)
// ---------------------------------------------------------------------------

pub struct DragGhost {
    label: String,
    bg: u32,
    border: u32,
    text: u32,
    accent: u32,
}

impl Render for DragGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .py(px(5.))
            .rounded(px(6.))
            .bg(rgb(self.bg).opacity(0.92))
            .border_1()
            .border_color(c(self.border))
            .shadow_lg()
            .child(div().size(px(7.)).rounded_full().bg(c(self.accent)))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(c(self.text))
                    .child(self.label.clone()),
            )
    }
}

fn ghost(
    drag: &SchemaDrag,
    t: &SchemaTheme,
    events: &DragEvents,
    offset: Point<gpui::Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<DragGhost> {
    let _ = offset;
    begin_session(drag, events, window, cx);
    let accent = match &drag.kind {
        DragKind::Calendar(cal) => cal.color.unwrap_or(t.accent_deep),
        DragKind::Generic => t.accent_deep,
    };
    let label = if drag.label.is_empty() {
        "拖拽中".to_string()
    } else {
        drag.label.clone()
    };
    let (bg, border, text) = (t.modal_bg, t.modal_border, t.text);
    cx.new(|_| DragGhost {
        label,
        bg,
        border,
        text,
        accent,
    })
}

// ---------------------------------------------------------------------------
// Element wiring
// ---------------------------------------------------------------------------

/// Make a stateful element draggable. The press must move past
/// GPUI's 2px threshold before the drag starts, so click /
/// double-click handlers on the same element keep working.
pub fn make_draggable(
    el: Stateful<Div>,
    drag: SchemaDrag,
    events: DragEvents,
    t: &SchemaTheme,
) -> Stateful<Div> {
    let theme = t.clone();
    el.cursor_grab()
        .on_drag(drag, move |drag, offset, window, cx| {
            ghost(drag, &theme, &events, offset, window, cx)
        })
}

/// What a drop target reports back. `compute` turns the drag +
/// final hover into the event payload (`None` = reject silently,
/// e.g. calendar no-op drop on the same day).
pub struct DropSpec {
    pub owner: String,
    /// Hover identity + calendar zone info for this target.
    pub hover: DragHover,
    /// Event id fired on drop (empty = highlight only).
    pub drop_event: String,
    /// Event id fired when hover enters this target (generic
    /// nodes only; calendar targets pass empty).
    pub over_event: String,
    /// Target payload echoed to the plugin (generic nodes).
    pub target_payload: Value,
    pub handler: EventHandler,
}

/// Wire a stateful element as a drop target: drag-over
/// highlight (same-plugin drags only), hover tracking for the
/// calendar preview / `onDragOver`, and the drop itself.
/// `compute` is only consulted for calendar targets; generic
/// targets pass `None` and get `{payload, target}`.
pub fn make_drop_target(
    el: Stateful<Div>,
    spec: DropSpec,
    t: &SchemaTheme,
    compute: Option<std::rc::Rc<dyn Fn(&SchemaDrag, Option<&DragHover>) -> Option<Value>>>,
) -> Stateful<Div> {
    let accent = t.accent_deep;
    let owner_over = spec.owner.clone();
    let owner_can = spec.owner.clone();
    let owner_move = spec.owner.clone();
    let owner_drop = spec.owner.clone();
    let hover_spec = spec.hover.clone();
    let over_event = spec.over_event.clone();
    let drop_event = spec.drop_event.clone();
    let target_payload_move = spec.target_payload.clone();
    let target_payload = spec.target_payload.clone();
    let handler_move = spec.handler.clone();
    let handler_drop = spec.handler.clone();
    el.drag_over::<SchemaDrag>(move |style, drag, _window, _cx| {
        if drag.owner == owner_over {
            style.bg(rgb(accent).opacity(0.14))
        } else {
            style
        }
    })
    .can_drop(move |value, _window, _cx| {
        value
            .downcast_ref::<SchemaDrag>()
            .map(|drag| drag.owner == owner_can)
            .unwrap_or(false)
    })
    .on_drag_move::<SchemaDrag>(move |event, window, cx| {
        let Some((drag, _)) = current() else {
            return;
        };
        if drag.owner != owner_move {
            return;
        }
        // on_drag_move fires for every move while a drag of this
        // type is active; only count it when the pointer is
        // actually inside this target's bounds.
        let pos = event.event.position;
        let bounds = event.bounds;
        let inside = pos.x >= bounds.origin.x
            && pos.x < bounds.origin.x + bounds.size.width
            && pos.y >= bounds.origin.y
            && pos.y < bounds.origin.y + bounds.size.height;
        if inside {
            let mut hover = hover_spec.clone();
            // Hour-axis targets encode the snapped minute in the
            // hover key via the calendar's own move handler; the
            // generic path keeps the static hover.
            if hover.minutes.is_none() && hover.day.is_some() && !hover.all_day_zone {
                // Calendar hour column: derive snapped minutes
                // from the pointer's offset inside the column.
                let rel_y = f32::from(pos.y - bounds.origin.y);
                let total = f32::from(bounds.size.height).max(1.);
                let raw = (rel_y / total * 1440.).clamp(0., 1439.);
                let snap = snap_minutes_from_key(&hover.key);
                let snapped = snap_to(raw as u32, snap);
                hover.minutes = Some(snapped);
                hover.key = format!("{}@{snapped}", hover.key);
            }
            if set_hover(Some(hover)) && !over_event.is_empty() {
                handler_move(
                    over_event.clone(),
                    json!({"payload": drag.payload, "target": target_payload_move}),
                    window,
                    cx,
                );
            }
        } else {
            clear_hover_if(&hover_spec.key);
        }
    })
    .on_drop::<SchemaDrag>(move |drag, window, cx| {
        if drag.owner != owner_drop || drop_event.is_empty() {
            return;
        }
        let payload = match &compute {
            Some(compute) => match compute(drag, hover().as_ref()) {
                Some(payload) => payload,
                None => return,
            },
            None => json!({"payload": drag.payload, "target": target_payload}),
        };
        mark_dropped();
        handler_drop(drop_event.clone(), payload, window, cx);
    })
}

/// Snap `minutes` down to a multiple of `snap` (clamped to the
/// day). Pure; unit-tested.
pub fn snap_to(minutes: u32, snap: u32) -> u32 {
    let snap = snap.clamp(1, 720);
    (minutes.min(1439) / snap * snap).min(1440 - snap.min(1440))
}

/// Calendar hour targets encode `snap:<minutes>` at the end of
/// their hover key so the generic move handler can snap without
/// knowing calendar layout. Default 30.
fn snap_minutes_from_key(key: &str) -> u32 {
    key.rsplit("snap:")
        .next()
        .and_then(|tail| tail.parse().ok())
        .unwrap_or(30)
}

/// Shared element id helper for drag wrappers.
pub fn drag_id(path: &str) -> SharedString {
    SharedString::from(format!("schema-drag-{path}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_cap_enforced() {
        let small = json!({"id": "a"});
        assert_eq!(
            checked_payload(&json!({"dragPayload": small}), "dragPayload"),
            Some(small)
        );
        assert_eq!(checked_payload(&json!({}), "dragPayload"), Some(json!({})));
        let big = json!({"blob": "x".repeat(MAX_PAYLOAD_BYTES)});
        assert_eq!(
            checked_payload(&json!({"dragPayload": big}), "dragPayload"),
            None
        );
    }

    #[test]
    fn snap_rounds_down_and_clamps() {
        assert_eq!(snap_to(0, 30), 0);
        assert_eq!(snap_to(29, 30), 0);
        assert_eq!(snap_to(30, 30), 30);
        assert_eq!(snap_to(95, 30), 90);
        assert_eq!(snap_to(1439, 30), 1410);
        assert_eq!(snap_to(1439, 60), 1380);
        assert_eq!(snap_to(100, 0), 100);
        assert_eq!(snap_to(100, 15), 90);
    }

    #[test]
    fn drag_uses_gpui_threshold_and_never_leaves_the_window() {
        // Click-vs-drag regression guard: dragging must go
        // through GPUI's on_drag (2px move threshold, click
        // suppression), never a hand-rolled mouse-down drag;
        // and no platform payload may be registered, so the
        // payload cannot leave the window / reach the clipboard.
        let src = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/schema_drag.rs"),
        )
        .unwrap();
        let src = src.split("#[cfg(test)]").next().unwrap();
        assert!(src.contains(".on_drag(drag"), "must use GPUI on_drag");
        assert!(
            !src.contains("external_drag_payload("),
            "payload must not leave the window"
        );
        assert!(
            !src.contains("on_mouse_down"),
            "no hand-rolled drag start (click would misfire)"
        );
        // AppView split into src/app/*.rs; scan main + app modules.
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
        for e in std::fs::read_dir(root.join("src/app")).unwrap().flatten() {
            main.push_str(&std::fs::read_to_string(e.path()).unwrap());
        }
        assert!(main.contains("stop_active_drag"), "Esc must cancel drag");
        assert!(main.contains("take_ended"), "poll must fire onDragEnd");
    }

    #[test]
    fn session_end_only_after_drag_finishes() {
        // No session: nothing to end.
        assert!(take_ended(false).is_none());
        let handler: EventHandler = std::rc::Rc::new(|_, _, _, _| {});
        stage_demo(
            SchemaDrag::generic("p", json!({"id": 1}), "x".into()),
            DragHover {
                key: "k".into(),
                day: None,
                minutes: None,
                all_day_zone: false,
            },
            handler,
        );
        // Staged demo sessions survive the poll.
        assert!(take_ended(false).is_none());
        assert!(is_active());
        SESSION.with(|slot| *slot.borrow_mut() = None);
        assert!(!is_active());
    }
}

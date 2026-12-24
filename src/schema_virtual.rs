//! VirtualList host component: true variable-height virtualization
//! for plugin views (chat messages, task rows).
//!
//! Built on GPUI's `list` element, which owns the hard parts:
//! measured item heights cached in a sum tree, scroll anchoring by
//! item index + offset-in-item (content above the viewport growing
//! or being remeasured does not move what the user is reading),
//! width-change invalidation of every cached height, overdraw
//! measurement around the viewport, and follow-tail semantics
//! (auto-scroll with the tail while at the bottom, pause when the
//! user scrolls up, resume when they return to the bottom).
//!
//! This module owns the schema-facing state the stateless renderer
//! cannot: one `ListState` per plugin/view/path (same thread-local
//! pattern as the overflow-scroll handles), diffed against the
//! incoming children on every render:
//!
//! - children carry a stable `key` (TSX `key` prop); the key
//!   sequence diff decides `splice` ranges so measured heights
//!   follow item identity across inserts/removals, not position.
//! - a content hash per child decides `remeasure_items` for rows
//!   whose content changed in place (a streaming chat message
//!   growing taller) without invalidating neighbours.
//! - `estimatedItemHeight` seeds the size hint for unmeasured
//!   rows so the scrollbar proportion is approximately right from
//!   the first frame and converges as rows are measured.
//!
//! Only visible rows (± overdraw) are turned into GPUI elements;
//! off-screen children exist only as JSON in the schema tree.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    div, list, prelude::*, px, rgb, CursorStyle, Div, FollowMode, ListAlignment, ListOffset,
    ListState, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, SharedString,
};
use serde_json::Value;

use crate::schema_ui::{EventHandler, SchemaInputState, SchemaScope, SchemaTheme};

/// Hard cap on children a plugin may hand one VirtualList. The
/// schema tree itself is JSON the plugin already paid to build;
/// the cap only stops pathological trees from pinning host memory
/// in the key/hash tables.
pub const MAX_ITEMS: usize = 10_000;
/// Extra measured space above/below the viewport (px). Rows in
/// the overdraw are built and measured so fast scrolling does not
/// pop in, at a bounded element cost.
const OVERDRAW: f32 = 400.;

struct VirtualState {
    list: ListState,
    keys: Vec<String>,
    hashes: Vec<u64>,
    /// Last `pinBottom` value seen; a change scrolls to the end
    /// and (re)engages follow-tail.
    pin: u64,
    follow: Follow,
    estimated: f32,
    /// Rows actually built into elements on the last frame
    /// (perf assertions / OBNOTE_PERF).
    built_last_frame: Rc<std::cell::Cell<usize>>,
    /// Screenshot staging (OBNOTE_DEMO_SCROLL_ITEM) done flag.
    demo_scrolled: bool,
}

thread_local! {
    static STATES: RefCell<HashMap<String, VirtualState>> =
        RefCell::new(HashMap::new());
    /// The list the user last clicked into; PageUp/PageDown/Home/
    /// End route here from the app key handler.
    static ACTIVE: RefCell<Option<String>> = const { RefCell::new(None) };
    /// In-flight scrollbar-thumb drag: (state key, grab offset
    /// inside the thumb in px).
    static THUMB_DRAG: RefCell<Option<(String, f32)>> = const { RefCell::new(None) };
}

fn state_key(scope: SchemaScope, path: &str) -> String {
    format!("{}/{}/{}", scope.plugin, scope.view, path)
}

/// Stable identity for one child: explicit `key`, else position.
/// Position keys still virtualize correctly; identity-following
/// heights across inserts need real keys (documented in SDK).
fn child_key(child: &Value, index: usize) -> String {
    match child.get("key") {
        Some(Value::String(text)) if !text.is_empty() => text.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => format!("#{index}"),
    }
}

pub(crate) fn child_hash(child: &Value) -> u64 {
    // Structural walk, no JSON serialization: hashing 1000 rows
    // per re-render must stay well under a frame (bench
    // virtual_list_1000). Object key order is insertion order
    // from the plugin's render, stable across re-renders.
    fn walk(value: &Value, hash: u64) -> u64 {
        let mix = crate::rendering::fast_hash_mix;
        match value {
            Value::Null => mix(hash, b"n"),
            Value::Bool(b) => mix(hash, if *b { b"t" } else { b"f" }),
            Value::Number(n) => mix(hash, n.to_string().as_bytes()),
            Value::String(text) => mix(mix(hash, b"s"), text.as_bytes()),
            Value::Array(items) => {
                let mut hash = mix(hash, b"[");
                for item in items {
                    hash = walk(item, hash);
                }
                mix(hash, b"]")
            }
            Value::Object(map) => {
                let mut hash = mix(hash, b"{");
                for (key, item) in map {
                    hash = walk(item, mix(hash, key.as_bytes()));
                }
                mix(hash, b"}")
            }
        }
    }
    walk(child, 0xcbf2_9ce4_8422_2325)
}

/// One splice operation: replace `old[range]` with `count` new
/// items. Pure, so the diff is unit-testable without GPUI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Splice {
    pub range: std::ops::Range<usize>,
    pub count: usize,
}

/// Diff old/new key sequences into the minimal single splice
/// (common prefix + common suffix). Chat appends, task inserts
/// and group reorders all reduce to one contiguous replacement;
/// a full reshuffle becomes one whole-range splice, which is
/// still correct (heights remeasure, anchor kept by GPUI).
pub fn diff_keys(old: &[String], new: &[String]) -> Option<Splice> {
    let mut prefix = 0;
    while prefix < old.len() && prefix < new.len() && old[prefix] == new[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < old.len() - prefix
        && suffix < new.len() - prefix
        && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let range = prefix..old.len() - suffix;
    let count = new.len() - prefix - suffix;
    if range.is_empty() && count == 0 {
        None
    } else {
        Some(Splice { range, count })
    }
}

/// Indices whose content changed while identity stayed: these
/// rows remeasure in place (streaming growth), neighbours keep
/// their cached heights.
pub fn changed_indices(old_hashes: &[u64], new_hashes: &[u64]) -> Vec<usize> {
    old_hashes
        .iter()
        .zip(new_hashes.iter())
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(i, _)| i)
        .collect()
}

/// Follow-tail state machine, mirrored for tests: the host owns
/// the transitions, GPUI's FollowMode executes them. Scrolling
/// up pauses, returning to the bottom resumes, a `pinBottom`
/// bump (send / stream chunk while following) re-engages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Follow {
    /// Not a follow-tail list.
    Off,
    /// At the bottom: new content auto-scrolls.
    Following,
    /// User scrolled up: position frozen until they return.
    Paused,
}

pub fn follow_on_scroll_up(follow: Follow) -> Follow {
    match follow {
        Follow::Following => Follow::Paused,
        other => other,
    }
}

pub fn follow_on_reach_bottom(follow: Follow) -> Follow {
    match follow {
        Follow::Paused => Follow::Following,
        other => other,
    }
}

pub fn follow_on_pin(follow: Follow) -> Follow {
    match follow {
        Follow::Off => Follow::Off,
        _ => Follow::Following,
    }
}

/// Keyboard paging amounts: PageUp/PageDown move ~90% of the
/// viewport (one line of context kept), Home/End jump.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum KeyScroll {
    By(f32),
    Top,
    Bottom,
}

pub fn key_scroll(key: &str, viewport_h: f32) -> Option<KeyScroll> {
    match key {
        "pageup" => Some(KeyScroll::By(-viewport_h.max(0.) * 0.9)),
        "pagedown" => Some(KeyScroll::By(viewport_h.max(0.) * 0.9)),
        "home" => Some(KeyScroll::Top),
        "end" => Some(KeyScroll::Bottom),
        _ => None,
    }
}

/// Route a paging key to the list the user last clicked into.
/// Returns true when consumed. Called from the app key handler
/// only when no input/overlay owns the keyboard and a plugin
/// surface is focused, so editor paging is never stolen.
pub fn handle_key(key: &str) -> bool {
    let Some(active) = ACTIVE.with(|a| a.borrow().clone()) else {
        return false;
    };
    STATES.with(|states| {
        let states = states.borrow();
        let Some(state) = states.get(&active) else {
            return false;
        };
        let viewport_h = f32::from(state.list.viewport_bounds().size.height);
        let Some(action) = key_scroll(key, viewport_h) else {
            return false;
        };
        match action {
            KeyScroll::By(delta) => state.list.scroll_by(px(delta)),
            KeyScroll::Top => state.list.scroll_to(ListOffset {
                item_ix: 0,
                offset_in_item: px(0.),
            }),
            KeyScroll::Bottom => state.list.scroll_to_end(),
        }
        true
    })
}

/// Rows built into GPUI elements on the last frame for one list
/// (test/perf introspection; `None` before first render).
#[cfg(test)]
pub(crate) fn built_last_frame(plugin: &str, view: &str, path: &str) -> Option<usize> {
    let key = format!("{plugin}/{view}/{path}");
    STATES.with(|states| states.borrow().get(&key).map(|s| s.built_last_frame.get()))
}

fn sync_state(
    key: &str,
    keys: Vec<String>,
    hashes: Vec<u64>,
    estimated: f32,
    follow: bool,
    pin: Option<u64>,
) -> (ListState, Rc<std::cell::Cell<usize>>) {
    STATES.with(|states| {
        let mut states = states.borrow_mut();
        let state = states.entry(key.to_string()).or_insert_with(|| {
            // Start empty: the key diff below splices the first
            // batch in (creating with keys.len() would double it).
            let list = ListState::new(0, ListAlignment::Top, px(OVERDRAW))
                .with_uniform_item_height(px(estimated));
            if follow {
                list.set_follow_mode(FollowMode::Tail);
            }
            VirtualState {
                list,
                keys: Vec::new(),
                hashes: Vec::new(),
                pin: 0,
                follow: if follow {
                    Follow::Following
                } else {
                    Follow::Off
                },
                estimated,
                built_last_frame: Rc::new(std::cell::Cell::new(0)),
                demo_scrolled: false,
            }
        });
        if state.estimated != estimated {
            state.estimated = estimated;
            state.list.clone().with_uniform_item_height(px(estimated));
        }
        // Prop toggles move between Off and Following; Paused is
        // entered by the user scrolling up (GPUI follow-tail) and
        // left by returning to the bottom or a pin bump.
        if follow && state.follow == Follow::Off {
            state.follow = Follow::Following;
            state.list.set_follow_mode(FollowMode::Tail);
        } else if !follow && state.follow != Follow::Off {
            state.follow = Follow::Off;
            state.list.set_follow_mode(FollowMode::Normal);
        } else if follow && !state.list.is_following_tail() {
            state.follow = follow_on_scroll_up(state.follow);
        } else if follow {
            state.follow = follow_on_reach_bottom(state.follow);
        }
        match diff_keys(&state.keys, &keys) {
            Some(splice) => {
                state.list.splice(splice.range.clone(), splice.count);
                // Spliced-in rows are unmeasured; seed the hint so
                // scrollbar proportion stays sane before they are
                // scrolled into view. (GPUI keeps measured rows'
                // real heights; only unmeasured rows take the hint.)
                state.list.clone().with_uniform_item_height(px(estimated));
            }
            None => {
                // Same identities: remeasure only rows whose
                // content changed (streaming growth). The scroll
                // anchor is preserved by GPUI, so a row growing
                // above the viewport does not move the reading
                // position; a row growing at the tail keeps the
                // bottom pinned while following.
                for ix in changed_indices(&state.hashes, &hashes) {
                    state.list.remeasure_items(ix..ix + 1);
                }
            }
        }
        if let Some(pin) = pin {
            if pin != state.pin {
                state.pin = pin;
                state.demo_scrolled = false;
                if follow {
                    // Re-engage follow-tail (user sent a message
                    // while scrolled up reading history).
                    state.follow = follow_on_pin(state.follow);
                    state.list.set_follow_mode(FollowMode::Tail);
                } else {
                    state.list.scroll_to_end();
                }
            }
        }
        // Screenshot staging: OBNOTE_DEMO_SCROLL_ITEM=<ix> parks
        // the list mid-way once enough rows exist (after the
        // pinBottom handling above, so it wins over follow-tail).
        if !state.demo_scrolled {
            if let Ok(ix) = std::env::var("OBNOTE_DEMO_SCROLL_ITEM")
                .unwrap_or_default()
                .parse::<usize>()
            {
                if keys.len() > ix {
                    state.demo_scrolled = true;
                    state.list.pause_following_tail();
                    state.list.scroll_to(ListOffset {
                        item_ix: ix,
                        offset_in_item: px(0.),
                    });
                }
            }
        }
        state.keys = keys;
        state.hashes = hashes;
        (state.list.clone(), state.built_last_frame.clone())
    })
}

/// Render one `virtual-list` schema node. Children are the rows;
/// each row is rendered through the normal schema renderer, but
/// only for indices GPUI asks for (visible ± overdraw).
#[allow(clippy::too_many_arguments)]
pub fn render_virtual_list(
    node: &Value,
    t: &SchemaTheme,
    input: &SchemaInputState,
    handler: &EventHandler,
    scope: SchemaScope,
    path: &str,
    depth: usize,
) -> Div {
    let children: Vec<Value> = node
        .get("children")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().take(MAX_ITEMS).cloned().collect())
        .unwrap_or_default();
    let keys: Vec<String> = children
        .iter()
        .enumerate()
        .map(|(i, child)| child_key(child, i))
        .collect();
    let hashes: Vec<u64> = children.iter().map(child_hash).collect();
    let estimated =
        crate::schema_ui::clamp_num(node.get("estimatedItemHeight"), 8., 2000.).unwrap_or(64.);
    let gap = crate::schema_ui::clamp_num(node.get("style").and_then(|s| s.get("gap")), 0., 64.)
        .unwrap_or(0.);
    let padding =
        crate::schema_ui::clamp_num(node.get("style").and_then(|s| s.get("padding")), 0., 64.)
            .unwrap_or(0.);
    let pin = node.get("pinBottom").and_then(|v| v.as_u64());
    // followTail defaults on when the plugin drives pinBottom
    // (chat); explicit false opts out.
    let follow = node
        .get("followTail")
        .and_then(|v| v.as_bool())
        .unwrap_or(pin.is_some());
    let key = state_key(scope, path);
    let total_items = children.len();
    let (list_state, built) = sync_state(&key, keys, hashes, estimated, follow, pin);
    if crate::rendering::perf_enabled() {
        let bounds = list_state.viewport_bounds();
        eprintln!(
            "[perf] virtual-list items={total_items} built_last_frame={} viewport={}x{}",
            built.get(),
            f32::from(bounds.size.width),
            f32::from(bounds.size.height)
        );
    }

    let theme = t.clone();
    let input_snapshot = input.snapshot();
    let handler = handler.clone();
    let plugin = scope.plugin.to_string();
    let view = scope.view.to_string();
    let item_path = path.to_string();
    let built_counter = built.clone();
    built.set(0);
    let total = children.len();
    let list_el = list(list_state.clone(), move |ix, _window, _cx| {
        built_counter.set(built_counter.get() + 1);
        let Some(child) = children.get(ix) else {
            return div().into_any_element();
        };
        let row = crate::schema_ui::render_node(
            child,
            &theme,
            &input_snapshot,
            &handler,
            SchemaScope {
                plugin: &plugin,
                view: &view,
            },
            &format!("{item_path}-{ix}"),
            depth + 1,
        );
        // Gap rides inside the measured row height (except after
        // the last row) so spacing survives virtualization.
        div()
            .flex()
            .flex_col()
            .w_full()
            .when(gap > 0. && ix + 1 < total, |d| d.pb(px(gap)))
            .child(row)
            .into_any_element()
    })
    .size_full()
    .p(px(padding));

    let group = format!("virtual-scroll-{path}");
    let scrollbar = render_scrollbar(&key, &group, &list_state, t);
    let key_down = key.clone();
    let key_move = key.clone();
    let key_up = key.clone();
    let key_up_out = key.clone();
    let root = div()
        .id(SharedString::from(format!("virtual-list-{path}")))
        .relative()
        .flex()
        .flex_col()
        .min_h(px(0.))
        .group(group)
        .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, _| {
            ACTIVE.with(|a| *a.borrow_mut() = Some(key_down.clone()));
        })
        .on_mouse_move(move |event: &MouseMoveEvent, window, _| {
            let drag = THUMB_DRAG.with(|d| d.borrow().clone());
            if let Some((drag_key, grab_dy)) = drag {
                if drag_key == key_move {
                    drag_thumb_to(&key_move, f32::from(event.position.y), grab_dy);
                    window.refresh();
                }
            }
        })
        .on_mouse_up(MouseButton::Left, move |_: &MouseUpEvent, window, _| {
            end_thumb_drag(&key_up);
            window.refresh();
        })
        .on_mouse_up_out(MouseButton::Left, move |_: &MouseUpEvent, window, _| {
            end_thumb_drag(&key_up_out);
            window.refresh();
        })
        .child(list_el)
        .children(scrollbar);
    div()
        .flex()
        .flex_col()
        .min_h(px(0.))
        .child(root.flex_1().min_h(px(0.)))
}

fn end_thumb_drag(key: &str) {
    let was = THUMB_DRAG.with(|d| {
        let mut d = d.borrow_mut();
        if d.as_ref().map(|(k, _)| k == key).unwrap_or(false) {
            d.take()
        } else {
            None
        }
    });
    if was.is_some() {
        STATES.with(|states| {
            if let Some(state) = states.borrow().get(key) {
                state.list.scrollbar_drag_ended();
            }
        });
    }
}

fn drag_thumb_to(key: &str, mouse_y: f32, grab_dy: f32) {
    STATES.with(|states| {
        let states = states.borrow();
        let Some(state) = states.get(key) else {
            return;
        };
        let bounds = state.list.viewport_bounds();
        let viewport_h = f32::from(bounds.size.height);
        let content_h = viewport_h + f32::from(state.list.max_offset_for_scrollbar().y);
        let thumb_y = mouse_y - f32::from(bounds.origin.y) - grab_dy;
        let target =
            crate::scrollbar::scroll_top_for_thumb_y(viewport_h, content_h, thumb_y, viewport_h);
        state
            .list
            .set_offset_from_scrollbar(gpui::point(px(0.), px(-target)));
    });
}

/// Overlay scrollbar with real proportion: content height is
/// measured rows + estimated unmeasured rows, so the thumb size
/// converges to exact as the user scrolls. Drag the thumb,
/// click the track to page — same geometry as the app scrollbar.
fn render_scrollbar(
    key: &str,
    group: &str,
    list_state: &ListState,
    t: &SchemaTheme,
) -> Option<gpui::AnyElement> {
    let bounds = list_state.viewport_bounds();
    let viewport_h = f32::from(bounds.size.height);
    if viewport_h <= 0. {
        return None;
    }
    let max_scroll = f32::from(list_state.max_offset_for_scrollbar().y);
    let scroll_top = -f32::from(list_state.scroll_px_offset_for_scrollbar().y);
    let content_h = viewport_h + max_scroll;
    let thumb = crate::scrollbar::thumb_geometry(viewport_h, content_h, scroll_top, viewport_h)?;
    let dragging = THUMB_DRAG.with(|d| d.borrow().as_ref().map(|(k, _)| k == key).unwrap_or(false));
    let key_owned = key.to_string();
    let list_down = list_state.clone();
    Some(
        div()
            .id(SharedString::from(format!("virtual-scrollbar-{key}")))
            .absolute()
            .right(px(0.))
            .top(px(0.))
            .bottom(px(0.))
            .w(px(12.))
            .cursor(CursorStyle::Arrow)
            .on_mouse_down(
                MouseButton::Left,
                move |event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let bounds = list_down.viewport_bounds();
                    let viewport_h = f32::from(bounds.size.height);
                    let content_h = viewport_h + f32::from(list_down.max_offset_for_scrollbar().y);
                    let scroll_top = -f32::from(list_down.scroll_px_offset_for_scrollbar().y);
                    let click_y = f32::from(event.position.y) - f32::from(bounds.origin.y);
                    match crate::scrollbar::page_scroll_top(
                        viewport_h, content_h, scroll_top, viewport_h, click_y,
                    ) {
                        Some(target) => {
                            list_down.set_offset_from_scrollbar(gpui::point(px(0.), px(-target)));
                        }
                        None => {
                            if let Some(thumb) = crate::scrollbar::thumb_geometry(
                                viewport_h, content_h, scroll_top, viewport_h,
                            ) {
                                list_down.scrollbar_drag_started();
                                THUMB_DRAG.with(|d| {
                                    *d.borrow_mut() = Some((key_owned.clone(), click_y - thumb.y));
                                });
                            }
                        }
                    }
                    window.refresh();
                },
            )
            .child(
                div()
                    .absolute()
                    .right(px(3.))
                    .top(px(thumb.y))
                    .w(px(6.))
                    .h(px(thumb.height))
                    .rounded_full()
                    .bg(rgb(t.text_faint).opacity(if dragging { 0.55 } else { 0.35 }))
                    .opacity(if dragging { 1. } else { 0. })
                    .group_hover(group.to_string(), |s| s.opacity(1.)),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn diff_append_prepend_remove_replace() {
        // Append (chat send): one splice at the tail.
        assert_eq!(
            diff_keys(&keys(&["a", "b"]), &keys(&["a", "b", "c"])),
            Some(Splice {
                range: 2..2,
                count: 1
            })
        );
        // Prepend (load earlier): splice at the head, existing
        // rows keep identity (and measured heights).
        assert_eq!(
            diff_keys(&keys(&["c", "d"]), &keys(&["a", "b", "c", "d"])),
            Some(Splice {
                range: 0..0,
                count: 2
            })
        );
        // Remove middle.
        assert_eq!(
            diff_keys(&keys(&["a", "b", "c"]), &keys(&["a", "c"])),
            Some(Splice {
                range: 1..2,
                count: 0
            })
        );
        // Replace one (task moved groups): single-row splice.
        assert_eq!(
            diff_keys(&keys(&["a", "b", "c"]), &keys(&["a", "x", "c"])),
            Some(Splice {
                range: 1..2,
                count: 1
            })
        );
        // Identical: no splice, heights untouched.
        assert_eq!(diff_keys(&keys(&["a", "b"]), &keys(&["a", "b"])), None);
        // Empty to filled and back.
        assert_eq!(
            diff_keys(&[], &keys(&["a"])),
            Some(Splice {
                range: 0..0,
                count: 1
            })
        );
        assert_eq!(
            diff_keys(&keys(&["a"]), &[]),
            Some(Splice {
                range: 0..1,
                count: 0
            })
        );
        // Full reshuffle: one whole-range splice (correct, just
        // remeasures).
        assert_eq!(
            diff_keys(&keys(&["a", "b"]), &keys(&["b", "a"])),
            Some(Splice {
                range: 0..2,
                count: 2
            })
        );
    }

    #[test]
    fn changed_indices_only_content_changes() {
        assert_eq!(changed_indices(&[1, 2, 3], &[1, 9, 3]), vec![1]);
        assert_eq!(changed_indices(&[1, 2], &[1, 2]), Vec::<usize>::new());
        // Streaming tail grows: only the last row remeasures.
        assert_eq!(changed_indices(&[5, 5, 5], &[5, 5, 6]), vec![2]);
    }

    #[test]
    fn follow_tail_state_machine() {
        // Scroll up pauses; reaching bottom resumes; pin
        // re-engages from paused; Off never follows.
        assert_eq!(follow_on_scroll_up(Follow::Following), Follow::Paused);
        assert_eq!(follow_on_scroll_up(Follow::Paused), Follow::Paused);
        assert_eq!(follow_on_scroll_up(Follow::Off), Follow::Off);
        assert_eq!(follow_on_reach_bottom(Follow::Paused), Follow::Following);
        assert_eq!(follow_on_reach_bottom(Follow::Following), Follow::Following);
        assert_eq!(follow_on_pin(Follow::Paused), Follow::Following);
        assert_eq!(follow_on_pin(Follow::Off), Follow::Off);
    }

    #[test]
    fn key_scroll_amounts() {
        assert_eq!(key_scroll("pagedown", 800.), Some(KeyScroll::By(720.)));
        assert_eq!(key_scroll("pageup", 800.), Some(KeyScroll::By(-720.)));
        assert_eq!(key_scroll("home", 800.), Some(KeyScroll::Top));
        assert_eq!(key_scroll("end", 800.), Some(KeyScroll::Bottom));
        assert_eq!(key_scroll("a", 800.), None);
        // Zero-height viewport (not laid out yet): paging is a
        // no-op amount, Home/End still work.
        assert_eq!(key_scroll("pagedown", 0.), Some(KeyScroll::By(0.)));
    }

    #[test]
    fn child_key_identity() {
        assert_eq!(child_key(&serde_json::json!({"key": "m1"}), 3), "m1");
        assert_eq!(child_key(&serde_json::json!({"key": 42}), 3), "42");
        assert_eq!(child_key(&serde_json::json!({"type": "text"}), 3), "#3");
        assert_eq!(child_key(&serde_json::json!({"key": ""}), 3), "#3");
    }

    #[test]
    fn sync_state_splice_keeps_item_count_exact() {
        // Regression: creating ListState with the first batch
        // size and then splicing it in doubled the row count.
        let key = "test-plugin/main/root-1";
        let keys: Vec<String> = (0..1000).map(|i| format!("m{i}")).collect();
        let hashes = vec![7u64; 1000];
        let (list, _) = sync_state(key, keys.clone(), hashes.clone(), 96., true, Some(1));
        assert_eq!(list.item_count(), 1000);
        // Append one (chat send): exactly one more row.
        let mut keys2 = keys.clone();
        keys2.push("m1000".to_string());
        let mut hashes2 = hashes.clone();
        hashes2.push(7);
        let (list, _) = sync_state(key, keys2.clone(), hashes2.clone(), 96., true, Some(2));
        assert_eq!(list.item_count(), 1001);
        // Content-only change (streaming tail): count unchanged.
        hashes2[1000] = 9;
        let (list, _) = sync_state(key, keys2, hashes2, 96., true, Some(2));
        assert_eq!(list.item_count(), 1001);
        // Clear (new chat): back to zero.
        let (list, _) = sync_state(key, Vec::new(), Vec::new(), 96., true, Some(3));
        assert_eq!(list.item_count(), 0);
        assert_eq!(built_last_frame("test-plugin", "main", "root-1"), Some(0));
    }

    /// Visible-window bound: with a 800px viewport, ~64px rows
    /// and 400px overdraw each side, built rows stay O(viewport)
    /// even for 1000 items — the element-count assertion behind
    /// the perf claim (GPUI asks render_item only for this
    /// window; the arithmetic mirrors its overdraw contract).
    #[test]
    fn visible_window_bounded_for_1000_items() {
        let items: Vec<(f32, f32)> = (0..1000).map(|i| (i as f32 * 64., 64.)).collect();
        let range = crate::rendering::visible_range(&items, 32_000., 800., OVERDRAW);
        assert!(range.len() < 40, "window {} rows", range.len());
        assert!(range.len() > 10, "window covers viewport");
    }
}

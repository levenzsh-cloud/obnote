//! Hand-drawn stroke icons (24×24, Lucide-style geometry, drawn for this
//! project). Rendered through GPUI's `svg()` element and tinted with
//! `text_color`, so one asset serves every state color.
//!
//! `icon_paths` is the single registry: every name used anywhere in the
//! app must resolve there (a test scans the sources for icon literals
//! and asserts this), unknown names fall back to a hollow circle so a
//! plugin-supplied bad name degrades instead of crashing.

use gpui::{div, prelude::*, svg, Hsla, IntoElement};

fn icon_svg(paths: &str) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{paths}</svg>"##
    )
}

/// All registered icon names (kept in sync with `icon_paths` by test;
/// mirrored in docs/plugin-sdk.md for plugin authors).
#[allow(dead_code)]
pub const ICON_NAMES: &[&str] = &[
    "search",
    "file-search",
    "graph",
    "git-fork",
    "calendar",
    "calendar-days",
    "calendar-clock",
    "command",
    "terminal",
    "file",
    "file-plus",
    "folder",
    "bookmark",
    "settings",
    "panel-left",
    "panel-right",
    "square-pen",
    "pen-line",
    "folder-plus",
    "arrow-down-up",
    "arrow-up-down",
    "arrow-up-narrow-wide",
    "fold",
    "chevrons-down-up",
    "chevrons-up-down",
    "arrow-left",
    "arrow-right",
    "ellipsis",
    "book-open",
    "x",
    "chevron-down",
    "chevron-up",
    "chevron-right",
    "plus",
    "link",
    "list",
    "tag",
    "tags",
    "sparkles",
    "lightbulb",
    "pen",
    "eye",
    "check",
    "arrow-up-right",
    "vault",
    "columns",
    "rows",
    "keyboard",
    "puzzle",
    "plug",
    "server",
    "info",
    "sliders",
    "type",
    "palette",
    "sun",
    "moon",
    "table",
    "lock",
    "pin",
    "hash",
    "square-check",
    "shield-check",
    "image",
    "paperclip",
    "database",
    "layout-grid",
    "layout-dashboard",
    "square-kanban",
    "trash",
    "filter",
    "arrow-up",
    "arrow-down",
    "sigma",
    "clock",
    "upload",
    "download",
    "music",
    "video",
    "refresh-cw",
    "crosshair",
    "copy",
    "scissors",
    "clipboard-paste",
    "bold",
    "italic",
    "underline",
    "strikethrough",
    "eraser",
    "message-square",
    "align-left",
    "align-center",
    "align-right",
    "merge",
    "history",
    "external-link",
    "folder-open",
    "file-output",
    "list-checks",
    "text-cursor",
    "locate-fixed",
    "panel-bottom",
    "undo-2",
    "redo-2",
    "clipboard-list",
    "circle-check",
    "flame",
    "circle-help",
    "triangle-alert",
    "circle-x",
    "zap",
    "bug",
    "quote",
    "layout-template",
    "loader-circle",
    "rotate-ccw",
    "replace",
    "minus",
    "shapes",
    "maximize",
    "group",
    "sticky-note",
    "square",
    "user",
    "grip-vertical",
    "star",
    "phone",
    "mail",
    "map-pin",
    "barcode",
    "list-ordered",
    "file-text",
    "circle-dollar-sign",
    "chart-bar",
];

pub fn icon_paths(name: &str) -> Option<&'static str> {
    Some(match name {
        "star" => {
            r#"<path d="M11.5 2.3a.5.5 0 0 1 1 0l2.1 4.6 5 .6a.5.5 0 0 1 .3.9l-3.7 3.4 1 4.9a.5.5 0 0 1-.8.5L12 14.8l-4.4 2.4a.5.5 0 0 1-.8-.5l1-4.9L4.1 8.4a.5.5 0 0 1 .3-.9l5-.6Z"/>"#
        }
        "phone" => {
            r#"<path d="M22 16.9v3a2 2 0 0 1-2.2 2 19.8 19.8 0 0 1-8.6-3.1 19.5 19.5 0 0 1-6-6A19.8 19.8 0 0 1 2.1 4.2 2 2 0 0 1 4.1 2h3a2 2 0 0 1 2 1.7c.1 1 .4 2 .7 2.9a2 2 0 0 1-.5 2.1L8.1 10a16 16 0 0 0 6 6l1.3-1.3a2 2 0 0 1 2.1-.4c.9.3 1.9.5 2.9.7a2 2 0 0 1 1.6 1.9Z"/>"#
        }
        "mail" => {
            r#"<rect x="2" y="4" width="20" height="16" rx="2"/><path d="m22 7-8.97 5.7a1.94 1.94 0 0 1-2.06 0L2 7"/>"#
        }
        "map-pin" => {
            r#"<path d="M20 10c0 6-8 12-8 12s-8-6-8-12a8 8 0 0 1 16 0Z"/><circle cx="12" cy="10" r="3"/>"#
        }
        "barcode" => {
            r#"<path d="M3 5v14"/><path d="M7 5v14"/><path d="M11 5v14"/><path d="M15 5v14"/><path d="M19 5v14"/><path d="M22 5v14"/>"#
        }
        "list-ordered" => {
            r#"<path d="M10 6h11"/><path d="M10 12h11"/><path d="M10 18h11"/><path d="M4 6h1v4"/><path d="M4 10h2"/><path d="M6 18H4c0-1 2-2 2-3s-1-1.5-2-1"/>"#
        }
        "file-text" => {
            r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M10 9H8"/><path d="M16 13H8"/><path d="M16 17H8"/>"#
        }
        "circle-dollar-sign" => {
            r#"<circle cx="12" cy="12" r="10"/><path d="M16 8h-6a2 2 0 1 0 0 4h4a2 2 0 1 1 0 4H8"/><path d="M12 18V6"/>"#
        }
        "chart-bar" => {
            r#"<path d="M3 3v16a2 2 0 0 0 2 2h16"/><path d="M7 16v-5"/><path d="M12 16V8"/><path d="M17 16v-8"/>"#
        }
        "minus" => r#"<path d="M5 12h14"/>"#,
        "grip-vertical" => {
            r##"<circle cx="9" cy="5" r="1" fill="#ffffff"/><circle cx="9" cy="12" r="1" fill="#ffffff"/><circle cx="9" cy="19" r="1" fill="#ffffff"/><circle cx="15" cy="5" r="1" fill="#ffffff"/><circle cx="15" cy="12" r="1" fill="#ffffff"/><circle cx="15" cy="19" r="1" fill="#ffffff"/>"##
        }
        "square" => r#"<rect x="3" y="3" width="18" height="18" rx="2"/>"#,
        "user" => {
            r#"<path d="M19 21v-2a4 4 0 0 0-4-4H9a4 4 0 0 0-4 4v2"/><circle cx="12" cy="7" r="4"/>"#
        }
        "shapes" => {
            r#"<path d="M8.3 10a.7.7 0 1 1 0-1.4.7.7 0 0 1 0 1.4Z"/><path d="M12 2.7 19.3 15H4.7Z"/><rect x="3" y="14" width="7" height="7" rx="1"/><circle cx="17.5" cy="17.5" r="3.5"/>"#
        }
        "maximize" => {
            r#"<path d="M8 3H5a2 2 0 0 0-2 2v3"/><path d="M16 3h3a2 2 0 0 1 2 2v3"/><path d="M8 21H5a2 2 0 0 1-2-2v-3"/><path d="M16 21h3a2 2 0 0 0 2-2v-3"/>"#
        }
        "group" => {
            r#"<path d="M3 7V5a2 2 0 0 1 2-2h2"/><path d="M17 3h2a2 2 0 0 1 2 2v2"/><path d="M21 17v2a2 2 0 0 1-2 2h-2"/><path d="M7 21H5a2 2 0 0 1-2-2v-2"/><rect x="7" y="7" width="10" height="10" rx="1"/>"#
        }
        "sticky-note" => {
            r#"<path d="M16 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2V8Z"/><path d="M15 3v4a2 2 0 0 0 2 2h4"/>"#
        }
        "search" => r#"<circle cx="11" cy="11" r="7"/><path d="m21 21-4.3-4.3"/>"#,
        "replace" => {
            r#"<path d="M14 4c0-1.1.9-2 2-2h2a2 2 0 0 1 2 2v2a2 2 0 0 1-2 2h-2a2 2 0 0 1-2-2Z"/><path d="M10 20c0 1.1-.9 2-2 2H6a2 2 0 0 1-2-2v-2a2 2 0 0 1 2-2h2a2 2 0 0 1 2 2Z"/><path d="m7 17 3-3-3-3"/><path d="m17 7-3 3 3 3"/>"#
        }
        "file-search" => {
            r#"<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8Z"/><path d="M14 2v6h6"/><circle cx="11" cy="14" r="2.8"/><path d="m13.1 16.1 2.4 2.4"/>"#
        }
        "graph" => {
            r#"<circle cx="6" cy="6" r="3"/><circle cx="18" cy="8" r="3"/><circle cx="9" cy="18" r="3"/><path d="M8.5 7.5 15 8M7.5 8.8 8.5 15M16.5 10.5 11.5 16"/>"#
        }
        "git-fork" => {
            r#"<circle cx="12" cy="18" r="3"/><circle cx="6" cy="6" r="3"/><circle cx="18" cy="6" r="3"/><path d="M18 9v2a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2V9M12 12v3"/>"#
        }
        "calendar" => {
            r#"<rect x="3" y="4" width="18" height="18" rx="2"/><path d="M16 2v4M8 2v4M3 10h18"/>"#
        }
        "calendar-days" => {
            r##"<rect x="3" y="4" width="18" height="18" rx="2"/><path d="M16 2v4M8 2v4M3 10h18"/><circle cx="8" cy="14" r=".7" fill="#ffffff"/><circle cx="12" cy="14" r=".7" fill="#ffffff"/><circle cx="16" cy="14" r=".7" fill="#ffffff"/><circle cx="8" cy="18" r=".7" fill="#ffffff"/><circle cx="12" cy="18" r=".7" fill="#ffffff"/>"##
        }
        "calendar-clock" => {
            r#"<path d="M21 7.5V6a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h3.5"/><path d="M16 2v4M8 2v4M3 10h18"/><circle cx="16.5" cy="16.5" r="5.5"/><path d="M16.5 13.5v3l2 1.2"/>"#
        }
        "command" => {
            r#"<path d="M15 6v12a3 3 0 1 0 3-3H6a3 3 0 1 0 3 3V6a3 3 0 1 0-3 3h12a3 3 0 1 0-3-3"/>"#
        }
        "terminal" => r#"<path d="m4 17 6-6-6-6M12 19h8"/>"#,
        "file" => {
            r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M10 13h4M10 17h4"/>"#
        }
        "file-plus" => {
            r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4M12 18v-6M9 15h6"/>"#
        }
        "folder" => {
            r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#
        }
        "bookmark" => r#"<path d="M19 21l-7-4-7 4V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2v16z"/>"#,
        // True cog (toothed ring + hub), not the sun's ray star.
        "settings" => {
            r#"<circle cx="12" cy="12" r="3"/><path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z"/>"#
        }
        "panel-left" => r#"<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M9.5 4v16"/>"#,
        "panel-right" => {
            r#"<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M14.5 4v16"/>"#
        }
        "square-pen" => {
            r#"<path d="M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7"/><path d="M18.4 2.6a2.1 2.1 0 0 1 3 3L12 15l-4 1 1-4Z"/>"#
        }
        "pen-line" => {
            r#"<path d="M12 20h9"/><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z"/>"#
        }
        "folder-plus" => {
            r#"<path d="M12 10v6M9 13h6"/><path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#
        }
        "arrow-down-up" => r#"<path d="m3 16 4 4 4-4M7 20V4M21 8l-4-4-4 4M17 4v16"/>"#,
        "arrow-up-down" => r#"<path d="m3 8 4-4 4 4M7 4v16M21 16l-4 4-4-4M17 20V4"/>"#,
        "arrow-up-narrow-wide" => {
            r#"<path d="M3 5h6M3 10h9M3 15h12"/><path d="m16 21 3.5-3.5L23 21M19.5 17.5V21"/>"#
        }
        "fold" => r#"<path d="m7 15 5 5 5-5M7 9l5-5 5 5"/>"#,
        // Collapse-all (folders expanded): chevrons converge.
        "chevrons-down-up" => r#"<path d="m7 15 5-5 5 5M7 9l5 5 5-5"/>"#,
        // Expand-all (folders collapsed): chevrons diverge.
        "chevrons-up-down" => r#"<path d="m7 9 5-5 5 5M7 15l5 5 5-5"/>"#,
        "arrow-left" => r#"<path d="M19 12H5M12 19l-7-7 7-7"/>"#,
        "arrow-right" => r#"<path d="M5 12h14M12 5l7 7-7 7"/>"#,
        "ellipsis" => {
            r##"<circle cx="5" cy="12" r=".6" fill="#ffffff"/><circle cx="12" cy="12" r=".6" fill="#ffffff"/><circle cx="19" cy="12" r=".6" fill="#ffffff"/>"##
        }
        "book-open" => {
            r#"<path d="M2 4h6a4 4 0 0 1 4 4v12a3 3 0 0 0-3-3H2Z"/><path d="M22 4h-6a4 4 0 0 0-4 4v12a3 3 0 0 1 3-3h7Z"/>"#
        }
        "x" => r#"<path d="M18 6 6 18M6 6l12 12"/>"#,
        "chevron-down" => r#"<path d="m6 9 6 6 6-6"/>"#,
        "chevron-up" => r#"<path d="m18 15-6-6-6 6"/>"#,
        "chevron-right" => r#"<path d="m9 18 6-6-6-6"/>"#,
        "plus" => r#"<path d="M12 5v14M5 12h14"/>"#,
        "link" => {
            r#"<path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/>"#
        }
        "list" => r#"<path d="M8 6h13M8 12h13M8 18h13M3.5 6h.01M3.5 12h.01M3.5 18h.01"/>"#,
        "tag" => {
            r##"<path d="M12.586 2.586A2 2 0 0 0 11.172 2H4a2 2 0 0 0-2 2v7.172a2 2 0 0 0 .586 1.414l8.704 8.704a2.426 2.426 0 0 0 3.42 0l6.58-6.58a2.426 2.426 0 0 0 0-3.42z"/><circle cx="7.5" cy="7.5" r=".5" fill="#ffffff"/>"##
        }
        "tags" => {
            r##"<path d="M9 5.5A2 2 0 0 0 7.6 4H4a1 1 0 0 0-1 1v3.6a2 2 0 0 0 .6 1.4l7.6 7.6a2 2 0 0 0 2.8 0l4.6-4.6a2 2 0 0 0 0-2.8z"/><path d="m14.5 4.5 5.7 5.7a2 2 0 0 1 0 2.8l-1.8 1.8"/><circle cx="6.5" cy="7.5" r=".5" fill="#ffffff"/>"##
        }
        "sparkles" => {
            r#"<path d="M12 3l1.9 5.8L20 10l-6.1 1.2L12 17l-1.9-5.8L4 10l6.1-1.2z"/><path d="M19 15l.8 2.2L22 18l-2.2.8L19 21l-.8-2.2L16 18l2.2-.8z"/>"#
        }
        "lightbulb" => {
            r#"<path d="M9 18h6M10 22h4"/><path d="M12 2a7 7 0 0 0-4 12.7c.6.5 1 1.4 1 2.3h6c0-.9.4-1.8 1-2.3A7 7 0 0 0 12 2z"/>"#
        }
        "pen" => {
            r#"<path d="M17 3a2.85 2.83 0 1 1 4 4L7.5 20.5 2 22l1.5-5.5Z"/><path d="m15 5 4 4"/>"#
        }
        "eye" => {
            r#"<path d="M2.06 12.35a1 1 0 0 1 0-.7 10.75 10.75 0 0 1 19.88 0 1 1 0 0 1 0 .7 10.75 10.75 0 0 1-19.88 0"/><circle cx="12" cy="12" r="3"/>"#
        }
        "check" => r#"<path d="M20 6 9 17l-5-5"/>"#,
        "arrow-up-right" => r#"<path d="M7 7h10v10M7 17 17 7"/>"#,
        "vault" => {
            r#"<path d="m12 2 9 5-9 5-9-5z"/><path d="m3 12 9 5 9-5"/><path d="m3 17 9 5 9-5"/>"#
        }
        "columns" => r#"<rect x="3" y="3" width="18" height="18" rx="2"/><path d="M12 3v18"/>"#,
        "rows" => r#"<rect x="3" y="3" width="18" height="18" rx="2"/><path d="M3 12h18"/>"#,
        "keyboard" => {
            r#"<rect x="2" y="6" width="20" height="12" rx="2"/><path d="M6 10h.01M10 10h.01M14 10h.01M18 10h.01M6 14h.01M18 14h.01M9 14h6"/>"#
        }
        // True jigsaw piece: knob on top, socket on the right.
        "puzzle" => {
            r#"<path d="M10.2 4h1.1a2.7 2.7 0 1 1 3.4 0h2.3a3 3 0 0 1 3 3v1.6a2.7 2.7 0 1 0 0 3.4V17a3 3 0 0 1-3 3h-2.3a2.7 2.7 0 1 0-3.4 0h-1.1a3 3 0 0 1-3-3v-2.3a2.7 2.7 0 1 1 0-3.4V7a3 3 0 0 1 3-3z"/>"#
        }
        "plug" => {
            r#"<path d="M9 2v6M15 2v6"/><path d="M5 8h14v2a7 7 0 0 1-14 0z"/><path d="M12 17v5"/>"#
        }
        "server" => {
            r#"<rect x="3" y="4" width="18" height="7" rx="2"/><rect x="3" y="13" width="18" height="7" rx="2"/><path d="M7 7.5h.01M7 16.5h.01"/>"#
        }
        "info" => r#"<circle cx="12" cy="12" r="9"/><path d="M12 16v-4M12 8h.01"/>"#,
        "sliders" => {
            r#"<path d="M4 6h10M18 6h2M4 12h4M12 12h8M4 18h13M21 18h-1"/><circle cx="16" cy="6" r="2"/><circle cx="10" cy="12" r="2"/><circle cx="19" cy="18" r="2"/>"#
        }
        "type" => r#"<path d="M5 7V5h14v2M12 5v14M9 19h6"/>"#,
        "palette" => {
            r##"<circle cx="12" cy="12" r="9"/><circle cx="8.5" cy="10" r=".8" fill="#ffffff"/><circle cx="12" cy="7.5" r=".8" fill="#ffffff"/><circle cx="15.5" cy="10" r=".8" fill="#ffffff"/><path d="M12 21c4 0 9-2.7 9-9"/>"##
        }
        "sun" => {
            r#"<circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4"/>"#
        }
        "moon" => r#"<path d="M21 12.8A9 9 0 1 1 11.2 3a7 7 0 0 0 9.8 9.8z"/>"#,
        "table" => {
            r#"<rect x="3" y="3" width="18" height="18" rx="2"/><path d="M3 9h18M3 15h18M9 3v18M15 3v18"/>"#
        }
        "lock" => {
            r#"<rect x="4" y="11" width="16" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/>"#
        }
        "pin" => r#"<path d="M12 17v5M9 3h6l1 7 3 3H5l3-3z"/>"#,
        "hash" => r#"<path d="M4 9h16M4 15h16M10 3 8 21M16 3l-2 18"/>"#,
        "square-check" => {
            r#"<rect x="3" y="3" width="18" height="18" rx="3"/><path d="m8.5 12.5 2.5 2.5 5-6"/>"#
        }
        "shield-check" => {
            r#"<path d="M12 22s8-3.6 8-10V5l-8-3-8 3v7c0 6.4 8 10 8 10z"/><path d="m9 11.5 2 2 4-4.5"/>"#
        }
        "image" => {
            r#"<rect x="3" y="3" width="18" height="18" rx="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-4.5-4.5L6 21"/>"#
        }
        "paperclip" => {
            r#"<path d="m21.4 11.05-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48"/>"#
        }
        "database" => {
            r#"<ellipse cx="12" cy="5" rx="8" ry="3"/><path d="M4 5v14c0 1.7 3.6 3 8 3s8-1.3 8-3V5"/><path d="M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3"/>"#
        }
        "layout-grid" => {
            r#"<rect x="3" y="3" width="7" height="7" rx="1"/><rect x="14" y="3" width="7" height="7" rx="1"/><rect x="3" y="14" width="7" height="7" rx="1"/><rect x="14" y="14" width="7" height="7" rx="1"/>"#
        }
        "layout-dashboard" => {
            r#"<rect x="3" y="3" width="8" height="9" rx="1"/><rect x="13" y="3" width="8" height="5" rx="1"/><rect x="13" y="10" width="8" height="11" rx="1"/><rect x="3" y="14" width="8" height="7" rx="1"/>"#
        }
        "square-kanban" => {
            r#"<rect x="3" y="3" width="18" height="18" rx="2"/><path d="M8 7v7M12 7v10M16 7v4"/>"#
        }
        "trash" => r#"<path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v6M14 11v6"/>"#,
        "filter" => r#"<path d="M4 5h16l-6 7v5l-4 2v-7z"/>"#,
        "arrow-up" => r#"<path d="M12 19V5M5 12l7-7 7 7"/>"#,
        "arrow-down" => r#"<path d="M12 5v14M19 12l-7 7-7-7"/>"#,
        "sigma" => r#"<path d="M18 5H7l7 7-7 7h11"/>"#,
        "clock" => r#"<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>"#,
        "globe" => {
            r#"<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a13.5 13.5 0 0 1 0 18M12 3a13.5 13.5 0 0 0 0 18"/>"#
        }
        "upload" => r#"<path d="M12 16V4M6 10l6-6 6 6"/><path d="M4 20h16"/>"#,
        "download" => r#"<path d="M12 4v12M6 10l6 6 6-6"/><path d="M4 20h16"/>"#,
        "music" => {
            r#"<path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/>"#
        }
        "video" => {
            r#"<rect x="2" y="5" width="14" height="14" rx="2"/><path d="m16 10 6-3v10l-6-3"/>"#
        }
        "refresh-cw" => r#"<path d="M21 12a9 9 0 1 1-2.64-6.36L21 8"/><path d="M21 3v5h-5"/>"#,
        "crosshair" => {
            r##"<circle cx="12" cy="12" r="7"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3"/><circle cx="12" cy="12" r=".8" fill="#ffffff"/>"##
        }
        "clipboard-list" => {
            r#"<rect x="8" y="2" width="8" height="4" rx="1"/><path d="M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2"/><path d="M9 12h6M9 16h4"/>"#
        }
        "circle-check" => r#"<circle cx="12" cy="12" r="9"/><path d="m8.5 12.5 2.5 2.5 5-6"/>"#,
        "flame" => {
            r#"<path d="M12 22c4 0 7-2.9 7-7 0-3-2-5.5-3.5-7C14 6.5 13 4.5 13 2c-3 2-5 4.5-5 7-1-.5-1.8-1.3-2.3-2.5C5 8 5 10 5 12a7 7 0 0 0 7 10z"/>"#
        }
        "circle-help" => {
            r#"<circle cx="12" cy="12" r="9"/><path d="M9.1 9a3 3 0 0 1 5.8 1c0 2-3 3-3 3M12 17h.01"/>"#
        }
        "triangle-alert" => {
            r#"<path d="M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z"/><path d="M12 9v4M12 17h.01"/>"#
        }
        "circle-x" => r#"<circle cx="12" cy="12" r="9"/><path d="m15 9-6 6M9 9l6 6"/>"#,
        "zap" => r#"<path d="M13 2 4.5 13.5H11L9.5 22 19 10h-6.5z"/>"#,
        "bug" => {
            r#"<path d="M8 2v4M16 2v4M12 8v13"/><rect x="5" y="6" width="14" height="14" rx="7"/><path d="M2 13h3M19 13h3M3 8l3 2M21 8l-3 2M3 19l3-2M21 19l-3-2"/>"#
        }
        "copy" => {
            r#"<rect x="9" y="9" width="12" height="12" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/>"#
        }
        "scissors" => {
            r#"<circle cx="6" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M20 4 8.12 15.88M14.47 14.48 20 20M8.12 8.12 12 12"/>"#
        }
        "clipboard-paste" => {
            r#"<path d="M8 4h8a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2Z"/><path d="M9 2h6v4H9zM12 12v6M9 15l3 3 3-3"/>"#
        }
        "bold" => r#"<path d="M6 4h7a4 4 0 0 1 0 8H6zM6 12h8a4 4 0 0 1 0 8H6z"/>"#,
        "italic" => r#"<path d="M19 4h-9M14 20H5M15 4 9 20"/>"#,
        "underline" => r#"<path d="M6 4v6a6 6 0 0 0 12 0V4M5 20h14"/>"#,
        "strikethrough" => r#"<path d="M16 5H9a3 3 0 0 0-2.8 4M14 12a4 4 0 0 1 0 8H6M4 12h16"/>"#,
        "eraser" => {
            r#"<path d="m7 21-4.3-4.3a2.4 2.4 0 0 1 0-3.4l9.6-9.6a2.4 2.4 0 0 1 3.4 0l5.6 5.6a2.4 2.4 0 0 1 0 3.4L13 21"/><path d="M22 21H7M5 11l9 9"/>"#
        }
        "message-square" => {
            r#"<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>"#
        }
        "align-left" => r#"<path d="M15 12H3M17 18H3M21 6H3"/>"#,
        "align-center" => r#"<path d="M17 12H7M19 18H5M21 6H3"/>"#,
        "align-right" => r#"<path d="M21 12H9M21 18H7M21 6H3"/>"#,
        "merge" => {
            r#"<path d="m8 6 4-4 4 4M12 2v10.3a4 4 0 0 1-1.17 2.83L4 22M20 22l-4.83-4.83"/>"#
        }
        "history" => r#"<path d="M3 12a9 9 0 1 0 2.64-6.36L3 8"/><path d="M3 3v5h5M12 7v5l4 2"/>"#,
        "external-link" => {
            r#"<path d="M15 3h6v6M10 14 21 3M21 14v5a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5"/>"#
        }
        "folder-open" => {
            r#"<path d="m6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.95 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2"/>"#
        }
        "file-output" => {
            r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4M9 15l3-3 3 3M12 12v9"/>"#
        }
        "list-checks" => r#"<path d="m3 17 2 2 4-4M3 7l2 2 4-4M13 6h8M13 12h8M13 18h8"/>"#,
        "text-cursor" => r#"<path d="M12 4v16M8 6V4h8v2M8 20v-2h8v2"/>"#,
        "locate-fixed" => {
            r#"<circle cx="12" cy="12" r="3"/><circle cx="12" cy="12" r="7"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3"/>"#
        }
        "panel-bottom" => {
            r#"<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M3 14.5h18"/>"#
        }
        "undo-2" => r#"<path d="M9 14 4 9l5-5"/><path d="M4 9h10.5a5.5 5.5 0 0 1 0 11H11"/>"#,
        "redo-2" => r#"<path d="m15 14 5-5-5-5"/><path d="M20 9H9.5a5.5 5.5 0 0 0 0 11H13"/>"#,
        "quote" => {
            r#"<path d="M10 11H6a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2h2a2 2 0 0 1 2 2v6a4 4 0 0 1-4 4"/><path d="M20 11h-4a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2h2a2 2 0 0 1 2 2v6a4 4 0 0 1-4 4"/>"#
        }
        "layout-template" => {
            r#"<rect x="3" y="3" width="18" height="7" rx="1"/><rect x="3" y="14" width="9" height="7" rx="1"/><rect x="16" y="14" width="5" height="7" rx="1"/>"#
        }
        "loader-circle" => r#"<path d="M21 12a9 9 0 1 1-6.2-8.56"/>"#,
        "rotate-ccw" => {
            r#"<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/>"#
        }
        _ => return None,
    })
}

pub fn icon(name: &str, size: f32, color: Hsla) -> impl IntoElement {
    let paths = icon_paths(name).unwrap_or(r#"<circle cx="12" cy="12" r="9"/>"#);
    let data = icon_svg(paths);
    div().flex_none().child(
        svg()
            .data(data.as_bytes())
            .size(gpui::px(size))
            .text_color(color),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_names_all_resolve_and_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for name in ICON_NAMES {
            assert!(
                icon_paths(name).is_some(),
                "ICON_NAMES entry {name} has no paths"
            );
            assert!(seen.insert(name), "duplicate icon name {name}");
        }
        assert!(icon_paths("definitely-not-an-icon").is_none());
    }

    /// Extract string literals that sit in icon-name position:
    /// `icon("x"`, `icon_button(..., "id", "x"`, `nav_item("label", "x"`,
    /// `icon: "x"`, `"icon": "x"`, and `("id", "x",` ribbon/tab tuples.
    fn used_icon_names(source: &str) -> Vec<String> {
        fn literals(s: &str) -> Vec<String> {
            let mut out = Vec::new();
            let bytes = s.as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'"' {
                    let mut j = i + 1;
                    let mut lit = String::new();
                    while j < bytes.len() && bytes[j] != b'"' {
                        if bytes[j] == b'\\' {
                            j += 1;
                        }
                        if j < bytes.len() {
                            lit.push(bytes[j] as char);
                            j += 1;
                        }
                    }
                    out.push(lit);
                    i = j + 1;
                } else {
                    i += 1;
                }
            }
            out
        }
        let mut names = Vec::new();
        for line in source.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("//") {
                continue;
            }
            if let Some(pos) = line.find("icon(\"") {
                if let Some(first) = literals(&line[pos..]).into_iter().next() {
                    names.push(first);
                }
            }
            if line.contains("icon_button(") {
                let lits = literals(line);
                // icon_button(&t, "id", "name", ...) — name is 2nd literal
                // (format!("...") ids contribute one literal too).
                if lits.len() >= 2 {
                    names.push(lits[1].clone());
                }
            }
            if line.contains("nav_item(") {
                let lits = literals(line);
                if lits.len() >= 2 {
                    names.push(lits[1].clone());
                }
            }
            for marker in ["icon: \"", "\"icon\": \""] {
                if let Some(pos) = line.find(marker) {
                    if let Some(first) =
                        literals(&line[pos + marker.len() - 1..]).into_iter().next()
                    {
                        names.push(first);
                    }
                }
            }
            // Ribbon / topbar tuples: ("top-left-files", "folder", ...)
            if trimmed.starts_with("(\"") && trimmed.contains("\", \"") {
                let lits = literals(trimmed);
                if lits.len() >= 2
                    && (lits[0].starts_with("top-") || lits[0].starts_with("ribbon-"))
                {
                    names.push(lits[1].clone());
                }
            }
        }
        names
    }

    #[test]
    fn every_icon_name_used_in_sources_is_defined() {
        let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut checked = 0;
        for entry in std::fs::read_dir(&src_dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("rs")
                || path.file_name().and_then(|n| n.to_str()) == Some("icons.rs")
            {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            for name in used_icon_names(&source) {
                if name.is_empty() || !name.chars().all(|c| c.is_ascii_lowercase() || c == '-') {
                    continue;
                }
                checked += 1;
                assert!(
                    icon_paths(&name).is_some(),
                    "{} uses undefined icon {name:?}",
                    path.display()
                );
            }
        }
        assert!(checked > 40, "scan found only {checked} icon usages");
    }
}

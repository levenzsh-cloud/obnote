//! JSON Canvas document model + editing operations (pure, unit-tested).
//!
//! Implements the JSON Canvas format (jsoncanvas.org, Obsidian `.canvas`
//! files) as a UI-free logic layer: parse/serialize, node/edge editing,
//! geometry (hit test, rubber-band select, edge anchors, group
//! containment), colors, and snapshot undo/redo. The GPUI canvas view
//! (parent integration) owns rendering, pan/zoom transform, and input;
//! this module owns the document so a `.canvas` file round-trips
//! losslessly between ObNote and Obsidian.
//!
//! ## UI integration interface
//!
//! ```ignore
//! mod canvas; // in main.rs (not wired yet)
//!
//! let mut doc = canvas::CanvasDoc::parse(&fs::read_to_string(path)?)?;
//! let mut history = canvas::History::new();
//!
//! // Render: iterate `doc.nodes` in array order (later = on top);
//! // draw group nodes first as backgrounds if desired. `hit_test`
//! // already prefers cards over the group containing them.
//! // Screen <-> canvas transform (pan/zoom) is the view's job; every
//! // coordinate here is in canvas units, stored as integers like
//! // Obsidian writes them.
//! // Drag: history.push_coalesced(&doc, "move:<id>") before applying
//! // each mousemove step (only the first snapshot is kept), then
//! // history.break_coalescing() on mouse-up. Other edits:
//! // history.push(&doc) before mutating. Undo:
//! // if let Some(prev) = history.undo(&doc) { doc = prev; }
//! // Save: fs::write(path, doc.to_json())  (tab-indented, stable
//! // field order, integer coordinates).
//! // Colors: canvas::parse_color(node.color.as_deref().unwrap_or(""))
//! //   -> Option<Rgb>; Rgb::to_u32() feeds gpui::rgb().
//! // File nodes: `file` is a vault-relative path, `subpath` an
//! // optional "#Heading" / "#^block" fragment. Link nodes: `url`.
//! // Text nodes: `text` is Markdown source.
//! ```
//!
//! ## Compatibility rules
//!
//! - Unknown fields at document/node/edge level and unknown node
//!   types, sides, and ends are preserved verbatim on round-trip
//!   (captured in `extra` maps / `Unknown(..)` variants), so files
//!   written by newer Obsidian or plugins never lose data here.
//! - Parsing is lenient: missing `nodes`/`edges` default to empty,
//!   missing coordinates/sizes get defaults, float coordinates round
//!   to integers, numeric ids/colors stringify, a missing node `type`
//!   is inferred from its payload fields, and missing ids are
//!   assigned. Structurally wrong JSON (e.g. `nodes` not an array)
//!   is an error rather than a silent drop, because saving after a
//!   silent drop would destroy the file.
//! - Serialization is stable: fixed field order (id, type, x, y,
//!   width, height, color, then type-specific fields; edges: id,
//!   fromNode, fromSide, fromEnd, toNode, toSide, toEnd, color,
//!   label), unknown fields after known ones in sorted key order,
//!   `None` optionals omitted, integer coordinates, tab indent
//!   (matching Obsidian's own JSON style) plus a trailing newline.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

/// Default size for a new text card (the JSON Canvas spec example size).
pub const DEFAULT_TEXT_WIDTH: i64 = 250;
pub const DEFAULT_TEXT_HEIGHT: i64 = 60;
/// Default size for a new file card (ObNote choice).
pub const DEFAULT_FILE_WIDTH: i64 = 400;
pub const DEFAULT_FILE_HEIGHT: i64 = 400;
/// Default size for a new link card (ObNote choice).
pub const DEFAULT_LINK_WIDTH: i64 = 400;
pub const DEFAULT_LINK_HEIGHT: i64 = 200;
/// Default size for a new empty group (ObNote choice; grouping a
/// selection should size the group to the selection instead).
pub const DEFAULT_GROUP_WIDTH: i64 = 600;
pub const DEFAULT_GROUP_HEIGHT: i64 = 400;
/// Resize floor applied by `resize_node` / `set_node_rect`.
pub const MIN_NODE_WIDTH: i64 = 50;
pub const MIN_NODE_HEIGHT: i64 = 30;
/// Snapshot undo depth cap.
pub const HISTORY_LIMIT: usize = 100;

// ---------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------

/// Parse failure. Bad JSON and structurally wrong JSON are both
/// reported here; the caller should surface it and refuse to
/// overwrite the file.
#[derive(Debug)]
pub enum CanvasError {
    /// Not valid JSON at all.
    Json(serde_json::Error),
    /// Valid JSON, but not a canvas document shape.
    Invalid(String),
}

impl fmt::Display for CanvasError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CanvasError::Json(e) => write!(f, "invalid canvas JSON: {e}"),
            CanvasError::Invalid(msg) => write!(f, "invalid canvas document: {msg}"),
        }
    }
}

impl std::error::Error for CanvasError {}

impl From<serde_json::Error> for CanvasError {
    fn from(e: serde_json::Error) -> Self {
        CanvasError::Json(e)
    }
}

// ---------------------------------------------------------------------
// Id generation
// ---------------------------------------------------------------------

/// Generates 16-hex-digit ids like Obsidian's (e.g. `6f0ad84c9a5f0f8e`).
///
/// xorshift64* over a seed taken from wall-clock time, pid, and a
/// process counter — no extra dependency. `with_seed` makes tests
/// deterministic. Uniqueness within a document is additionally
/// enforced by `CanvasDoc` (it regenerates on collision), so even a
/// repeated seed cannot produce a duplicate id in one document.
#[derive(Debug, Clone)]
pub struct IdGen {
    state: u64,
}

impl IdGen {
    pub fn new() -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        let seed = nanos
            ^ ((std::process::id() as u64) << 32)
            ^ COUNTER.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed);
        Self::with_seed(seed)
    }

    pub fn with_seed(seed: u64) -> Self {
        // xorshift state must be non-zero.
        IdGen {
            state: if seed == 0 {
                0x2545_F491_4F6C_DD1D
            } else {
                seed
            },
        }
    }

    pub fn next_id(&mut self) -> String {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        format!("{:016x}", x.wrapping_mul(0x2545_F491_4F6C_DD1D))
    }
}

impl Default for IdGen {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------
// Colors
// ---------------------------------------------------------------------

/// An RGB color, channel values 0..=255.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    /// `0xRRGGBB`, for `gpui::rgb(..)`.
    pub fn to_u32(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | self.b as u32
    }

    /// `"#RRGGBB"` uppercase, as the spec writes hex colors.
    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
}

/// Obsidian's six preset canvas colors: `(preset id, name, hex)`.
/// Hex values approximate Obsidian's palette variables
/// (`--color-red` etc.); the stored form in the file is the preset
/// id `"1"`..`"6"`, so the exact rendering hex is theme territory.
pub const COLOR_PRESETS: [(&str, &str, &str); 6] = [
    ("1", "red", "#E93147"),
    ("2", "orange", "#EC7500"),
    ("3", "yellow", "#E0AC00"),
    ("4", "green", "#08B94E"),
    ("5", "cyan", "#00BFBC"),
    ("6", "purple", "#7852EE"),
];

/// The RGB value of a preset id `"1"`..`"6"`, if it is one.
pub fn preset_color(id: &str) -> Option<Rgb> {
    COLOR_PRESETS
        .iter()
        .find(|(preset, _, _)| *preset == id)
        .and_then(|(_, _, hex)| parse_hex_color(hex))
}

fn parse_hex_color(s: &str) -> Option<Rgb> {
    let hex = s.strip_prefix('#')?;
    let expanded;
    let hex = if hex.len() == 3 {
        // Lenient "#RGB" (spec only writes "#RRGGBB").
        expanded = hex.chars().flat_map(|c| [c, c]).collect::<String>();
        &expanded
    } else {
        hex
    };
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(hex, 16).ok()?;
    Some(Rgb {
        r: (v >> 16) as u8,
        g: (v >> 8) as u8,
        b: v as u8,
    })
}

/// Parse a canvas color string: preset `"1"`..`"6"` or hex
/// `"#RRGGBB"` (leniently also `"#RGB"`). `None` for anything else.
pub fn parse_color(s: &str) -> Option<Rgb> {
    preset_color(s).or_else(|| parse_hex_color(s))
}

/// Whether `s` is a color this layer will store: a preset id or a
/// hex color. `set_node_color` / `set_edge_color` reject the rest
/// so the UI cannot write a color Obsidian would not understand.
pub fn is_valid_color(s: &str) -> bool {
    parse_color(s).is_some()
}

// ---------------------------------------------------------------------
// Node / edge kinds
// ---------------------------------------------------------------------

/// Node `type`. Unknown types (future spec, plugins) are preserved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeKind {
    Text,
    File,
    Link,
    Group,
    Unknown(String),
}

impl NodeKind {
    pub fn as_str(&self) -> &str {
        match self {
            NodeKind::Text => "text",
            NodeKind::File => "file",
            NodeKind::Link => "link",
            NodeKind::Group => "group",
            NodeKind::Unknown(s) => s,
        }
    }

    pub fn from_str_lenient(s: &str) -> Self {
        match s {
            "text" => NodeKind::Text,
            "file" => NodeKind::File,
            "link" => NodeKind::Link,
            "group" => NodeKind::Group,
            other => NodeKind::Unknown(other.to_string()),
        }
    }

    pub fn is_group(&self) -> bool {
        matches!(self, NodeKind::Group)
    }
}

impl Default for NodeKind {
    fn default() -> Self {
        // Missing `type`; `CanvasDoc::parse` infers the real kind
        // from payload fields, defaulting to text.
        NodeKind::Unknown(String::new())
    }
}

impl Serialize for NodeKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for NodeKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = lenient_string_value(Value::deserialize(deserializer)?);
        Ok(NodeKind::from_str_lenient(&s))
    }
}

/// Edge attachment side. Unknown values are preserved; geometry
/// treats them like an omitted side (auto-facing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Side {
    Top,
    Right,
    Bottom,
    Left,
    Unknown(String),
}

impl Side {
    pub fn as_str(&self) -> &str {
        match self {
            Side::Top => "top",
            Side::Right => "right",
            Side::Bottom => "bottom",
            Side::Left => "left",
            Side::Unknown(s) => s,
        }
    }

    pub fn from_str_lenient(s: &str) -> Self {
        match s {
            "top" => Side::Top,
            "right" => Side::Right,
            "bottom" => Side::Bottom,
            "left" => Side::Left,
            other => Side::Unknown(other.to_string()),
        }
    }

    pub fn opposite(&self) -> Option<Side> {
        match self {
            Side::Top => Some(Side::Bottom),
            Side::Bottom => Some(Side::Top),
            Side::Left => Some(Side::Right),
            Side::Right => Some(Side::Left),
            Side::Unknown(_) => None,
        }
    }

    /// The known side, or `None` for an unknown value.
    pub fn known(&self) -> Option<Side> {
        match self {
            Side::Unknown(_) => None,
            known => Some(known.clone()),
        }
    }
}

impl Serialize for Side {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Side {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = lenient_string_value(Value::deserialize(deserializer)?);
        Ok(Side::from_str_lenient(&s))
    }
}

/// Edge end decoration. Spec defaults: `fromEnd` = none,
/// `toEnd` = arrow (see `CanvasEdge::effective_from_end`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    None,
    Arrow,
    Unknown(String),
}

impl End {
    pub fn as_str(&self) -> &str {
        match self {
            End::None => "none",
            End::Arrow => "arrow",
            End::Unknown(s) => s,
        }
    }

    pub fn from_str_lenient(s: &str) -> Self {
        match s {
            "none" => End::None,
            "arrow" => End::Arrow,
            other => End::Unknown(other.to_string()),
        }
    }
}

impl Serialize for End {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for End {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = lenient_string_value(Value::deserialize(deserializer)?);
        Ok(End::from_str_lenient(&s))
    }
}

// ---------------------------------------------------------------------
// Lenient field deserializers
// ---------------------------------------------------------------------

/// Stringify a scalar JSON value (string as-is, number/bool via
/// `to_string`, null/object/array as empty). Used for ids, types,
/// and colors that other tools may write as numbers.
fn lenient_string_value(v: Value) -> String {
    match v {
        Value::String(s) => s,
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

fn de_lenient_string<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    Ok(lenient_string_value(Value::deserialize(deserializer)?))
}

fn de_opt_lenient_string<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    let v = Value::deserialize(deserializer)?;
    if v.is_null() {
        return Ok(None);
    }
    Ok(Some(lenient_string_value(v)))
}

fn lenient_i64(v: &Value, default: i64) -> Option<i64> {
    match v {
        Value::Null => Some(default),
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f.round() as i64)),
        Value::String(s) => s
            .trim()
            .parse::<i64>()
            .ok()
            .or_else(|| s.trim().parse::<f64>().ok().map(|f| f.round() as i64)),
        _ => None,
    }
}

macro_rules! de_coord {
    ($name:ident, $default:expr) => {
        fn $name<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i64, D::Error> {
            let v = Value::deserialize(deserializer)?;
            lenient_i64(&v, $default).ok_or_else(|| {
                serde::de::Error::custom(format!("expected a number coordinate, got {v}"))
            })
        }
    };
}

de_coord!(de_x, 0);
de_coord!(de_y, 0);
de_coord!(de_width, DEFAULT_TEXT_WIDTH);
de_coord!(de_height, DEFAULT_TEXT_HEIGHT);

fn default_width() -> i64 {
    DEFAULT_TEXT_WIDTH
}

fn default_height() -> i64 {
    DEFAULT_TEXT_HEIGHT
}

// ---------------------------------------------------------------------
// Document model
// ---------------------------------------------------------------------

/// One canvas node. Type-specific payload fields are all present as
/// options (only the ones matching `kind` are normally set); keeping
/// them flat is what lets unknown node types round-trip: their
/// non-standard fields land in `extra`, standard-named ones here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CanvasNode {
    #[serde(default, deserialize_with = "de_lenient_string")]
    pub id: String,
    #[serde(rename = "type", default)]
    pub kind: NodeKind,
    #[serde(default, deserialize_with = "de_x")]
    pub x: i64,
    #[serde(default, deserialize_with = "de_y")]
    pub y: i64,
    #[serde(default = "default_width", deserialize_with = "de_width")]
    pub width: i64,
    #[serde(default = "default_height", deserialize_with = "de_height")]
    pub height: i64,
    /// Preset `"1"`..`"6"` or `"#RRGGBB"`; see `parse_color`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_opt_lenient_string"
    )]
    pub color: Option<String>,
    /// Text nodes: Markdown source.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_opt_lenient_string"
    )]
    pub text: Option<String>,
    /// File nodes: vault-relative path.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_opt_lenient_string"
    )]
    pub file: Option<String>,
    /// File nodes: optional `"#Heading"` / `"#^block"` fragment.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_opt_lenient_string"
    )]
    pub subpath: Option<String>,
    /// Link nodes: the URL.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_opt_lenient_string"
    )]
    pub url: Option<String>,
    /// Group nodes: display label.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_opt_lenient_string"
    )]
    pub label: Option<String>,
    /// Group nodes: background image path/URL (spec field).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_opt_lenient_string"
    )]
    pub background: Option<String>,
    /// Group nodes: `"cover"` / `"ratio"` / `"repeat"` (kept as a
    /// string so unknown values round-trip).
    #[serde(
        rename = "backgroundStyle",
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_opt_lenient_string"
    )]
    pub background_style: Option<String>,
    /// Unknown fields, preserved verbatim (sorted key order out).
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl CanvasNode {
    fn new(id: String, kind: NodeKind, x: i64, y: i64, width: i64, height: i64) -> Self {
        CanvasNode {
            id,
            kind,
            x,
            y,
            width: width.max(MIN_NODE_WIDTH),
            height: height.max(MIN_NODE_HEIGHT),
            color: None,
            text: None,
            file: None,
            subpath: None,
            url: None,
            label: None,
            background: None,
            background_style: None,
            extra: BTreeMap::new(),
        }
    }

    pub fn is_group(&self) -> bool {
        self.kind.is_group()
    }

    /// The node's rectangle in canvas coordinates (normalized, so a
    /// hand-edited negative width/height still yields sane geometry
    /// while the stored values round-trip untouched).
    pub fn rect(&self) -> Rect {
        Rect::new(
            self.x as f64,
            self.y as f64,
            self.width as f64,
            self.height as f64,
        )
        .normalized()
    }

    pub fn center(&self) -> Point {
        self.rect().center()
    }
}

/// One canvas edge (connection between two nodes).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CanvasEdge {
    #[serde(default, deserialize_with = "de_lenient_string")]
    pub id: String,
    #[serde(rename = "fromNode", default, deserialize_with = "de_lenient_string")]
    pub from_node: String,
    /// `None` = omitted in the file; geometry picks the side facing
    /// the other node.
    #[serde(rename = "fromSide", default, skip_serializing_if = "Option::is_none")]
    pub from_side: Option<Side>,
    /// `None` = omitted; spec default is `End::None`.
    #[serde(rename = "fromEnd", default, skip_serializing_if = "Option::is_none")]
    pub from_end: Option<End>,
    #[serde(rename = "toNode", default, deserialize_with = "de_lenient_string")]
    pub to_node: String,
    #[serde(rename = "toSide", default, skip_serializing_if = "Option::is_none")]
    pub to_side: Option<Side>,
    /// `None` = omitted; spec default is `End::Arrow`.
    #[serde(rename = "toEnd", default, skip_serializing_if = "Option::is_none")]
    pub to_end: Option<End>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_opt_lenient_string"
    )]
    pub color: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_opt_lenient_string"
    )]
    pub label: Option<String>,
    /// Unknown fields, preserved verbatim (sorted key order out).
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl CanvasEdge {
    /// `from_end` with the spec default (`none`) applied.
    pub fn effective_from_end(&self) -> End {
        self.from_end.clone().unwrap_or(End::None)
    }

    /// `to_end` with the spec default (`arrow`) applied.
    pub fn effective_to_end(&self) -> End {
        self.to_end.clone().unwrap_or(End::Arrow)
    }
}

/// A whole `.canvas` document. `nodes` array order is z-order:
/// later nodes render (and hit-test) on top of earlier ones.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanvasDoc {
    #[serde(default, deserialize_with = "de_nodes")]
    pub nodes: Vec<CanvasNode>,
    #[serde(default, deserialize_with = "de_edges")]
    pub edges: Vec<CanvasEdge>,
    /// Unknown top-level fields, preserved verbatim.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
    /// Id source for `add_*` / `duplicate_*`; not serialized.
    #[serde(skip)]
    id_gen: IdGen,
}

impl PartialEq for CanvasDoc {
    /// Document equality ignores the id generator state, so a
    /// parse -> serialize -> parse round-trip compares equal.
    fn eq(&self, other: &Self) -> bool {
        self.nodes == other.nodes && self.edges == other.edges && self.extra == other.extra
    }
}

impl Default for CanvasDoc {
    fn default() -> Self {
        CanvasDoc::new()
    }
}

/// `nodes: null` reads as empty; any other non-array is an error
/// (dropping it silently would lose data on the next save).
fn de_nodes<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<CanvasNode>, D::Error> {
    let v = Value::deserialize(deserializer)?;
    match v {
        Value::Null => Ok(Vec::new()),
        Value::Array(_) => serde_json::from_value(v).map_err(serde::de::Error::custom),
        other => Err(serde::de::Error::custom(format!(
            "\"nodes\" must be an array, got {other}"
        ))),
    }
}

fn de_edges<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<CanvasEdge>, D::Error> {
    let v = Value::deserialize(deserializer)?;
    match v {
        Value::Null => Ok(Vec::new()),
        Value::Array(_) => serde_json::from_value(v).map_err(serde::de::Error::custom),
        other => Err(serde::de::Error::custom(format!(
            "\"edges\" must be an array, got {other}"
        ))),
    }
}

// ---------------------------------------------------------------------
// Geometry primitives (canvas coordinates, y grows downward)
// ---------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub fn new(x: f64, y: f64) -> Self {
        Point { x, y }
    }
}

/// Axis-aligned rectangle in canvas coordinates. `width`/`height`
/// may be negative straight from a rubber-band drag; call
/// `normalized()` (the selection/hit helpers already do).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    /// Rectangle spanning two opposite corners (drag selection).
    pub fn from_corners(a: Point, b: Point) -> Self {
        Rect::new(a.x, a.y, b.x - a.x, b.y - a.y).normalized()
    }

    pub fn normalized(self) -> Self {
        Rect {
            x: if self.width < 0.0 {
                self.x + self.width
            } else {
                self.x
            },
            y: if self.height < 0.0 {
                self.y + self.height
            } else {
                self.y
            },
            width: self.width.abs(),
            height: self.height.abs(),
        }
    }

    pub fn left(&self) -> f64 {
        self.normalized().x
    }

    pub fn top(&self) -> f64 {
        self.normalized().y
    }

    pub fn right(&self) -> f64 {
        let r = self.normalized();
        r.x + r.width
    }

    pub fn bottom(&self) -> f64 {
        let r = self.normalized();
        r.y + r.height
    }

    pub fn center(&self) -> Point {
        let r = self.normalized();
        Point::new(r.x + r.width / 2.0, r.y + r.height / 2.0)
    }

    /// Half-open containment: left/top edges in, right/bottom out,
    /// so abutting cards never both claim a point.
    pub fn contains_point(&self, p: Point) -> bool {
        let r = self.normalized();
        p.x >= r.x && p.x < r.x + r.width && p.y >= r.y && p.y < r.y + r.height
    }

    /// `other` fully inside `self` (edges may touch).
    pub fn contains_rect(&self, other: &Rect) -> bool {
        let (a, b) = (self.normalized(), other.normalized());
        b.x >= a.x
            && b.y >= a.y
            && b.x + b.width <= a.x + a.width
            && b.y + b.height <= a.y + a.height
    }

    /// Positive-area overlap (touching edges do not intersect).
    pub fn intersects(&self, other: &Rect) -> bool {
        let (a, b) = (self.normalized(), other.normalized());
        a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
    }

    pub fn union(&self, other: &Rect) -> Rect {
        let (a, b) = (self.normalized(), other.normalized());
        let x = a.x.min(b.x);
        let y = a.y.min(b.y);
        Rect::new(
            x,
            y,
            (a.x + a.width).max(b.x + b.width) - x,
            (a.y + a.height).max(b.y + b.height) - y,
        )
    }

    pub fn inflated(&self, margin: f64) -> Rect {
        let r = self.normalized();
        Rect::new(
            r.x - margin,
            r.y - margin,
            r.width + margin * 2.0,
            r.height + margin * 2.0,
        )
    }
}

/// Rubber-band selection rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectMode {
    /// Only nodes fully inside the selection rectangle.
    Contained,
    /// Any node overlapping the selection rectangle.
    Intersecting,
}

/// Midpoint of one side of `rect` — where an edge attaches.
/// `Side::Unknown` falls back to the center; callers resolving an
/// omitted/unknown side should use `CanvasDoc::edge_endpoints`,
/// which picks the facing side instead.
pub fn side_anchor(rect: &Rect, side: &Side) -> Point {
    let r = rect.normalized();
    let c = r.center();
    match side {
        Side::Top => Point::new(c.x, r.y),
        Side::Bottom => Point::new(c.x, r.y + r.height),
        Side::Left => Point::new(r.x, c.y),
        Side::Right => Point::new(r.x + r.width, c.y),
        Side::Unknown(_) => c,
    }
}

/// The side of `from` that faces `to` (dominant axis between
/// centers), for edges whose side is omitted.
pub fn auto_side(from: &Rect, to: &Rect) -> Side {
    let (a, b) = (from.center(), to.center());
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    if dx.abs() >= dy.abs() {
        if dx >= 0.0 {
            Side::Right
        } else {
            Side::Left
        }
    } else if dy >= 0.0 {
        Side::Bottom
    } else {
        Side::Top
    }
}

// ---------------------------------------------------------------------
// Document operations
// ---------------------------------------------------------------------

impl CanvasDoc {
    pub fn new() -> Self {
        CanvasDoc {
            nodes: Vec::new(),
            edges: Vec::new(),
            extra: BTreeMap::new(),
            id_gen: IdGen::new(),
        }
    }

    /// Empty document with a deterministic id seed (tests).
    pub fn with_seed(seed: u64) -> Self {
        CanvasDoc {
            id_gen: IdGen::with_seed(seed),
            ..CanvasDoc::new()
        }
    }

    /// Reseed the id generator (tests, or after loading a file when
    /// deterministic ids are wanted). Collisions with existing ids
    /// are still regenerated away.
    pub fn set_seed(&mut self, seed: u64) {
        self.id_gen = IdGen::with_seed(seed);
    }

    /// Parse a `.canvas` file's contents. Empty/whitespace input is
    /// an empty document (a freshly created canvas file). See the
    /// module header for the leniency rules.
    pub fn parse(input: &str) -> Result<Self, CanvasError> {
        if input.trim().is_empty() {
            return Ok(CanvasDoc::new());
        }
        let value: Value = serde_json::from_str(input)?;
        if !value.is_object() {
            return Err(CanvasError::Invalid(
                "top level must be a JSON object".to_string(),
            ));
        }
        let mut doc: CanvasDoc = serde_json::from_value(value)?;
        doc.fix_up_after_parse();
        Ok(doc)
    }

    fn fix_up_after_parse(&mut self) {
        for i in 0..self.nodes.len() {
            if self.nodes[i].id.is_empty() {
                self.nodes[i].id = self.fresh_id();
            }
            let node = &mut self.nodes[i];
            if let NodeKind::Unknown(t) = &node.kind {
                if t.is_empty() {
                    node.kind = if node.file.is_some() {
                        NodeKind::File
                    } else if node.url.is_some() {
                        NodeKind::Link
                    } else if node.label.is_some()
                        || node.background.is_some()
                        || node.background_style.is_some()
                    {
                        NodeKind::Group
                    } else {
                        NodeKind::Text
                    };
                }
            }
        }
        for i in 0..self.edges.len() {
            if self.edges[i].id.is_empty() {
                self.edges[i].id = self.fresh_id();
            }
        }
    }

    /// Serialize tab-indented with stable field order and a trailing
    /// newline (Obsidian's JSON style).
    pub fn to_json(&self) -> String {
        let mut out = Vec::new();
        let formatter = serde_json::ser::PrettyFormatter::with_indent(b"\t");
        let mut serializer = serde_json::Serializer::with_formatter(&mut out, formatter);
        // Serializing this model cannot fail: every field is plain
        // data and `extra` values came from JSON.
        self.serialize(&mut serializer)
            .expect("canvas document serialization is infallible");
        let mut s = String::from_utf8(out).expect("serde_json writes UTF-8");
        s.push('\n');
        s
    }

    /// Single-line serialization (clipboard, tests, hashing).
    pub fn to_json_compact(&self) -> String {
        serde_json::to_string(self).expect("canvas document serialization is infallible")
    }

    /// Non-fatal problems worth surfacing on load: duplicate ids,
    /// dangling edges, invalid colors, payload fields missing for
    /// the node type. The document is still usable and saveable;
    /// nothing here is auto-repaired except what `parse` already did.
    pub fn validate(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        for node in &self.nodes {
            if !seen.insert(node.id.as_str()) {
                warnings.push(format!("duplicate node id {:?}", node.id));
            }
            if let Some(color) = &node.color {
                if !is_valid_color(color) {
                    warnings.push(format!("node {:?} has invalid color {color:?}", node.id));
                }
            }
            let missing = match node.kind {
                NodeKind::Text if node.text.is_none() => Some("text"),
                NodeKind::File if node.file.is_none() => Some("file"),
                NodeKind::Link if node.url.is_none() => Some("url"),
                _ => None,
            };
            if let Some(field) = missing {
                warnings.push(format!(
                    "node {:?} of type {:?} is missing {field:?}",
                    node.id,
                    node.kind.as_str()
                ));
            }
        }
        let mut seen_edges: HashSet<&str> = HashSet::new();
        for edge in &self.edges {
            if !seen_edges.insert(edge.id.as_str()) {
                warnings.push(format!("duplicate edge id {:?}", edge.id));
            }
            for (end, node_id) in [("fromNode", &edge.from_node), ("toNode", &edge.to_node)] {
                if self.node(node_id).is_none() {
                    warnings.push(format!(
                        "edge {:?} {end} references missing node {node_id:?}",
                        edge.id
                    ));
                }
            }
            if let Some(color) = &edge.color {
                if !is_valid_color(color) {
                    warnings.push(format!("edge {:?} has invalid color {color:?}", edge.id));
                }
            }
        }
        warnings
    }

    // -- lookup -------------------------------------------------------

    pub fn node(&self, id: &str) -> Option<&CanvasNode> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn node_mut(&mut self, id: &str) -> Option<&mut CanvasNode> {
        self.nodes.iter_mut().find(|n| n.id == id)
    }

    pub fn node_index(&self, id: &str) -> Option<usize> {
        self.nodes.iter().position(|n| n.id == id)
    }

    pub fn edge(&self, id: &str) -> Option<&CanvasEdge> {
        self.edges.iter().find(|e| e.id == id)
    }

    pub fn edge_mut(&mut self, id: &str) -> Option<&mut CanvasEdge> {
        self.edges.iter_mut().find(|e| e.id == id)
    }

    fn fresh_id(&mut self) -> String {
        loop {
            let id = self.id_gen.next_id();
            if self.node(&id).is_none() && self.edge(&id).is_none() {
                return id;
            }
        }
    }

    // -- creation -----------------------------------------------------

    fn push_node(&mut self, mut node: CanvasNode) -> String {
        node.id = self.fresh_id();
        let id = node.id.clone();
        self.nodes.push(node);
        id
    }

    /// Add a text card on top (end of the z-order). Returns its id.
    pub fn add_text(
        &mut self,
        x: i64,
        y: i64,
        width: i64,
        height: i64,
        text: impl Into<String>,
    ) -> String {
        let mut node = CanvasNode::new(String::new(), NodeKind::Text, x, y, width, height);
        node.text = Some(text.into());
        self.push_node(node)
    }

    /// Add a file card. `file` is vault-relative; `subpath` is an
    /// optional `"#Heading"` / `"#^block"` fragment.
    pub fn add_file(
        &mut self,
        x: i64,
        y: i64,
        width: i64,
        height: i64,
        file: impl Into<String>,
        subpath: Option<String>,
    ) -> String {
        let mut node = CanvasNode::new(String::new(), NodeKind::File, x, y, width, height);
        node.file = Some(file.into());
        node.subpath = subpath;
        self.push_node(node)
    }

    /// Add a link card for `url`.
    pub fn add_link(
        &mut self,
        x: i64,
        y: i64,
        width: i64,
        height: i64,
        url: impl Into<String>,
    ) -> String {
        let mut node = CanvasNode::new(String::new(), NodeKind::Link, x, y, width, height);
        node.url = Some(url.into());
        self.push_node(node)
    }

    /// Add a group. Containment is purely geometric (no parent
    /// pointers in the format): nodes fully inside the group's
    /// rectangle are its members, see `contained_nodes`.
    pub fn add_group(
        &mut self,
        x: i64,
        y: i64,
        width: i64,
        height: i64,
        label: Option<String>,
    ) -> String {
        let mut node = CanvasNode::new(String::new(), NodeKind::Group, x, y, width, height);
        node.label = label;
        self.push_node(node)
    }

    /// Connect two nodes. `None` sides mean "auto-facing" and are
    /// omitted from the file; ends take the spec defaults (none ->
    /// arrow) unless set via `edge_mut`. Returns the edge id, or
    /// `None` if either node is missing or both ends are the same
    /// node. Duplicate connections are allowed (the UI decides).
    pub fn add_edge(
        &mut self,
        from_node: &str,
        from_side: Option<Side>,
        to_node: &str,
        to_side: Option<Side>,
    ) -> Option<String> {
        if from_node == to_node || self.node(from_node).is_none() || self.node(to_node).is_none() {
            return None;
        }
        let id = self.fresh_id();
        self.edges.push(CanvasEdge {
            id: id.clone(),
            from_node: from_node.to_string(),
            from_side,
            from_end: None,
            to_node: to_node.to_string(),
            to_side,
            to_end: None,
            color: None,
            label: None,
            extra: BTreeMap::new(),
        });
        Some(id)
    }

    // -- removal / duplication ----------------------------------------

    /// Remove a node and every edge touching it. `false` if absent.
    pub fn remove_node(&mut self, id: &str) -> bool {
        let before = self.nodes.len();
        self.nodes.retain(|n| n.id != id);
        if self.nodes.len() == before {
            return false;
        }
        self.edges.retain(|e| e.from_node != id && e.to_node != id);
        true
    }

    pub fn remove_edge(&mut self, id: &str) -> bool {
        let before = self.edges.len();
        self.edges.retain(|e| e.id != id);
        self.edges.len() != before
    }

    /// Duplicate one node with a fresh id, offset by `(dx, dy)`,
    /// placed on top. Edges are not copied (use `duplicate_nodes`
    /// for a selection, which copies edges internal to it).
    pub fn duplicate_node(&mut self, id: &str, dx: i64, dy: i64) -> Option<String> {
        self.duplicate_nodes(&[id.to_string()], dx, dy)
            .into_iter()
            .next()
    }

    /// Duplicate a set of nodes (paste / alt-drag): fresh ids,
    /// offset by `(dx, dy)`, appended on top in original z-order,
    /// edges with both ends in the set copied with fresh ids.
    /// Returns the new node ids in z-order; unknown ids are skipped.
    pub fn duplicate_nodes(&mut self, ids: &[String], dx: i64, dy: i64) -> Vec<String> {
        let wanted: HashSet<&str> = ids.iter().map(|s| s.as_str()).collect();
        let sources: Vec<CanvasNode> = self
            .nodes
            .iter()
            .filter(|n| wanted.contains(n.id.as_str()))
            .cloned()
            .collect();
        let mut id_map: BTreeMap<String, String> = BTreeMap::new();
        let mut new_ids = Vec::new();
        for mut node in sources {
            let old_id = node.id.clone();
            node.id = self.fresh_id();
            node.x += dx;
            node.y += dy;
            id_map.insert(old_id, node.id.clone());
            new_ids.push(node.id.clone());
            self.nodes.push(node);
        }
        let copied_edges: Vec<CanvasEdge> = self
            .edges
            .iter()
            .filter(|e| id_map.contains_key(&e.from_node) && id_map.contains_key(&e.to_node))
            .cloned()
            .collect();
        for mut edge in copied_edges {
            edge.id = self.fresh_id();
            edge.from_node = id_map[&edge.from_node].clone();
            edge.to_node = id_map[&edge.to_node].clone();
            self.edges.push(edge);
        }
        new_ids
    }

    // -- move / resize / edit ------------------------------------------

    /// Move one node to `(x, y)`. A group moved this way leaves its
    /// members behind; use `move_group` to carry them.
    pub fn move_node(&mut self, id: &str, x: i64, y: i64) -> bool {
        match self.node_mut(id) {
            Some(node) => {
                node.x = x;
                node.y = y;
                true
            }
            None => false,
        }
    }

    pub fn move_node_by(&mut self, id: &str, dx: i64, dy: i64) -> bool {
        match self.node_mut(id) {
            Some(node) => {
                node.x += dx;
                node.y += dy;
                true
            }
            None => false,
        }
    }

    /// Move several nodes by the same delta (multi-selection drag).
    /// Each id moves at most once even if listed twice or if the
    /// set contains both a group and its members. Returns how many
    /// nodes moved.
    pub fn move_nodes(&mut self, ids: &[String], dx: i64, dy: i64) -> usize {
        let wanted: HashSet<&str> = ids.iter().map(|s| s.as_str()).collect();
        let mut moved = 0;
        for node in &mut self.nodes {
            if wanted.contains(node.id.as_str()) {
                node.x += dx;
                node.y += dy;
                moved += 1;
            }
        }
        moved
    }

    /// Move a group to `(x, y)`, carrying every node fully contained
    /// in it (nested groups and their members included, each moved
    /// once). Containment is judged before the move. `false` if the
    /// id is missing or not a group.
    pub fn move_group(&mut self, id: &str, x: i64, y: i64) -> bool {
        let Some(group) = self.node(id).filter(|n| n.is_group()) else {
            return false;
        };
        let (dx, dy) = (x - group.x, y - group.y);
        let mut ids = self.contained_nodes(id);
        ids.push(id.to_string());
        self.move_nodes(&ids, dx, dy);
        true
    }

    /// Resize, clamped to `MIN_NODE_WIDTH` x `MIN_NODE_HEIGHT`.
    pub fn resize_node(&mut self, id: &str, width: i64, height: i64) -> bool {
        match self.node_mut(id) {
            Some(node) => {
                node.width = width.max(MIN_NODE_WIDTH);
                node.height = height.max(MIN_NODE_HEIGHT);
                true
            }
            None => false,
        }
    }

    /// Move + resize in one step (corner-drag), same clamping.
    pub fn set_node_rect(&mut self, id: &str, x: i64, y: i64, width: i64, height: i64) -> bool {
        match self.node_mut(id) {
            Some(node) => {
                node.x = x;
                node.y = y;
                node.width = width.max(MIN_NODE_WIDTH);
                node.height = height.max(MIN_NODE_HEIGHT);
                true
            }
            None => false,
        }
    }

    pub fn set_text(&mut self, id: &str, text: impl Into<String>) -> bool {
        match self.node_mut(id) {
            Some(node) => {
                node.text = Some(text.into());
                true
            }
            None => false,
        }
    }

    /// Set a group's label (`None` clears it).
    pub fn set_label(&mut self, id: &str, label: Option<String>) -> bool {
        match self.node_mut(id) {
            Some(node) => {
                node.label = label;
                true
            }
            None => false,
        }
    }

    /// Set or clear a node's color. Rejects colors that are neither
    /// a preset `"1"`..`"6"` nor hex (`false`, node unchanged).
    pub fn set_node_color(&mut self, id: &str, color: Option<&str>) -> bool {
        if let Some(c) = color {
            if !is_valid_color(c) {
                return false;
            }
        }
        match self.node_mut(id) {
            Some(node) => {
                node.color = color.map(|c| c.to_string());
                true
            }
            None => false,
        }
    }

    /// Set or clear an edge's color; same validation as nodes.
    pub fn set_edge_color(&mut self, id: &str, color: Option<&str>) -> bool {
        if let Some(c) = color {
            if !is_valid_color(c) {
                return false;
            }
        }
        match self.edge_mut(id) {
            Some(edge) => {
                edge.color = color.map(|c| c.to_string());
                true
            }
            None => false,
        }
    }

    // -- z-order --------------------------------------------------------

    /// Move a node to the top of the z-order (end of the array).
    pub fn bring_to_front(&mut self, id: &str) -> bool {
        match self.node_index(id) {
            Some(i) => {
                let node = self.nodes.remove(i);
                self.nodes.push(node);
                true
            }
            None => false,
        }
    }

    /// Move a node to the bottom of the z-order (start of the array).
    pub fn send_to_back(&mut self, id: &str) -> bool {
        match self.node_index(id) {
            Some(i) => {
                let node = self.nodes.remove(i);
                self.nodes.insert(0, node);
                true
            }
            None => false,
        }
    }

    /// Swap a node with the one above it. `false` if absent or
    /// already on top.
    pub fn bring_forward(&mut self, id: &str) -> bool {
        match self.node_index(id) {
            Some(i) if i + 1 < self.nodes.len() => {
                self.nodes.swap(i, i + 1);
                true
            }
            _ => false,
        }
    }

    /// Swap a node with the one below it. `false` if absent or
    /// already at the bottom.
    pub fn send_backward(&mut self, id: &str) -> bool {
        match self.node_index(id) {
            Some(i) if i > 0 => {
                self.nodes.swap(i, i - 1);
                true
            }
            _ => false,
        }
    }

    // -- geometry queries ------------------------------------------------

    /// Topmost node at a canvas point. Cards win over groups (so
    /// clicking a card inside a group selects the card even if the
    /// group is later in z-order); among cards, and among groups,
    /// later z-order wins. Group borders are not special-cased —
    /// the view may add its own border hit zone.
    pub fn hit_test(&self, point: Point) -> Option<&CanvasNode> {
        self.nodes
            .iter()
            .rev()
            .find(|n| !n.is_group() && n.rect().contains_point(point))
            .or_else(|| {
                self.nodes
                    .iter()
                    .rev()
                    .find(|n| n.is_group() && n.rect().contains_point(point))
            })
    }

    pub fn hit_test_id(&self, point: Point) -> Option<String> {
        self.hit_test(point).map(|n| n.id.clone())
    }

    /// Rubber-band select: ids of nodes fully inside `rect`
    /// (groups included if fully inside), in z-order.
    pub fn rect_select(&self, rect: Rect) -> Vec<String> {
        self.rect_select_mode(rect, SelectMode::Contained)
    }

    pub fn rect_select_mode(&self, rect: Rect, mode: SelectMode) -> Vec<String> {
        let rect = rect.normalized();
        self.nodes
            .iter()
            .filter(|n| match mode {
                SelectMode::Contained => rect.contains_rect(&n.rect()),
                SelectMode::Intersecting => rect.intersects(&n.rect()),
            })
            .map(|n| n.id.clone())
            .collect()
    }

    /// Ids of nodes fully inside a group's rectangle (the group
    /// itself excluded; nested groups and their members included),
    /// in z-order. Empty if `group_id` is missing or not a group.
    /// Partially overlapping nodes are not members.
    pub fn contained_nodes(&self, group_id: &str) -> Vec<String> {
        let Some(group) = self.node(group_id).filter(|n| n.is_group()) else {
            return Vec::new();
        };
        let group_rect = group.rect();
        self.nodes
            .iter()
            .filter(|n| n.id != group_id && group_rect.contains_rect(&n.rect()))
            .map(|n| n.id.clone())
            .collect()
    }

    /// The smallest group fully containing a node, if any (for
    /// highlighting the group a dragged card would join).
    pub fn parent_group(&self, node_id: &str) -> Option<String> {
        let node = self.node(node_id)?;
        let node_rect = node.rect();
        self.nodes
            .iter()
            .filter(|g| g.is_group() && g.id != node_id && g.rect().contains_rect(&node_rect))
            .min_by(|a, b| {
                let area = |n: &CanvasNode| (n.width as f64) * (n.height as f64);
                area(a)
                    .partial_cmp(&area(b))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|g| g.id.clone())
    }

    /// Anchor points `(from, to)` for drawing an edge: side
    /// midpoints, with omitted/unknown sides resolved to the side
    /// facing the other node. `None` if either endpoint node is
    /// missing (dangling edge — skip drawing, keep the data).
    pub fn edge_endpoints(&self, edge: &CanvasEdge) -> Option<(Point, Point)> {
        let from = self.node(&edge.from_node)?;
        let to = self.node(&edge.to_node)?;
        let (from_rect, to_rect) = (from.rect(), to.rect());
        let from_side = edge
            .from_side
            .as_ref()
            .and_then(|s| s.known())
            .unwrap_or_else(|| auto_side(&from_rect, &to_rect));
        let to_side = edge
            .to_side
            .as_ref()
            .and_then(|s| s.known())
            .unwrap_or_else(|| auto_side(&to_rect, &from_rect));
        Some((
            side_anchor(&from_rect, &from_side),
            side_anchor(&to_rect, &to_side),
        ))
    }

    /// Bounding box of all nodes (zoom-to-fit), or of the given ids
    /// when `ids` is `Some`. `None` when nothing matches.
    pub fn content_bounds(&self, ids: Option<&[String]>) -> Option<Rect> {
        let wanted: Option<HashSet<&str>> =
            ids.map(|list| list.iter().map(|s| s.as_str()).collect());
        self.nodes
            .iter()
            .filter(|n| {
                wanted
                    .as_ref()
                    .is_none_or(|set| set.contains(n.id.as_str()))
            })
            .map(|n| n.rect())
            .reduce(|acc, r| acc.union(&r))
    }
}

// ---------------------------------------------------------------------
// Undo / redo history (snapshots)
// ---------------------------------------------------------------------

/// Snapshot undo/redo stack, capped at `HISTORY_LIMIT` entries
/// (oldest dropped). Canvas documents are small, so whole-document
/// clones are the simple, correct unit — every edit, however
/// compound (group move, paste, delete-with-edges), undoes as one.
///
/// Protocol: `push(&doc)` records the state *before* an edit.
/// `undo(&doc)` returns the state to restore and remembers `doc`
/// for redo; `redo(&doc)` is symmetric. Any new `push` clears redo.
///
/// Continuous gestures (drag-move, resize) coalesce: call
/// `push_coalesced(&doc, key)` before applying each step with a
/// stable key like `"move:<node-id>"` — only the first snapshot of
/// a run with the same key is kept, so the whole drag is one undo
/// step. Call `break_coalescing()` when the gesture ends so the
/// next drag of the same node starts a fresh entry.
#[derive(Debug, Clone)]
pub struct History {
    undo_stack: Vec<CanvasDoc>,
    redo_stack: Vec<CanvasDoc>,
    limit: usize,
    coalesce_key: Option<String>,
}

impl Default for History {
    fn default() -> Self {
        Self::new()
    }
}

impl History {
    pub fn new() -> Self {
        Self::with_limit(HISTORY_LIMIT)
    }

    pub fn with_limit(limit: usize) -> Self {
        History {
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            limit: limit.max(1),
            coalesce_key: None,
        }
    }

    fn record(&mut self, before: CanvasDoc) {
        self.undo_stack.push(before);
        while self.undo_stack.len() > self.limit {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    /// Record the pre-edit state. Clears the redo stack and any
    /// coalescing run.
    pub fn push(&mut self, before: &CanvasDoc) {
        self.coalesce_key = None;
        self.record(before.clone());
    }

    /// Like `push`, but consecutive calls with the same `key` keep
    /// only the first snapshot. Returns `true` if a snapshot was
    /// recorded. See the type docs for the drag protocol.
    pub fn push_coalesced(&mut self, before: &CanvasDoc, key: &str) -> bool {
        if self.coalesce_key.as_deref() == Some(key) {
            return false;
        }
        self.coalesce_key = Some(key.to_string());
        self.record(before.clone());
        true
    }

    /// End a coalescing run (mouse-up after a drag).
    pub fn break_coalescing(&mut self) {
        self.coalesce_key = None;
    }

    /// Step back: returns the document to restore, or `None` when
    /// there is nothing to undo. `current` becomes redoable.
    pub fn undo(&mut self, current: &CanvasDoc) -> Option<CanvasDoc> {
        let previous = self.undo_stack.pop()?;
        self.coalesce_key = None;
        self.redo_stack.push(current.clone());
        while self.redo_stack.len() > self.limit {
            self.redo_stack.remove(0);
        }
        Some(previous)
    }

    /// Step forward again after `undo`.
    pub fn redo(&mut self, current: &CanvasDoc) -> Option<CanvasDoc> {
        let next = self.redo_stack.pop()?;
        self.coalesce_key = None;
        self.undo_stack.push(current.clone());
        while self.undo_stack.len() > self.limit {
            self.undo_stack.remove(0);
        }
        Some(next)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo_len(&self) -> usize {
        self.undo_stack.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo_stack.len()
    }

    /// Forget everything (file switch, external reload).
    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.coalesce_key = None;
    }
}

// ---------------------------------------------------------------------
// File-card excerpt + link-card URL safety (pure helpers for the UI)
// ---------------------------------------------------------------------

/// Body of a note with YAML frontmatter removed, for card excerpts.
///
/// Tolerant where real vault files are sloppy: a UTF-8 BOM and blank
/// lines before the opening `---` fence still count as frontmatter
/// (the old `starts_with("---")` + `splitn(3, "---")` excerpt leaked
/// `tags:`/`status:` lines into the card in exactly those cases, and
/// also cut early when a frontmatter *value* contained `---`).
/// Fences are whole lines (`---` or the YAML document end `...`,
/// trailing spaces allowed), so `---` inside a value never ends the
/// block. An opening fence with no closing fence is only treated as
/// frontmatter when every remaining line still looks like YAML
/// (`key: value`, `- item`, or indented continuation); otherwise the
/// `---` was a thematic break and the text is body.
fn strip_frontmatter(content: &str) -> &str {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    // Skip blank lines before the fence, tracking byte offsets.
    let mut rest = content;
    loop {
        let line_end = rest.find('\n').unwrap_or(rest.len());
        if rest[..line_end].trim().is_empty() && line_end < rest.len() {
            rest = &rest[line_end + 1..];
        } else {
            break;
        }
    }
    let first_end = rest.find('\n').unwrap_or(rest.len());
    if rest[..first_end].trim_end() != "---" {
        return content;
    }
    if first_end >= rest.len() {
        return "";
    }
    let mut body = &rest[first_end + 1..];
    loop {
        let line_end = body.find('\n').unwrap_or(body.len());
        let line = body[..line_end].trim_end();
        if line == "---" || line == "..." {
            return if line_end < body.len() {
                &body[line_end + 1..]
            } else {
                ""
            };
        }
        if line_end >= body.len() {
            break;
        }
        body = &body[line_end + 1..];
    }
    // No closing fence: frontmatter only if it all still looks YAML.
    let yamlish = rest[first_end + 1..].lines().all(|line| {
        let t = line.trim();
        t.is_empty()
            || line.starts_with([' ', '\t'])
            || t.starts_with("- ")
            || t == "-"
            || t.split_once(':')
                .map(|(k, _)| {
                    !k.is_empty()
                        && k.chars()
                            .all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '-' | ' '))
                })
                .unwrap_or(false)
    });
    if yamlish {
        ""
    } else {
        content
    }
}

/// Light Markdown cleanup of one excerpt line, keeping readable text:
/// heading `#`s, quote/list/task markers, link/image/wikilink syntax
/// (label kept), emphasis/code markers, and inline HTML tags go away.
fn clean_excerpt_line(line: &str) -> String {
    let mut s = line.trim().to_string();
    // Blockquote markers (possibly nested).
    while let Some(rest) = s.strip_prefix('>') {
        s = rest.trim_start().to_string();
    }
    // ATX heading: keep the heading text, drop the hashes.
    let hashes = s.chars().take_while(|ch| *ch == '#').count();
    if (1..=6).contains(&hashes) && s[hashes..].starts_with([' ', '\t']) {
        s = s[hashes..].trim_start().to_string();
        s = s.trim_end_matches('#').trim_end().to_string();
    }
    // List markers and task checkboxes.
    for marker in ["- ", "* ", "+ "] {
        if let Some(rest) = s.strip_prefix(marker) {
            s = rest.trim_start().to_string();
            break;
        }
    }
    let digits = s.chars().take_while(|ch| ch.is_ascii_digit()).count();
    if digits > 0 && (s[digits..].starts_with(". ") || s[digits..].starts_with(") ")) {
        s = s[digits + 2..].trim_start().to_string();
    }
    for task in ["[ ] ", "[x] ", "[X] "] {
        if let Some(rest) = s.strip_prefix(task) {
            s = rest.trim_start().to_string();
            break;
        }
    }
    // Wikilinks/embeds: [[target|alias]] -> alias, [[target]] -> target
    // (heading/block fragment dropped when there is no alias).
    loop {
        let Some(start) = s.find("[[") else { break };
        let Some(rel_end) = s[start + 2..].find("]]") else {
            break;
        };
        let inner = &s[start + 2..start + 2 + rel_end];
        let label = match inner.split_once('|') {
            Some((_, alias)) => alias.trim().to_string(),
            None => inner
                .split(['#', '^'])
                .next()
                .unwrap_or(inner)
                .trim()
                .to_string(),
        };
        let embed = start > 0 && s[..start].ends_with('!');
        let from = if embed { start - 1 } else { start };
        s = format!("{}{}{}", &s[..from], label, &s[start + 2 + rel_end + 2..]);
    }
    // Inline links/images: [label](url) / ![alt](url) / [label][ref]
    // keep the label. A bare [label] with no target stays as-is.
    loop {
        let Some(open) = s.find('[') else { break };
        let Some(rel_close) = s[open..].find(']') else {
            break;
        };
        let close = open + rel_close;
        let after = &s[close + 1..];
        let target_end = if after.starts_with('(') {
            after.find(')').map(|i| close + 1 + i + 1)
        } else if after.starts_with('[') {
            after.find(']').map(|i| close + 1 + i + 1)
        } else {
            None
        };
        let Some(end) = target_end else { break };
        let label = s[open + 1..close].to_string();
        let from = if open > 0 && s[..open].ends_with('!') {
            open - 1
        } else {
            open
        };
        s = format!("{}{}{}", &s[..from], label, &s[end..]);
    }
    // Autolinks <https://…> keep the URL; other inline HTML tags drop.
    loop {
        let Some(open) = s.find('<') else { break };
        let Some(rel_close) = s[open..].find('>') else {
            break;
        };
        let inner = &s[open + 1..open + rel_close];
        let keep = if inner.contains("://") || inner.contains('@') {
            inner.to_string()
        } else {
            String::new()
        };
        s = format!("{}{}{}", &s[..open], keep, &s[open + rel_close + 1..]);
    }
    for marker in ["**", "__", "~~", "`"] {
        s = s.replace(marker, "");
    }
    s = s.replace('*', "");
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Plain-text excerpt for a file card: frontmatter stripped, then the
/// first `max_lines` non-empty body lines with light Markdown cleanup.
/// Fence lines, thematic breaks, and table separator rows are skipped
/// (code/table content lines themselves are kept as readable text).
pub fn file_card_summary(content: &str, max_lines: usize) -> String {
    let body = strip_frontmatter(content);
    let mut out: Vec<String> = Vec::new();
    for line in body.lines() {
        if out.len() >= max_lines {
            break;
        }
        let t = line.trim();
        if t.is_empty()
            || t.starts_with("```")
            || t.starts_with("~~~")
            || matches!(t, "---" | "***" | "___" | "...")
            || (t.starts_with('|') && t.chars().all(|ch| matches!(ch, '|' | '-' | ':' | ' ')))
        {
            continue;
        }
        let cleaned = clean_excerpt_line(line);
        if !cleaned.is_empty() {
            out.push(cleaned);
        }
    }
    out.join("\n")
}

/// Whether a link-card URL may be handed to the system browser.
///
/// Only `http://` / `https://` with a non-empty host. Everything else
/// — `javascript:`, `file:`, `data:`, protocol-relative `//host`,
/// scheme-without-slashes, embedded whitespace/control characters, and
/// shell metacharacters that have no business unencoded in a URL
/// (`"`, `<`, `>`, `` ` ``, `^`, `|`, `\`) — is rejected, because a
/// `.canvas` file is untrusted input and the URL eventually reaches a
/// platform opener (`open` / `xdg-open` / `explorer`).
pub fn is_openable_link_url(url: &str) -> bool {
    let url = url.trim();
    if url.is_empty()
        || url.chars().any(|ch| {
            ch.is_whitespace()
                || ch.is_control()
                || matches!(ch, '"' | '<' | '>' | '`' | '^' | '|' | '\\')
        })
    {
        return false;
    }
    let lower = url.to_ascii_lowercase();
    let rest = if let Some(rest) = lower.strip_prefix("https://") {
        &url[url.len() - rest.len()..]
    } else if let Some(rest) = lower.strip_prefix("http://") {
        &url[url.len() - rest.len()..]
    } else {
        return false;
    };
    // Authority ends at the first path/query/fragment delimiter.
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    // Strip any userinfo; what remains must be host[:port].
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, hp)| hp)
        .unwrap_or(authority);
    let host = if let Some(bracketed) = host_port.strip_prefix('[') {
        // IPv6 literal: [::1] or [::1]:8080.
        match bracketed.split_once(']') {
            Some((addr, tail)) => {
                if !(tail.is_empty()
                    || tail
                        .strip_prefix(':')
                        .map(|p| !p.is_empty() && p.chars().all(|ch| ch.is_ascii_digit()))
                        .unwrap_or(false))
                {
                    return false;
                }
                addr
            }
            None => return false,
        }
    } else {
        match host_port.rsplit_once(':') {
            Some((host, port)) => {
                if port.is_empty() || !port.chars().all(|ch| ch.is_ascii_digit()) {
                    return false;
                }
                host
            }
            None => host_port,
        }
    };
    !host.is_empty()
        && !host.starts_with(['.', '-'])
        && !host.ends_with(['.', '-'])
        && host
            .chars()
            .all(|ch| ch.is_alphanumeric() || matches!(ch, '.' | '-' | '_' | ':'))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A spec-shaped document covering every node type, sides, ends,
    /// preset + hex colors, subpath, label, and background fields.
    /// Field order inside objects deliberately differs from our
    /// serialization order.
    const SPEC_EXAMPLE: &str = r##"{
	"nodes": [
		{"id": "6f0ad84c9a5f0f8e", "type": "text", "text": "Hello **world**", "x": -320, "y": -140, "width": 250, "height": 60, "color": "4"},
		{"id": "a1b2c3d4e5f60708", "type": "file", "file": "Notes/Idea.md", "subpath": "#Heading", "x": 0, "y": -200, "width": 400, "height": 400},
		{"id": "1122334455667788", "type": "link", "url": "https://jsoncanvas.org", "x": 480, "y": -140, "width": 400, "height": 200, "color": "#FF8800"},
		{"id": "99aabbccddeeff00", "type": "group", "label": "Cluster", "background": "assets/bg.png", "backgroundStyle": "cover", "x": -380, "y": -260, "width": 1400, "height": 560, "color": "6"}
	],
	"edges": [
		{"id": "deadbeefcafef00d", "fromNode": "6f0ad84c9a5f0f8e", "fromSide": "right", "fromEnd": "none", "toNode": "a1b2c3d4e5f60708", "toSide": "left", "toEnd": "arrow", "color": "1", "label": "see also"},
		{"id": "0123456789abcdef", "fromNode": "a1b2c3d4e5f60708", "toNode": "1122334455667788"}
	]
}"##;

    #[test]
    fn spec_example_round_trips() {
        let doc = CanvasDoc::parse(SPEC_EXAMPLE).unwrap();
        assert_eq!(doc.nodes.len(), 4);
        assert_eq!(doc.edges.len(), 2);
        assert_eq!(doc.nodes[0].kind, NodeKind::Text);
        assert_eq!(doc.nodes[0].text.as_deref(), Some("Hello **world**"));
        assert_eq!(doc.nodes[1].subpath.as_deref(), Some("#Heading"));
        assert_eq!(doc.nodes[3].background_style.as_deref(), Some("cover"));
        assert_eq!(doc.edges[0].from_side, Some(Side::Right));
        assert_eq!(doc.edges[0].effective_to_end(), End::Arrow);
        // Omitted ends take spec defaults.
        assert_eq!(doc.edges[1].effective_from_end(), End::None);
        assert_eq!(doc.edges[1].effective_to_end(), End::Arrow);
        assert!(doc.validate().is_empty(), "{:?}", doc.validate());

        let json = doc.to_json();
        let reparsed = CanvasDoc::parse(&json).unwrap();
        assert_eq!(doc, reparsed);
        // Serialization is a fixed point.
        assert_eq!(json, reparsed.to_json());
    }

    #[test]
    fn serialization_field_order_and_integer_coords() {
        let mut doc = CanvasDoc::with_seed(7);
        let a = doc.add_text(10, 20, 250, 60, "hi");
        let b = doc.add_link(400, 20, 400, 200, "https://example.com");
        doc.set_node_color(&a, Some("2"));
        let edge = doc
            .add_edge(&a, Some(Side::Right), &b, Some(Side::Left))
            .unwrap();
        doc.set_edge_color(&edge, Some("#00FF00"));

        let compact = doc.to_json_compact();
        // Node: id, type, x, y, width, height, color, text.
        let node_part = &compact[..compact.find("\"edges\"").unwrap()];
        let order: Vec<usize> = [
            "\"id\"",
            "\"type\"",
            "\"x\"",
            "\"y\"",
            "\"width\"",
            "\"height\"",
            "\"color\"",
            "\"text\":\"hi\"",
        ]
        .iter()
        .map(|k| node_part.find(k).unwrap())
        .collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{compact}");
        // Edge: id, fromNode, fromSide, toNode, toSide, color
        // (fromEnd/toEnd omitted at their defaults).
        let edge_part = &compact[compact.find("\"edges\"").unwrap()..];
        let order: Vec<usize> = [
            "\"id\"",
            "\"fromNode\"",
            "\"fromSide\"",
            "\"toNode\"",
            "\"toSide\"",
            "\"color\"",
        ]
        .iter()
        .map(|k| edge_part.find(k).unwrap())
        .collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{compact}");
        assert!(compact.contains("\"x\":10"), "{compact}");
        assert!(!compact.contains(".0"), "no float coords: {compact}");
        // Pretty form is tab-indented with a trailing newline.
        let pretty = doc.to_json();
        assert!(pretty.contains("\n\t\"nodes\""), "{pretty}");
        assert!(pretty.ends_with("}\n"));
    }

    #[test]
    fn unknown_fields_and_types_round_trip() {
        let input = r#"{
            "nodes": [
                {"id": "n1", "type": "mindmap", "x": 0, "y": 0, "width": 100, "height": 100,
                 "branches": [{"label": "a"}], "pluginData": {"v": 2}},
                {"id": "n2", "type": "text", "text": "t", "x": 200, "y": 0, "width": 100, "height": 60,
                 "customFlag": true}
            ],
            "edges": [
                {"id": "e1", "fromNode": "n1", "fromSide": "diagonal", "toNode": "n2",
                 "toEnd": "diamond", "weight": 3}
            ],
            "meta": {"createdBy": "future-tool"},
            "version": 9
        }"#;
        let doc = CanvasDoc::parse(input).unwrap();
        assert_eq!(doc.nodes[0].kind, NodeKind::Unknown("mindmap".into()));
        assert_eq!(
            doc.edges[0].from_side,
            Some(Side::Unknown("diagonal".into()))
        );
        assert_eq!(doc.edges[0].to_end, Some(End::Unknown("diamond".into())));
        assert_eq!(doc.extra["version"], Value::from(9));

        let reparsed = CanvasDoc::parse(&doc.to_json()).unwrap();
        assert_eq!(doc, reparsed);
        let json = doc.to_json();
        for needle in [
            "mindmap",
            "branches",
            "pluginData",
            "customFlag",
            "diagonal",
            "diamond",
            "weight",
            "createdBy",
        ] {
            assert!(json.contains(needle), "lost {needle}: {json}");
        }
    }

    #[test]
    fn lenient_parsing() {
        // Empty file = empty document.
        assert_eq!(CanvasDoc::parse("").unwrap().nodes.len(), 0);
        assert_eq!(CanvasDoc::parse("  \n").unwrap().edges.len(), 0);
        // Missing nodes/edges.
        let doc = CanvasDoc::parse("{}").unwrap();
        assert!(doc.nodes.is_empty() && doc.edges.is_empty());
        let doc = CanvasDoc::parse(r#"{"nodes": null}"#).unwrap();
        assert!(doc.nodes.is_empty());
        // Missing fields get defaults; float coords round; numeric
        // id/color stringify; missing type inferred from payload.
        let doc = CanvasDoc::parse(
            r#"{"nodes": [
                {"id": 42, "text": "no type, no size", "x": 10.6, "y": -3.4, "color": 3},
                {"file": "a.md"},
                {"url": "https://x.example"},
                {"label": "grp"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(doc.nodes[0].id, "42");
        assert_eq!(doc.nodes[0].kind, NodeKind::Text);
        assert_eq!((doc.nodes[0].x, doc.nodes[0].y), (11, -3));
        assert_eq!(
            (doc.nodes[0].width, doc.nodes[0].height),
            (DEFAULT_TEXT_WIDTH, DEFAULT_TEXT_HEIGHT)
        );
        assert_eq!(doc.nodes[0].color.as_deref(), Some("3"));
        assert_eq!(doc.nodes[1].kind, NodeKind::File);
        assert_eq!(doc.nodes[2].kind, NodeKind::Link);
        assert_eq!(doc.nodes[3].kind, NodeKind::Group);
        // Missing ids are assigned, unique, 16 hex digits.
        let ids: Vec<&str> = doc.nodes.iter().map(|n| n.id.as_str()).collect();
        assert!(ids[1..]
            .iter()
            .all(|id| id.len() == 16 && id.chars().all(|c| c.is_ascii_hexdigit())));
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len());
    }

    #[test]
    fn bad_input_is_an_error_not_a_drop() {
        assert!(matches!(
            CanvasDoc::parse("{not json"),
            Err(CanvasError::Json(_))
        ));
        assert!(matches!(
            CanvasDoc::parse("[1,2]"),
            Err(CanvasError::Invalid(_))
        ));
        assert!(CanvasDoc::parse(r#"{"nodes": {"a": 1}}"#).is_err());
        assert!(CanvasDoc::parse(r#"{"nodes": [{"x": {"bad": true}}]}"#).is_err());
    }

    #[test]
    fn id_gen_deterministic_and_hex() {
        let mut a = IdGen::with_seed(1234);
        let mut b = IdGen::with_seed(1234);
        let ids_a: Vec<String> = (0..100).map(|_| a.next_id()).collect();
        let ids_b: Vec<String> = (0..100).map(|_| b.next_id()).collect();
        assert_eq!(ids_a, ids_b);
        assert!(ids_a
            .iter()
            .all(|id| id.len() == 16 && id.chars().all(|c| c.is_ascii_hexdigit())));
        assert_eq!(ids_a.iter().collect::<HashSet<_>>().len(), 100);
        // Zero seed is remapped, not stuck.
        assert_ne!(IdGen::with_seed(0).next_id(), "0000000000000000");
    }

    #[test]
    fn add_operations_and_id_uniqueness() {
        let mut doc = CanvasDoc::with_seed(99);
        let t = doc.add_text(0, 0, 250, 60, "hello");
        let f = doc.add_file(300, 0, 400, 400, "Notes/a.md", Some("#^block1".into()));
        let l = doc.add_link(800, 0, 400, 200, "https://example.com");
        let g = doc.add_group(-50, -50, 1300, 500, Some("All".into()));
        assert_eq!(doc.nodes.len(), 4);
        assert_eq!(doc.node(&f).unwrap().subpath.as_deref(), Some("#^block1"));
        assert!(doc.node(&g).unwrap().is_group());

        let e = doc.add_edge(&t, None, &l, None).unwrap();
        assert_eq!(doc.edge(&e).unwrap().from_node, t);
        // Missing endpoint and self-edge are rejected.
        assert!(doc.add_edge(&t, None, "nope", None).is_none());
        assert!(doc.add_edge(&t, None, &t, None).is_none());

        // Reseeding to the same seed cannot duplicate an existing id.
        doc.set_seed(99);
        let t2 = doc.add_text(0, 100, 250, 60, "again");
        let all: Vec<&str> = doc.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(all.iter().collect::<HashSet<_>>().len(), all.len());
        assert_ne!(t2, t);
    }

    #[test]
    fn remove_node_removes_touching_edges() {
        let mut doc = CanvasDoc::with_seed(1);
        let a = doc.add_text(0, 0, 100, 60, "a");
        let b = doc.add_text(200, 0, 100, 60, "b");
        let c = doc.add_text(400, 0, 100, 60, "c");
        doc.add_edge(&a, None, &b, None).unwrap();
        doc.add_edge(&b, None, &c, None).unwrap();
        let keep = doc.add_edge(&a, None, &c, None).unwrap();

        assert!(doc.remove_node(&b));
        assert_eq!(doc.nodes.len(), 2);
        assert_eq!(doc.edges.len(), 1);
        assert_eq!(doc.edges[0].id, keep);
        assert!(!doc.remove_node(&b));
        assert!(doc.remove_edge(&keep));
        assert!(!doc.remove_edge(&keep));
    }

    #[test]
    fn move_resize_and_color() {
        let mut doc = CanvasDoc::with_seed(2);
        let a = doc.add_text(0, 0, 250, 60, "a");
        assert!(doc.move_node(&a, 10, 20));
        assert!(doc.move_node_by(&a, 5, -5));
        assert_eq!((doc.node(&a).unwrap().x, doc.node(&a).unwrap().y), (15, 15));
        assert!(!doc.move_node("nope", 0, 0));

        assert!(doc.resize_node(&a, 10, 5));
        assert_eq!(
            (doc.node(&a).unwrap().width, doc.node(&a).unwrap().height),
            (MIN_NODE_WIDTH, MIN_NODE_HEIGHT)
        );
        assert!(doc.set_node_rect(&a, 0, 0, 300, 90));
        assert_eq!(
            doc.node(&a).unwrap().rect(),
            Rect::new(0.0, 0.0, 300.0, 90.0)
        );

        assert!(doc.set_node_color(&a, Some("5")));
        assert!(doc.set_node_color(&a, Some("#12abEF")));
        assert_eq!(doc.node(&a).unwrap().color.as_deref(), Some("#12abEF"));
        // Invalid colors are rejected, node unchanged.
        assert!(!doc.set_node_color(&a, Some("7")));
        assert!(!doc.set_node_color(&a, Some("red")));
        assert_eq!(doc.node(&a).unwrap().color.as_deref(), Some("#12abEF"));
        assert!(doc.set_node_color(&a, None));
        assert_eq!(doc.node(&a).unwrap().color, None);
    }

    #[test]
    fn duplicate_single_and_selection() {
        let mut doc = CanvasDoc::with_seed(3);
        let a = doc.add_text(0, 0, 100, 60, "a");
        let b = doc.add_text(200, 0, 100, 60, "b");
        let c = doc.add_text(400, 0, 100, 60, "c");
        doc.add_edge(&a, Some(Side::Right), &b, Some(Side::Left))
            .unwrap();
        doc.add_edge(&b, None, &c, None).unwrap();

        let a2 = doc.duplicate_node(&a, 20, 20).unwrap();
        assert_ne!(a2, a);
        assert_eq!(
            (doc.node(&a2).unwrap().x, doc.node(&a2).unwrap().y),
            (20, 20)
        );
        assert_eq!(doc.node(&a2).unwrap().text.as_deref(), Some("a"));
        // On top, edges not copied for a single duplicate.
        assert_eq!(doc.nodes.last().unwrap().id, a2);
        assert_eq!(doc.edges.len(), 2);
        assert!(doc.duplicate_node("nope", 0, 0).is_none());

        // Selection duplicate copies internal edges only (a->b yes,
        // b->c no), remapped to the new ids.
        let new_ids = doc.duplicate_nodes(&[a.clone(), b.clone()], 0, 200);
        assert_eq!(new_ids.len(), 2);
        assert_eq!(doc.edges.len(), 3);
        let copied = doc.edges.last().unwrap();
        assert_eq!(copied.from_node, new_ids[0]);
        assert_eq!(copied.to_node, new_ids[1]);
        assert_eq!(copied.from_side, Some(Side::Right));
        assert_eq!(doc.node(&new_ids[1]).unwrap().y, 200);
    }

    #[test]
    fn z_order_operations() {
        let mut doc = CanvasDoc::with_seed(4);
        let a = doc.add_text(0, 0, 100, 60, "a");
        let b = doc.add_text(0, 0, 100, 60, "b");
        let c = doc.add_text(0, 0, 100, 60, "c");
        let order = |doc: &CanvasDoc| doc.nodes.iter().map(|n| n.id.clone()).collect::<Vec<_>>();
        assert_eq!(order(&doc), vec![a.clone(), b.clone(), c.clone()]);
        assert!(doc.bring_to_front(&a));
        assert_eq!(order(&doc), vec![b.clone(), c.clone(), a.clone()]);
        assert!(doc.send_to_back(&a));
        assert_eq!(order(&doc), vec![a.clone(), b.clone(), c.clone()]);
        assert!(doc.bring_forward(&a));
        assert_eq!(order(&doc), vec![b.clone(), a.clone(), c.clone()]);
        assert!(doc.send_backward(&a));
        assert_eq!(order(&doc), vec![a.clone(), b.clone(), c.clone()]);
        assert!(!doc.bring_forward(&c));
        assert!(!doc.send_backward(&a));
        assert!(!doc.bring_to_front("nope"));
    }

    #[test]
    fn hit_test_prefers_cards_then_topmost() {
        let mut doc = CanvasDoc::with_seed(5);
        let under = doc.add_text(0, 0, 200, 100, "under");
        let over = doc.add_text(50, 25, 200, 100, "over");
        // Group added last (top of z-order) still loses to cards.
        let group = doc.add_group(-100, -100, 600, 400, None);

        assert_eq!(
            doc.hit_test_id(Point::new(60.0, 30.0)).as_deref(),
            Some(over.as_str())
        );
        assert_eq!(
            doc.hit_test_id(Point::new(10.0, 10.0)).as_deref(),
            Some(under.as_str())
        );
        assert_eq!(
            doc.hit_test_id(Point::new(-50.0, -50.0)).as_deref(),
            Some(group.as_str())
        );
        assert_eq!(doc.hit_test_id(Point::new(1000.0, 1000.0)), None);
        // Half-open: the right edge belongs to whatever is beyond.
        assert_eq!(
            doc.hit_test_id(Point::new(250.0, 30.0)).as_deref(),
            Some(group.as_str())
        );
    }

    #[test]
    fn rect_select_contained_and_intersecting() {
        let mut doc = CanvasDoc::with_seed(6);
        let a = doc.add_text(0, 0, 100, 60, "a");
        let b = doc.add_text(150, 0, 100, 60, "b");
        let c = doc.add_text(400, 0, 100, 60, "c");
        // Dragged up-left: negative-size rect normalizes.
        let sel = Rect::new(260.0, 70.0, -270.0, -80.0);
        assert_eq!(doc.rect_select(sel), vec![a.clone(), b.clone()]);
        // Partial overlap: contained excludes b, intersecting keeps it.
        let partial = Rect::new(-10.0, -10.0, 180.0, 80.0);
        assert_eq!(doc.rect_select(partial), vec![a.clone()]);
        assert_eq!(
            doc.rect_select_mode(partial, SelectMode::Intersecting),
            vec![a.clone(), b.clone()]
        );
        assert!(doc
            .rect_select(Rect::new(0.0, 500.0, 10.0, 10.0))
            .is_empty());
        let _ = c;
    }

    #[test]
    fn group_containment_and_move() {
        let mut doc = CanvasDoc::with_seed(7);
        let inside = doc.add_text(100, 100, 100, 60, "inside");
        let partial = doc.add_text(350, 100, 100, 60, "partial");
        let outside = doc.add_text(600, 100, 100, 60, "outside");
        let nested = doc.add_group(50, 50, 200, 150, Some("nested".into()));
        let group = doc.add_group(0, 0, 400, 300, Some("outer".into()));

        let contained = doc.contained_nodes(&group);
        assert!(contained.contains(&inside));
        assert!(contained.contains(&nested));
        assert!(!contained.contains(&partial));
        assert!(!contained.contains(&outside));
        assert!(!contained.contains(&group));
        assert_eq!(doc.parent_group(&inside).as_deref(), Some(nested.as_str()));
        assert_eq!(doc.parent_group(&outside), None);
        // Not a group / missing id.
        assert!(doc.contained_nodes(&inside).is_empty());
        assert!(doc.contained_nodes("nope").is_empty());

        // Moving the outer group carries members (incl. the nested
        // group) once; partial/outside stay.
        assert!(doc.move_group(&group, 1000, 1000));
        assert_eq!(
            (doc.node(&inside).unwrap().x, doc.node(&inside).unwrap().y),
            (1100, 1100)
        );
        assert_eq!(
            (doc.node(&nested).unwrap().x, doc.node(&nested).unwrap().y),
            (1050, 1050)
        );
        assert_eq!(
            (doc.node(&partial).unwrap().x, doc.node(&partial).unwrap().y),
            (350, 100)
        );
        assert_eq!(
            (doc.node(&outside).unwrap().x, doc.node(&outside).unwrap().y),
            (600, 100)
        );
        assert!(!doc.move_group(&inside, 0, 0));
    }

    #[test]
    fn edge_anchors_and_auto_side() {
        let mut doc = CanvasDoc::with_seed(8);
        let a = doc.add_text(0, 0, 100, 60, "a");
        let b = doc.add_text(300, 10, 100, 60, "b");
        let below = doc.add_text(10, 300, 100, 60, "below");

        // Explicit sides: side midpoints.
        let e = doc
            .add_edge(&a, Some(Side::Right), &b, Some(Side::Left))
            .unwrap();
        let (from, to) = doc.edge_endpoints(doc.edge(&e).unwrap()).unwrap();
        assert_eq!(from, Point::new(100.0, 30.0));
        assert_eq!(to, Point::new(300.0, 40.0));

        // Omitted sides face each other (right/left, then bottom/top).
        let e2 = doc.add_edge(&a, None, &b, None).unwrap();
        let (from, to) = doc.edge_endpoints(doc.edge(&e2).unwrap()).unwrap();
        assert_eq!(from, Point::new(100.0, 30.0));
        assert_eq!(to, Point::new(300.0, 40.0));
        let e3 = doc.add_edge(&a, None, &below, None).unwrap();
        let (from, to) = doc.edge_endpoints(doc.edge(&e3).unwrap()).unwrap();
        assert_eq!(from, Point::new(50.0, 60.0));
        assert_eq!(to, Point::new(60.0, 300.0));

        // Dangling edge: no endpoints, but the data survives.
        let mut dangling = doc.edge(&e).unwrap().clone();
        dangling.to_node = "ghost".into();
        assert!(doc.edge_endpoints(&dangling).is_none());
    }

    #[test]
    fn content_bounds() {
        let mut doc = CanvasDoc::with_seed(9);
        assert_eq!(doc.content_bounds(None), None);
        let a = doc.add_text(-100, -50, 100, 60, "a");
        let b = doc.add_text(200, 100, 100, 60, "b");
        assert_eq!(
            doc.content_bounds(None),
            Some(Rect::new(-100.0, -50.0, 400.0, 210.0))
        );
        assert_eq!(
            doc.content_bounds(Some(&[b])),
            Some(Rect::new(200.0, 100.0, 100.0, 60.0))
        );
        assert_eq!(doc.content_bounds(Some(&["nope".to_string()])), None);
        let _ = a;
    }

    #[test]
    fn colors() {
        assert_eq!(COLOR_PRESETS.len(), 6);
        assert_eq!(
            parse_color("1"),
            Some(Rgb {
                r: 0xE9,
                g: 0x31,
                b: 0x47
            })
        );
        assert_eq!(parse_color("6").unwrap().to_hex(), "#7852EE");
        assert_eq!(parse_color("#00ff00"), Some(Rgb { r: 0, g: 255, b: 0 }));
        assert_eq!(parse_color("#0F0"), Some(Rgb { r: 0, g: 255, b: 0 }));
        assert_eq!(parse_color("#00FF00").unwrap().to_u32(), 0x00FF00);
        for bad in ["0", "7", "red", "#12345", "#GGGGGG", "FF0000", ""] {
            assert_eq!(parse_color(bad), None, "{bad}");
            assert!(!is_valid_color(bad), "{bad}");
        }
        for (id, _, hex) in COLOR_PRESETS {
            assert_eq!(preset_color(id), parse_color(hex));
        }
    }

    #[test]
    fn validate_reports_problems() {
        let doc = CanvasDoc::parse(
            r#"{"nodes": [
                {"id": "a", "type": "file", "x": 0, "y": 0, "width": 10, "height": 10, "color": "9"},
                {"id": "a", "type": "text", "text": "dup", "x": 0, "y": 0, "width": 10, "height": 10}
            ], "edges": [
                {"id": "e", "fromNode": "a", "toNode": "ghost"}
            ]}"#,
        )
        .unwrap();
        let warnings = doc.validate();
        assert_eq!(warnings.len(), 4, "{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("duplicate node id")));
        assert!(warnings.iter().any(|w| w.contains("invalid color")));
        assert!(warnings.iter().any(|w| w.contains("missing \"file\"")));
        assert!(warnings
            .iter()
            .any(|w| w.contains("missing node \"ghost\"")));
    }

    #[test]
    fn history_undo_redo() {
        let mut doc = CanvasDoc::with_seed(10);
        let mut history = History::new();
        assert!(!history.can_undo() && !history.can_redo());
        assert!(history.undo(&doc).is_none());

        history.push(&doc);
        let a = doc.add_text(0, 0, 100, 60, "a");
        history.push(&doc);
        doc.move_node(&a, 50, 50);

        let prev = history.undo(&doc).unwrap();
        assert_eq!(prev.node(&a).unwrap().x, 0);
        assert!(history.can_redo());
        let prev2 = history.undo(&prev).unwrap();
        assert!(prev2.nodes.is_empty());
        assert!(!history.can_undo());

        let next = history.redo(&prev2).unwrap();
        assert_eq!(next.nodes.len(), 1);
        let next2 = history.redo(&next).unwrap();
        assert_eq!(next2.node(&a).unwrap().x, 50);
        assert!(!history.can_redo());

        // A fresh edit after undo clears redo.
        let back = history.undo(&next2).unwrap();
        assert!(history.can_redo());
        history.push(&back);
        assert!(!history.can_redo());
    }

    #[test]
    fn history_coalesces_drag_and_caps() {
        let mut doc = CanvasDoc::with_seed(11);
        let a = doc.add_text(0, 0, 100, 60, "a");
        let mut history = History::new();

        // One drag = many steps, one undo entry, back to drag start.
        for step in 1..=10 {
            let recorded = history.push_coalesced(&doc, &format!("move:{a}"));
            assert_eq!(recorded, step == 1);
            doc.move_node(&a, step * 10, 0);
        }
        history.break_coalescing();
        assert_eq!(history.undo_len(), 1);
        // Next drag of the same node is a new entry.
        assert!(history.push_coalesced(&doc, &format!("move:{a}")));
        doc.move_node(&a, 500, 0);
        history.break_coalescing();
        assert_eq!(history.undo_len(), 2);

        let back = history.undo(&doc).unwrap();
        assert_eq!(back.node(&a).unwrap().x, 100);
        let start = history.undo(&back).unwrap();
        assert_eq!(start.node(&a).unwrap().x, 0);

        // Cap: oldest entries drop off.
        let mut capped = History::with_limit(3);
        let mut d = CanvasDoc::with_seed(12);
        for i in 0..10 {
            capped.push(&d);
            d.add_text(i, 0, 100, 60, "x");
        }
        assert_eq!(capped.undo_len(), 3);
        capped.clear();
        assert!(!capped.can_undo() && !capped.can_redo());
    }

    #[test]
    fn move_nodes_dedupes() {
        let mut doc = CanvasDoc::with_seed(13);
        let a = doc.add_text(0, 0, 100, 60, "a");
        let b = doc.add_text(200, 0, 100, 60, "b");
        let moved = doc.move_nodes(&[a.clone(), a.clone(), b.clone(), "nope".into()], 10, 5);
        assert_eq!(moved, 2);
        assert_eq!((doc.node(&a).unwrap().x, doc.node(&a).unwrap().y), (10, 5));
        assert_eq!((doc.node(&b).unwrap().x, doc.node(&b).unwrap().y), (210, 5));
    }

    #[test]
    fn file_card_summary_strips_frontmatter() {
        let note = "---\ntags: [a, b]\nstatus: doing\n---\n# 标题\n正文第一行\n";
        assert_eq!(file_card_summary(note, 6), "标题\n正文第一行");
        // BOM and blank lines before the fence (the screenshot leak).
        let bom = "\u{feff}\n\n---\ntags: [a]\nstatus: doing\n---\n正文\n";
        assert_eq!(file_card_summary(bom, 6), "正文");
        // CRLF + trailing spaces on fences, `...` document end.
        let crlf = "---  \r\ntags: [a]\r\n...\r\n正文\r\n";
        assert_eq!(file_card_summary(crlf, 6), "正文");
        // `---` inside a frontmatter value must not end the block.
        let dashes = "---\ndescription: a --- b\nstatus: x\n---\n正文\n";
        assert_eq!(file_card_summary(dashes, 6), "正文");
        // Unclosed fence with YAML-only content: no body to show.
        assert_eq!(file_card_summary("---\ntags: [a]\nstatus: x\n", 6), "");
        // Unclosed fence followed by prose: `---` was a thematic break.
        assert_eq!(
            file_card_summary("---\n这是一段正文\n第二行\n", 6),
            "这是一段正文\n第二行"
        );
        // No frontmatter at all.
        assert_eq!(file_card_summary("# 标题\n正文\n", 6), "标题\n正文");
        // Frontmatter only, empty body.
        assert_eq!(file_card_summary("---\ntags: [a]\n---\n", 6), "");
    }

    #[test]
    fn file_card_summary_cleans_markdown() {
        let note = "\
## 计划 **重点**
- [ ] 见 [官网](https://example.com) 与 [[笔记#章节|别名]] 和 [[另一篇]]
> 引用 `code` ~~删除~~
![示意图](img.png) <https://example.org> <b>粗</b>
---
| 列 | 值 |
|---|---|
| 甲 | 乙 |
";
        assert_eq!(
            file_card_summary(note, 6),
            "计划 重点\n见 官网 与 别名 和 另一篇\n引用 code 删除\n示意图 https://example.org 粗\n| 列 | 值 |\n| 甲 | 乙 |"
        );
        // Line cap applies after cleanup/skipping.
        assert_eq!(file_card_summary("一\n\n二\n三\n", 2), "一\n二");
    }

    #[test]
    fn openable_link_url_scheme_validation() {
        for ok in [
            "https://example.com",
            "http://example.com/path?q=1&r=2#frag",
            "HTTPS://Example.COM/Path",
            "https://sub.example.co.uk:8443/a",
            "http://localhost:8000/x",
            "http://127.0.0.1:3000",
            "http://[::1]:8080/x",
            "https://user@example.com/",
        ] {
            assert!(is_openable_link_url(ok), "{ok}");
        }
        for bad in [
            "",
            "javascript:alert(1)",
            "JaVaScRiPt:alert(1)",
            "file:///etc/passwd",
            "data:text/html,<script>1</script>",
            "ftp://example.com",
            "mailto:a@example.com",
            "//example.com/path",
            "https:example.com",
            "https://",
            "https:///path",
            "https://?q=1",
            "https://exa mple.com",
            "https://example.com/\njavascript:alert(1)",
            "https://example.com\";calc",
            "https://example.com\\@evil.com",
            "example.com",
            "https://example.com:abc/",
            "https://.example.com/",
        ] {
            assert!(!is_openable_link_url(bad), "{bad:?}");
        }
    }
}

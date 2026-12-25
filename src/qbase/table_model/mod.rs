// Ported from Quiet (s1dashu/quiet-md @36fbe1d, MIT © 2026 s1dashu):
// crates/core/src/table_model.rs. Adapted for ObNote (namespace, no wasm/folder/
// obsidian-base/serve); see THIRD_PARTY.md. Upstream sync is manual.
//! 数据表's data, below its engine (`table`): a base's tables, fields,
//! records and views (`model`), what each field type does with a value
//! (`field`), the fill handle's series (`fill`), the rows' order keys
//! (`order`), and the block a page holds (`TableRef`). No IO.

pub mod field;
pub mod fill;
mod model;
pub mod order;

pub use model::*;

/// The block's default height in a page.
pub const DEFAULT_HEIGHT: f32 = 420.;

/// A table or column name the file can carry as it is: not empty, not one of
/// our bookkeeping names (`_fields`, `id`), nothing SQLite reserves.
pub fn sqlite_name_ok(n: &str) -> bool {
    let l = n.to_ascii_lowercase();
    !n.trim().is_empty()
        && n.trim() == n
        && !n.starts_with('_')
        && !l.starts_with("sqlite_")
        && l != "id"
        && !n.contains('\0')
}

/// A 数据表 block: which file, and which of its tables and views shows.
/// The data itself lives in the file (`.sqlite`), not in the page.
#[derive(Clone, Debug, PartialEq)]
pub struct TableRef {
    /// A standalone table's document id in the library. Page assets have no id.
    pub doc_id: Option<String>,
    /// Relative to the library (`.assets/<uuid>.sqlite`, or a standalone table's fallback path).
    pub src: String,
    /// The table and view shown, by name (None: the first).
    pub table: Option<String>,
    pub view: Option<String>,
    pub height: f32,
    /// Dragged wider or narrower than the text column, centred on it (None: the column's width).
    pub width: Option<f32>,
    /// ObNote: unknown `<datatable>` attributes, kept verbatim so a
    /// round trip through ObNote never drops what a newer Quiet (or
    /// another tool) wrote. Serialized after the known attributes.
    pub extra: Vec<(String, String)>,
}

impl TableRef {
    pub fn new(src: impl Into<String>) -> Self {
        TableRef {
            doc_id: None,
            src: src.into(),
            table: None,
            view: None,
            height: DEFAULT_HEIGHT,
            width: None,
            extra: Vec::new(),
        }
    }
}

/// `Value::Number`: a finite number as a JSON number, NaN and the infinities as text.
pub(crate) mod number {
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
        if v.is_finite() {
            s.serialize_f64(*v)
        } else {
            s.serialize_str(if v.is_nan() {
                "NaN"
            } else if *v > 0. {
                "inf"
            } else {
                "-inf"
            })
        }
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum N {
            F(f64),
            S(String),
        }
        Ok(match N::deserialize(d)? {
            N::F(f) => f,
            N::S(s) => match s.as_str() {
                "inf" => f64::INFINITY,
                "-inf" => f64::NEG_INFINITY,
                _ => f64::NAN,
            },
        })
    }
}

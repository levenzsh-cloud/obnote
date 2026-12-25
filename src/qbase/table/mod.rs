// Adapted from Quiet (s1dashu/quiet-md @36fbe1d, MIT © 2026 s1dashu):
// crates/core/src/table/mod.rs. Dropped vs upstream: folder tables (overlap
// .base), obsidian_base, serve/sqlite_remote/sqlite_vfs (web), file_doc /
// block_* helpers (depend on Quiet's block Document). See THIRD_PARTY.md.
//! 多维表 engine: `model` is the data, `field` what each field type does
//! with a value, `ops` every change (with undo), `calc` the computed
//! columns, `formula` the formula language, `query` a view's rows (filter /
//! sort / group / stats), `actions` the edits the UI asks for, `sqlite`
//! the file, `csv` import/export and the clipboard. No GPUI.

pub mod actions;
pub mod calc;
pub mod csv;
pub mod formula;
#[cfg(test)]
mod fuzz_tests;
pub mod merge;
pub mod ops;
pub mod query;
pub mod sample;
pub mod sqlite;
pub mod wire;

pub use crate::qbase::table_model::field;
pub use crate::qbase::table_model::*;
pub use ops::Doc;
#[cfg(test)]
pub use ops::Op;

/// The table and view a reference shows: by name, else the first.
pub fn shown<'a>(base: &'a Base, r: &TableRef) -> Option<(&'a Table, &'a View)> {
    let t = r
        .table
        .as_deref()
        .and_then(|n| base.table_named(n))
        .or(base.tables.first())?;
    let v = r
        .view
        .as_deref()
        .and_then(|n| t.views.iter().find(|v| v.name == n))
        .or(t.views.first())?;
    Some((t, v))
}

/// What a table file's Note cells point at, for the notes' backlinks: per
/// cell, the note's path from the vault top, its record's place in its
/// table and that record's title (its first field). `rel` is the file's
/// own path from there.
pub fn note_links(root: &std::path::Path, rel: &str) -> Vec<(String, usize, String)> {
    let Ok(base) = sqlite::load(&root.join(rel)) else {
        return vec![];
    };
    let mut out = vec![];
    for t in &base.tables {
        let notes: Vec<&Field> = t
            .fields
            .iter()
            .filter(|f| f.ty == FieldType::Note)
            .collect();
        if notes.is_empty() {
            continue;
        }
        for (i, r) in t.records.iter().enumerate() {
            for f in &notes {
                let Value::Text(href) = r.get(f.id) else {
                    continue;
                };
                let Some(note) = field::note_rel(rel, href) else {
                    continue;
                };
                let title = t
                    .primary()
                    .filter(|p| p.ty != FieldType::Note)
                    .map(|p| field::display_in(&base, p, r.get(p.id)))
                    .unwrap_or_default();
                out.push((
                    note,
                    i,
                    if title.trim().is_empty() {
                        format!("#{}", i + 1)
                    } else {
                        title.replace(['\n', '\r'], " ")
                    },
                ));
            }
        }
    }
    out
}

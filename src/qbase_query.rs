//! qbase (.sqlite 多维表) read paths shared by the plugin host
//! (`data.query` with `source`), the MCP server, and the note
//! backlink panel: query one table, derive Note-field backlinks,
//! and rewrite Note cells when a note is renamed. Note cells store
//! an href relative to the table file's folder (Quiet format,
//! `field::note_href`/`note_rel`); everything here speaks
//! vault-relative paths at the boundary.

use std::path::Path;

use serde_json::{json, Value as Json};

use crate::qbase::table::{field, sqlite, Doc};
use crate::qbase::table_model::{Base, Field, FieldType, Record, Table, Value};

/// One Note-field reference to a note, for the backlink panel.
#[derive(Clone, Debug, PartialEq)]
pub struct QBaseBacklink {
    /// Vault-relative .sqlite file.
    pub file: String,
    /// Table name inside the file.
    pub table: String,
    /// Index of the table inside the file (for opening).
    pub table_idx: usize,
    /// Record id (for locating the row).
    pub rec: u64,
    /// Record title (primary field display).
    pub title: String,
    /// Note field name holding the reference.
    pub field: String,
}

/// All Note cells across `files` pointing at `note_rel`.
/// Unreadable/non-table files are skipped, never an error: the
/// backlink panel must render even with a broken .sqlite around.
pub fn qbase_backlinks(root: &Path, files: &[String], note_rel: &str) -> Vec<QBaseBacklink> {
    let mut out = Vec::new();
    for file in files {
        let Ok(base) = sqlite::load(&root.join(file)) else {
            continue;
        };
        for (table_idx, table) in base.tables.iter().enumerate() {
            for f in table.fields.iter().filter(|f| f.ty == FieldType::Note) {
                for rec in &table.records {
                    let Value::Text(href) = rec.get(f.id) else {
                        continue;
                    };
                    if field::note_rel(file, href).as_deref() != Some(note_rel) {
                        continue;
                    }
                    let title = table
                        .primary()
                        .filter(|p| p.ty != FieldType::Note)
                        .map(|p| field::display_in(&base, p, rec.get(p.id)))
                        .unwrap_or_default();
                    out.push(QBaseBacklink {
                        file: file.clone(),
                        table: table.name.clone(),
                        table_idx,
                        rec: rec.id,
                        title: if title.trim().is_empty() {
                            "未命名记录".into()
                        } else {
                            title.replace(['\n', '\r'], " ")
                        },
                        field: f.name.clone(),
                    });
                }
            }
        }
    }
    out
}

/// Rewrite Note cells pointing at `old_rel` to `new_rel` in every
/// file; returns cells changed. Open in-memory docs are the
/// caller's problem (reload after); the file write goes through
/// the engine's `rewrite_notes` so stamps stay consistent.
pub fn rewrite_qbase_note_refs(
    root: &Path,
    files: &[String],
    old_rel: &str,
    new_rel: &str,
) -> usize {
    let mut changed = 0;
    for file in files {
        let file_c = file.clone();
        let n = sqlite::rewrite_notes(&root.join(file), |href| {
            if field::note_rel(&file_c, href).as_deref() == Some(old_rel) {
                Some(field::note_href(&file_c, new_rel))
            } else {
                None
            }
        })
        .unwrap_or(0);
        changed += n;
    }
    changed
}

/// Validate a plugin/MCP-supplied .sqlite path: vault-relative,
/// no escape, must end .sqlite and be a real 多维表 file.
fn checked_sqlite_rel(root: &Path, raw: &str) -> Result<String, String> {
    let rel = raw.trim().trim_start_matches('/');
    if rel.is_empty() || rel.contains('\\') || !rel.to_lowercase().ends_with(".sqlite") {
        return Err(format!("source.path 须为 Vault 内 .sqlite 相对路径：{raw}"));
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in rel.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(format!("source.path 越出 Vault：{raw}"));
                }
            }
            p => parts.push(p),
        }
    }
    let rel = parts.join("/");
    if rel.is_empty() || !sqlite::is_table_file(&root.join(&rel)) {
        return Err(format!("多维表文件不存在或不是多维表：{rel}"));
    }
    Ok(rel)
}

/// Typed JSON for one cell: numbers/bools stay typed, dates ISO,
/// selects option names, Note the vault-relative path (or the raw
/// href when it no longer resolves), links record titles.
fn cell_json(base: &Base, file: &str, f: &Field, v: &Value) -> Json {
    match v {
        Value::Empty => Json::Null,
        Value::Text(s) if f.ty == FieldType::Note => {
            json!(field::note_rel(file, s).unwrap_or_else(|| s.clone()))
        }
        Value::Text(s) => json!(s),
        Value::Number(n) => json!(n),
        Value::Bool(b) => json!(b),
        Value::Date(ms) => json!(field::format_date(*ms, f.opts.date, f.opts.time)),
        Value::Select(ids) => json!(ids
            .iter()
            .filter_map(|id| f.option(*id))
            .map(|o| o.name.clone())
            .collect::<Vec<_>>()),
        Value::Links(_) | Value::Files(_) | Value::List(_) | Value::Error(_) => {
            json!(field::display_in(base, f, v))
        }
    }
}

/// Does a cell satisfy one `where` condition? `cond` is either a
/// plain value (equality; arrays match any member) or
/// `{op: eq|ne|gt|gte|lt|lte|contains, value}`. Comparison runs
/// on the typed JSON form, so select fields compare by option
/// name and dates by ISO string.
fn cond_matches(cell: &Json, cond: &Json) -> bool {
    let (op, want) = match cond.as_object() {
        Some(obj) if obj.contains_key("op") => (
            obj.get("op").and_then(|o| o.as_str()).unwrap_or("eq"),
            obj.get("value").cloned().unwrap_or(Json::Null),
        ),
        _ => ("eq", cond.clone()),
    };
    let eq = |a: &Json, b: &Json| match (a, b) {
        (Json::Array(items), _) => items.iter().any(|i| i == b),
        _ => a == b,
    };
    match op {
        "eq" => eq(cell, &want),
        "ne" => !eq(cell, &want),
        "contains" => match (cell, &want) {
            (Json::String(s), Json::String(w)) => s.contains(w.as_str()),
            _ => eq(cell, &want),
        },
        "gt" | "gte" | "lt" | "lte" => {
            let ord = match (cell, &want) {
                (Json::Number(a), Json::Number(b)) => a
                    .as_f64()
                    .partial_cmp(&b.as_f64())
                    .unwrap_or(std::cmp::Ordering::Equal),
                (Json::String(a), Json::String(b)) => a.cmp(b),
                _ => return false,
            };
            match op {
                "gt" => ord == std::cmp::Ordering::Greater,
                "gte" => ord != std::cmp::Ordering::Less,
                "lt" => ord == std::cmp::Ordering::Less,
                _ => ord != std::cmp::Ordering::Greater,
            }
        }
        _ => false,
    }
}

/// `data.query` with `source: {kind:"sqlite", path, table?}`:
/// `fields?` projection, `where?` conditions, `sort?` field name,
/// `order?`, `limit?`/`offset?` paging. Returns
/// `{source, table, fields, records: [{id, values}], total}`.
pub fn query_qbase(root: &Path, params: &Json) -> Result<Json, String> {
    let source = params
        .get("source")
        .ok_or("缺少 source（{kind:\"sqlite\", path, table?}）")?;
    if source.get("kind").and_then(|k| k.as_str()) != Some("sqlite") {
        return Err("source.kind 只支持 \"sqlite\"（.base 查询不带 source）".into());
    }
    let path = source
        .get("path")
        .and_then(|p| p.as_str())
        .ok_or("source.path 必填（Vault 内 .sqlite 相对路径）")?;
    let rel = checked_sqlite_rel(root, path)?;
    let base = sqlite::load(&root.join(&rel)).map_err(|e| format!("读取多维表失败：{e}"))?;
    // Doc::new computes formula/lookup cells.
    let doc = Doc::new(base);
    let base = &doc.base;
    let table: &Table = match source.get("table").and_then(|t| t.as_str()) {
        Some(name) => base
            .table_named(name)
            .ok_or_else(|| format!("表不存在：{name}（可用：{}）", table_names(base)))?,
        None => base.tables.first().ok_or("多维表文件里没有表")?,
    };
    let fields: Vec<&Field> = match params.get("fields").and_then(|f| f.as_array()) {
        Some(names) => {
            let mut out = Vec::new();
            for name in names.iter().filter_map(|n| n.as_str()) {
                out.push(
                    table
                        .field_named(name)
                        .ok_or_else(|| format!("字段不存在：{name}"))?,
                );
            }
            out
        }
        None => table.fields.iter().collect(),
    };
    let wheres: Vec<(&Field, Json)> = match params.get("where").and_then(|w| w.as_object()) {
        Some(obj) => {
            let mut out = Vec::new();
            for (name, cond) in obj {
                out.push((
                    table
                        .field_named(name)
                        .ok_or_else(|| format!("where 字段不存在：{name}"))?,
                    cond.clone(),
                ));
            }
            out
        }
        None => Vec::new(),
    };
    let mut matched: Vec<&Record> = table
        .records
        .iter()
        .filter(|rec| {
            wheres
                .iter()
                .all(|(f, cond)| cond_matches(&cell_json(base, &rel, f, rec.get(f.id)), cond))
        })
        .collect();
    let total = matched.len();
    if let Some(sort_name) = params.get("sort").and_then(|s| s.as_str()) {
        let sf = table
            .field_named(sort_name)
            .ok_or_else(|| format!("sort 字段不存在：{sort_name}"))?;
        let desc = params.get("order").and_then(|o| o.as_str()) == Some("desc");
        matched.sort_by(|a, b| {
            let (va, vb) = (a.get(sf.id), b.get(sf.id));
            // Empties last in both directions (grid behavior).
            let ord = match (va, vb) {
                (Value::Empty, Value::Empty) => std::cmp::Ordering::Equal,
                (Value::Empty, _) => std::cmp::Ordering::Greater,
                (_, Value::Empty) => std::cmp::Ordering::Less,
                _ => {
                    let o = field::compare(sf, va, vb);
                    if desc {
                        o.reverse()
                    } else {
                        o
                    }
                }
            };
            ord.then_with(|| a.id.cmp(&b.id))
        });
    }
    let limit = params
        .get("limit")
        .and_then(|l| l.as_u64())
        .unwrap_or(100)
        .min(1000) as usize;
    let offset = params
        .get("offset")
        .and_then(|l| l.as_u64())
        .unwrap_or(0)
        .min(100_000) as usize;
    let records: Vec<Json> = matched
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|rec| {
            let mut values = serde_json::Map::new();
            for f in &fields {
                values.insert(f.name.clone(), cell_json(base, &rel, f, rec.get(f.id)));
            }
            json!({"id": rec.id, "values": values})
        })
        .collect();
    Ok(json!({
        "source": {"kind": "sqlite", "path": rel},
        "table": table.name,
        "fields": fields.iter().map(|f| json!({"name": f.name, "type": f.ty.key()})).collect::<Vec<_>>(),
        "records": records,
        "total": total,
    }))
}

fn table_names(base: &Base) -> String {
    base.tables
        .iter()
        .map(|t| t.name.as_str())
        .collect::<Vec<_>>()
        .join("、")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qbase::table_model::{FieldOpts, FieldType};

    fn fixture(tag: &str) -> (std::path::PathBuf, String) {
        let dir =
            std::env::temp_dir().join(format!("obnote-qbase-query-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("项目")).unwrap();
        let mut doc = Doc::new(Base::blank_named(field::now(), "项目管理", "项目"));
        let tid = doc.base.tables[0].id;
        let status_opts: Vec<crate::qbase::table_model::SelectOption> =
            [("进行中", 4u8), ("已完成", 3)]
                .iter()
                .map(|(n, c)| crate::qbase::table_model::SelectOption {
                    id: doc.base.new_id(),
                    name: n.to_string(),
                    color: *c,
                })
                .collect();
        let status = doc
            .add_field(
                tid,
                None,
                "状态",
                FieldType::SingleSelect,
                FieldOpts {
                    options: status_opts,
                    ..Default::default()
                },
            )
            .unwrap();
        let hours = doc
            .add_field(tid, None, "工时", FieldType::Number, FieldOpts::default())
            .unwrap();
        let note = doc
            .add_field(tid, None, "关联笔记", FieldType::Note, FieldOpts::default())
            .unwrap();
        let primary = doc.base.tables[0].fields[0].id;
        let mut pf = doc.base.tables[0].fields[0].clone();
        pf.name = "项目".into();
        doc.change_field(tid, pf);
        let seeded: Vec<u64> = doc.base.tables[0].records.iter().map(|r| r.id).collect();
        doc.remove_records(tid, &seeded);
        let opt = |doc: &Doc, name: &str| {
            doc.base.tables[0]
                .field(status)
                .and_then(|f| f.opts.options.iter().find(|o| o.name == name))
                .map(|o| o.id)
                .unwrap()
        };
        for (name, st, h, href) in [
            ("甲", "进行中", 64., "甲笔记.md"),
            ("乙", "已完成", 32., "../知识库/乙笔记.xml"),
            ("丙", "进行中", 8., ""),
        ] {
            let rec = doc.add_records(tid, None, 1, &[])[0];
            doc.set_cells(
                tid,
                vec![
                    (rec, primary, Value::Text(name.into())),
                    (rec, status, Value::Select(vec![opt(&doc, st)])),
                    (rec, hours, Value::Number(h)),
                    (
                        rec,
                        note,
                        if href.is_empty() {
                            Value::Empty
                        } else {
                            Value::Text(href.into())
                        },
                    ),
                ],
            );
        }
        let rel = "项目/项目管理.sqlite".to_string();
        sqlite::create(&dir.join(&rel), &doc.base).unwrap();
        (dir, rel)
    }

    #[test]
    fn query_filters_sorts_pages_and_projects() {
        let (dir, rel) = fixture("query");
        let out = query_qbase(
            &dir,
            &json!({
                "source": {"kind": "sqlite", "path": rel},
                "where": {"状态": "进行中", "工时": {"op": "gt", "value": 10}},
                "fields": ["项目", "工时", "关联笔记"],
                "sort": "工时", "order": "desc", "limit": 1, "offset": 0,
            }),
        )
        .unwrap();
        assert_eq!(out["total"], 1);
        assert_eq!(out["table"], "项目管理");
        let rec = &out["records"][0];
        assert_eq!(rec["values"]["项目"], "甲");
        assert_eq!(rec["values"]["工时"], 64.0);
        // Note cell resolves to the vault-relative path.
        assert_eq!(rec["values"]["关联笔记"], "项目/甲笔记.md");
        // Paging over the unfiltered set.
        let page = query_qbase(
            &dir,
            &json!({"source": {"kind": "sqlite", "path": rel}, "sort": "工时", "limit": 2, "offset": 2}),
        )
        .unwrap();
        assert_eq!(page["total"], 3);
        assert_eq!(page["records"].as_array().unwrap().len(), 1);
        assert_eq!(page["records"][0]["values"]["项目"], "甲");
        // Bad source/path/field are explicit errors, not empty results.
        assert!(query_qbase(&dir, &json!({"source": {"kind": "base", "path": rel}})).is_err());
        assert!(query_qbase(
            &dir,
            &json!({"source": {"kind": "sqlite", "path": "../逃逸.sqlite"}})
        )
        .is_err());
        assert!(query_qbase(
            &dir,
            &json!({"source": {"kind": "sqlite", "path": rel}, "where": {"不存在": 1}})
        )
        .is_err());
    }

    #[test]
    fn backlinks_and_rename_rewrite() {
        let (dir, rel) = fixture("links");
        let files = vec![rel.clone()];
        let links = qbase_backlinks(&dir, &files, "知识库/乙笔记.xml");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].table, "项目管理");
        assert_eq!(links[0].title, "乙");
        assert_eq!(links[0].field, "关联笔记");
        // Rename syncs the cell; the old path no longer backlinks.
        let changed = rewrite_qbase_note_refs(&dir, &files, "项目/甲笔记.md", "项目/甲笔记改名.md");
        assert_eq!(changed, 1);
        assert!(qbase_backlinks(&dir, &files, "项目/甲笔记.md").is_empty());
        assert_eq!(qbase_backlinks(&dir, &files, "项目/甲笔记改名.md").len(), 1);
        // Deleted note: cell kept, backlink derivation still sees it
        // (UI shows unresolved), nothing is dropped.
        assert_eq!(
            qbase_backlinks(&dir, &files, "项目/甲笔记改名.md")[0].title,
            "甲"
        );
    }
}

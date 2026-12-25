// Ported from Quiet (s1dashu/quiet-md @36fbe1d, MIT © 2026 s1dashu):
// crates/core/src/table/merge.rs. Adapted for ObNote (namespace, no wasm/folder/
// obsidian-base/serve); see THIRD_PARTY.md. Upstream sync is manual.
//! Two writers of one 数据表 file: ours (`dirty` on `ours` since `ancestor`, the file as we last read
//! or wrote it) and theirs (the file now). Merged cell by cell: a cell we changed is ours, every other
//! cell theirs; rows either side added stay, a row either side removed goes (unless the other changed
//! it). A table whose shape we changed (`dirty.schema`) takes our columns, with their cells in them;
//! views and the table list are ours when we changed them (`dirty.meta`), else theirs. What is left
//! to write is what we changed, now over their file: the returned `Dirty`.
use super::ops::Dirty;
use crate::qbase::table_model::*;
use std::collections::{HashMap, HashSet};

pub fn three_way(ancestor: &Base, ours: &Base, theirs: &Base, dirty: &Dirty) -> (Base, Dirty) {
    let mut out = Base {
        tables: vec![],
        ids: ours.ids.clone(),
        writer: ours.writer.clone(),
        locked: ours.locked.clone(),
    };
    let mut left = dirty.clone();
    let gone: HashSet<&str> = dirty.dropped.iter().map(String::as_str).collect();
    // The tables in their order, or ours when we moved, added or dropped one.
    let order: Vec<TableId> = if dirty.meta || !dirty.schema.is_empty() {
        let mut o: Vec<TableId> = ours.tables.iter().map(|t| t.id).collect();
        // one they added that we never saw stays, at the end
        o.extend(
            theirs
                .tables
                .iter()
                .filter(|t| ancestor.table(t.id).is_none() && ours.table(t.id).is_none())
                .map(|t| t.id),
        );
        o
    } else {
        let mut o: Vec<TableId> = theirs.tables.iter().map(|t| t.id).collect();
        o.extend(
            ours.tables
                .iter()
                .filter(|t| theirs.table(t.id).is_none() && ancestor.table(t.id).is_none())
                .map(|t| t.id),
        );
        o
    };
    for id in order {
        let (a, o, t) = (ancestor.table(id), ours.table(id), theirs.table(id));
        let merged = match (o, t) {
            (Some(o), Some(t)) => table(a, o, t, dirty),
            // only ours (new here, or they dropped it while we changed it): ours, written whole
            (Some(o), None) => {
                if a.is_some() && !dirty.schema.contains(&id) && !dirty.rows.contains_key(&id) {
                    continue;
                }
                left.schema.insert(id);
                o.clone()
            }
            // only theirs: new there, or dropped here
            (None, Some(t)) => {
                if a.is_some() && gone.contains(t.name.as_str()) {
                    continue;
                }
                t.clone()
            }
            (None, None) => continue,
        };
        out.ids.take(merged.records.iter().map(|r| r.id));
        out.tables.push(merged);
    }
    out.ids.take(theirs.all_ids());
    // Records whose sort keys clash after the merge get new ones, written with the rest.
    for t in &mut out.tables {
        for r in super::order::repair(&mut t.records) {
            left.row(t.id, r)
        }
    }
    (out, left)
}

fn table(a: Option<&Table>, o: &Table, t: &Table, dirty: &Dirty) -> Table {
    let shape = dirty.schema.contains(&o.id);
    let mut out = if shape {
        Table {
            records: vec![],
            ..o.clone()
        }
    } else {
        Table {
            records: vec![],
            ..t.clone()
        }
    };
    if dirty.meta && !shape {
        out.views = o.views.clone();
        out.name = o.name.clone();
    }
    out.next_auto = o.next_auto.max(t.next_auto);
    let rows = dirty.rows.get(&o.id);
    let removed = dirty.removed.get(&o.id);
    let changed = |id: &RecId| rows.is_some_and(|r| r.contains(id));
    let (ai, oi) = (index(a), index(Some(o)));
    let fields: Vec<FieldId> = out.fields.iter().map(|f| f.id).collect();
    for tr in &t.records {
        if removed.is_some_and(|r| r.contains(&tr.id)) {
            // removed here: gone, unless they changed it since
            if ai.get(&tr.id).is_none_or(|ar| same(ar, tr, &fields)) {
                continue;
            }
        }
        let mut r = tr.clone();
        if changed(&tr.id) {
            if let Some(or) = oi.get(&tr.id) {
                let ar = ai.get(&tr.id);
                let mut touched = false;
                for f in &fields {
                    let mine = or.get(*f);
                    if ar.is_none_or(|ar| ar.get(*f) != mine) && r.get(*f) != mine {
                        r.set(*f, mine.clone());
                        touched = true;
                    }
                }
                if touched {
                    r.modified = r.modified.max(or.modified);
                    r.updated_by = or.updated_by.clone();
                }
                if ar.is_some_and(|ar| ar.ord != or.ord) {
                    r.ord = or.ord.clone();
                }
            }
        }
        if shape {
            r.cells.retain(|f, _| fields.contains(f));
        }
        out.records.push(r);
    }
    let theirs: HashSet<RecId> = t.records.iter().map(|r| r.id).collect();
    for or in &o.records {
        if theirs.contains(&or.id) {
            continue;
        }
        // ours alone: added here (kept), or removed there (kept only if we changed it)
        let ar = ai.get(&or.id);
        if ar.is_some() && !(changed(&or.id) && ar.is_some_and(|ar| !same(ar, or, &fields))) {
            continue;
        }
        out.records.push(or.clone());
    }
    out.records
        .sort_by(|x, y| x.ord.cmp(&y.ord).then(x.id.cmp(&y.id)));
    out
}

/// `b` added to `a`.
pub fn union(a: &mut Dirty, b: Dirty) {
    a.schema.extend(b.schema);
    for (t, r) in b.rows {
        a.rows.entry(t).or_default().extend(r)
    }
    for (t, r) in b.removed {
        a.removed.entry(t).or_default().extend(r)
    }
    a.meta |= b.meta;
    for d in b.dropped {
        if !a.dropped.contains(&d) {
            a.dropped.push(d)
        }
    }
}

fn index(tb: Option<&Table>) -> HashMap<RecId, &Record> {
    tb.map(|tb| tb.records.iter().map(|r| (r.id, r)).collect())
        .unwrap_or_default()
}

fn same(a: &Record, b: &Record, fields: &[FieldId]) -> bool {
    fields.iter().all(|f| a.get(*f) == b.get(*f))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qbase::table::Doc;

    fn base() -> Base {
        let mut b = Base::blank_named(1, "表", "名称");
        let t = b.tables[0].id;
        let mut d = Doc::new(b);
        let f2 = d.add_field(t, None, "备注", FieldType::Text, Default::default());
        let ids = d.add_records(t, None, 3, &[]);
        for (i, r) in ids.iter().enumerate() {
            let p = d.base.tables[0].fields[0].id;
            d.set_cells(
                t,
                vec![
                    (*r, p, Value::Text(format!("第{i}行"))),
                    (*r, f2.unwrap(), Value::Text(format!("备注{i}"))),
                ],
            );
        }
        b = d.base;
        b
    }

    fn elsewhere(b: &Base) -> Base {
        let mut b = b.clone();
        b.ids = IdGen::seeded(0xE15E);
        let all: Vec<u64> = b
            .all_ids()
            .chain(b.tables.iter().flat_map(|t| t.records.iter().map(|r| r.id)))
            .collect();
        b.ids.take(all);
        b
    }

    #[test]
    fn cells_merge_rows_added_and_removed_on_both_sides() {
        let anc = base();
        let t = anc.tables[0].id;
        let (p, n) = (anc.tables[0].fields[0].id, anc.tables[0].fields[1].id);
        let r: Vec<RecId> = anc.tables[0].records.iter().map(|r| r.id).collect();
        // ours: row 0's 名称, a new row, row 2 removed
        let mut ours = Doc::new(anc.clone());
        ours.set_cells(t, vec![(r[0], p, Value::Text("我们改的".into()))]);
        let mine = ours.add_records(t, None, 1, &[(p, Value::Text("我们加的".into()))])[0];
        ours.remove_records(t, &[r[2]]);
        // theirs (another device: its own ids): row 0's 备注 (another cell of the same row), row 1
        // changed, a row of their own
        let mut th = Doc::new(elsewhere(&anc));
        th.set_cells(
            t,
            vec![
                (r[0], n, Value::Text("他们改的备注".into())),
                (r[1], p, Value::Text("他们改的".into())),
            ],
        );
        let theirs_new = th.add_records(t, None, 1, &[(p, Value::Text("他们加的".into()))])[0];
        let (m, left) = three_way(&anc, &ours.base, &th.base, &ours.dirty);
        let tb = &m.tables[0];
        let cell = |id: RecId, f: FieldId| tb.record(id).map(|x| x.get(f).clone());
        assert_eq!(cell(r[0], p), Some(Value::Text("我们改的".into())));
        assert_eq!(cell(r[0], n), Some(Value::Text("他们改的备注".into())));
        assert_eq!(cell(r[1], p), Some(Value::Text("他们改的".into())));
        assert!(tb.record(r[2]).is_none());
        assert_eq!(cell(mine, p), Some(Value::Text("我们加的".into())));
        assert_eq!(cell(theirs_new, p), Some(Value::Text("他们加的".into())));
        assert!(tb.records.windows(2).all(|w| w[0].ord < w[1].ord));
        // what is left to write: our rows (now merged) and our removal; their row 1 untouched
        assert!(
            left.rows[&t].contains(&r[0])
                && left.rows[&t].contains(&mine)
                && !left.rows[&t].contains(&r[1])
        );
        assert!(left.removed[&t].contains(&r[2]));
    }

    #[test]
    fn a_row_removed_there_that_we_changed_stays() {
        let anc = base();
        let t = anc.tables[0].id;
        let p = anc.tables[0].fields[0].id;
        let r0 = anc.tables[0].records[0].id;
        let mut ours = Doc::new(anc.clone());
        ours.set_cells(t, vec![(r0, p, Value::Text("还要".into()))]);
        let mut th = Doc::new(elsewhere(&anc));
        th.remove_records(t, &[r0]);
        let (m, _) = three_way(&anc, &ours.base, &th.base, &ours.dirty);
        assert_eq!(
            m.tables[0].record(r0).map(|x| x.get(p).clone()),
            Some(Value::Text("还要".into()))
        );
    }
}

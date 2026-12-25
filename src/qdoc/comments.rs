// Ported from Quiet (s1dashu/quiet-md @36fbe1d, MIT © 2026 s1dashu):
// crates/core/src/comments.rs. Subset only: anchor bookkeeping the .xml round-trip and editor core need; quote/merge/sidecar dropped (threads themselves round-trip via docxml).
// See THIRD_PARTY.md and src/qdoc/mod.rs. Upstream sync is manual.

use std::collections::HashSet;
use std::ops::Range;

use crate::qdoc::model::{Block, BlockId, BlockKind, Document};

/// A 回应 as DocxXML and the CLI take it: one emoji (a grapheme, up to 16 bytes), no markup.
pub fn valid_reaction(e: &str) -> bool {
    !e.is_empty() && e.len() <= 16 && !e.contains(|c: char| c.is_ascii() || c.is_whitespace())
}

pub fn system_author() -> String {
    ["USER", "USERNAME", "LOGNAME"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .find(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "我".to_string())
}

/// Whether `id` is one `new_id` could have made (what a file says is checked
/// before it goes in an attribute or a mark).
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Unix ms as `2026-12-06T09:00:00.000Z`.
pub fn iso(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60,
        ms % 1000
    )
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// `iso` read back; also a bare number of ms. None for anything else.
pub fn parse_iso(s: &str) -> Option<u64> {
    let s = s.trim();
    if let Ok(n) = s.parse::<u64>() {
        return Some(n);
    }
    let b = s.as_bytes();
    if b.len() < 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let num = |r: Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, sec) = (
        num(0..4)?,
        num(5..7)?,
        num(8..10)?,
        num(11..13)?,
        num(14..16)?,
        num(17..19)?,
    );
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    let rest = &s[19..];
    let (frac, zone) = match rest.strip_prefix('.') {
        Some(r) => {
            let n = r.find(|c: char| !c.is_ascii_digit()).unwrap_or(r.len());
            (&r[..n], &r[n..])
        }
        None => ("", rest),
    };
    let ms = if frac.is_empty() {
        0
    } else {
        format!("{frac:0<3}")[..3].parse::<i64>().ok()?
    };
    let off = match zone {
        "Z" | "" => 0,
        z if z.len() == 6 && (z.starts_with('+') || z.starts_with('-')) => {
            let v = z[1..3].parse::<i64>().ok()? * 3600 + z[4..6].parse::<i64>().ok()? * 60;
            if z.starts_with('-') {
                -v
            } else {
                v
            }
        }
        _ => return None,
    };
    let t = crate::qbase::time::days_from_civil(y, mo as u32, d as u32) * 86_400
        + h * 3600
        + mi * 60
        + sec
        - off;
    u64::try_from(t * 1000 + ms).ok()
}

/// Blocks a comment anchors as a whole (`Block::comments`): those without
/// text a mark could go on. A code block's text takes no marks.
pub fn whole_block(kind: &BlockKind) -> bool {
    matches!(
        kind,
        BlockKind::Code { .. }
            | BlockKind::Image { .. }
            | BlockKind::File(_)
            | BlockKind::Board(_)
            | BlockKind::DataTable(_)
            | BlockKind::Table(_)
            | BlockKind::Divider
            | BlockKind::Html(_)
            | BlockKind::Countdown(_)
    )
}

/// After a block changed kind: anchors `ids` (what it had, as marks or on the
/// whole block) go where the new kind keeps them — its text's marks when it
/// takes them and has text, else the whole block.
pub fn refit(b: &mut Block, ids: &[String]) {
    if ids.is_empty() {
        return;
    }
    let n = b.text.len();
    if marks_text(&b.kind) && n > 0 {
        b.comments.clear();
        b.text.update_marks(0..n, |m| {
            ids.iter().for_each(|id| add_id(&mut m.comments, id))
        });
    } else {
        if b.text.runs.iter().any(|r| !r.marks.comments.is_empty()) {
            b.text.update_marks(0..n, |m| m.comments.clear())
        }
        ids.iter().for_each(|id| add_id(&mut b.comments, id));
    }
}

/// The ids anchored on `b` itself, as marks or on the whole block.
pub fn ids_on(b: &Block) -> Vec<String> {
    let mut v = b.comments.clone();
    for r in &b.text.runs {
        r.marks.comments.iter().for_each(|id| add_id(&mut v, id))
    }
    v
}

/// Blocks whose text takes comment marks.
pub fn marks_text(kind: &BlockKind) -> bool {
    kind.has_text() && !matches!(kind, BlockKind::Code { .. })
}

/// Puts `id` in a sorted id list.
pub fn add_id(ids: &mut Vec<String>, id: &str) {
    if let Err(i) = ids.binary_search_by(|x| x.as_str().cmp(id)) {
        ids.insert(i, id.to_string())
    }
}

/// Where a thread is anchored: a range of one block's text, or (`range` None)
/// the whole block.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub id: String,
    pub block: BlockId,
    pub range: Option<Range<usize>>,
}

/// Every anchor in the document, in document order (a thread over two blocks
/// has a span in each).
pub fn spans(doc: &Document) -> Vec<Span> {
    spans_of(&mut |f| doc.for_each_block(f))
}

/// `spans` of the blocks `each` visits.
pub fn spans_of(each: &mut dyn FnMut(&mut dyn FnMut(&Block))) -> Vec<Span> {
    let mut out = vec![];
    each(&mut |b| {
        for id in &b.comments {
            out.push(Span {
                id: id.clone(),
                block: b.id,
                range: None,
            })
        }
        let mut open: Vec<(String, Range<usize>)> = vec![];
        for (r, m) in b.text.spans() {
            // Close what this run doesn't continue, extend what it does.
            for (id, range) in std::mem::take(&mut open) {
                if m.comments.contains(&id) {
                    open.push((id, range.start..r.end))
                } else {
                    out.push(Span {
                        id,
                        block: b.id,
                        range: Some(range),
                    })
                }
            }
            for id in &m.comments {
                if !open.iter().any(|(o, _)| o == id) {
                    open.push((id.clone(), r.clone()))
                }
            }
        }
        out.extend(open.into_iter().map(|(id, range)| Span {
            id,
            block: b.id,
            range: Some(range),
        }));
    });
    out
}

/// Ids of the threads that have an anchor in the text.
pub fn anchored(doc: &Document) -> HashSet<String> {
    let mut out = HashSet::new();
    doc.for_each_block(|b| {
        out.extend(b.comments.iter().cloned());
        for r in &b.text.runs {
            out.extend(r.marks.comments.iter().cloned())
        }
    });
    out
}

/// What a whole-block anchor reads as: a code block's first line, an image's
/// caption or file name, else the kind.
pub fn block_label(b: &Block) -> String {
    let short = |s: &str| {
        s.lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(80)
            .collect::<String>()
    };
    match &b.kind {
        BlockKind::Code { .. } => short(&b.text.text),
        BlockKind::Image { caption, src, .. } => caption
            .clone()
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| file_name(src)),
        BlockKind::File(f) => f.name.clone(),
        BlockKind::Board(_) => "画板".into(),
        BlockKind::DataTable(_) => "数据表".into(),
        BlockKind::Table(_) => "表格".into(),
        BlockKind::Divider => "分割线".into(),
        BlockKind::Html(_) => "HTML".into(),
        BlockKind::Countdown(_) => "倒计时".into(),
        _ => short(&b.text.plain_text()),
    }
}

fn file_name(src: &str) -> String {
    src.rsplit(['/', '\\']).next().unwrap_or(src).to_string()
}

/// Takes the anchors of the threads `drop` says off the text.
pub fn strip(doc: &mut Document, drop: impl Fn(&str) -> bool) {
    doc.for_each_block_mut(|b| strip_block(b, &drop));
    // a block's marked words merged into the title (a selection from the title typed over) carry their ids
    if doc
        .title
        .runs
        .iter()
        .any(|r| r.marks.comments.iter().any(|id| drop(id)))
    {
        let n = doc.title.len();
        doc.title
            .update_marks(0..n, |m| m.comments.retain(|id| !drop(id)));
    }
}

/// `strip` for one block and what it holds.
pub fn strip_blocks(blocks: &mut [Block], drop: &dyn Fn(&str) -> bool) {
    for b in blocks {
        strip_block(b, drop);
        strip_blocks(&mut b.children, drop);
        if let BlockKind::Table(t) = &mut b.kind {
            t.rows
                .iter_mut()
                .flatten()
                .for_each(|c| strip_blocks(&mut c.blocks, drop));
        }
    }
}

fn strip_block(b: &mut Block, drop: &dyn Fn(&str) -> bool) {
    b.comments.retain(|id| !drop(id));
    if b.text
        .runs
        .iter()
        .any(|r| r.marks.comments.iter().any(|id| drop(id)))
    {
        let n = b.text.len();
        b.text
            .update_marks(0..n, |m| m.comments.retain(|id| !drop(id)));
    }
}

// Ported from Quiet (s1dashu/quiet-md @36fbe1d, MIT © 2026 s1dashu):
// crates/core/src/editor/core.rs. Adapted for ObNote (namespace crate::qdoc,
// edition 2021, stubbed neighbours; see THIRD_PARTY.md and
// src/qdoc/mod.rs). Upstream sync is manual.
//! GUI-independent editing operations on a [`Document`].
//!
//! Positions are `(block id, utf-8 byte offset)`. The title is addressed with
//! the reserved id [`TITLE`]. Every mutation goes through [`Core`], which keeps
//! the selection valid and records undo snapshots.

use super::json::{self, JsonFormat, JsonFormatError};
use crate::qdoc::model::*;
use std::cell::{Cell, RefCell};
// ObNote: std hash maps instead of rustc_hash (no new dependency;
// iteration order is never observed). HashMap::new() still works.
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::time::Duration;
use std::time::Instant; // ObNote: std, not web_time (no wasm target)
use unicode_segmentation::UnicodeSegmentation;

#[path = "multi.rs"]
mod multi;

pub const TITLE: BlockId = BlockId(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pos {
    pub block: BlockId,
    pub offset: usize,
}

impl Pos {
    pub fn new(block: BlockId, offset: usize) -> Self {
        Pos { block, offset }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: Pos,
    pub head: Pos,
}

impl Selection {
    pub fn caret(p: Pos) -> Self {
        Selection { anchor: p, head: p }
    }
    pub fn is_collapsed(&self) -> bool {
        self.anchor == self.head
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Seg {
    Child(usize),
    Cell(usize, usize, usize),
}

pub type Path = Vec<Seg>;

/// 格式刷's format (`Core::pick_format`).
#[derive(Clone, Debug, PartialEq)]
pub struct Brush {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub text_color: Option<ColorName>,
    pub bg_color: Option<ColorName>,
    /// The block's kind, when the whole of a paragraph, heading or list item was taken.
    pub kind: Option<BlockKind>,
}

/// The kinds 格式刷 carries from block to block: a paragraph, a heading, a list item.
fn paints_kind(k: &BlockKind) -> bool {
    matches!(
        k,
        BlockKind::Text
            | BlockKind::Heading { .. }
            | BlockKind::Bullet
            | BlockKind::Ordered { .. }
            | BlockKind::Todo { .. }
    )
}

/// A selectable stop in document order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Unit {
    pub id: BlockId,
    /// Text-bearing (caret can move inside) vs. atomic (divider, image, ...).
    pub text: bool,
    /// Table this unit lives in, if any (selection never crosses this boundary).
    pub scope: Option<BlockId>,
}

// ------------------------------------------------------------------ tree access

pub fn find_path(blocks: &[Block], id: BlockId) -> Option<Path> {
    for (i, b) in blocks.iter().enumerate() {
        if b.id == id {
            return Some(vec![Seg::Child(i)]);
        }
        if let Some(mut p) = find_path(&b.children, id) {
            p.insert(0, Seg::Child(i));
            // Child paths are relative to `b`; re-root below.
            return Some(p);
        }
        if let BlockKind::Table(t) = &b.kind {
            for (r, row) in t.rows.iter().enumerate() {
                for (c, cell) in row.iter().enumerate() {
                    if let Some(mut p) = find_path(&cell.blocks, id) {
                        let first = match p[0] {
                            Seg::Child(k) => Seg::Cell(r, c, k),
                            s => s,
                        };
                        p[0] = first;
                        p.insert(0, Seg::Child(i));
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

/// Paths of every block (table cells included), for bulk lookups that would
/// otherwise call `find_path` once per block.
pub fn path_index(blocks: &[Block]) -> HashMap<BlockId, Path> {
    fn walk(
        blocks: &[Block],
        base: &[Seg],
        seg: &dyn Fn(usize) -> Seg,
        out: &mut HashMap<BlockId, Path>,
    ) {
        for (i, b) in blocks.iter().enumerate() {
            let mut p = base.to_vec();
            p.push(seg(i));
            walk(&b.children, &p, &Seg::Child, out);
            if let BlockKind::Table(t) = &b.kind {
                for (r, row) in t.rows.iter().enumerate() {
                    for (c, cell) in row.iter().enumerate() {
                        walk(&cell.blocks, &p, &move |k| Seg::Cell(r, c, k), out);
                    }
                }
            }
            out.entry(b.id).or_insert(p);
        }
    }
    let mut out = HashMap::new();
    walk(blocks, &[], &Seg::Child, &mut out);
    out
}

/// `Core::path`'s memo: each block's step from its parent, a path built only when asked for (an
/// index of a million characters' blocks with a path each took ~3 ms to build, after every Enter),
/// and the block the step is to.
#[derive(Clone, Default)]
struct Places {
    at: HashMap<BlockId, u32>,
    steps: Vec<(u32, Seg, BlockId)>,
}

impl Places {
    fn walk(&mut self, blocks: &[Block], up: u32, seg: &dyn Fn(usize) -> Seg, fresh: bool) {
        for (i, b) in blocks.iter().enumerate() {
            self.steps.push((up, seg(i), b.id));
            let me = self.steps.len() as u32;
            self.walk(&b.children, me, &Seg::Child, fresh);
            if let BlockKind::Table(t) = &b.kind {
                for (r, row) in t.rows.iter().enumerate() {
                    for (c, cell) in row.iter().enumerate() {
                        self.walk(&cell.blocks, me, &move |k| Seg::Cell(r, c, k), fresh)
                    }
                }
            }
            if fresh {
                self.at.insert(b.id, me - 1);
            } else {
                self.at.entry(b.id).or_insert(me - 1);
            }
        }
    }

    fn fill(&mut self, blocks: &[Block]) {
        self.at.clear();
        self.steps.clear();
        self.walk(blocks, 0, &Seg::Child, false);
    }

    /// After an edit of the top-level blocks `range` (as they are now), the blocks in them indexed
    /// again, the others staying (those after found where they moved to, `find`): the block an
    /// Enter made looked up without searching the page or indexing it all again.
    fn refresh(&mut self, blocks: &[Block], range: std::ops::Range<usize>) {
        if self.at.is_empty() {
            return;
        }
        // the steps no longer used piling up: indexed again when next needed
        if self.steps.len() > 2 * self.at.len() + 4096 {
            self.at.clear();
            self.steps.clear();
            return;
        }
        let k = range.start;
        self.walk(&blocks[range], 0, &move |i| Seg::Child(k + i), true);
    }

    /// `id`'s path in `blocks`, also when the top-level block holding it has moved a little since
    /// the index was made (blocks added or removed before it: an Enter above).
    fn find(&self, blocks: &[Block], id: BlockId) -> Option<Path> {
        let (mut p, top) = self.get(id)?;
        if block_at(blocks, &p).is_some_and(|b| b.id == id) {
            return Some(p);
        }
        let Some(Seg::Child(i)) = p.first().copied() else {
            return None;
        };
        let j = (1..=64)
            .flat_map(|d| [i.checked_sub(d), Some(i + d)])
            .flatten()
            .find(|j| blocks.get(*j).is_some_and(|b| b.id == top))?;
        p[0] = Seg::Child(j);
        block_at(blocks, &p)
            .is_some_and(|b| b.id == id)
            .then_some(p)
    }

    /// The path as indexed, and the top-level block it starts from.
    fn get(&self, id: BlockId) -> Option<(Path, BlockId)> {
        let mut i = *self.at.get(&id)? as usize;
        let mut p = vec![];
        loop {
            let (up, s, b) = self.steps[i];
            p.push(s);
            if up == 0 {
                p.reverse();
                return Some((p, b));
            }
            i = up as usize - 1;
        }
    }
}

/// Whether a block is one of `ids` or nested inside one of them.
fn inside_of(paths: HashMap<BlockId, Path>, ids: &[BlockId]) -> impl Fn(BlockId) -> bool + use<> {
    let set: HashSet<Path> = ids.iter().filter_map(|id| paths.get(id)).cloned().collect();
    move |id| {
        paths
            .get(&id)
            .is_some_and(|p| (1..=p.len()).any(|n| set.contains(&p[..n])))
    }
}

/// Every block by id (table cells included).
pub fn block_index(doc: &Document) -> HashMap<BlockId, &Block> {
    fn walk<'a>(blocks: &'a [Block], out: &mut HashMap<BlockId, &'a Block>) {
        for b in blocks {
            out.entry(b.id).or_insert(b);
            walk(&b.children, out);
            if let BlockKind::Table(t) = &b.kind {
                t.rows.iter().flatten().for_each(|c| walk(&c.blocks, out));
            }
        }
    }
    let mut out = HashMap::new();
    walk(&doc.blocks, &mut out);
    out
}

/// Position of every unit in document order.
pub fn unit_positions(units: &[Unit]) -> HashMap<BlockId, usize> {
    units.iter().enumerate().map(|(i, u)| (u.id, i)).collect()
}

// A path is interpreted as: first seg indexes the root list; each following
// seg indexes into the previous block's children (Child) or table cell (Cell).

pub fn block_at<'a>(blocks: &'a [Block], path: &[Seg]) -> Option<&'a Block> {
    let Seg::Child(i) = path[0] else { return None };
    let mut b = blocks.get(i)?;
    for seg in &path[1..] {
        b = match *seg {
            Seg::Child(k) => b.children.get(k)?,
            Seg::Cell(r, c, k) => match &b.kind {
                BlockKind::Table(t) => t.rows.get(r)?.get(c)?.blocks.get(k)?,
                _ => return None,
            },
        };
    }
    Some(b)
}

pub fn block_at_mut<'a>(blocks: &'a mut [Block], path: &[Seg]) -> Option<&'a mut Block> {
    let Seg::Child(i) = path[0] else { return None };
    let mut b = blocks.get_mut(i)?;
    for seg in &path[1..] {
        b = match *seg {
            Seg::Child(k) => b.children.get_mut(k)?,
            Seg::Cell(r, c, k) => match &mut b.kind {
                BlockKind::Table(t) => t.rows.get_mut(r)?.get_mut(c)?.blocks.get_mut(k)?,
                _ => return None,
            },
        };
    }
    Some(b)
}

/// The list containing the block at `path`, and its index in that list.
pub fn siblings_at<'a>(blocks: &'a [Block], path: &[Seg]) -> Option<(&'a [Block], usize)> {
    let (last, outer) = path.split_last()?;
    if outer.is_empty() {
        let Seg::Child(i) = *last else { return None };
        return Some((blocks, i));
    }
    let parent = block_at(blocks, outer)?;
    match (*last, &parent.kind) {
        (Seg::Child(k), _) => Some((&parent.children, k)),
        (Seg::Cell(r, c, k), BlockKind::Table(t)) => Some((&t.rows.get(r)?.get(c)?.blocks, k)),
        _ => None,
    }
}

/// `siblings_at` for writing.
/// Where two steps from the same parent lead in the list they share, if they do.
fn same_list(a: Seg, b: Seg) -> Option<(usize, usize)> {
    match (a, b) {
        (Seg::Child(i), Seg::Child(j)) => Some((i, j)),
        (Seg::Cell(r, c, i), Seg::Cell(r2, c2, j)) if (r, c) == (r2, c2) => Some((i, j)),
        _ => None,
    }
}

pub fn container_mut<'a>(
    blocks: &'a mut Vec<Block>,
    path: &[Seg],
) -> Option<(&'a mut Vec<Block>, usize)> {
    if path.len() == 1 {
        let Seg::Child(i) = path[0] else { return None };
        return Some((blocks, i));
    }
    let parent = block_at_mut(blocks, &path[..path.len() - 1])?;
    match *path.last().unwrap() {
        Seg::Child(k) => Some((&mut parent.children, k)),
        Seg::Cell(r, c, k) => match &mut parent.kind {
            BlockKind::Table(t) => Some((&mut t.rows.get_mut(r)?.get_mut(c)?.blocks, k)),
            _ => None,
        },
    }
}

pub fn parent_path(path: &[Seg]) -> Option<&[Seg]> {
    if path.len() > 1 {
        Some(&path[..path.len() - 1])
    } else {
        None
    }
}

/// Maximum nesting of text blocks below one container.
pub const MAX_NEST_DEPTH: usize = 16;

/// Nesting depth of the block at `path` counted from its nearest container
/// (document root or table cell).
fn nest_depth(path: &[Seg]) -> usize {
    path.iter()
        .rev()
        .take_while(|s| matches!(s, Seg::Child(_)))
        .count()
}

fn seg_index(s: Seg) -> usize {
    match s {
        Seg::Child(i) | Seg::Cell(_, _, i) => i,
    }
}

fn with_index(s: Seg, i: usize) -> Seg {
    match s {
        Seg::Child(_) => Seg::Child(i),
        Seg::Cell(r, c, _) => Seg::Cell(r, c, i),
    }
}

pub fn units(doc: &Document) -> Vec<Unit> {
    let mut out = vec![Unit {
        id: TITLE,
        text: true,
        scope: None,
    }];
    units_walk(&doc.blocks, None, &mut out, None);
    out
}

/// Whether the top-level blocks after `before` are hidden under a folded heading, and up to which
/// level: the headings before, back to one of the first level.
fn folded_over(before: &[Block]) -> Option<u8> {
    let (mut hide, mut stop) = (None, u8::MAX);
    for b in before.iter().rev() {
        if let BlockKind::Heading { level, .. } = b.kind {
            if level < stop {
                if b.folded {
                    hide = Some(level)
                }
                stop = level;
                if stop <= 1 {
                    break;
                }
            }
        }
    }
    hide
}

/// `units` of `blocks`, `hide`: hidden under a folded heading of that level to start with.
fn units_walk(blocks: &[Block], scope: Option<BlockId>, out: &mut Vec<Unit>, hide: Option<u8>) {
    fn walk(blocks: &[Block], scope: Option<BlockId>, out: &mut Vec<Unit>, hide: Option<u8>) {
        let mut hide_below: Option<u8> = hide;
        for b in blocks {
            // Folded headings hide following siblings until a heading of the
            // same or higher level.
            if let Some(level) = hide_below {
                match b.kind {
                    BlockKind::Heading { level: l, .. } if l <= level => hide_below = None,
                    _ => continue,
                }
            }
            if b.kind.has_text() {
                out.push(Unit {
                    id: b.id,
                    text: true,
                    scope,
                });
                if let BlockKind::Heading { level, .. } = b.kind {
                    if b.folded {
                        hide_below = Some(level);
                    }
                }
                if !b.folded {
                    walk(&b.children, scope, out, None);
                }
            } else if b.kind.is_container() {
                walk(&b.children, scope, out, None);
            } else if let BlockKind::Table(t) = &b.kind {
                for row in &t.rows {
                    for cell in row {
                        walk(&cell.blocks, Some(b.id), out, None);
                    }
                }
            } else {
                out.push(Unit {
                    id: b.id,
                    text: false,
                    scope,
                });
            }
        }
    }
    walk(blocks, scope, out, hide)
}

pub fn prev_grapheme(s: &str, offset: usize) -> usize {
    s[..offset]
        .grapheme_indices(true)
        .next_back()
        .map(|(i, _)| i)
        .unwrap_or(0)
}

pub fn next_grapheme(s: &str, offset: usize) -> usize {
    s[offset..]
        .graphemes(true)
        .next()
        .map(|g| offset + g.len())
        .unwrap_or(s.len())
}

pub fn prev_word(s: &str, offset: usize) -> usize {
    let mut last = 0;
    for (i, w) in s.split_word_bound_indices() {
        if i >= offset {
            break;
        }
        if !w.trim().is_empty() {
            last = i;
        }
    }
    last
}

pub fn next_word(s: &str, offset: usize) -> usize {
    for (i, w) in s.split_word_bound_indices() {
        let end = i + w.len();
        if end > offset && !w.trim().is_empty() {
            return end;
        }
    }
    s.len()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DropPlace {
    Before,
    After,
    FirstChild,
}

/// Where the outline drops a heading's section: before or after another's, or inside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionPlace {
    Before,
    After,
    Inside,
}

pub fn word_at(s: &str, offset: usize) -> Range<usize> {
    let Some(r) = s
        .split_word_bound_indices()
        .find(|(i, w)| offset >= *i && offset < i + w.len())
        .map(|(i, w)| i..i + w.len())
    else {
        return offset..offset;
    };
    // ObNote: upstream refines a CJK run with ICU's dictionary segmenter
    // (icu_segmenter + baked dictionaries, ~1 MB). Not ported: a CJK
    // ideograph is its own UAX #29 word here, so double-click selects one
    // character instead of the word. Revisit with the UI slice.
    r
}

// ------------------------------------------------------------------ core

#[derive(Clone)]
struct Snapshot {
    doc: Kept,
    sel: Selection,
    /// Rough heap size of what `doc` doesn't share with the step before it, for the undo budget.
    bytes: usize,
    /// The `generation` the document was `doc` at, when known: `copy` starts from it.
    generation: Option<u64>,
}

/// A step of the history to change in place: no longer the document as it was at its generation.
fn unshared(s: &mut std::sync::Arc<Snapshot>) -> &mut Snapshot {
    let s = std::sync::Arc::make_mut(s);
    s.generation = None;
    s
}

/// `Core::copy`: what a copy of the document starts from, and the text typed in since.
pub struct DocCopy {
    base: CopyBase,
    texts: Vec<(Option<Path>, BlockId, RichText)>,
}

enum CopyBase {
    Own(Document),
    Shared(std::sync::Arc<Snapshot>),
}

impl DocCopy {
    /// The document as it was when `Core::copy` was called. None if what it started from is not
    /// as `copy` found it (never so: then the document is saved from itself).
    pub fn make(self) -> Option<Document> {
        let mut doc = match self.base {
            CopyBase::Own(d) => d,
            CopyBase::Shared(s) => s.doc.to_doc(),
        };
        for (p, id, text) in self.texts {
            match p {
                None => doc.title = text,
                Some(p) => {
                    let b = block_at_mut(&mut doc.blocks, &p).filter(|b| b.id == id)?;
                    b.text = text;
                }
            }
        }
        Some(doc)
    }
}

/// `Core::start_copy`: the document as of `generation`, its top-level blocks copied up to `next`.
pub struct SlowCopy {
    generation: u64,
    next: usize,
    doc: Document,
}

impl SlowCopy {
    /// What was copied so far, to be freed where the caller says.
    pub fn into_doc(self) -> Document {
        self.doc
    }
}

/// What `Core::copy_some` came to.
pub enum Copying {
    Done(DocCopy),
    More(SlowCopy),
    Changed(Document),
}

/// The undo history keeps at most this many steps …
const UNDO_STEPS: usize = 500;
/// … and roughly this much memory (what each step doesn't share with the one before it), but
/// never fewer than `UNDO_MIN_STEPS` steps however long the document.
const UNDO_BYTES: usize = 256 << 20;
const UNDO_MIN_STEPS: usize = 20;

/// Rough heap size of a top-level block and what it holds.
fn block_bytes(b: &Block) -> usize {
    let mut n = 0;
    each_block(std::slice::from_ref(b), &mut |b| {
        n += std::mem::size_of::<Block>()
            + b.text.text.len()
            + b.text.runs.len() * std::mem::size_of::<crate::qdoc::model::Run>();
        if let BlockKind::Raw { xml, .. } = &b.kind {
            n += xml.len();
        }
        // A board is shared between snapshots until it changes; counted once
        // per snapshot all the same (a rough budget).
        if let BlockKind::Board(bd) = &b.kind {
            n += bd.scene_len(); // ObNote: verbatim-scene board stub
        }
    });
    n
}

/// A document without its blocks.
fn head_of(d: &Document) -> Document {
    Document {
        title: d.title.clone(),
        icon: d.icon.clone(),
        cover: d.cover.clone(),
        props: d.props.clone(),
        comments: d.comments.clone(),
        blocks: vec![],
    }
}

/// A document as a step of the history keeps it: its top-level blocks shared with the steps around
/// it that have them as they are, so recording a step of a long document copies only the blocks
/// changed since the step before (Enter in a million characters copied them all, 13–30 ms).
#[derive(Clone, Default)]
struct Kept {
    extra: Vec<Selection>,
    head: Document,
    blocks: Vec<std::sync::Arc<Block>>,
}

/// Where `was` has `now`'s top-level blocks as they are: the first `a` of each and the last from
/// `n` of `now` and from `w` of `was` (an edit is mostly in one place), and between those, for each
/// of `now`'s, the one of `was` with its id if it is as it was (a move).
struct Same {
    a: usize,
    n: usize,
    w: usize,
    mid: Vec<Option<usize>>,
}

/// `only` (`Core::hinted`): the blocks of `was` that may differ from those of `now` with their ids,
/// and how many of `was` come before the first of them and after the last, which are as they were
/// (not looked at: reading each of a million characters' 14,000 blocks took a frame ~2 ms, their
/// memory cold).
fn same_blocks(
    now: &[Block],
    was: &[std::sync::Arc<Block>],
    only: Option<(&[BlockId], usize, usize)>,
) -> Same {
    let same = |i: usize, j: usize| {
        now[i].id == was[j].id
            && (only.is_some_and(|o| !o.0.contains(&was[j].id)) || now[i] == *was[j])
    };
    let (mut a, mut n, mut w) = (0, now.len(), was.len());
    // the blocks either side where they are said to be: those next to the edit in their places
    if let Some((_, before, after)) = only {
        if before + after <= w
            && before + after <= n
            && (before == 0 || now[before - 1].id == was[before - 1].id)
            && (after == 0 || now[n - after].id == was[w - after].id)
        {
            (a, n, w) = (before, n - after, w - after);
        }
    }
    while a < n && a < w && same(a, a) {
        a += 1
    }
    while n > a && w > a && same(n - 1, w - 1) {
        n -= 1;
        w -= 1
    }
    let mut mid = vec![None; n - a];
    if n > a && w > a {
        let ids: HashMap<BlockId, usize> = (a..w).map(|j| (was[j].id, j)).collect();
        for (i, o) in (a..n).zip(mid.iter_mut()) {
            if let Some(&j) = ids.get(&now[i].id) {
                if only.is_some_and(|o| !o.0.contains(&now[i].id)) || now[i] == *was[j] {
                    *o = Some(j)
                }
            }
        }
    }
    Same { a, n, w, mid }
}

impl Kept {
    /// `doc` kept, sharing with `like` the top-level blocks it has as they are; with the bytes copied.
    fn of(doc: &Document, like: Option<&Kept>, same: Option<&Same>) -> (Kept, usize) {
        let mut bytes = doc.title.text.len() + doc.blocks.len() * std::mem::size_of::<usize>();
        let mut copy = |b: &Block| {
            bytes += block_bytes(b);
            std::sync::Arc::new(b.clone())
        };
        let blocks = match like {
            None => doc.blocks.iter().map(copy).collect(),
            Some(k) => {
                let found;
                let Same { a, n, w, mid } = match same {
                    Some(s) => s,
                    None => {
                        found = same_blocks(&doc.blocks, &k.blocks, None);
                        &found
                    }
                };
                let mut out = Vec::with_capacity(doc.blocks.len());
                out.extend_from_slice(&k.blocks[..*a]);
                out.extend(
                    doc.blocks[*a..*n]
                        .iter()
                        .zip(mid)
                        .map(|(b, j)| j.map_or_else(|| copy(b), |j| k.blocks[j].clone())),
                );
                out.extend_from_slice(&k.blocks[*w..]);
                out
            }
        };
        (
            Kept {
                extra: Vec::new(),
                head: head_of(doc),
                blocks,
            },
            bytes,
        )
    }

    /// A copy of the document kept.
    fn to_doc(&self) -> Document {
        Document {
            blocks: self.blocks.iter().map(|b| (**b).clone()).collect(),
            ..head_of(&self.head)
        }
    }

    /// Undo and redo: `now` traded for the document kept here, its blocks `now` has as they are
    /// staying rather than copied; and `now` kept, sharing those with this step, with the bytes it
    /// adds. The icon, the threads and folding stay as `now` has them: they aren't undone.
    fn trade(&self, mut now: Document) -> (Document, Kept, usize) {
        let Same { a, n, w, mid } = same_blocks(&now.blocks, &self.blocks, None);
        let middle: Vec<Block> = now.blocks.drain(a..n).collect();
        // A block's id is in one top-level block of each document: those copied over take their
        // folding from the ones not staying.
        let mut folded = HashMap::new();
        for (b, j) in middle.iter().zip(&mid) {
            if j.is_none() {
                each_block(std::slice::from_ref(b), &mut |b| {
                    folded.insert(b.id, b.folded);
                })
            }
        }
        let mut bytes =
            now.title.text.len() + (now.blocks.len() + middle.len()) * std::mem::size_of::<usize>();
        let mut staying: Vec<Option<Block>> = vec![None; w - a];
        let mut kept = Vec::with_capacity(now.blocks.len() + middle.len());
        kept.extend_from_slice(&self.blocks[..a]);
        for (b, j) in middle.into_iter().zip(mid) {
            kept.push(match j {
                Some(j) => {
                    staying[j - a] = Some(b);
                    self.blocks[j].clone()
                }
                None => {
                    bytes += block_bytes(&b);
                    std::sync::Arc::new(b)
                }
            });
        }
        kept.extend_from_slice(&self.blocks[w..]);
        let back = self.blocks[a..w].iter().zip(staying).map(|(k, b)| {
            b.unwrap_or_else(|| {
                let mut b = (**k).clone();
                each_block_mut(std::slice::from_mut(&mut b), &mut |b| {
                    if let Some(f) = folded.get(&b.id) {
                        b.folded = *f
                    }
                });
                b
            })
        });
        now.blocks.splice(a..a, back);
        let h = &self.head;
        let doc = Document {
            title: h.title.clone(),
            icon: now.icon.clone(),
            cover: h.cover.clone(),
            props: h.props.clone(),
            comments: now.comments.clone(),
            blocks: std::mem::take(&mut now.blocks),
        };
        (
            doc,
            Kept {
                extra: Vec::new(),
                head: now,
                blocks: kept,
            },
            bytes,
        )
    }

    /// Every block, as `Document::for_each_block`.
    fn each(&self, f: &mut dyn FnMut(&Block)) {
        for b in &self.blocks {
            each_block(std::slice::from_ref(&**b), f)
        }
    }
}

/// `f` on the top-level blocks of `steps` that `touches` says it changes (outside the history: a
/// relinked picture, a thread's anchors), each once however many steps share it (`done`, by
/// the block shared: what it was, what it is now). Whether any changed.
type Done = HashMap<usize, (std::sync::Arc<Block>, Option<std::sync::Arc<Block>>)>;
fn edit_steps<'a>(
    steps: impl Iterator<Item = &'a mut std::sync::Arc<Snapshot>>,
    done: &mut Done,
    touches: &dyn Fn(&Block) -> bool,
    f: &mut dyn FnMut(&mut Block),
) -> bool {
    let mut hit = false;
    for s in steps {
        let new: Vec<(usize, std::sync::Arc<Block>)> = s
            .doc
            .blocks
            .iter()
            .enumerate()
            .filter_map(|(i, b)| {
                let (_, n) = done
                    .entry(std::sync::Arc::as_ptr(b) as usize)
                    .or_insert_with(|| {
                        (
                            b.clone(),
                            touches(b).then(|| {
                                let mut n = (**b).clone();
                                f(&mut n);
                                std::sync::Arc::new(n)
                            }),
                        )
                    });
                n.clone().map(|n| (i, n))
            })
            .collect();
        if new.is_empty() {
            continue;
        }
        hit = true;
        let k = &mut unshared(s).doc;
        for (i, n) in new {
            k.blocks[i] = n
        }
    }
    hit
}

/// A plain paragraph's first-line indent: two full-width spaces kept as body
/// text, so Markdown, reading mode and export all show the same thing.
pub const PARA_INDENT: &str = "\u{3000}\u{3000}";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    Typing,
    MultiTyping,
    Delete,
    /// Typing in an equation's editor.
    Equation,
    Other,
}

/// Puts thread `id`'s anchor on `anchors` (block, range, the words there when
/// it was made) in `doc`: an undo step's version of a block whose words moved
/// gets the nearest place they are now, one without them gets nothing.
/// A deleted thread kept for 撤销 (`Core::comment_snapshot`).
#[derive(Clone, Debug)]
pub struct RemovedComment {
    pub thread: crate::qdoc::model::Thread,
    at: usize,
    anchors: Vec<(BlockId, Option<Range<usize>>, String)>,
    /// Each undo then redo step's anchors, for a history still `depth` deep.
    history: Vec<Vec<(BlockId, Option<Range<usize>>, String)>>,
    depth: (usize, usize),
}

/// Where thread `id` is anchored in `doc`, as `mark_comment` takes it.
fn comment_anchors(
    each: &mut dyn FnMut(&mut dyn FnMut(&Block)),
    id: &str,
) -> Vec<(BlockId, Option<Range<usize>>, String)> {
    let spans: Vec<_> = crate::qdoc::comments::spans_of(each)
        .into_iter()
        .filter(|s| s.id == id)
        .collect();
    let want: HashSet<BlockId> = spans.iter().map(|s| s.block).collect();
    let mut words: HashMap<BlockId, String> = HashMap::new();
    if !want.is_empty() {
        each(&mut |b| {
            if want.contains(&b.id) {
                words.insert(b.id, b.text.text.clone());
            }
        })
    }
    spans
        .into_iter()
        .map(|s| {
            let w = s
                .range
                .as_ref()
                .and_then(|r| words.get(&s.block).and_then(|t| t.get(r.clone())))
                .unwrap_or_default()
                .to_string();
            (s.block, s.range, w)
        })
        .collect()
}

fn mark_comment(
    blocks: &mut [Block],
    id: &str,
    anchors: &[(BlockId, Option<Range<usize>>, String)],
) {
    each_block_mut(blocks, &mut |b| {
        for (bid, r, words) in anchors {
            if *bid != b.id {
                continue;
            }
            match r {
                None => {
                    if crate::qdoc::comments::whole_block(&b.kind) {
                        crate::qdoc::comments::add_id(&mut b.comments, id)
                    }
                }
                Some(r) => {
                    if !crate::qdoc::comments::marks_text(&b.kind) || words.is_empty() {
                        continue;
                    }
                    let at = if b.text.text.get(r.clone()) == Some(words.as_str()) {
                        Some(r.start)
                    } else {
                        b.text
                            .text
                            .match_indices(words.as_str())
                            .map(|(i, _)| i)
                            .min_by_key(|i| i.abs_diff(r.start))
                    };
                    if let Some(at) = at {
                        b.text.update_marks(at..at + words.len(), |m| {
                            crate::qdoc::comments::add_id(&mut m.comments, id)
                        })
                    }
                }
            }
        }
    });
}

/// Whether `b` or a block in it is one of `ids`.
fn holds(b: &Block, ids: &[BlockId]) -> bool {
    let mut n = false;
    each_block(std::slice::from_ref(b), &mut |b| n |= ids.contains(&b.id));
    n
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockSel {
    pub anchor: BlockId,
    pub head: BlockId,
}

#[derive(Clone, Debug, PartialEq)]
enum Stop {
    Cell(BlockId, usize, usize),
    Block(BlockId),
    Root,
}

/// Whether the block at `outer` is the one at `inner` or one of its ancestors.
fn covers(outer: &[Seg], inner: &[Seg]) -> bool {
    outer.len() <= inner.len() && inner.starts_with(outer)
}

#[derive(Clone)]
pub struct Core {
    pub doc: Document,
    pub sel: Selection,
    pub extra: Vec<Selection>,
    /// Set while whole blocks are selected (Esc, handle click, ⌘A, ⇧↑ at a block edge).
    pub block_sel: Option<BlockSel>,
    /// Set while table cells are selected (a cell drag, a row / column bar
    /// click). The caret stays collapsed in the anchor cell meanwhile.
    pub cell_sel: Option<super::table_ops::CellSel>,
    /// Marks to apply to the next typed text (set by ⌘B etc. on a caret).
    pub pending_marks: Option<Marks>,
    undo: std::collections::VecDeque<std::sync::Arc<Snapshot>>,
    redo: Vec<std::sync::Arc<Snapshot>>,
    last_edit: Option<(EditKind, Instant, BlockId)>,
    pub dirty: bool,
    /// Bumped by every change to the document, including folding.
    pub generation: u64,
    /// `find_path` memo. Entries are checked against the tree on use, so
    /// edits never need to invalidate it; a stale entry triggers a rebuild.
    paths: RefCell<Places>,
    /// Memo hits since the last rebuild.
    path_hits: Cell<u32>,
    /// [`Core::reminders`] as of a `generation`.
    reminders: RefCell<Option<(u64, Vec<InlineReminder>)>>,
    /// Misses since the last rebuild, and how many it takes to rebuild.
    path_misses: Cell<(u32, u32)>,
    /// A message for the view to toast (e.g. 当前位置不支持粘贴表格).
    pub notice: Option<&'static str>,
    /// Backspace at the start of the body merges the first paragraph into the
    /// title and moves the caret there (设置 › 退格键回到标题).
    pub backspace_to_title: bool,
    /// A Markdown file: shortcuts for what only DocxXML keeps (heading
    /// auto-numbering) leave the typed text as it is.
    pub markdown: bool,
    /// 设置 › 编辑's typing options the view keeps here (`Typing`).
    pub typing: Typing,
    /// Where the caret last typed between a `$` / `$$` pair (#69): the pair
    /// becomes an equation once the caret leaves it (`equation_on_leave`).
    typed_in_equation: Option<Pos>,
    /// An open edit group (`begin_group`): its edits are one undo step.
    group: EditGroup,
    /// The blocks whose text alone changed since some generation (`text_edits_since`).
    text_edits: TextEdits,
    diff: DiffMemo,
    /// `hinted`: the edit at a generation (the history's newest step) and the one it made, and the only
    /// top-level blocks there it may have changed (others it may have added, removed or moved).
    /// With how many top-level blocks came before the first of those and after the last.
    hint: Option<(u64, u64, Vec<BlockId>, usize, usize)>,
    /// In a `hinted` edit, the top-level blocks it named (`normalize` looks only around them).
    /// With where the first of them was and how many top-level blocks there were (`path` looks for
    /// the blocks the edit makes around them).
    scope: Option<(Vec<BlockId>, usize, usize)>,
}

/// Typing's trail: from generation `.0` to `.1`, nothing changed but the text of these blocks
/// (the title as `TITLE`) — none added, removed, moved, refolded or turned into another kind. Any
/// other change moves the generation past `.1` without extending it, which ends the trail; a
/// copy of the `Core` starts without one (its generations are its own from then on).
#[derive(Default)]
struct TextEdits(Option<(u64, u64, Vec<BlockId>)>);

impl Clone for TextEdits {
    fn clone(&self) -> Self {
        TextEdits(None)
    }
}

/// What changed in the document since a generation (`Core::changes_since`): `ids`, the blocks added or
/// changed, at any level (with all they hold; a block whose children changed among them; the title as
/// `TITLE`), and `gone`, the blocks removed — nothing else. Only the text of `ids` unless `shape`; the
/// other blocks in the order they were but `moved`, blocks as they were that may have changed places
/// (with all they hold); `headings` when `shape` and a heading is among `ids` or `gone`, as it is now or
/// was, or the headings are in another order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Changes {
    pub ids: Vec<BlockId>,
    pub gone: Vec<BlockId>,
    pub shape: bool,
    pub moved: Vec<BlockId>,
    pub headings: bool,
}

/// `Core::diff` as of a generation and the history step it compared with (a copy of the Core keeps none).
#[derive(Default)]
struct DiffMemo(RefCell<Option<((u64, usize), Option<std::sync::Arc<(Same, Changes)>>)>>);

impl Clone for DiffMemo {
    fn clone(&self) -> Self {
        DiffMemo::default()
    }
}

/// 设置 › 编辑: how typing behaves, set by the view from the preferences.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Typing {
    /// Markdown typed turns into blocks and marks (`# `, `- `, `> `, ```` ``` ````, `**x**`…).
    pub md_shortcuts: bool,
    /// An opening bracket or quote typed brings its closing one (`pair_typed`).
    pub auto_pair: bool,
    /// Straight quotes typed become curly ones, `--` a dash, `...` an ellipsis (`smart_typed`).
    pub smart_punct: bool,
    /// `=` typed after a sum brings its answer (`calc_typed`).
    pub calc: bool,
    /// What Tab puts in a code block: 2 or 4 spaces, or 0 for a tab.
    pub code_indent: u8,
}

impl Default for Typing {
    fn default() -> Self {
        Typing {
            md_shortcuts: true,
            auto_pair: false,
            smart_punct: false,
            calc: false,
            code_indent: 4,
        }
    }
}

impl Typing {
    /// One level of indent in a code block.
    pub fn indent(&self) -> &'static str {
        match self.code_indent {
            0 => "\t",
            2 => "  ",
            _ => "    ",
        }
    }
}

/// Brackets and quotes `pair_typed` closes: the opening one, its closing one.
const PAIRS: [(char, char); 13] = [
    ('(', ')'),
    ('[', ']'),
    ('{', '}'),
    ('"', '"'),
    ('\'', '\''),
    ('`', '`'),
    ('（', '）'),
    ('“', '”'),
    ('‘', '’'),
    ('「', '」'),
    ('『', '』'),
    ('《', '》'),
    ('【', '】'),
];

/// Vim's undo unit (one command, or one Insert from the command that began it to Esc), however
/// many checkpoints its edits take and however slowly it is typed: `Some(false)` open with no
/// snapshot yet, `Some(true)` once its first checkpoint took one. A copy of the `Core` (another
/// window taking this document) starts outside any group: its own edits must record their own.
#[derive(Debug, Default)]
struct EditGroup(Option<bool>);

impl Clone for EditGroup {
    fn clone(&self) -> Self {
        EditGroup(None)
    }
}

impl Core {
    pub fn new(doc: Document) -> Self {
        let first = units(&doc).get(1).map(|u| u.id).unwrap_or(TITLE);
        // Not inside a folded code block: the caret there would open it.
        let hidden = find_path(&doc.blocks, first)
            .and_then(|p| block_at(&doc.blocks, &p))
            .is_some_and(|b| b.folded && matches!(b.kind, BlockKind::Code { .. }));
        let start = if doc.title.is_empty() || hidden {
            TITLE
        } else {
            first
        };
        Core {
            doc,
            extra: Vec::new(),
            sel: Selection::caret(Pos::new(start, 0)),
            block_sel: None,
            cell_sel: None,
            pending_marks: None,
            undo: Default::default(),
            redo: vec![],
            last_edit: None,
            dirty: false,
            generation: 0,
            paths: Default::default(),
            path_hits: Cell::new(u32::MAX),
            reminders: RefCell::new(None),
            path_misses: Cell::new((0, 1)),
            notice: None,
            backspace_to_title: false,
            markdown: false,
            typing: Typing::default(),
            typed_in_equation: None,
            group: EditGroup(None),
            text_edits: TextEdits::default(),
            diff: DiffMemo::default(),
            hint: None,
            scope: None,
        }
    }

    // ---- lookup

    /// The document's 日期提醒, worked out again only after a change: the reminder loops ask
    /// every minute, and each walk of a big document took its main thread 100–200 ms and paged
    /// all of it back in (100 MB of Markdown: the footprint from 1055 to 1585 MB, every minute).
    pub fn reminders(&self) -> Vec<InlineReminder> {
        let mut memo = self.reminders.borrow_mut();
        if let Some((g, rs)) = memo.as_ref() {
            if *g == self.generation {
                return rs.clone();
            }
        }
        let rs = self.doc.reminders();
        *memo = Some((self.generation, rs.clone()));
        rs
    }

    pub fn text_of(&self, id: BlockId) -> Option<&RichText> {
        if id == TITLE {
            return Some(&self.doc.title);
        }
        let p = self.path(id)?;
        // Atomic blocks (divider, image, ...) have no caret text.
        block_at(&self.doc.blocks, &p)
            .filter(|b| b.kind.has_text())
            .map(|b| &b.text)
    }

    /// Path of block `id` (cf. `find_path`), answered from the memo when
    /// its entry still points at the block.
    pub fn path(&self, id: BlockId) -> Option<Path> {
        if let Some(p) = self.paths.borrow().find(&self.doc.blocks, id) {
            self.path_hits.set(self.path_hits.get().saturating_add(1));
            return Some(p);
        }
        // In an edit that says where it acts (`hinted`): a block it made, among the top-level blocks
        // from a little before where it acts to a little after, those it added included (the page
        // searched, or indexed again, took a paste ~2 ms in a million characters)
        if let Some((_, lo, len)) = &self.scope {
            let n = self.doc.blocks.len();
            let (a, b) = (
                lo.saturating_sub(2),
                (lo + 4 + (n.max(*len) - len) + self.scope.as_ref().map_or(0, |s| s.0.len()))
                    .min(n),
            );
            if let Some(mut p) = find_path(&self.doc.blocks[a..b], id) {
                if let Some(Seg::Child(k)) = p.first_mut() {
                    *k += a
                }
                return Some(p);
            }
        }
        // A rebuild costs many searches. When the last one went stale before
        // it paid off (a loop restructuring the tree at every step), search
        // directly for a while, backing off further each time.
        let (misses, need) = self.path_misses.get();
        if misses + 1 < need {
            self.path_misses.set((misses + 1, need));
            return find_path(&self.doc.blocks, id);
        }
        // (a few searches, ~0.15 ms each in a million characters, before a rebuild, ~0.35 ms: the
        // block an Enter made is looked up once or twice)
        let need = if self.path_hits.get() < 64 {
            (need * 2).min(1 << 16)
        } else {
            4
        };
        self.path_misses.set((0, need));
        self.paths.borrow_mut().fill(&self.doc.blocks);
        self.path_hits.set(0);
        self.paths.borrow().get(id).map(|(p, _)| p)
    }

    pub fn text_mut(&mut self, id: BlockId) -> Option<&mut RichText> {
        self.generation += 1;
        if id == TITLE {
            return Some(&mut self.doc.title);
        }
        let p = self.path(id)?;
        block_at_mut(&mut self.doc.blocks, &p)
            .filter(|b| b.kind.has_text())
            .map(|b| &mut b.text)
    }

    pub fn block(&self, id: BlockId) -> Option<&Block> {
        let p = self.path(id)?;
        block_at(&self.doc.blocks, &p)
    }

    pub fn block_mut(&mut self, id: BlockId) -> Option<&mut Block> {
        self.generation += 1;
        let p = self.path(id)?;
        block_at_mut(&mut self.doc.blocks, &p)
    }

    pub fn parent_of(&self, id: BlockId) -> Option<&Block> {
        let p = self.path(id)?;
        let pp = parent_path(&p)?;
        block_at(&self.doc.blocks, pp)
    }

    /// A picture in a row of pictures (`crate::qdoc::picture::picture_row`): it fills its column.
    pub fn in_picture_row(&self, id: BlockId) -> bool {
        self.parent_of(id)
            .filter(|c| matches!(c.kind, BlockKind::Column { .. }))
            .and_then(|c| self.parent_of(c.id))
            .is_some_and(crate::qdoc::picture::picture_row)
    }

    pub fn is_in_table(&self, id: BlockId) -> bool {
        self.path(id)
            .is_some_and(|p| p.iter().any(|s| matches!(s, Seg::Cell(..))))
    }

    pub fn units(&self) -> Vec<Unit> {
        units(&self.doc)
    }

    fn unit_index(&self, units: &[Unit], id: BlockId) -> Option<usize> {
        units.iter().position(|u| u.id == id)
    }

    pub fn len_of(&self, id: BlockId) -> usize {
        self.text_of(id).map(|t| t.len()).unwrap_or(0)
    }

    /// (start, end) of the selection in document order.
    pub fn ordered(&self) -> (Pos, Pos) {
        let s = self.sel;
        if s.anchor.block == s.head.block {
            if s.anchor.offset <= s.head.offset {
                (s.anchor, s.head)
            } else {
                (s.head, s.anchor)
            }
        } else {
            self.ordered_in(&self.units())
        }
    }

    /// The units of the top-level blocks around the one holding `id`, as `units` has them: at least
    /// one before that block's and one after, where there are (listing the page's took a ↑ / ↓ ~3 ms
    /// in a million characters).
    pub fn units_near(&self, id: BlockId) -> Vec<Unit> {
        let (n, blocks) = (self.doc.blocks.len(), &self.doc.blocks);
        let k = match id {
            _ if n == 0 => return self.units(),
            TITLE => 0,
            _ => match self.path(id).and_then(|p| p.first().copied()) {
                Some(Seg::Child(k)) if k < n => k,
                _ => return self.units(),
            },
        };
        let mut here = vec![];
        units_walk(&blocks[k..=k], None, &mut here, folded_over(&blocks[..k]));
        let mut w = 2;
        loop {
            let (a, b) = (k.saturating_sub(w), (k + w + 1).min(n));
            let mut out = if a == 0 {
                vec![Unit {
                    id: TITLE,
                    text: true,
                    scope: None,
                }]
            } else {
                vec![]
            };
            units_walk(&blocks[a..k], None, &mut out, folded_over(&blocks[..a]));
            let before = out.len();
            out.extend_from_slice(&here);
            let mid = out.len();
            units_walk(
                &blocks[k + 1..b],
                None,
                &mut out,
                folded_over(&blocks[..=k]),
            );
            if before > 0 && (mid < out.len() || b == n) || a == 0 && b == n {
                return out;
            }
            w *= 4;
        }
    }

    /// `ordered` with the units already at hand.
    pub fn ordered_in(&self, us: &[Unit]) -> (Pos, Pos) {
        let s = self.sel;
        if s.anchor.block == s.head.block {
            return self.ordered();
        }
        let a = self.unit_index(us, s.anchor.block).unwrap_or(0);
        let h = self.unit_index(us, s.head.block).unwrap_or(0);
        if a <= h {
            (s.anchor, s.head)
        } else {
            (s.head, s.anchor)
        }
    }

    /// Selected byte range inside block `id`, if the selection touches it.
    pub fn range_in(&self, id: BlockId, units: &[Unit]) -> Option<Range<usize>> {
        let (s, e) = self.ordered_in(units);
        if s.block == e.block {
            return (s.block == id).then_some(s.offset..e.offset);
        }
        let si = self.unit_index(units, s.block)?;
        let ei = self.unit_index(units, e.block)?;
        let i = self.unit_index(units, id)?;
        if i < si || i > ei {
            return None;
        }
        let len = self.len_of(id);
        let a = if i == si { s.offset } else { 0 };
        let b = if i == ei { e.offset } else { len };
        Some(a..b)
    }

    /// Atomic blocks fully covered by the selection (rendered as selected).
    pub fn atomic_selected(&self, id: BlockId, units: &[Unit]) -> bool {
        if self.sel.anchor.block == self.sel.head.block {
            return self.sel.anchor.block == id;
        }
        let (s, e) = self.ordered_in(units);
        if s.block == id && e.block == id {
            return true;
        }
        let (Some(si), Some(ei), Some(i)) = (
            self.unit_index(units, s.block),
            self.unit_index(units, e.block),
            self.unit_index(units, id),
        ) else {
            return false;
        };
        si != ei && i >= si && i <= ei
    }

    /// `atomic_selected`, the units listed only when the selection spans blocks.
    pub fn atomic_selected_by<'a>(&self, id: BlockId, units: impl FnOnce() -> &'a [Unit]) -> bool {
        if self.sel.anchor.block == self.sel.head.block {
            self.sel.anchor.block == id
        } else {
            self.atomic_selected(id, units())
        }
    }

    /// Whether a click at `pos` lands inside what is already selected.
    ///
    /// A right-click inside the selection keeps it; anywhere else it has to
    /// replace it (browsers get this wrong and Copy then acts on something
    /// the user can no longer see selected).
    pub fn selection_holds(&self, pos: Pos) -> bool {
        if self.block_sel.is_some() {
            return self.block_sel_ids().contains(&pos.block);
        }
        if self.sel.is_collapsed() {
            return false;
        }
        let us = self.units();
        self.range_in(pos.block, &us)
            .is_some_and(|r| pos.offset >= r.start && pos.offset <= r.end)
    }

    pub fn selected_text(&self) -> String {
        self.selection_text(false)
    }

    fn selection_text(&self, copying: bool) -> String {
        let us = self.units();
        let (s, e) = self.ordered_in(&us);
        let si = self.unit_index(&us, s.block).unwrap_or(0);
        let ei = self.unit_index(&us, e.block).unwrap_or(0);
        let index = block_index(&self.doc);
        let mut markers = None;
        let mut out = String::new();
        for u in us[si..=ei.max(si)].iter().filter(|u| u.text) {
            let Some(t) = (if u.id == TITLE {
                Some(&self.doc.title)
            } else {
                index.get(&u.id).map(|b| &b.text)
            }) else {
                continue;
            };
            let a = if u.id == s.block { s.offset } else { 0 };
            let b = if u.id == e.block { e.offset } else { t.len() };
            if !out.is_empty() {
                out.push('\n');
            }
            // Copy the marker of a whole list item, never part of a word (#861).
            if copying
                && a == 0
                && b == t.len()
                && index
                    .get(&u.id)
                    .is_some_and(|b| matches!(b.kind, BlockKind::Ordered { .. }))
            {
                if let Some(&marker) = markers
                    .get_or_insert_with(|| copy_markers(&self.doc.blocks))
                    .get(&u.id)
                {
                    out.push_str(&marker.text());
                }
            }
            // Equations as their LaTeX source (#69): copied text keeps them.
            out.push_str(&t.slice(a.min(b)..b).plain_text());
        }
        out
    }

    /// Reformat selected JSON in one undo step, keeping the result selected.
    /// In paragraphs, line breaks stay inside the replacement paragraph so
    /// Markdown can read the indentation back as text. With only the caret in
    /// a code block, the whole block is the JSON.
    pub fn format_json_selection(&mut self, format: JsonFormat) -> Result<bool, JsonFormatError> {
        let (mut start, mut end) = self.ordered();
        if start == end && !self.in_block_mode() && self.cell_sel.is_none() {
            if let Some(b) = self
                .block(start.block)
                .filter(|b| matches!(b.kind, BlockKind::Code { .. }))
            {
                (start, end) = (Pos::new(b.id, 0), Pos::new(b.id, b.text.len()));
            }
        }
        let source = self
            .json_source(start, end)
            .ok_or(JsonFormatError::Selection)?;
        let replacement = json::format(&source, format)?;
        if source.text == replacement.text {
            return Ok(false);
        }

        let backward = self.sel.head == start;
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        self.pending_marks = None;
        self.typed_in_equation = None;
        let start = if start.block == end.block {
            self.text_mut(start.block)
                .unwrap()
                .replace(start.offset..end.offset, &replacement);
            start
        } else {
            let start = self.delete_selection_inner();
            self.text_mut(start.block)
                .unwrap()
                .replace(start.offset..start.offset, &replacement);
            start
        };
        let end = Pos::new(start.block, start.offset + replacement.len());
        self.sel = if backward {
            Selection {
                anchor: end,
                head: start,
            }
        } else {
            Selection {
                anchor: start,
                head: end,
            }
        };
        Ok(true)
    }

    /// Keep paragraph boundaries as whitespace. Check the actual blocks and
    /// runs before deleting a range: a clipboard copy can skip atomic blocks
    /// and turn inline objects into plain text.
    fn json_source(&self, start: Pos, end: Pos) -> Option<RichText> {
        if start == end || self.in_block_mode() || self.cell_sel.is_some() {
            return None;
        }
        let (a, b) = (self.path(start.block)?, self.path(end.block)?);
        let (siblings, first) = siblings_at(&self.doc.blocks, &a)?;
        let (end_siblings, last) = siblings_at(&self.doc.blocks, &b)?;
        if !std::ptr::eq(siblings, end_siblings) {
            return None;
        }
        let blocks = siblings.get(first..=last)?;
        let single = blocks.len() == 1;
        let mut out = RichText::default();
        for block in blocks {
            if !matches!(block.kind, BlockKind::Text)
                && !(single && matches!(block.kind, BlockKind::Code { .. }))
            {
                return None;
            }
            if !single && !block.children.is_empty() {
                return None;
            }
            let lo = if block.id == start.block {
                start.offset
            } else {
                0
            };
            let hi = if block.id == end.block {
                end.offset
            } else {
                block.text.len()
            };
            block.text.text.get(lo..hi)?;
            let part = block.text.slice(lo..hi);
            // A bare address can pick up a link on Markdown paste or reopen.
            // Its visible JSON characters still spell the address itself.
            for (range, marks) in part.spans() {
                if *marks == Marks::default() {
                    continue;
                }
                let link = marks.link.as_deref()?;
                let label = &part.text[range];
                if *marks
                    != (Marks {
                        link: Some(link.to_string()),
                        ..Marks::default()
                    })
                    || crate::qdoc::paste::bare_url(label) != Some(label.len())
                    || (link != label
                        && !(label.starts_with("www.")
                            && link.strip_prefix("https://") == Some(label)))
                {
                    return None;
                }
            }
            if block.id != start.block {
                out.push("\n", Marks::default());
            }
            out.append(&part);
        }
        Some(out)
    }

    /// What ⌘C copies: the text for the clipboard and the blocks (for the
    /// DocxXML and HTML beside it); None with nothing selected. The text is
    /// the user's text as written, no Markdown marks (「复制为 Markdown」 is
    /// its own command): whole blocks and cells as the document's plain text,
    /// a selection inside the text as it reads.
    /// A caret on a picture or other textless block selects it (`atomic_selected`): ⌘C copies
    /// it and ⌘X removes it.
    pub fn caret_on_atomic(&self) -> bool {
        self.cell_sel.is_none()
            && !self.in_block_mode()
            && self.sel.is_collapsed()
            && self.sel.head.block != TITLE
            && self.text_of(self.sel.head.block).is_none()
    }

    pub fn copied(&self) -> Option<(String, Vec<Block>)> {
        let cells = self.cell_sel.is_some();
        let blocks = if cells {
            self.selected_cells_content()
        } else {
            self.selected_blocks_content()
        };
        let text = if self.in_block_mode() || cells || self.caret_on_atomic() {
            let mut plain = Document {
                blocks: blocks.clone(),
                ..Default::default()
            };
            let mut markers = None;
            plain.for_each_block_mut(|b| {
                if matches!(b.kind, BlockKind::Ordered { .. }) {
                    if let Some(&marker) = markers
                        .get_or_insert_with(|| {
                            copy_markers(if cells { &blocks } else { &self.doc.blocks })
                        })
                        .get(&b.id)
                    {
                        b.text.insert_plain(0, &marker.text(), Marks::default());
                    }
                }
            });
            plain.plain_text()
        } else if self.sel.is_collapsed() {
            return None;
        } else {
            self.selection_text(true)
        };
        Some((text, blocks))
    }

    // ---- undo

    /// Take in a whole revision of the document (written outside the editor, or the merge a save
    /// made with such a change) as one step of the undo history: ⌘Z puts back what was there.
    /// The caret stays in the block of the same text nearest where it was.
    /// The rest of a page opened in two parts (a big Markdown file, `markdown::split_point`): its
    /// blocks after those already here, as if they had always been. No step of the history: every
    /// step gets them too, so undoing back to the page as it opened keeps them.
    pub fn append_loaded(&mut self, blocks: Vec<Block>) {
        if blocks.is_empty() {
            return;
        }
        let kept: Vec<std::sync::Arc<Block>> = if self.undo.is_empty() && self.redo.is_empty() {
            vec![]
        } else {
            blocks.iter().cloned().map(std::sync::Arc::new).collect()
        };
        for s in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            unshared(s).doc.blocks.extend(kept.iter().cloned())
        }
        self.doc.blocks.extend(blocks);
        self.generation += 1;
        self.break_coalescing();
    }

    pub fn take_revision(&mut self, next: Document) {
        if next == self.doc {
            return;
        }
        let old_units = self.units();
        let new_units = units(&next);
        let probe = Core::new(next.clone());
        let remap = |pos: Pos| {
            if pos.block == TITLE {
                return pos;
            }
            let ix = old_units
                .iter()
                .position(|u| u.id == pos.block)
                .unwrap_or(0);
            let text = self.text_of(pos.block).map(|t| t.text.clone());
            let block = text
                .and_then(|t| {
                    new_units
                        .iter()
                        .enumerate()
                        .filter(|(_, u)| {
                            u.id != TITLE && probe.text_of(u.id).is_some_and(|v| v.text == t)
                        })
                        .min_by_key(|(j, _)| j.abs_diff(ix))
                        .map(|(_, u)| u)
                })
                .or_else(|| new_units.get(ix))
                .or_else(|| new_units.last());
            Pos::new(block.map_or(TITLE, |u| u.id), pos.offset)
        };
        let head = remap(self.sel.head);
        let anchor = if self.sel.is_collapsed() {
            head
        } else {
            remap(self.sel.anchor)
        };
        let scope = |p: Pos| {
            new_units
                .iter()
                .find(|u| u.id == p.block)
                .and_then(|u| u.scope)
        };
        let sel = if scope(anchor) == scope(head) {
            Selection { anchor, head }
        } else {
            Selection::caret(head)
        };
        self.checkpoint(EditKind::Other);
        self.doc = next;
        if self.doc.blocks.is_empty() {
            self.doc.blocks.push(Block::text(""));
        }
        self.normalize();
        self.sel = sel;
        self.block_sel = None;
        self.cell_sel = None;
        self.pending_marks = None;
        self.fix_selection();
    }

    /// Record a snapshot before mutating. Consecutive typing in the same block
    /// coalesces into one undo step while each keystroke follows the previous
    /// one within 700 ms (the window slides).
    pub fn checkpoint(&mut self, kind: EditKind) {
        // A single-selection command may follow an undo inside an edit group.
        // Remember all ranges for undo, but don't leave stale offsets after it.
        self.checkpoint_selections(kind);
        self.extra.clear();
    }

    fn checkpoint_selections(&mut self, kind: EditKind) {
        // where the document is as the history's newest step, if the view asked already (`diff`)
        let known = self.undo.back().and_then(|s| match &*self.diff.0.borrow() {
            Some((k, d)) if *k == (self.generation, std::sync::Arc::as_ptr(s) as usize) => {
                d.clone()
            }
            _ => None,
        });
        // or only typed in since then (`text_edits_since`): the top-level blocks typed in are all
        // that may differ (comparing every block took an Enter after typing ~6 ms in a million characters)
        let typed = self.undo.back().filter(|_| known.is_none()).and_then(|s| {
            let at = s.generation?;
            let (from, to, ids) = self.text_edits.0.as_ref()?;
            if !(*from <= at && *to == self.generation)
                || self.doc.blocks.len() != s.doc.blocks.len()
            {
                return None;
            }
            let ks: Vec<usize> = ids
                .iter()
                .filter(|id| **id != TITLE)
                .filter_map(|id| match self.path(*id)?.first() {
                    Some(Seg::Child(k)) => Some(*k),
                    _ => None,
                })
                .collect();
            let tops: Vec<BlockId> = ks.iter().map(|k| self.doc.blocks[*k].id).collect();
            let (lo, hi) = (
                ks.iter().min().copied().unwrap_or(0),
                ks.iter().max().map_or(0, |k| k + 1),
            );
            Some(same_blocks(
                &self.doc.blocks,
                &s.doc.blocks,
                Some((&tops, lo, self.doc.blocks.len() - hi)),
            ))
        });
        self.generation += 1;
        let now = Instant::now();
        let block = self.sel.head.block;
        let coalesce = matches!(
            self.last_edit,
            Some((k, t, b)) if k == kind && kind != EditKind::Other && b == block
                && (kind == EditKind::Equation || now.duration_since(t) < Duration::from_millis(700))
        );
        if !coalesce && self.group.0 != Some(true) {
            // (the document as it was before this call's bump)
            let (mut doc, bytes) = Kept::of(
                &self.doc,
                self.undo.back().map(|s| &s.doc),
                known.as_ref().map(|d| &d.0).or(typed.as_ref()),
            );
            doc.extra.clone_from(&self.extra);
            let bytes = bytes + std::mem::size_of_val(doc.extra.as_slice());
            self.push_undo(Snapshot {
                doc,
                sel: self.sel,
                bytes,
                generation: Some(self.generation - 1),
            });
        }
        if self.group.0.is_some() {
            self.group.0 = Some(true);
        }
        self.last_edit = Some((kind, now, block));
        self.redo.clear();
        self.dirty = true;
    }

    /// Put `doc` back outside the edit history (阅读模式 refusing an edit).
    pub fn restore(&mut self, doc: Document) {
        self.generation += 1;
        self.doc = doc;
        self.block_sel = None;
        self.cell_sel = None;
        self.last_edit = None;
        if self.group.0.is_some() {
            self.group.0 = Some(false);
        }
        self.dirty = false;
        self.fix_selection();
    }

    /// Points every image whose source is `from` at `to`, in the document and
    /// across the undo / redo history, outside the edit history: a pasted web
    /// image becoming its downloaded copy (#220) is the same picture, so an
    /// undo must not bring the expiring link back. Whether the document changed.
    pub fn relink_image(&mut self, from: &str, to: &str) -> bool {
        fn walk(blocks: &mut [Block], from: &str, to: &str) -> bool {
            let mut hit = false;
            for b in blocks {
                hit |= walk(&mut b.children, from, to);
                match &mut b.kind {
                    BlockKind::Image { src, .. } if src == from => {
                        *src = to.to_string();
                        hit = true;
                    }
                    BlockKind::Table(t) => {
                        for cell in t.rows.iter_mut().flatten() {
                            hit |= walk(&mut cell.blocks, from, to);
                        }
                    }
                    _ => {}
                }
            }
            hit
        }
        let has = |b: &Block| {
            let mut n = false;
            each_block(std::slice::from_ref(b), &mut |b| {
                n |= matches!(&b.kind, BlockKind::Image { src, .. } if src == from)
            });
            n
        };
        edit_steps(
            self.undo.iter_mut().chain(self.redo.iter_mut()),
            &mut Done::default(),
            &has,
            &mut |b| {
                walk(std::slice::from_mut(b), from, to);
            },
        );
        let hit = walk(&mut self.doc.blocks, from, to);
        if hit {
            self.generation += 1;
        }
        hit
    }

    /// Links to files a move rewrote on disk (`Store::follow_moved_links`:
    /// `to` gives the new URL of one that changed), in the document and across
    /// the undo / redo history, outside the edit history, so neither writes the
    /// old path back. Whether the document changed.
    pub fn relink_files(&mut self, to: &dyn Fn(&str) -> Option<String>) -> bool {
        let has = |b: &Block| {
            let mut n = false;
            each_block(std::slice::from_ref(b), &mut |b| {
                n |= b
                    .text
                    .runs
                    .iter()
                    .any(|r| r.marks.link.as_deref().is_some_and(|l| to(l).is_some()))
            });
            n
        };
        edit_steps(
            self.undo.iter_mut().chain(self.redo.iter_mut()),
            &mut Done::default(),
            &has,
            &mut |b| {
                map_links_in(std::slice::from_mut(b), &mut |l| to(l));
            },
        );
        let hit = self.doc.map_links(&mut |l| to(l));
        if hit {
            self.generation += 1;
        }
        hit
    }

    /// Follow a library rename in the live document and undo snapshots (#899, #921).
    pub fn follow_assets(&mut self, moves: &[(std::path::PathBuf, std::path::PathBuf)]) -> bool {
        let moved = |src: &str| {
            moves.iter().find_map(|(from, to)| {
                let tail = std::path::Path::new(src).strip_prefix(from).ok()?;
                Some(
                    if tail.as_os_str().is_empty() {
                        to.clone()
                    } else {
                        to.join(tail)
                    }
                    .to_string_lossy()
                    .into_owned(),
                )
            })
        };
        let touches = |b: &Block| {
            let mut hit = false;
            each_block(std::slice::from_ref(b), &mut |b| {
                hit |= match &b.kind {
                    BlockKind::Image { src, .. } | BlockKind::File(FileBlock { src, .. }) => {
                        moved(src).is_some()
                    }
                    _ => false,
                } || b.text.runs.iter().any(|r| {
                    r.marks
                        .inline
                        .as_ref()
                        .and_then(Inline::file)
                        .is_some_and(|f| moved(&f.src).is_some())
                });
            });
            hit
        };
        edit_steps(
            self.undo.iter_mut().chain(self.redo.iter_mut()),
            &mut Done::default(),
            &touches,
            &mut |b| Document::map_block_sources(std::slice::from_mut(b), &mut |s| moved(s)),
        );
        for step in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            if let Some(new) = step.doc.head.cover.as_ref().and_then(|c| moved(&c.src)) {
                if let Some(c) = &mut unshared(step).doc.head.cover {
                    c.src = new;
                }
            }
        }
        let mut changed = false;
        self.doc.map_sources(|s| {
            let new = moved(s);
            changed |= new.is_some();
            new
        });
        if changed {
            self.generation += 1;
        }
        changed
    }

    /// Every file source this editor can still bring back: the cover, images,
    /// attachments (inline ones too) and 数据表 files of the open document, and
    /// of the undo and redo snapshots behind it. The unused-asset sweep reads
    /// the disk, so without these a picture deleted a moment ago — still one
    /// Undo away — would be taken as unused (#237).
    pub fn asset_refs(&self) -> Vec<String> {
        fn take(b: &Block, out: &mut Vec<String>) {
            each_block(std::slice::from_ref(b), &mut |b| {
                match &b.kind {
                    BlockKind::Image { src, .. } | BlockKind::File(FileBlock { src, .. }) => {
                        out.push(src.clone())
                    }
                    BlockKind::DataTable(t) => out.push(t.src.clone()),
                    _ => {}
                }
                out.extend(
                    b.text
                        .runs
                        .iter()
                        .filter_map(|r| r.marks.inline.as_ref().and_then(Inline::file))
                        .map(|f| f.src.clone()),
                );
            });
        }
        let mut out: Vec<String> = self.doc.cover.iter().map(|c| c.src.clone()).collect();
        for b in &self.doc.blocks {
            take(b, &mut out)
        }
        // a block shared by steps once
        let mut seen = HashSet::new();
        for s in self.undo.iter().chain(self.redo.iter()) {
            out.extend(s.doc.head.cover.as_ref().map(|c| c.src.clone()));
            for b in &s.doc.blocks {
                if seen.insert(std::sync::Arc::as_ptr(b) as usize) {
                    take(b, &mut out)
                }
            }
        }
        out
    }

    pub fn break_coalescing(&mut self) {
        self.last_edit = None;
    }

    /// Opens an edit group (see `EditGroup`): the edits until `end_group` undo as one step.
    /// Nothing when one is open already.
    pub fn begin_group(&mut self) {
        if self.group.0.is_none() {
            self.group.0 = Some(false);
            self.last_edit = None;
        }
    }

    /// Closes the edit group; the next edit starts a step of its own.
    pub fn end_group(&mut self) {
        self.group.0 = None;
        self.last_edit = None;
    }

    fn push_undo(&mut self, s: Snapshot) {
        self.undo.push_back(std::sync::Arc::new(s));
        let mut total: usize = self.undo.iter().map(|s| s.bytes).sum();
        while self.undo.len() > UNDO_STEPS
            || (total > UNDO_BYTES && self.undo.len() > UNDO_MIN_STEPS)
        {
            let Some(old) = self.undo.pop_front() else {
                break;
            };
            total -= old.bytes;
        }
    }

    pub fn receive_file_title(&mut self, title: &str) {
        if self.doc.title.text == title {
            return;
        }
        let rename = |doc: &mut Document, sel: &mut Selection| {
            doc.title = RichText::plain(title);
            for pos in [&mut sel.anchor, &mut sel.head] {
                if pos.block == TITLE {
                    pos.offset = title
                        .grapheme_indices(true)
                        .map(|(i, _)| i)
                        .chain(std::iter::once(title.len()))
                        .take_while(|i| *i <= pos.offset)
                        .last()
                        .unwrap_or(0);
                }
            }
        };
        rename(&mut self.doc, &mut self.sel);
        if !self.extra.is_empty() {
            self.fix_selection();
        }
        for snapshot in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            let snapshot = unshared(snapshot);
            rename(&mut snapshot.doc.head, &mut snapshot.sel);
        }
        self.last_edit = None;
        self.generation += 1;
    }

    pub fn undo(&mut self) -> bool {
        self.typed_in_equation = None;
        let Some(s) = self.undo.pop_back() else {
            return false;
        };
        // An open group's step is gone (or redone): what it edits next records its own.
        if self.group.0.is_some() {
            self.group.0 = Some(false);
        }
        self.generation += 1;
        let (doc, mut kept, bytes) = s.doc.trade(std::mem::take(&mut self.doc));
        kept.extra = std::mem::replace(&mut self.extra, s.doc.extra.clone());
        let bytes = bytes + std::mem::size_of_val(kept.extra.as_slice());
        self.doc = doc;
        self.redo.push(std::sync::Arc::new(Snapshot {
            doc: kept,
            sel: self.sel,
            bytes,
            generation: None,
        }));
        self.sel = s.sel;
        self.block_sel = None;
        self.cell_sel = None;
        self.last_edit = None;
        self.dirty = true;
        self.unhide_selection();
        self.fix_selection();
        true
    }

    pub fn redo(&mut self) -> bool {
        self.typed_in_equation = None;
        let Some(s) = self.redo.pop() else {
            return false;
        };
        if self.group.0.is_some() {
            self.group.0 = Some(false);
        }
        self.generation += 1;
        let (doc, mut kept, bytes) = s.doc.trade(std::mem::take(&mut self.doc));
        kept.extra = std::mem::replace(&mut self.extra, s.doc.extra.clone());
        let bytes = bytes + std::mem::size_of_val(kept.extra.as_slice());
        self.doc = doc;
        self.push_undo(Snapshot {
            doc: kept,
            sel: self.sel,
            bytes,
            generation: None,
        });
        self.sel = s.sel;
        self.block_sel = None;
        self.cell_sel = None;
        self.last_edit = None;
        self.dirty = true;
        self.unhide_selection();
        self.fix_selection();
        true
    }

    /// Clamp the selection to existing blocks / valid char boundaries.
    /// A selection put back by undo / redo was taken with the folds of its time, but folds stay
    /// outside the history (`Kept::trade`): an end a fold now hides goes, as a caret, to
    /// the end of the shown block just before it (the fold's own block), as `fix_selection_after_fold`
    /// does. Left alone, `fix_selection` would send it to the page's first block, out of its table.
    fn unhide_selection(&mut self) {
        let us = self.units();
        let shown = |id: BlockId| us.iter().any(|u| u.id == id);
        let Some(hidden) = [self.sel.head.block, self.sel.anchor.block]
            .into_iter()
            .find(|&id| !shown(id) && self.block(id).is_some())
        else {
            return;
        };
        let order = self.block_order(false);
        let Some(i) = order.iter().position(|&id| id == hidden) else {
            return;
        };
        if let Some(&to) = order[..i].iter().rev().find(|&&id| shown(id)) {
            self.sel = Selection::caret(Pos::new(to, self.len_of(to)));
        }
    }

    pub fn fix_selection(&mut self) {
        // listed only when asked (~1 ms in a million characters, at every move of a block)
        let us = std::cell::OnceCell::new();
        let us = || us.get_or_init(|| self.units());
        let fix = |core: &Core, p: Pos| -> Pos {
            match core.text_of(p.block) {
                Some(t) => {
                    let mut o = p.offset.min(t.len());
                    while !t.text.is_char_boundary(o) {
                        o -= 1;
                    }
                    Pos::new(p.block, o)
                }
                None if us().iter().any(|u| u.id == p.block) => Pos::new(p.block, 0),
                // A picture or other atomic block a fold hides is still there (`reveal_caret` shows it).
                None if core.block(p.block).is_some_and(|b| {
                    !b.kind.is_container() && !matches!(b.kind, BlockKind::Table(_))
                }) =>
                {
                    Pos::new(p.block, 0)
                }
                None => Pos::new(us().get(1).map(|u| u.id).unwrap_or(TITLE), 0),
            }
        };
        let sel = Selection {
            anchor: fix(self, self.sel.anchor),
            head: fix(self, self.sel.head),
        };
        // A text selection stays inside one table cell or outside tables (an undo can bring back
        // one that crossed: its blocks have moved since); then it is the caret where its head is.
        let scope = |id: BlockId| us().iter().find(|u| u.id == id).map(|u| u.scope);
        let crossed = self.cell_sel.is_none()
            && sel.anchor.block != sel.head.block
            && scope(sel.anchor.block) != scope(sel.head.block);
        self.sel = if crossed {
            Selection::caret(sel.head)
        } else {
            sel
        };
        if !self.extra.is_empty() {
            self.set_selections(self.selections());
        }
    }

    // ---- primitive mutations (no checkpoint)

    fn ensure_non_empty(&mut self) {
        if self.doc.blocks.is_empty() {
            self.doc.blocks.push(Block::text(""));
        }
    }

    /// Remove a block; its children are lifted into its place.
    fn remove_lift(&mut self, id: BlockId) {
        let Some(p) = self.path(id) else { return };
        let Some((list, i)) = container_mut(&mut self.doc.blocks, &p) else {
            return;
        };
        let b = list.remove(i);
        let kids = b.children;
        for (k, c) in kids.into_iter().enumerate() {
            list.insert(i + k, c);
        }
    }

    fn remove_subtree(&mut self, id: BlockId) -> Option<Block> {
        let p = self.path(id)?;
        let (list, i) = container_mut(&mut self.doc.blocks, &p)?;
        Some(list.remove(i))
    }

    pub fn insert_after(&mut self, id: BlockId, b: Block) {
        if id == TITLE {
            self.doc.blocks.insert(0, b);
            return;
        }
        let Some(p) = self.path(id) else { return };
        if let Some((list, i)) = container_mut(&mut self.doc.blocks, &p) {
            list.insert(i + 1, b);
        }
    }

    /// `blocks` in order right after `id` (at the top for the title).
    fn insert_all_after(&mut self, id: BlockId, blocks: Vec<Block>) {
        let mut anchor = id;
        for b in blocks {
            let next = b.id;
            self.insert_after(anchor, b);
            anchor = next;
        }
    }

    fn insert_before(&mut self, id: BlockId, b: Block) {
        let Some(p) = self.path(id) else { return };
        if let Some((list, i)) = container_mut(&mut self.doc.blocks, &p) {
            list.insert(i, b);
        }
    }

    /// Drop empty containers left behind after deletions/moves. In an edit that says where it acts
    /// (`hinted`), only the top-level blocks from the first of those it named to the last, and one
    /// more on each side: the whole page took 1–11 ms in a million characters at each move of a block.
    fn normalize(&mut self) {
        if let Some((tops, at, len)) = self.scope.clone() {
            if !self.doc.blocks.is_empty() {
                // where they are now, and where they were with the blocks the edit added
                let n = self.doc.blocks.len();
                let ks: Vec<usize> = tops
                    .iter()
                    .filter_map(|id| match self.path(*id)?.first() {
                        Some(Seg::Child(k)) => Some(*k),
                        _ => None,
                    })
                    .collect();
                let lo = ks.iter().copied().min().unwrap_or(at).min(at);
                let hi = ks
                    .iter()
                    .copied()
                    .max()
                    .unwrap_or(at)
                    .max(at + tops.len() + n.saturating_sub(len));
                {
                    let hi = (hi + 1).min(n - 1);
                    for i in (lo.saturating_sub(1).min(hi)..=hi).rev() {
                        let mut one =
                            vec![std::mem::replace(&mut self.doc.blocks[i], Block::text(""))];
                        normalize_list(&mut one, false);
                        self.doc.blocks.splice(i..i + 1, one);
                    }
                    self.ensure_non_empty();
                    return;
                }
            }
        }
        normalize_list(&mut self.doc.blocks, false);
        self.ensure_non_empty();
    }
}

impl Core {
    /// Whether `normalize` would leave the page as it is (`random_edits`).
    #[cfg(test)]
    pub(crate) fn is_normal(&self) -> bool {
        let mut b = self.doc.blocks.clone();
        normalize_list(&mut b, false);
        !b.is_empty() && b == self.doc.blocks
    }
}

fn normalize_list(list: &mut Vec<Block>, in_cell: bool) {
    {
        fn walk(list: &mut Vec<Block>, in_cell: bool) {
            for b in list.iter_mut() {
                walk(&mut b.children, false);
                if let BlockKind::Table(t) = &mut b.kind {
                    for row in &mut t.rows {
                        for cell in row {
                            walk(&mut cell.blocks, true);
                            if cell.blocks.is_empty() && !cell.is_covered() {
                                cell.blocks.push(Block::text(""));
                            }
                        }
                    }
                }
                if matches!(b.kind, BlockKind::Grid) {
                    drop_empty_columns(&mut b.children);
                }
            }
            list.retain(|b| {
                !(matches!(b.kind, BlockKind::Quote | BlockKind::Callout { .. })
                    && b.children.is_empty())
            });
            // A grid left with one column dissolves into its content.
            let mut i = 0;
            while i < list.len() {
                if matches!(list[i].kind, BlockKind::Grid) && list[i].children.len() <= 1 {
                    let g = list.remove(i);
                    let content: Vec<Block> =
                        g.children.into_iter().flat_map(|c| c.children).collect();
                    let n = content.len();
                    list.splice(i..i, content);
                    i += n;
                } else {
                    i += 1;
                }
            }
            let _ = in_cell;
        }
        walk(list, in_cell);
    }
}

impl Core {
    /// Delete the current selection (if any). Returns the collapsed caret.
    fn delete_selection_inner(&mut self) -> Pos {
        let (s, e) = self.ordered();
        if s == e {
            return s;
        }
        if s.block == e.block {
            if let Some(t) = self.text_mut(s.block) {
                t.replace(s.offset..e.offset, &RichText::default());
            } else {
                // Atomic block selected on its own.
                return self.delete_atomic(s.block);
            }
            self.sel = Selection::caret(s);
            return s;
        }
        let us = self.units();
        let si = self.unit_index(&us, s.block).unwrap_or(0);
        let ei = self.unit_index(&us, e.block).unwrap_or(0);
        let start_unit = us[si];
        let end_unit = us[ei];
        // Tail of the end block survives and joins the start block.
        let tail = if end_unit.text {
            self.text_of(e.block)
                .map(|t| t.slice(e.offset..t.len()))
                .unwrap_or_default()
        } else {
            RichText::default()
        };
        let middle: Vec<BlockId> = us[si + 1..ei].iter().map(|u| u.id).collect();
        if start_unit.text {
            let tail = if self.is_code(s.block) {
                RichText::plain(tail.plain_text())
            } else {
                tail
            };
            if let Some(t) = self.text_mut(s.block) {
                let len = t.len();
                t.replace(s.offset..len, &tail);
            }
            for id in middle.iter().rev() {
                self.remove_lift(*id);
            }
            if e.block != TITLE {
                // Children of the end block move under the start block when
                // it can hold them; otherwise they follow it.
                let kids = self
                    .block_mut(e.block)
                    .map(|b| std::mem::take(&mut b.children))
                    .unwrap_or_default();
                self.remove_lift(e.block);
                match self.block_mut(s.block) {
                    Some(b) if b.kind.nests() => {
                        let mut kids = kids;
                        kids.append(&mut b.children);
                        b.children = kids;
                    }
                    _ => self.insert_all_after(s.block, kids),
                }
            }
            self.normalize();
            self.sel = Selection::caret(s);
            s
        } else {
            // Selection starts on an atomic block: remove everything up to the end.
            for id in middle.iter().rev() {
                self.remove_lift(*id);
            }
            if end_unit.text {
                if let Some(t) = self.text_mut(e.block) {
                    t.replace(0..e.offset, &RichText::default());
                }
                self.remove_subtree(s.block);
                self.normalize();
                let p = Pos::new(e.block, 0);
                self.sel = Selection::caret(p);
                p
            } else {
                self.remove_subtree(e.block);
                self.delete_atomic(s.block)
            }
        }
    }

    /// Remove an atomic block, putting the caret on a neighbor (or a fresh paragraph).
    fn delete_atomic(&mut self, id: BlockId) -> Pos {
        let us = self.units();
        let i = self.unit_index(&us, id).unwrap_or(0);
        let p = self.path(id);
        let Some(p) = p else { return self.sel.head };
        let in_scope = us[i].scope;
        let next = us
            .get(i + 1)
            .filter(|u| u.text && u.scope == in_scope)
            .map(|u| u.id);
        let prev = us
            .get(i.wrapping_sub(1))
            .filter(|u| u.text && u.scope == in_scope && u.id != TITLE)
            .map(|u| u.id);
        let (list, k) = container_mut(&mut self.doc.blocks, &p).unwrap();
        let pos = if let Some(n) = next.or(prev) {
            list.remove(k);
            if Some(n) == next {
                Pos::new(n, 0)
            } else {
                Pos::new(n, self.len_of(n))
            }
        } else {
            let nb = Block::text("");
            let nid = nb.id;
            list[k] = nb;
            Pos::new(nid, 0)
        };
        self.normalize();
        self.sel = Selection::caret(pos);
        pos
    }

    // ---- public editing commands

    pub fn delete_selection(&mut self) {
        self.hinted(&self.sel_ends(), Some(1), Self::delete_selection_here)
    }

    fn delete_selection_here(&mut self) {
        if !self.sel.is_collapsed() {
            self.checkpoint(EditKind::Other);
            self.delete_selection_inner();
        }
    }

    /// Insert text at the selection. `\n` in a text block is a soft break.
    pub fn insert_text(&mut self, s: &str) {
        let from = self.generation;
        let caret = self.sel.is_collapsed()
            && self.block_sel.is_none()
            && self.text_of(self.sel.head.block).is_some();
        self.checkpoint(EditKind::Typing);
        self.insert_text_inner(s);
        if caret {
            self.note_text(from, self.sel.head.block)
        }
    }

    fn insert_text_inner(&mut self, s: &str) {
        let mut p = self.delete_selection_inner();
        if self.text_of(p.block).is_none() {
            // Caret on an atomic block: typing goes into a new paragraph below.
            let b = Block::text("");
            let id = b.id;
            self.insert_after(p.block, b);
            p = Pos::new(id, 0);
        }
        let marks = match self.pending_marks.take() {
            Some(m) => m,
            None => self
                .text_of(p.block)
                .map(|t| t.marks_at(p.offset))
                .unwrap_or_default(),
        };
        let marks = if self.is_code(p.block) || p.block == TITLE {
            Marks::default()
        } else {
            marks
        };
        if let Some(t) = self.text_mut(p.block) {
            t.insert_plain(p.offset, s, marks);
        }
        self.sel = Selection::caret(Pos::new(p.block, p.offset + s.len()));
    }

    /// The blocks whose text alone changed between generation `since` and now (empty when it is
    /// now), or None when anything else may have changed too, or `since` is too long ago. A
    /// view keeping something worked out from the whole document at `since` need only look at
    /// these blocks again: typing in a long document doesn't walk it on every key.
    pub fn text_edits_since(&self, since: u64) -> Option<&[BlockId]> {
        if since == self.generation {
            return Some(&[]);
        }
        match &self.text_edits.0 {
            Some((from, to, ids)) if *to == self.generation && *from <= since && since < *to => {
                Some(ids)
            }
            _ => None,
        }
    }

    /// The ends of the selection, the block selection's too.
    fn sel_ends(&self) -> Vec<BlockId> {
        let mut out = vec![self.sel.anchor.block, self.sel.head.block];
        out.extend(
            self.extra
                .iter()
                .flat_map(|s| [s.anchor.block, s.head.block]),
        );
        out.extend(self.block_sel.iter().flat_map(|b| [b.anchor, b.head]));
        out
    }

    /// `op`, an edit that changes no top-level block but those holding `ids` (each, or with `span`
    /// all from the first to the last of them and `span` more on either side; the title stands for
    /// the first) and blocks it adds, removes or moves: `diff` compares only those with the history's step.
    pub(super) fn hinted<R>(
        &mut self,
        ids: &[BlockId],
        span: Option<usize>,
        op: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let from = self.generation;
        let ks: Vec<usize> = ids
            .iter()
            .filter_map(|id| match *id {
                TITLE => Some(0),
                id => match self.path(id)?.first() {
                    Some(Seg::Child(k)) => Some(*k),
                    _ => None,
                },
            })
            .collect();
        let len = self.doc.blocks.len();
        let ks: Vec<usize> = ks.into_iter().filter(|k| *k < len).collect();
        let (lo, hi) = match (ks.iter().min(), ks.iter().max()) {
            (Some(a), Some(b)) => (
                a.saturating_sub(span.unwrap_or(0)),
                (b + span.unwrap_or(0) + 1).min(len),
            ),
            _ => (0, len),
        };
        let tops: Vec<BlockId> = match span {
            None => ks.iter().map(|k| self.doc.blocks[*k].id).collect(),
            Some(_) => self.doc.blocks[lo..hi].iter().map(|b| b.id).collect(),
        };
        let outer = self.scope.replace((tops.clone(), lo, len));
        let r = op(self);
        self.scope = outer;
        let now = self.doc.blocks.len();
        if len - hi <= now && lo <= now - (len - hi) {
            self.paths
                .borrow_mut()
                .refresh(&self.doc.blocks, lo..now - (len - hi))
        }
        self.hint = Some((from, self.generation, tops, lo, len - hi));
        r
    }

    /// What changed since generation `since` (`Changes`), or None when that isn't known: after
    /// typing, the blocks typed in (`text_edits_since`); after an edit recorded in the undo history at
    /// `since` (or typing since then), what differs from it there (`diff`): after Enter in a long
    /// document a view need look again only at the blocks split, not walk it all.
    pub fn changes_since(&self, since: u64) -> Option<Changes> {
        if let Some(ids) = self.text_edits_since(since) {
            return Some(Changes {
                ids: ids.to_vec(),
                ..Default::default()
            });
        }
        let at = self.undo.back()?.generation?;
        let typed: &[BlockId] = match &self.text_edits.0 {
            _ if at == since => &[],
            Some((from, to, ids)) if at > since && *to == at && *from <= since => ids,
            _ => return None,
        };
        let d = self.diff()?;
        let mut c = d.1.clone();
        for id in typed {
            if !c.ids.contains(id) {
                c.ids.push(*id)
            }
            c.headings |= self
                .block(*id)
                .is_some_and(|b| matches!(b.kind, BlockKind::Heading { .. }));
        }
        Some(c)
    }

    /// The document against the history's newest step (once a generation): where they have the same
    /// top-level blocks, and what differs. None when more than the blocks and the title differ.
    fn diff(&self) -> Option<std::sync::Arc<(Same, Changes)>> {
        let s = self.undo.back()?;
        let key = (self.generation, std::sync::Arc::as_ptr(s) as usize);
        if let Some((k, d)) = &*self.diff.0.borrow() {
            if *k == key {
                return d.clone();
            }
        }
        let (h, d) = (&s.doc.head, &self.doc);
        let r = (h.icon == d.icon
            && h.cover == d.cover
            && h.props == d.props
            && h.comments == d.comments)
            .then(|| {
                let hint = self
                    .hint
                    .as_ref()
                    .filter(|h| Some(h.0) == s.generation && h.1 == self.generation);
                let same =
                    same_blocks(&d.blocks, &s.doc.blocks, hint.map(|h| (&h.2[..], h.3, h.4)));
                let mut c = Changes {
                    shape: true,
                    ..Default::default()
                };
                if h.title != d.title {
                    c.ids.push(TITLE)
                }
                let mut here = HashSet::new();
                let mut last = None;
                let mut moved = false;
                for (b, j) in d.blocks[same.a..same.n].iter().zip(&same.mid) {
                    match j {
                        None => each_block(std::slice::from_ref(b), &mut |b| {
                            c.ids.push(b.id);
                            here.insert(b.id);
                            c.headings |= matches!(b.kind, BlockKind::Heading { .. });
                        }),
                        Some(j) => {
                            moved |= last.is_some_and(|l| l > *j);
                            last = Some(*j)
                        }
                    }
                }
                // kept, out of their order: the ones between those kept in place before and after
                if moved {
                    // (a paragraph moved past a heading leaves the headings in their order)
                    let mut order = vec![];
                    for (b, _) in d.blocks[same.a..same.n]
                        .iter()
                        .zip(&same.mid)
                        .filter(|(_, j)| j.is_some())
                    {
                        each_block(std::slice::from_ref(b), &mut |b| {
                            c.moved.push(b.id);
                            if matches!(b.kind, BlockKind::Heading { .. }) {
                                order.push(b.id)
                            }
                        });
                    }
                    let kept: HashSet<usize> = same.mid.iter().flatten().copied().collect();
                    let mut was = vec![];
                    for j in (same.a..same.w).filter(|j| kept.contains(j)) {
                        each_block(std::slice::from_ref(&*s.doc.blocks[j]), &mut |b| {
                            if matches!(b.kind, BlockKind::Heading { .. }) {
                                was.push(b.id)
                            }
                        });
                    }
                    c.headings |= order != was;
                }
                let kept: HashSet<usize> = same.mid.iter().flatten().copied().collect();
                for j in (same.a..same.w).filter(|j| !kept.contains(j)) {
                    each_block(std::slice::from_ref(&*s.doc.blocks[j]), &mut |b| {
                        if !here.contains(&b.id) {
                            c.gone.push(b.id)
                        }
                        c.headings |= matches!(b.kind, BlockKind::Heading { .. });
                    });
                }
                std::sync::Arc::new((same, c))
            });
        *self.diff.0.borrow_mut() = Some((key, r.clone()));
        r
    }

    /// A copy of the document, to be made on another thread (`DocCopy::make`): `own`, a copy of
    /// it as it was at a generation (an earlier save's), or else the newest step of the undo history
    /// (shared, made when it was recorded), with the text typed in since (`text_edits_since`). When
    /// the document changed otherwise since both (a block split, a paste, with no typing since):
    /// copied here, whole, if `whole`, else None. `own` is taken only when used (a document is
    /// freed in as long as it took to copy: where, the caller says).
    pub fn copy(&self, own: &mut Option<(u64, Document)>, whole: bool) -> Option<DocCopy> {
        if let Some((g, _)) = own {
            if let Some(texts) = self.texts_since(*g) {
                if let Some((_, d)) = own.take() {
                    return Some(DocCopy {
                        base: CopyBase::Own(d),
                        texts,
                    });
                }
            }
        }
        if let Some(s) = self.undo.back() {
            if let Some(g) = s.generation {
                if let Some(texts) = self.texts_since(g) {
                    return Some(DocCopy {
                        base: CopyBase::Shared(s.clone()),
                        texts,
                    });
                }
            }
        }
        whole.then(|| DocCopy {
            base: CopyBase::Own(self.doc.clone()),
            texts: vec![],
        })
    }

    /// A copy of the document to make a slice at a time (`copy_some`): one of a million characters
    /// took 30 ms at once on a window's thread.
    pub fn start_copy(&self) -> SlowCopy {
        let d = &self.doc;
        SlowCopy {
            generation: self.generation,
            next: 0,
            doc: Document {
                title: d.title.clone(),
                icon: d.icon.clone(),
                cover: d.cover.clone(),
                props: d.props.clone(),
                comments: d.comments.clone(),
                blocks: Vec::with_capacity(d.blocks.len()),
            },
        }
    }

    /// `c` taken on by top-level blocks for about `budget`, then: more to copy, the copy (with the
    /// text typed in meanwhile), or the document changed otherwise meanwhile (what was copied, to
    /// be freed where the caller says).
    pub fn copy_some(&self, mut c: SlowCopy, budget: std::time::Duration) -> Copying {
        if self.text_edits_since(c.generation).is_none() || self.doc.blocks.len() < c.next {
            return Copying::Changed(c.doc);
        }
        let start = Instant::now();
        while let Some(b) = self.doc.blocks.get(c.next) {
            c.doc.blocks.push(b.clone());
            c.next += 1;
            if start.elapsed() >= budget {
                break;
            }
        }
        if c.next < self.doc.blocks.len() {
            return Copying::More(c);
        }
        let mut own = Some((c.generation, c.doc));
        match self.copy(&mut own, false) {
            Some(copy) if own.is_none() => Copying::Done(copy),
            _ => Copying::Changed(own.map(|o| o.1).unwrap_or_default()),
        }
    }

    /// The text of each block typed in since generation `since`, where it is: None when the
    /// document changed otherwise too.
    fn texts_since(&self, since: u64) -> Option<Vec<(Option<Path>, BlockId, RichText)>> {
        self.text_edits_since(since)?
            .iter()
            .map(|&id| {
                if id == TITLE {
                    return Some((None, id, self.doc.title.clone()));
                }
                let p = self.path(id)?;
                let t = block_at(&self.doc.blocks, &p)?.text.clone();
                Some((Some(p), id, t))
            })
            .collect()
    }

    /// Typing changed only the text of `id` since generation `from`: the trail goes on if it
    /// reached `from`, else starts there.
    fn note_text(&mut self, from: u64, id: BlockId) {
        const MOST: usize = 64;
        let to = self.generation;
        self.text_edits.0 = match self.text_edits.0.take() {
            Some((start, end, mut ids))
                if end == from && (ids.contains(&id) || ids.len() < MOST) =>
            {
                if !ids.contains(&id) {
                    ids.push(id)
                }
                Some((start, to, ids))
            }
            _ => Some((from, to, vec![id])),
        };
    }

    /// Replace `range` in the caret block (IME / input handler path).
    pub fn replace_in_block(&mut self, id: BlockId, range: Range<usize>, s: &str) {
        self.hinted(&[id], Some(1), |c| c.replace_in_block_here(id, range, s))
    }

    fn replace_in_block_here(&mut self, id: BlockId, range: Range<usize>, s: &str) {
        let from = self.generation;
        self.checkpoint(EditKind::Typing);
        let marks = self
            .text_of(id)
            .map(|t| t.marks_at(range.start))
            .unwrap_or_default();
        let marks = self.pending_marks.take().unwrap_or(marks);
        let marks = if self.is_code(id) || id == TITLE {
            Marks::default()
        } else {
            marks
        };
        if let Some(t) = self.text_mut(id) {
            let mut ins = RichText::default();
            ins.push(s, marks);
            t.replace(range.start..range.end.min(t.len()), &ins);
            self.note_text(from, id);
        }
        self.sel = Selection::caret(Pos::new(id, range.start + s.len()));
    }

    /// Insert an equation at the caret; returns its position.
    pub fn insert_equation(&mut self, src: &str) -> Option<Pos> {
        self.insert_object(InlineKind::Equation(src.to_string()))
    }

    /// The selected text as LaTeX source, if it can become an equation (#192):
    /// within one text block (not the title or a code block), not blank, and
    /// free of inline objects. Inline code and links are dropped.
    pub fn selection_equation_source(&self) -> Option<String> {
        let (s, e) = self.ordered();
        if s.block != e.block || s.offset >= e.offset || s.block == TITLE || self.is_code(s.block) {
            return None;
        }
        let part = self.text_of(s.block)?.slice(s.offset..e.offset);
        let src = part.plain_text();
        (!src.trim().is_empty() && part.runs.iter().all(|r| r.marks.inline.is_none()))
            .then_some(src)
    }

    /// Turn the selected text into an inline equation with it as the source
    /// (one undo step); returns the equation's position.
    pub fn selection_to_equation(&mut self) -> Option<Pos> {
        let src = self.selection_equation_source()?;
        let (s, e) = self.ordered();
        let mut marks = self
            .text_of(s.block)?
            .slice(s.offset..e.offset)
            .runs
            .first()?
            .marks
            .clone();
        marks.code = false;
        marks.link = None;
        marks.inline = Some(crate::qdoc::docxml::to_inline(InlineKind::Equation(src)));
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let mut ins = RichText::default();
        ins.push(EQUATION, marks);
        self.text_mut(s.block)?.replace(s.offset..e.offset, &ins);
        self.sel = Selection::caret(Pos::new(s.block, s.offset + EQUATION.len()));
        Some(s)
    }

    /// Insert a 按钮 at the caret; returns its position.
    pub fn insert_button(&mut self, b: &InlineButton) -> Option<Pos> {
        self.insert_object(InlineKind::Button(b.clone()))
    }

    /// Insert a 日期提醒 at the caret; returns its position.
    pub fn insert_reminder(&mut self, r: &InlineReminder) -> Option<Pos> {
        self.insert_object(InlineKind::Reminder(*r))
    }

    /// @文档: an inline link to a local document.
    pub fn insert_doc_link(&mut self, l: &InlineDocLink) -> Option<Pos> {
        self.insert_object(InlineKind::DocLink(l.clone()))
    }

    fn insert_object(&mut self, kind: InlineKind) -> Option<Pos> {
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let p = self.delete_selection_inner();
        if self.is_code(p.block) || p.block == TITLE {
            return None;
        }
        let mut marks = self.text_of(p.block)?.marks_at(p.offset);
        marks.inline = Some(crate::qdoc::docxml::to_inline(kind));
        let t = self.text_mut(p.block)?;
        let mut ins = RichText::default();
        ins.push(EQUATION, marks);
        t.replace(p.offset..p.offset, &ins);
        self.sel = Selection::caret(Pos::new(p.block, p.offset + EQUATION.len()));
        Some(p)
    }

    /// The inline object at `p`.
    pub fn object_at(&self, p: Pos) -> Option<&Inline> {
        let t = self.text_of(p.block)?;
        let (_, m) = t
            .spans()
            .find(|(r, _)| r.start <= p.offset && p.offset < r.end)?;
        m.inline.as_ref()
    }

    /// Replace the object at `p` with one of `kind` (one undo step, except
    /// that an equation's live edits coalesce).
    fn set_object(&mut self, p: Pos, kind: InlineKind) {
        let obj = crate::qdoc::docxml::to_inline(kind);
        if self.object_at(p).is_none_or(|old| old.kind == obj.kind) {
            return;
        }
        let keep = self.sel;
        self.sel = Selection::caret(p);
        if matches!(obj.kind, InlineKind::Equation(_)) {
            self.checkpoint(EditKind::Equation);
        } else {
            self.checkpoint(EditKind::Other);
            self.break_coalescing();
        }
        self.sel = keep;
        if let Some(t) = self.text_mut(p.block) {
            t.update_marks(p.offset..p.offset + EQUATION.len(), |m| {
                m.inline = Some(obj.clone())
            });
        }
    }

    pub fn footnote_at(&self, p: Pos) -> Option<String> {
        self.object_at(p)?.footnote().map(str::to_string)
    }

    /// The line defining footnote `id` (`[^id]: …`), the first in reading order.
    pub fn footnote_def(&self, id: &str) -> Option<BlockId> {
        // Folded sections too (`units` skips them): the jump unfolds them.
        fn find(list: &[Block], id: &str) -> Option<BlockId> {
            list.iter().find_map(|b| {
                if crate::qdoc::paste::footnote_def(&b.text.text) == Some(id) {
                    Some(b.id)
                } else {
                    find(&b.children, id)
                }
            })
        }
        find(&self.doc.blocks, id)
    }

    pub fn doc_link_at(&self, p: Pos) -> Option<InlineDocLink> {
        self.object_at(p)?.doc_link().cloned()
    }

    /// The LaTeX source of the equation at `p`.
    pub fn equation_source(&self, p: Pos) -> Option<String> {
        self.object_at(p)?.equation().map(str::to_string)
    }

    /// Replace the source of the equation at `p` (its editor's live updates
    /// coalesce into one undo step).
    pub fn set_equation_source(&mut self, p: Pos, src: &str) {
        if self.equation_source(p).is_some() {
            self.set_object(p, InlineKind::Equation(src.to_string()));
        }
    }

    /// The 按钮 at `p`.
    pub fn button_at(&self, p: Pos) -> Option<InlineButton> {
        self.object_at(p)?.button().cloned()
    }

    /// Replace the 按钮 at `p` (one undo step).
    pub fn set_button(&mut self, p: Pos, b: &InlineButton) {
        if self.button_at(p).is_some() {
            self.set_object(p, InlineKind::Button(b.clone()));
        }
    }

    /// 属性: the document's front matter becomes `yaml` (`props::set` and kin
    /// write it), one undo step; the caret stays where it is.
    pub fn set_props(&mut self, yaml: String) {
        if self.doc.props.as_deref().unwrap_or("") == yaml {
            return;
        }
        self.checkpoint(EditKind::Other);
        self.doc.props = Some(yaml);
    }

    /// The 日期提醒 at `p`.
    pub fn reminder_at(&self, p: Pos) -> Option<InlineReminder> {
        self.object_at(p)?.reminder().copied()
    }

    /// Replace the 日期提醒 at `p` (one undo step).
    pub fn set_reminder(&mut self, p: Pos, r: &InlineReminder) {
        if self.reminder_at(p).is_some() {
            self.set_object(p, InlineKind::Reminder(*r));
        }
    }

    /// The inline attachment (文本视图) at `p`.
    pub fn file_at(&self, p: Pos) -> Option<FileBlock> {
        self.object_at(p)?.file().cloned()
    }

    /// 卡片视图 / 预览视图 of an attachment block.
    pub fn set_file_view(&mut self, id: BlockId, view: crate::qdoc::model::FileView) {
        if !matches!(self.kind_of(id), Some(BlockKind::File(f)) if f.view != view) {
            return;
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        if let Some(BlockKind::File(f)) = self.block_mut(id).map(|b| &mut b.kind) {
            f.view = view;
        }
    }

    pub fn set_html_view(&mut self, id: BlockId, view: crate::qdoc::model::HtmlView) {
        if !matches!(self.kind_of(id), Some(BlockKind::Html(a)) if a.view != view) {
            return;
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        if let Some(BlockKind::Html(a)) = self.block_mut(id).map(|b| &mut b.kind) {
            a.view = view;
        }
    }

    /// 画板: block `id`'s scene replaced (the full-window board closed with
    /// changes), as one undo step. False when nothing changed.
    /// `join`: the open board saving as it's edited — every change after
    /// the session's first joins its undo step.
    pub fn set_board(
        &mut self,
        id: BlockId,
        bd: crate::qdoc::board_model::Board,
        join: bool,
    ) -> bool {
        if !matches!(self.kind_of(id), Some(BlockKind::Board(b)) if **b != bd) {
            return false;
        }
        if join {
            self.generation += 1;
            self.redo.clear();
            self.dirty = true;
        } else {
            self.checkpoint(EditKind::Other);
            self.break_coalescing();
        }
        if let Some(b) = self.block_mut(id) {
            b.kind = BlockKind::Board(std::sync::Arc::new(bd));
        }
        true
    }

    /// 数据表: which table and view block `id` shows, and its height. False when nothing changed.
    pub fn set_table_ref(&mut self, id: BlockId, t: crate::qbase::table_model::TableRef) -> bool {
        if !matches!(self.kind_of(id), Some(BlockKind::DataTable(old)) if *old != t) {
            return false;
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        if let Some(b) = self.block_mut(id) {
            b.kind = BlockKind::DataTable(t);
        }
        true
    }

    /// 文本视图: the block becomes a paragraph holding the attachment
    /// inline (same alignment); the caret lands after it.
    pub fn file_to_inline(&mut self, id: BlockId) {
        let Some(BlockKind::File(f)) = self.kind_of(id).cloned() else {
            return;
        };
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let Some(b) = self.block_mut(id) else { return };
        let mut marks = crate::qdoc::model::Marks::default();
        marks.inline = Some(crate::qdoc::docxml::to_inline(InlineKind::File(f)));
        let mut t = RichText::default();
        t.push(EQUATION, marks);
        b.kind = BlockKind::Text;
        b.text = t;
        self.block_sel = None;
        self.sel = Selection::caret(Pos::new(id, EQUATION.len()));
    }

    /// 卡片视图 / 预览视图 of an inline attachment: it moves out of its
    /// paragraph into a block right after it (taking the paragraph's place
    /// when nothing else is left in it).
    pub fn inline_to_file(
        &mut self,
        p: Pos,
        view: crate::qdoc::model::FileView,
    ) -> Option<BlockId> {
        let mut f = self.file_at(p)?;
        f.view = view;
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let t = self.text_mut(p.block)?;
        t.replace(p.offset..p.offset + EQUATION.len(), &RichText::default());
        let b = self.block(p.block)?;
        let empty = matches!(b.kind, BlockKind::Text) && b.text.is_empty() && b.children.is_empty();
        let id = if empty {
            let b = self.block_mut(p.block)?;
            b.kind = BlockKind::File(f);
            b.id
        } else {
            let nb = Block::new(BlockKind::File(f), RichText::default());
            let id = nb.id;
            self.insert_after(p.block, nb);
            id
        };
        (self.block_sel, self.cell_sel) = (None, None);
        self.sel = Selection::caret(Pos::new(id, 0));
        Some(id)
    }

    /// 卡片视图 / 预览视图 of a 嵌入 (#831), or its preview's height (None: as tall as it starts).
    pub fn set_embed(
        &mut self,
        id: BlockId,
        view: crate::qdoc::model::FileView,
        height: Option<f32>,
    ) {
        if !matches!(self.kind_of(id), Some(BlockKind::Embed { view: v, height: h }) if *v != view || *h != height)
        {
            return;
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        if let Some(b) = self.block_mut(id) {
            b.kind = BlockKind::Embed { view, height }
        }
    }

    /// 链接视图: the 嵌入 becomes a paragraph holding its mention (same alignment); the caret
    /// lands after it. A Markdown file's `![[…]]` becomes those words again.
    pub fn embed_to_inline(&mut self, id: BlockId) {
        if !matches!(self.kind_of(id), Some(BlockKind::Embed { .. })) {
            return;
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let Some(b) = self.block_mut(id) else { return };
        b.kind = BlockKind::Text;
        let end = b.text.len();
        self.block_sel = None;
        self.sel = Selection::caret(Pos::new(id, end));
    }

    /// 卡片视图 / 预览视图 of a mention: it moves out of its paragraph into a 嵌入 right after
    /// it (taking the paragraph's place when nothing else is left in it), as `inline_to_file`.
    pub fn inline_to_embed(
        &mut self,
        p: Pos,
        view: crate::qdoc::model::FileView,
    ) -> Option<BlockId> {
        if p.block == TITLE {
            return None;
        }
        let link = self.doc_link_at(p)?;
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let t = self.text_mut(p.block)?;
        t.replace(p.offset..p.offset + EQUATION.len(), &RichText::default());
        let b = self.block(p.block)?;
        let empty = matches!(b.kind, BlockKind::Text)
            && b.text.text.trim().is_empty()
            && b.children.is_empty();
        let nb = crate::qdoc::docxml::embed_block(link, view);
        let id = if empty {
            let b = self.block_mut(p.block)?;
            (b.kind, b.text) = (nb.kind, nb.text);
            b.id
        } else {
            let id = nb.id;
            self.insert_after(p.block, nb);
            id
        };
        (self.block_sel, self.cell_sel) = (None, None);
        self.sel = Selection::caret(Pos::new(id, 0));
        Some(id)
    }

    /// Insert `blocks` in a row like `insert_block` (one undo step); the
    /// last one's id.
    pub fn insert_blocks(&mut self, mut blocks: Vec<Block>) -> Option<BlockId> {
        self.pasted_comments(&mut blocks);
        let mut it = blocks.into_iter();
        let mut last = self.insert_block(it.next()?);
        for b in it {
            let id = b.id;
            self.insert_after(last, b);
            last = id;
        }
        Some(last)
    }

    pub fn is_code(&self, id: BlockId) -> bool {
        self.block(id)
            .is_some_and(|b| matches!(b.kind, BlockKind::Code { .. }))
    }

    pub fn kind_of(&self, id: BlockId) -> Option<&BlockKind> {
        self.block(id).map(|b| &b.kind)
    }

    /// Enter.
    pub fn enter(&mut self) {
        self.hinted(&self.sel_ends(), Some(1), Self::enter_here)
    }

    fn enter_here(&mut self) {
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let p = self.delete_selection_inner();
        if p.block == TITLE {
            // Enter in the title moves into the body, splitting the title text.
            let tail = self.doc.title.split_off(p.offset);
            let first = self.doc.blocks.first().map(|b| b.id);
            let first_empty = self.doc.blocks.first().is_some_and(|b| {
                matches!(b.kind, BlockKind::Text) && b.text.is_empty() && b.children.is_empty()
            });
            if tail.is_empty() && first_empty {
                self.sel = Selection::caret(Pos::new(first.unwrap(), 0));
            } else {
                let b = Block::new(BlockKind::Text, tail);
                let id = b.id;
                self.doc.blocks.insert(0, b);
                self.sel = Selection::caret(Pos::new(id, 0));
            }
            return;
        }
        let Some(block) = self.block(p.block).cloned() else {
            // Atomic: add a paragraph after it.
            let b = Block::text("");
            let id = b.id;
            self.insert_after(p.block, b);
            self.sel = Selection::caret(Pos::new(id, 0));
            return;
        };
        if !block.kind.has_text() {
            let b = Block::text("");
            let id = b.id;
            self.insert_after(p.block, b);
            self.sel = Selection::caret(Pos::new(id, 0));
            return;
        }
        if let BlockKind::Code { .. } = block.kind {
            // The new line keeps the current line's indentation.
            let before = &block.text.text[..p.offset];
            let line = &before[before.rfind('\n').map_or(0, |i| i + 1)..];
            let indent: String = line
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .collect();
            let ins = format!("\n{indent}");
            self.text_mut(p.block)
                .unwrap()
                .insert_plain(p.offset, &ins, Marks::default());
            self.sel = Selection::caret(Pos::new(p.block, p.offset + ins.len()));
            return;
        }
        let empty = block.text.is_empty();
        // Empty list item / todo: outdent if nested, otherwise turn into text.
        if empty && block.kind.is_list() {
            if self.parent_is_text_block(p.block) {
                self.outdent_one(p.block);
            } else {
                self.block_mut(p.block).unwrap().kind = BlockKind::Text;
            }
            self.sel = Selection::caret(Pos::new(p.block, 0));
            return;
        }
        // Empty last paragraph inside a quote/callout exits the container.
        if empty && matches!(block.kind, BlockKind::Text) && block.children.is_empty() {
            if let Some(parent) = self.parent_of(p.block).cloned() {
                if matches!(parent.kind, BlockKind::Quote | BlockKind::Callout { .. })
                    && parent.children.last().map(|c| c.id) == Some(p.block)
                    && parent.children.len() > 1
                {
                    let b = self.remove_subtree(p.block).unwrap();
                    self.insert_after(parent.id, b);
                    self.sel = Selection::caret(Pos::new(p.block, 0));
                    return;
                }
            }
            if self.parent_is_text_block(p.block) {
                self.outdent_one(p.block);
                self.sel = Selection::caret(Pos::new(p.block, 0));
                return;
            }
        }
        let new_kind = match &block.kind {
            // Below a folded heading's section a paragraph would still be in
            // it, hidden; a heading of the same level ends the section.
            BlockKind::Heading { level, .. } if block.folded => BlockKind::Heading {
                level: *level,
                seq_auto: false,
            },
            BlockKind::Heading { .. } => BlockKind::Text,
            BlockKind::Ordered { .. } => BlockKind::Ordered { seq: None },
            BlockKind::Todo { .. } => BlockKind::Todo { done: false },
            k => k.clone(),
        };
        if p.offset == 0 && !empty {
            // Caret at start: push an empty block of the same kind above.
            let kind = match &block.kind {
                BlockKind::Heading { .. } => BlockKind::Text,
                _ => new_kind,
            };
            let mut nb = Block::new(kind, RichText::default());
            nb.align = block.align;
            self.insert_before(p.block, nb);
            self.sel = Selection::caret(Pos::new(p.block, 0));
            return;
        }
        let tail = self.text_mut(p.block).unwrap().split_off(p.offset);
        let mut nb = Block::new(
            if tail.is_empty() {
                new_kind
            } else {
                block.kind.clone().reset_for_split()
            },
            tail,
        );
        nb.align = block.align;
        if !nb.text.is_empty() {
            nb.bg = block.bg.clone();
        }
        // A first-line indent goes on with the paragraph (#625): the new one
        // starts indented too, the caret after it.
        let indent = matches!(nb.kind, BlockKind::Text)
            && block.text.text.starts_with(PARA_INDENT)
            && p.offset >= PARA_INDENT.len()
            && !nb.text.text.starts_with(PARA_INDENT);
        if indent {
            nb.text.insert_plain(0, PARA_INDENT, Marks::default());
        }
        let nid = nb.id;
        let has_kids = !block.children.is_empty() && !block.folded;
        if has_kids {
            // New item becomes the first child, like an outliner.
            self.block_mut(p.block).unwrap().children.insert(0, nb);
        } else {
            // A folded heading keeps its section: the new block goes below it.
            let after = self.fold_end(p.block);
            self.insert_after(after, nb);
        }
        self.sel = Selection::caret(Pos::new(nid, if indent { PARA_INDENT.len() } else { 0 }));
        if block.folded && matches!(block.kind, BlockKind::Heading { .. }) {
            self.continue_md_heading(nid);
        }
    }

    fn parent_is_text_block(&self, id: BlockId) -> bool {
        self.parent_of(id).is_some_and(|p| p.kind.has_text())
    }

    /// Backspace.
    pub fn backspace(&mut self) {
        self.hinted(&self.sel_ends(), Some(1), Self::backspace_here)
    }

    fn backspace_here(&mut self) {
        if !self.sel.is_collapsed() {
            self.checkpoint(EditKind::Delete);
            self.delete_selection_inner();
            return;
        }
        let p = self.sel.head;
        if p.offset > 0 {
            let start = prev_grapheme(&self.text_of(p.block).unwrap().text, p.offset);
            // An inline equation right before the caret (#765): the first Backspace selects it so
            // it isn't wiped out in one keystroke; the second Backspace deletes the selection.
            if self.equation_source(Pos::new(p.block, start)).is_some() {
                self.sel = Selection {
                    anchor: p,
                    head: Pos::new(p.block, start),
                };
                self.pending_marks = None;
                self.break_coalescing();
                return;
            }
            let from = self.generation;
            self.checkpoint(EditKind::Delete);
            let t = self.text_mut(p.block).unwrap();
            t.replace(start..p.offset, &RichText::default());
            self.sel = Selection::caret(Pos::new(p.block, start));
            if self.block_sel.is_none() {
                self.note_text(from, p.block)
            }
            return;
        }
        if p.block == TITLE {
            return;
        }
        let Some(block) = self.block(p.block).cloned() else {
            self.checkpoint(EditKind::Other);
            self.delete_atomic(p.block);
            return;
        };
        if !block.kind.has_text() {
            self.checkpoint(EditKind::Other);
            self.delete_atomic(p.block);
            return;
        }
        // Unless 退格键回到标题 is on, a plain paragraph opening the body never
        // merges into the title and the caret stays in the body (an empty one
        // goes when text follows).
        if !self.backspace_to_title
            && matches!(block.kind, BlockKind::Text)
            && !self.parent_is_text_block(p.block)
            && !self.first_in_quote(p.block)
        {
            let us = self.units();
            if let Some(i) = self.unit_index(&us, p.block) {
                if i > 0 && us[i - 1].id == TITLE && us[i].scope.is_none() {
                    if block.text.is_empty() && block.children.is_empty() {
                        if let Some(next) = us
                            .get(i + 1)
                            .filter(|u| u.text && u.scope == us[i].scope && u.id != TITLE)
                        {
                            let next = next.id;
                            self.checkpoint(EditKind::Other);
                            self.break_coalescing();
                            self.remove_subtree(p.block);
                            self.normalize();
                            self.sel = Selection::caret(Pos::new(next, 0));
                        }
                    }
                    return;
                }
            }
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        match block.kind {
            BlockKind::Text => {}
            BlockKind::Code { .. } => {
                if block.text.is_empty() {
                    self.block_mut(p.block).unwrap().kind = BlockKind::Text;
                }
                return;
            }
            _ => {
                // Non-text block at offset 0 first degrades to a paragraph.
                let b = self.block_mut(p.block).unwrap();
                b.kind = BlockKind::Text;
                return;
            }
        }
        // Indented paragraph: outdent.
        if self.parent_is_text_block(p.block) {
            self.outdent_one(p.block);
            return;
        }
        // First paragraph in a quote/callout: lift it out.
        if self.first_in_quote(p.block) {
            let parent = self.parent_of(p.block).unwrap().id;
            let b = self.remove_subtree(p.block).unwrap();
            self.insert_before(parent, b);
            self.normalize();
            return;
        }
        self.merge_into_previous(p.block);
    }

    fn first_in_quote(&self, id: BlockId) -> bool {
        self.parent_of(id).is_some_and(|q| {
            matches!(q.kind, BlockKind::Quote | BlockKind::Callout { .. })
                && q.children.first().map(|c| c.id) == Some(id)
        })
    }

    fn merge_into_previous(&mut self, id: BlockId) {
        let us = self.units();
        let Some(i) = self.unit_index(&us, id) else {
            return;
        };
        if i == 0 {
            return;
        }
        let cur = us[i];
        let prev = us[i - 1];
        // Backspace never leaves a cell. An empty first line goes
        // when a paragraph follows it in the cell, which takes the caret.
        // Once the cell is empty the table gets selected, so holding
        // Backspace inside it ends up removing the table.
        if let Some(mut p) = self.path(id) {
            if let Some(&Seg::Cell(r, c, 0)) = p.last() {
                if self.len_of(id) == 0
                    && self
                        .block(id)
                        .is_some_and(|b| b.children.is_empty() && matches!(b.kind, BlockKind::Text))
                {
                    let table = self.table_scope_at(&p);
                    *p.last_mut().unwrap() = Seg::Cell(r, c, 1);
                    match block_at(&self.doc.blocks, &p).map(|b| (b.id, b.kind.has_text())) {
                        Some((next, true)) => {
                            self.remove_subtree(id);
                            self.normalize();
                            self.sel = Selection::caret(Pos::new(next, 0));
                        }
                        Some(_) => {}
                        None => {
                            if let Some(t) = table {
                                self.select_block(t);
                            }
                        }
                    }
                }
                return;
            }
        }
        if prev.scope != cur.scope {
            // Previous unit is a cell of a table right before this block:
            // an empty paragraph disappears, then the table gets selected so
            // the next Backspace removes it.
            if let Some(t) = self.enclosing_table_in(prev.id, cur.scope) {
                if self.len_of(id) == 0
                    && self
                        .block(id)
                        .is_some_and(|b| b.children.is_empty() && matches!(b.kind, BlockKind::Text))
                {
                    self.remove_subtree(id);
                    self.normalize();
                    self.sel = Selection::caret(Pos::new(prev.id, self.len_of(prev.id)));
                } else {
                    self.sel = Selection::caret(Pos::new(id, 0));
                }
                self.select_block(t);
            }
            return;
        }
        if !prev.text {
            // Previous is atomic (divider, image...): an empty paragraph just
            // disappears, otherwise the atomic block is removed.
            if self.len_of(id) == 0 && self.block(id).is_some_and(|b| b.children.is_empty()) {
                self.remove_subtree(id);
                self.normalize();
                self.sel = Selection::caret(Pos::new(prev.id, 0));
            } else {
                self.remove_subtree(prev.id);
                self.normalize();
                self.sel = Selection::caret(Pos::new(id, 0));
            }
            return;
        }
        if self.is_code(prev.id) {
            // Don't merge text into code; just move the caret.
            self.sel = Selection::caret(Pos::new(prev.id, self.len_of(prev.id)));
            return;
        }
        let text = self.text_of(id).cloned().unwrap_or_default();
        let kids = self
            .block_mut(id)
            .map(|b| std::mem::take(&mut b.children))
            .unwrap_or_default();
        let at = self.len_of(prev.id);
        self.text_mut(prev.id).unwrap().append(&text);
        self.remove_subtree(id);
        match self.block_mut(prev.id) {
            Some(pb) if pb.kind.nests() => pb.children.extend(kids),
            _ => self.insert_all_after(prev.id, kids),
        }
        self.normalize();
        self.sel = Selection::caret(Pos::new(prev.id, at));
    }

    /// Forward delete.
    pub fn delete_forward(&mut self) {
        self.hinted(&self.sel_ends(), Some(1), Self::delete_forward_here)
    }

    fn delete_forward_here(&mut self) {
        if !self.sel.is_collapsed() {
            self.checkpoint(EditKind::Delete);
            self.delete_selection_inner();
            return;
        }
        let p = self.sel.head;
        let Some(len) = self.text_of(p.block).map(|t| t.len()) else {
            self.checkpoint(EditKind::Other);
            self.delete_atomic(p.block);
            return;
        };
        if p.offset < len {
            let from = self.generation;
            self.checkpoint(EditKind::Delete);
            let t = self.text_mut(p.block).unwrap();
            let end = next_grapheme(&t.text, p.offset);
            t.replace(p.offset..end, &RichText::default());
            if self.block_sel.is_none() {
                self.note_text(from, p.block)
            }
            return;
        }
        let us = self.units();
        let Some(i) = self.unit_index(&us, p.block) else {
            return;
        };
        let Some(next) = us.get(i + 1).copied() else {
            return;
        };
        if next.scope != us[i].scope {
            // A table follows: select it, so the next Delete removes it.
            if let Some(t) = self.enclosing_table_in(next.id, us[i].scope) {
                self.checkpoint(EditKind::Other);
                if p.block != TITLE
                    && len == 0
                    && self
                        .block(p.block)
                        .is_some_and(|b| b.children.is_empty() && matches!(b.kind, BlockKind::Text))
                {
                    self.remove_subtree(p.block);
                    self.normalize();
                    self.sel = Selection::caret(Pos::new(next.id, 0));
                }
                self.select_block(t);
            }
            return;
        }
        // Nor does Delete pull the next cell in.
        if self
            .path(next.id)
            .is_some_and(|q| matches!(q.last(), Some(Seg::Cell(_, _, 0))))
        {
            return;
        }
        self.checkpoint(EditKind::Other);
        if !next.text {
            self.remove_subtree(next.id);
            self.normalize();
            self.sel = Selection::caret(p);
            return;
        }
        if self.is_code(next.id) || self.is_code(p.block) {
            return;
        }
        self.merge_into_previous(next.id);
        self.sel = Selection::caret(p);
    }

    /// Delete to start of the visual line is GUI-dependent; this deletes to block start.
    pub fn delete_to_start(&mut self) {
        let p = self.sel.head;
        if self.sel.is_collapsed() && p.offset > 0 {
            self.sel.anchor = Pos::new(p.block, 0);
        }
        self.backspace();
    }

    pub fn delete_word_back(&mut self) {
        let p = self.sel.head;
        if self.sel.is_collapsed() && p.offset > 0 {
            let t = &self.text_of(p.block).unwrap().text;
            self.sel.anchor = Pos::new(p.block, prev_word(t, p.offset));
        }
        self.backspace();
    }

    // ---- indentation

    /// Blocks touched by the selection that are "top-most" (no ancestor also selected).
    pub fn selected_blocks(&self) -> Vec<BlockId> {
        if self.block_sel.is_some() {
            return self.block_sel_ids();
        }
        if self.cell_sel.is_some() {
            return self.cell_blocks();
        }
        // in one block, a shown one with text: that block (listing the page's units took ~6 ms at
        // each 上移块 in a million characters)
        let id = self.sel.head.block;
        if self.sel.anchor.block == id
            && id != TITLE
            && self.block(id).is_some_and(|b| b.kind.has_text())
            && !self.is_hidden(id)
        {
            return vec![id];
        }
        self.selected_blocks_listed()
    }

    /// `selected_blocks` from the page's units.
    pub(crate) fn selected_blocks_listed(&self) -> Vec<BlockId> {
        let us = self.units();
        let (s, e) = self.ordered_in(&us);
        let si = self.unit_index(&us, s.block).unwrap_or(0);
        let ei = self.unit_index(&us, e.block).unwrap_or(0);
        let ids: Vec<BlockId> = us[si..=ei]
            .iter()
            .map(|u| u.id)
            .filter(|id| *id != TITLE)
            .collect();
        // their paths only: the whole page's took ~3 ms at each 上移块 in a million characters
        let paths = ids
            .iter()
            .filter_map(|id| Some((*id, self.path(*id)?)))
            .collect();
        self.topmost_in(&ids, &paths)
    }

    pub fn indent(&mut self) {
        self.hinted(&self.sel_ends(), Some(1), Self::indent_here)
    }

    fn indent_here(&mut self) {
        let ids = self.selected_blocks();
        if ids.is_empty() {
            return;
        }
        self.checkpoint(EditKind::Other);
        for id in ids {
            self.indent_one(id);
        }
    }

    /// Whether Tab would nest `id` under its previous sibling.
    pub fn can_indent(&self, id: BlockId) -> bool {
        let Some(p) = self.path(id) else { return false };
        let i = seg_index(*p.last().unwrap());
        if i == 0 {
            return false;
        }
        let mut prev_path = p.clone();
        *prev_path.last_mut().unwrap() = with_index(*p.last().unwrap(), i - 1);
        let Some(prev) = block_at(&self.doc.blocks, &prev_path) else {
            return false;
        };
        let can_parent = prev.kind.nests();
        let me = block_at(&self.doc.blocks, &p).unwrap();
        can_parent
            && !matches!(me.kind, BlockKind::Column { .. })
            && nest_depth(&p) < MAX_NEST_DEPTH
    }

    /// Whether Shift+Tab would lift `id` out of its parent.
    pub fn can_outdent(&self, id: BlockId) -> bool {
        let Some(p) = self.path(id) else { return false };
        let Some(pp) = parent_path(&p) else {
            return false;
        };
        let Some(parent) = block_at(&self.doc.blocks, pp) else {
            return false;
        };
        parent.kind.has_text() && !matches!(p.last(), Some(Seg::Cell(..)))
    }

    fn indent_one(&mut self, id: BlockId) -> bool {
        let Some(p) = self.path(id) else { return false };
        let i = seg_index(*p.last().unwrap());
        if i == 0 {
            return false;
        }
        let mut prev_path = p.clone();
        *prev_path.last_mut().unwrap() = with_index(*p.last().unwrap(), i - 1);
        let Some(prev) = block_at(&self.doc.blocks, &prev_path) else {
            return false;
        };
        // Nestable parents: text, headings and the list kinds.
        let can_parent = matches!(
            prev.kind,
            BlockKind::Text
                | BlockKind::Heading { .. }
                | BlockKind::Bullet
                | BlockKind::Ordered { .. }
                | BlockKind::Todo { .. }
        );
        let me = block_at(&self.doc.blocks, &p).unwrap();
        if !can_parent
            || matches!(me.kind, BlockKind::Column { .. })
            || nest_depth(&p) >= MAX_NEST_DEPTH
        {
            return false;
        }
        let b = self.remove_subtree(id).unwrap();
        let prev = block_at_mut(&mut self.doc.blocks, &prev_path).unwrap();
        prev.children.push(b);
        true
    }

    pub fn outdent(&mut self) {
        self.hinted(&self.sel_ends(), Some(1), Self::outdent_here)
    }

    fn outdent_here(&mut self) {
        let ids = self.selected_blocks();
        if ids.is_empty() {
            return;
        }
        self.checkpoint(EditKind::Other);
        for id in ids.into_iter().rev() {
            self.outdent_one(id);
        }
    }

    /// Move a nested block after its parent; following siblings become its children.
    fn outdent_one(&mut self, id: BlockId) -> bool {
        let Some(p) = self.path(id) else { return false };
        let Some(pp) = parent_path(&p) else {
            return false;
        };
        let Some(parent) = block_at(&self.doc.blocks, pp) else {
            return false;
        };
        if !parent.kind.has_text() || matches!(p.last(), Some(Seg::Cell(..))) {
            return false;
        }
        let parent_id = parent.id;
        let i = seg_index(*p.last().unwrap());
        let pb = block_at_mut(&mut self.doc.blocks, pp).unwrap();
        let mut b = pb.children.remove(i);
        let following: Vec<Block> = pb.children.drain(i..).collect();
        // They stay below it: as its children, or after it when it can't hold any (code).
        let id = b.id;
        if b.kind.nests() {
            b.children.extend(following);
            self.insert_after(parent_id, b);
        } else {
            self.insert_after(parent_id, b);
            self.insert_all_after(id, following);
        }
        true
    }

    /// Whether 全文首行缩进 indents a paragraph (two full-width spaces): a
    /// plain paragraph outside table cells, quotes, callouts and list items.
    pub fn para_indent_scope(&self, id: BlockId) -> bool {
        if id == TITLE || !matches!(self.kind_of(id), Some(BlockKind::Text)) || self.is_in_table(id)
        {
            return false;
        }
        let Some(p) = self.path(id) else { return false };
        (1..p.len()).all(|n| {
            block_at(&self.doc.blocks, &p[..n]).is_some_and(|b| {
                !matches!(b.kind, BlockKind::Quote | BlockKind::Callout { .. }) && !b.kind.is_list()
            })
        })
    }

    /// How many plain paragraphs the 全文首行缩进 action applies to.
    pub fn para_indent_count(&self) -> usize {
        let mut n = 0;
        self.doc.for_each_block(|b| {
            if matches!(b.kind, BlockKind::Text)
                && !b.text.text.is_empty()
                && self.para_indent_scope(b.id)
            {
                n += 1;
            }
        });
        n
    }

    /// 全文首行缩进: every plain paragraph outside table cells, quotes,
    /// callouts and lists gets the first-line indent once, as one undo step;
    /// returns how many changed. An empty paragraph has no first line to
    /// indent and keeps its place.
    pub fn indent_all_paragraphs(&mut self) -> usize {
        let mut ids = vec![];
        self.doc.for_each_block(|b| {
            if matches!(b.kind, BlockKind::Text)
                && !b.text.text.is_empty()
                && self.para_indent_scope(b.id)
            {
                ids.push(b.id);
            }
        });
        let todo: Vec<BlockId> = ids
            .into_iter()
            .filter(|id| {
                self.text_of(*id)
                    .is_some_and(|t| !t.text.starts_with(PARA_INDENT))
            })
            .collect();
        if todo.is_empty() {
            return 0;
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        for id in &todo {
            let Some(marks) = self.text_of(*id).map(|t| t.marks_at(0)) else {
                continue;
            };
            if let Some(text) = self.text_mut(*id) {
                text.insert_plain(0, PARA_INDENT, marks);
            }
        }
        // The indent moves the characters after it right; keep the selection on
        // its own characters (the fuzz test caught it going off the text).
        for p in [&mut self.sel.anchor, &mut self.sel.head] {
            if todo.contains(&p.block) && p.offset > 0 {
                p.offset += PARA_INDENT.len();
            }
        }
        todo.len()
    }

    /// Numbering is scoped to siblings, including lists inside cells and containers.
    pub fn ordered_number_options(&self, id: BlockId) -> Option<(u32, Option<u32>)> {
        let path = self.path(id)?;
        let (list, i) = siblings_at(&self.doc.blocks, &path)?;
        if !matches!(list[i].kind, BlockKind::Ordered { .. }) {
            return None;
        }
        let previous = (0..i)
            .rev()
            .find(|j| matches!(list[*j].kind, BlockKind::Ordered { .. }));
        Some((
            ordered_number(list, i),
            previous.map(|j| ordered_number(list, j).saturating_add(1)),
        ))
    }

    pub fn set_ordered_number(&mut self, id: BlockId, value: u32, continue_previous: bool) {
        if value == 0 || self.ordered_number_options(id).is_none() {
            return;
        }
        let seq = if continue_previous {
            let Some(path) = self.path(id) else { return };
            let Some((list, i)) = siblings_at(&self.doc.blocks, &path) else {
                return;
            };
            if i > 0 && matches!(list[i - 1].kind, BlockKind::Ordered { .. }) {
                None
            } else {
                Some(value)
            }
        } else {
            Some(value)
        };
        self.checkpoint(EditKind::Other);
        if let Some(b) = self.block_mut(id) {
            b.kind = BlockKind::Ordered { seq };
        }
        self.break_coalescing();
    }

    // ---- block kind changes

    pub fn turn_into(&mut self, ids: &[BlockId], kind: BlockKind) {
        self.hinted(ids, Some(1), |c| c.turn_into_here(ids, kind))
    }

    fn turn_into_here(&mut self, ids: &[BlockId], kind: BlockKind) {
        let ids: Vec<BlockId> = ids.iter().copied().filter(|id| *id != TITLE).collect();
        if ids.is_empty() {
            return;
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        if matches!(kind, BlockKind::Quote | BlockKind::Callout { .. }) {
            self.wrap_blocks(&ids, kind);
        } else {
            for id in &ids {
                self.turn_one(*id, kind.clone());
            }
            if let [id] = ids.as_slice() {
                if self.sel.head.block == *id && matches!(kind, BlockKind::Heading { .. }) {
                    self.continue_md_heading(*id);
                }
            }
        }
        self.normalize();
        self.fix_selection();
    }

    /// Keyboard turn-into toggles: when every target already has the kind,
    /// it goes back to plain text (or leaves the quote).
    pub fn toggle_turn_into(&mut self, ids: &[BlockId], kind: BlockKind) {
        let same = |k: &BlockKind| match (k, &kind) {
            (BlockKind::Heading { level: a, .. }, BlockKind::Heading { level: b, .. }) => a == b,
            (a, b) => std::mem::discriminant(a) == std::mem::discriminant(b),
        };
        let already = !ids.is_empty()
            && ids.iter().all(|id| match kind {
                BlockKind::Quote => self
                    .parent_of(*id)
                    .is_some_and(|p| matches!(p.kind, BlockKind::Quote)),
                _ => self.kind_of(*id).is_some_and(same),
            });
        if !already {
            self.turn_into(ids, kind);
        } else if matches!(kind, BlockKind::Quote) {
            self.checkpoint(EditKind::Other);
            for id in ids {
                self.lift_out_of_container(*id);
            }
            self.normalize();
            self.fix_selection();
        } else {
            self.turn_into(ids, BlockKind::Text);
        }
    }

    /// Move a container's children out in place of it.
    pub fn unwrap_container(&mut self, children: &[BlockId]) {
        self.hinted(children, Some(1), |c| c.unwrap_container_here(children))
    }

    fn unwrap_container_here(&mut self, children: &[BlockId]) {
        self.checkpoint(EditKind::Other);
        for c in children {
            self.lift_out_of_container(*c);
        }
        self.normalize();
        self.fix_selection();
    }

    /// Wrap runs of adjacent sibling blocks into one quote / callout each.
    fn wrap_blocks(&mut self, ids: &[BlockId], kind: BlockKind) {
        let disc = std::mem::discriminant(&kind);
        // Blocks already inside the same kind of container stay put.
        let ids: Vec<BlockId> = ids
            .iter()
            .copied()
            .filter(|id| {
                !self
                    .parent_of(*id)
                    .is_some_and(|p| std::mem::discriminant(&p.kind) == disc)
            })
            .filter(|id| {
                !(disc == std::mem::discriminant(&BlockKind::Quote)
                    && self
                        .kind_of(*id)
                        .is_some_and(|k| matches!(k, BlockKind::Quote | BlockKind::Table(_))))
            })
            .collect();
        let mut groups: Vec<Vec<BlockId>> = vec![];
        let mut last: Option<Path> = None;
        for id in ids {
            let Some(p) = self.path(id) else { continue };
            let adjacent = last.as_ref().is_some_and(|l| {
                l.len() == p.len()
                    && l[..l.len() - 1] == p[..p.len() - 1]
                    // (the next in the same list: a table's next cell is another)
                    && with_index(*l.last().unwrap(), seg_index(*l.last().unwrap()) + 1) == *p.last().unwrap()
            });
            if adjacent {
                groups.last_mut().unwrap().push(id);
            } else {
                groups.push(vec![id]);
            }
            last = Some(p);
        }
        for g in groups {
            let p = self.path(g[0]).unwrap();
            let (list, i) = container_mut(&mut self.doc.blocks, &p).unwrap();
            let inner: Vec<Block> = list.drain(i..i + g.len()).collect();
            list.insert(
                i,
                Block::new(kind.clone(), RichText::default()).with_children(inner),
            );
        }
    }

    /// Move a block out of its quote / callout, splitting the container when
    /// the block sits in the middle.
    fn lift_out_of_container(&mut self, id: BlockId) {
        let Some(parent) = self.parent_of(id).cloned() else {
            return;
        };
        if !matches!(parent.kind, BlockKind::Quote | BlockKind::Callout { .. }) {
            return;
        }
        let i = parent.children.iter().position(|c| c.id == id).unwrap();
        let pp = self.path(parent.id).unwrap();
        let (list, k) = container_mut(&mut self.doc.blocks, &pp).unwrap();
        let mut before = list.remove(k);
        let kind = before.kind.clone();
        let mut after_kids = before.children.split_off(i);
        let me = after_kids.remove(0);
        let mut at = k;
        if !before.children.is_empty() {
            list.insert(at, before);
            at += 1;
        }
        list.insert(at, me);
        if !after_kids.is_empty() {
            let mut rest = Block::new(kind, RichText::default());
            rest.children = after_kids;
            list.insert(at + 1, rest);
        }
    }

    /// Markdown stores the number as editable text. Only a newly made, empty
    /// heading continues a sequence; never rewrite an existing heading on load.
    fn continue_md_heading(&mut self, id: BlockId) {
        if !self.markdown || !self.sel.is_collapsed() {
            return;
        }
        let Some(b) = self.block(id) else { return };
        let BlockKind::Heading {
            level,
            seq_auto: false,
        } = b.kind
        else {
            return;
        };
        if !b.text.is_empty() {
            return;
        }
        let Some((siblings, i)) = self
            .path(id)
            .and_then(|p| siblings_at(&self.doc.blocks, &p))
        else {
            return;
        };
        let Some(previous) = siblings[..i]
            .iter()
            .rev()
            .find(|b| matches!(b.kind, BlockKind::Heading { level: l, .. } if l <= level))
        else {
            return;
        };
        if !matches!(previous.kind, BlockKind::Heading { level: l, .. } if l == level) {
            return;
        }
        let Some((marker, _)) = previous.text.text.split_once([' ', '\t']) else {
            return;
        };
        let digits = marker.trim_end_matches(['.', '。']);
        let suffix = &marker[digits.len()..];
        if !matches!(suffix, "." | "。") && !(suffix.is_empty() && digits.contains('.')) {
            return;
        }
        if !digits
            .split('.')
            .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        {
            return;
        }
        let last = digits.rsplit('.').next().unwrap_or_default();
        let Some(next) = last.parse::<u32>().ok().and_then(|n| n.checked_add(1)) else {
            return;
        };
        let width = last.len();
        let prefix = format!("{}{next:0width$}{suffix} ", &digits[..digits.len() - width]);
        if let Some(text) = self.text_mut(id) {
            text.insert_plain(0, &prefix, Marks::default());
            self.sel = Selection::caret(Pos::new(id, prefix.len()));
        }
    }

    fn turn_one(&mut self, id: BlockId, kind: BlockKind) {
        if id == TITLE {
            return;
        }
        match kind {
            BlockKind::Quote | BlockKind::Callout { .. } => {
                // Already inside such a container? Then nothing to do.
                if self.parent_of(id).is_some_and(|p| {
                    std::mem::discriminant(&p.kind) == std::mem::discriminant(&kind)
                }) {
                    return;
                }
                let Some(p) = self.path(id) else { return };
                let (list, i) = container_mut(&mut self.doc.blocks, &p).unwrap();
                let inner = list.remove(i);
                let wrapper = Block::new(kind, RichText::default()).with_children(vec![inner]);
                list.insert(i, wrapper);
            }
            k => {
                // Turning a block inside a quote/callout into plain text keeps it there.
                let Some(b) = self.block_mut(id) else { return };
                if !b.kind.has_text() {
                    return;
                }
                let anchors = crate::qdoc::comments::ids_on(b);
                let to_code = matches!(k, BlockKind::Code { .. })
                    && !matches!(b.kind, BlockKind::Code { .. });
                if let BlockKind::Code { .. } = k {
                    b.text = RichText::plain(b.text.plain_text());
                }
                // A folded heading hides its section, a code block its code, any other fold just the
                // children: drop the fold rather than hide or reveal something else.
                if matches!(b.kind, BlockKind::Heading { .. })
                    != matches!(k, BlockKind::Heading { .. })
                    || matches!(b.kind, BlockKind::Code { .. })
                        != matches!(k, BlockKind::Code { .. })
                {
                    b.folded = false;
                }
                // Headings, lists and text can all hold children, so the
                // subtree stays attached; a code block can't, its children follow it instead.
                b.kind = k;
                // 评论 stay on it: a code block's on the whole block, words again once it is text.
                if to_code || !b.comments.is_empty() {
                    crate::qdoc::comments::refit(b, &anchors)
                }
                if !b.kind.nests() {
                    let kids = std::mem::take(&mut b.children);
                    self.insert_all_after(id, kids);
                }
            }
        }
    }

    pub fn set_align(&mut self, ids: &[BlockId], align: Align) {
        self.checkpoint(EditKind::Other);
        for id in ids {
            if let Some(b) = self.block_mut(*id) {
                b.align = align;
            }
        }
    }

    pub fn set_block_bg(&mut self, ids: &[BlockId], bg: Option<ColorName>) {
        self.hinted(ids, Some(1), |c| c.set_block_bg_here(ids, bg))
    }

    fn set_block_bg_here(&mut self, ids: &[BlockId], bg: Option<ColorName>) {
        self.checkpoint(EditKind::Other);
        for id in ids {
            if let Some(b) = self.block_mut(*id) {
                if b.kind.takes_bg() {
                    b.bg = bg.clone();
                }
            }
        }
    }

    pub fn toggle_todo(&mut self, id: BlockId) {
        self.hinted(&[id], Some(1), |c| c.toggle_todo_here(id))
    }

    fn toggle_todo_here(&mut self, id: BlockId) {
        self.checkpoint(EditKind::Other);
        if let Some(b) = self.block_mut(id) {
            if let BlockKind::Todo { done } = &mut b.kind {
                *done = !*done;
            }
        }
    }

    /// What folds: headings always; paragraphs with children; list
    /// and todo items with children (or still marked folded). Never inside a
    /// table or a callout.
    pub fn can_fold(&self, id: BlockId) -> bool {
        let Some(p) = self.path(id) else { return false };
        if p.iter().any(|s| matches!(s, Seg::Cell(..)))
            || (1..p.len()).any(|k| {
                block_at(&self.doc.blocks, &p[..k])
                    .is_some_and(|a| matches!(a.kind, BlockKind::Callout { .. }))
            })
        {
            return false;
        }
        let Some(b) = block_at(&self.doc.blocks, &p) else {
            return false;
        };
        match b.kind {
            BlockKind::Heading { .. } => true,
            BlockKind::Text => !b.children.is_empty(),
            BlockKind::Bullet | BlockKind::Ordered { .. } | BlockKind::Todo { .. } => {
                !b.children.is_empty() || b.folded
            }
            _ => false,
        }
    }

    /// `folded` is part of the document (a single transaction).
    pub fn toggle_fold(&mut self, id: BlockId) {
        self.generation += 1;
        self.dirty = true;
        if let Some(b) = self.block_mut(id) {
            b.folded = !b.folded;
        }
        self.fix_selection_after_fold(id);
    }

    /// Folds or opens a code block (saved like any fold, outside the edit
    /// history). A caret inside the code it hides leaves for the block itself.
    /// Returns whether anything changed.
    pub fn set_code_folded(&mut self, id: BlockId, folded: bool) -> bool {
        if !self
            .block(id)
            .is_some_and(|b| matches!(b.kind, BlockKind::Code { .. }) && b.folded != folded)
        {
            return false;
        }
        let Some(b) = self.block_mut(id) else {
            return false;
        };
        b.folded = folded;
        self.generation += 1;
        self.dirty = true;
        if folded
            && self.block_sel.is_none()
            && (self.sel.head.block == id || self.sel.anchor.block == id)
        {
            self.select_block(id);
        }
        true
    }

    /// The last block a folded heading hides (itself when nothing is hidden),
    /// so content added "after" it lands below the folded section.
    pub fn fold_end(&self, id: BlockId) -> BlockId {
        let Some(b) = self.block(id) else { return id };
        let BlockKind::Heading { level, .. } = b.kind else {
            return id;
        };
        if !b.folded {
            return id;
        }
        let Some(p) = self.path(id) else { return id };
        let Some((list, i)) = siblings_at(&self.doc.blocks, &p) else {
            return id;
        };
        list[i + 1..]
            .iter()
            .take_while(|s| !matches!(s.kind, BlockKind::Heading { level: l, .. } if l <= level))
            .last()
            .map(|s| s.id)
            .unwrap_or(id)
    }

    /// Unfolds whatever hides `id`: folded ancestors, and folded headings
    /// above it in the same list.
    pub fn unfold_to(&mut self, id: BlockId) {
        self.generation += 1;
        // Fold state is saved with the document, so opening one is an edit.
        fn go(list: &mut [Block], id: BlockId, changed: &mut bool) {
            let Some(i) = list
                .iter()
                .position(|b| find_path(std::slice::from_ref(b), id).is_some())
            else {
                return;
            };
            loop {
                let mut hider: Option<(u8, usize)> = None;
                for (j, b) in list[..i].iter().enumerate() {
                    if let BlockKind::Heading { level, .. } = b.kind {
                        if hider.is_some_and(|(l, _)| level <= l) {
                            hider = None;
                        }
                        if hider.is_none() && b.folded {
                            hider = Some((level, j));
                        }
                    }
                }
                if let (Some((l, _)), BlockKind::Heading { level, .. }) = (hider, &list[i].kind) {
                    if *level <= l {
                        hider = None;
                    }
                }
                match hider {
                    Some((_, j)) => {
                        list[j].folded = false;
                        *changed = true;
                    }
                    None => break,
                }
            }
            if list[i].id != id {
                let b = &mut list[i];
                *changed |= b.folded;
                b.folded = false;
                go(&mut b.children, id, changed);
                if let BlockKind::Table(t) = &mut b.kind {
                    t.rows
                        .iter_mut()
                        .flatten()
                        .for_each(|cell| go(&mut cell.blocks, id, changed));
                }
            }
        }
        let mut changed = false;
        go(&mut self.doc.blocks, id, &mut changed);
        self.dirty |= changed;
    }

    /// Whether folding hides `id` (block_order's rule, without walking the
    /// whole document): a folded ancestor, or a folded heading above it or
    /// above an ancestor with no heading at its level or higher in between.
    pub fn is_hidden(&self, id: BlockId) -> bool {
        let Some(p) = self.path(id) else { return false };
        for n in 1..=p.len() {
            let Some((list, i)) = siblings_at(&self.doc.blocks, &p[..n]) else {
                return false;
            };
            if n < p.len() && list[i].folded {
                return true;
            }
            let mut stop = match list[i].kind {
                BlockKind::Heading { level, .. } => level,
                _ => u8::MAX,
            };
            for b in list[..i].iter().rev() {
                if let BlockKind::Heading { level, .. } = b.kind {
                    if level < stop {
                        if b.folded {
                            return true;
                        }
                        stop = level;
                    }
                }
            }
        }
        false
    }

    /// Unfolds whatever hides either end of the (block) selection, so no
    /// command leaves it out of sight (indenting under a folded section,
    /// lifting a folded heading out of its parent, ...).
    pub fn reveal_caret(&mut self) {
        let ends = match self.block_sel {
            Some(bs) => [bs.anchor, bs.head],
            None => [self.sel.anchor.block, self.sel.head.block],
        };
        for id in ends {
            if id != TITLE && self.is_hidden(id) {
                self.unfold_to(id);
            }
        }
    }

    fn fix_selection_after_fold(&mut self, id: BlockId) {
        let us = self.units();
        if let Some(bs) = self.block_sel {
            // A block selection reaching into what just got hidden is dropped.
            let shown = self.block_order(true);
            if !shown.contains(&bs.anchor) || !shown.contains(&bs.head) {
                self.block_sel = None;
                self.sel = Selection::caret(Pos::new(id, self.len_of(id)));
            }
        }
        if !us.iter().any(|u| u.id == self.sel.head.block)
            || !us.iter().any(|u| u.id == self.sel.anchor.block)
        {
            // The caret got hidden: move it to the end of the folded block.
            self.sel = Selection::caret(Pos::new(id, self.len_of(id)));
            self.fix_selection();
        }
    }

    /// Insert a new block after the caret block (or replace it when it's an
    /// empty paragraph), returning its id.
    pub fn insert_block(&mut self, b: Block) -> BlockId {
        self.hinted(&self.sel_ends(), Some(1), |c| c.insert_block_here(b))
    }

    fn insert_block_here(&mut self, b: Block) -> BlockId {
        self.checkpoint(EditKind::Other);
        let id = b.id;
        let at = self.sel.head.block;
        let replace = at != TITLE
            && self.block(at).is_some_and(|x| {
                matches!(x.kind, BlockKind::Text) && x.text.is_empty() && x.children.is_empty()
            });
        if replace {
            let p = self.path(at).unwrap();
            let (list, i) = container_mut(&mut self.doc.blocks, &p).unwrap();
            list[i] = b;
        } else {
            self.insert_after(at, b);
        }
        id
    }

    /// Make sure something editable follows `id` (used after inserting atomic blocks).
    pub fn ensure_paragraph_after(&mut self, id: BlockId) -> BlockId {
        let us = self.units();
        let i = self.unit_index(&us, id);
        if let Some(i) = i {
            if let Some(n) = us.get(i + 1) {
                if n.text && n.scope == us[i].scope && self.cell_of(n.id) == self.cell_of(id) {
                    return n.id;
                }
            }
        }
        // In a cell the next unit may be the next cell's (#602): the line goes in this cell, as Feishu's.
        let b = Block::text("");
        let nid = b.id;
        self.insert_after(id, b);
        nid
    }

    /// A new empty paragraph right after `id` (undoable), returning its id.
    pub fn insert_paragraph_after(&mut self, id: BlockId) -> BlockId {
        self.hinted(&[id], Some(1), |c| c.insert_paragraph_after_here(id))
    }

    fn insert_paragraph_after_here(&mut self, id: BlockId) -> BlockId {
        self.checkpoint(EditKind::Other);
        let b = Block::text("");
        let nid = b.id;
        self.insert_after(id, b);
        nid
    }

    pub fn delete_block(&mut self, id: BlockId) {
        self.hinted(&[id], Some(1), |c| c.delete_block_here(id))
    }

    fn delete_block_here(&mut self, id: BlockId) {
        self.checkpoint(EditKind::Other);
        let us = self.units();
        let i = self.unit_index(&us, id).unwrap_or(0);
        self.remove_subtree(id);
        self.normalize();
        let us2 = self.units();
        let target = us2
            .get(i.min(us2.len() - 1).max(1))
            .or(us2.last())
            .map(|u| u.id)
            .unwrap_or(TITLE);
        self.sel = Selection::caret(Pos::new(target, 0));
    }

    /// Move block `id` before/after `target` (drag and drop).
    pub fn move_block(&mut self, id: BlockId, target: BlockId, after: bool) {
        self.hinted(&[id, target], None, |c| {
            c.move_block_here(id, target, after)
        })
    }

    fn move_block_here(&mut self, id: BlockId, target: BlockId, after: bool) {
        if id == target {
            return;
        }
        // Can't drop a block inside itself.
        if let (Some(p), Some(t)) = (self.path(id), self.path(target)) {
            if t.starts_with(&p) {
                return;
            }
        }
        self.checkpoint(EditKind::Other);
        // in the same list: the blocks between turned round in place (taken out and put back, the
        // blocks after both moved twice: ~1 ms each in a million characters)
        let mut rotated = false;
        if let (Some(p), Some(t)) = (self.path(id), self.path(target)) {
            if p.len() == t.len() && p[..p.len() - 1] == t[..t.len() - 1] {
                if let Some((i, j)) = same_list(*p.last().unwrap(), *t.last().unwrap()) {
                    if let Some((list, _)) = container_mut(&mut self.doc.blocks, &p) {
                        let j = if after { j + 1 } else { j };
                        if i < j {
                            list[i..j].rotate_left(1)
                        } else {
                            list[j..=i].rotate_right(1)
                        }
                        rotated = true;
                    }
                }
            }
        }
        if !rotated {
            let Some(b) = self.remove_subtree(id) else {
                return;
            };
            if after {
                self.insert_after(target, b)
            } else {
                self.insert_before(target, b)
            }
        }
        self.normalize();
        self.fix_selection();
    }

    /// Drag and drop: move `ids` (top-most blocks, document order) next to
    /// `target` or in as its first children. False when nothing would change.
    pub fn move_blocks(&mut self, ids: &[BlockId], target: BlockId, place: DropPlace) -> bool {
        self.hinted(&[ids, &[target]].concat(), None, |c| {
            c.move_blocks_here(ids, target, place)
        })
    }

    fn move_blocks_here(&mut self, ids: &[BlockId], target: BlockId, place: DropPlace) -> bool {
        let Some(tp) = self.path(target) else {
            return false;
        };
        if ids
            .iter()
            .any(|id| self.path(*id).is_none_or(|p| tp.starts_with(&p)))
        {
            return false;
        }
        if place == DropPlace::FirstChild && !self.holds_dropped(target) {
            return false;
        }
        let before = self.doc.blocks.clone();
        let blocks: Vec<Block> = ids
            .iter()
            .filter_map(|id| self.remove_subtree(*id))
            .collect();
        let first = blocks.first().map(|b| b.id);
        match place {
            DropPlace::Before => blocks
                .into_iter()
                .for_each(|b| self.insert_before(target, b)),
            DropPlace::After => self.insert_all_after(target, blocks),
            DropPlace::FirstChild => {
                if let Some(t) = self.block_mut(target) {
                    t.children.splice(0..0, blocks);
                }
            }
        }
        if self.doc.blocks == before || first.is_none() {
            self.doc.blocks = before;
            return false;
        }
        let after = std::mem::replace(&mut self.doc.blocks, before);
        self.checkpoint(EditKind::Other);
        self.doc.blocks = after;
        self.normalize();
        self.fix_selection();
        // A selection reaching into the moved blocks may now cross into or out of a table.
        let us = self.units();
        let scope = |id| us.iter().find(|u| u.id == id).map(|u| u.scope);
        if scope(self.sel.anchor.block) != scope(self.sel.head.block) {
            self.sel = Selection::caret(self.sel.head);
        }
        true
    }

    /// Only text blocks and the containers a drop can open hold children.
    fn holds_dropped(&self, id: BlockId) -> bool {
        self.kind_of(id).is_some_and(|k| {
            k.nests()
                || matches!(
                    k,
                    BlockKind::Quote | BlockKind::Callout { .. } | BlockKind::Column { .. }
                )
        })
    }

    /// Side drops accept a single image and a root image or an existing grid column.
    pub fn can_move_image_beside(&self, image: BlockId, target: BlockId) -> bool {
        image != target
            && matches!(self.kind_of(image), Some(BlockKind::Image { .. }))
            && self.takes_images_beside(target)
    }

    /// Whether a picture can go beside `target`: a picture at the top level, or in a row
    /// with a column to spare.
    pub fn takes_images_beside(&self, target: BlockId) -> bool {
        if !matches!(self.kind_of(target), Some(BlockKind::Image { .. })) {
            return false;
        }
        match self.parent_of(target) {
            None => true,
            Some(col) if matches!(col.kind, BlockKind::Column { .. }) => {
                self.parent_of(col.id).is_some_and(|grid| {
                    matches!(grid.kind, BlockKind::Grid) && grid.children.len() < MAX_COLUMNS
                })
            }
            _ => false,
        }
    }

    /// Move an image to a neighbouring column, creating a grid when needed.
    /// The image id, dimensions and caption survive, and the entire move undoes once.
    pub fn move_image_beside(&mut self, image: BlockId, target: BlockId, before: bool) -> bool {
        if !self.can_move_image_beside(image, target) {
            return false;
        }
        self.checkpoint(EditKind::Other);
        self.place_image_beside(image, target, before);
        self.normalize();
        self.clear_block_sel();
        self.cell_sel = None;
        self.sel = Selection::caret(Pos::new(image, 0));
        self.fix_selection();
        true
    }

    /// New pictures (dropped files) beside `target`, in their order, as one edit: a row
    /// made or widened as `move_image_beside` does. Those past the row's last column go
    /// after it. False (nothing changed) unless `target` is a picture a row can take.
    pub fn insert_images_beside(
        &mut self,
        blocks: Vec<Block>,
        target: BlockId,
        before: bool,
    ) -> bool {
        if blocks.is_empty()
            || !blocks
                .iter()
                .all(|b| matches!(b.kind, BlockKind::Image { .. }))
        {
            return false;
        }
        let Some(first) = blocks.first().map(|b| b.id) else {
            return false;
        };
        if !self.takes_images_beside(target) {
            return false;
        }
        self.checkpoint(EditKind::Other);
        let ids: Vec<BlockId> = blocks.iter().map(|b| b.id).collect();
        self.insert_all_after(target, blocks);
        let mut anchor = target;
        for (i, &id) in ids.iter().enumerate() {
            let side = i == 0 && before;
            if !self.can_move_image_beside(id, anchor) {
                break;
            }
            self.place_image_beside(id, anchor, side);
            anchor = id;
        }
        self.normalize();
        self.clear_block_sel();
        self.cell_sel = None;
        self.sel = Selection::caret(Pos::new(*ids.last().unwrap_or(&first), 0));
        self.fix_selection();
        true
    }

    /// Inside a column (of a 分栏 or a row of pictures), where no grid may go.
    pub fn in_columns(&self, id: BlockId) -> bool {
        let mut at = id;
        while let Some(p) = self.parent_of(at) {
            if matches!(p.kind, BlockKind::Column { .. }) {
                return true;
            }
            at = p.id;
        }
        false
    }

    /// A heading's section in its list (#582): it and the blocks after it up to the next
    /// heading as high or higher. Empty for anything but a heading.
    pub fn section_ids(&self, id: BlockId) -> Vec<BlockId> {
        let Some(&BlockKind::Heading { level, .. }) = self.kind_of(id) else {
            return vec![];
        };
        if self.is_in_table(id) {
            return vec![id];
        }
        let list: &[Block] = match self.parent_of(id) {
            None => &self.doc.blocks,
            Some(b) => &b.children,
        };
        let Some(i) = list.iter().position(|b| b.id == id) else {
            return vec![];
        };
        let mut out = vec![id];
        for b in &list[i + 1..] {
            if matches!(b.kind, BlockKind::Heading { level: l, .. } if l <= level) {
                break;
            }
            out.push(b.id);
        }
        out
    }

    /// The outline's drag and drop (#582): heading `id` and its section move before or after
    /// `target`'s section at `target`'s level, or `Inside` it as its last subsection a level
    /// deeper; the headings in the section shift by as many levels (1–9). One undo step;
    /// false when nothing would change.
    pub fn move_section(&mut self, id: BlockId, target: BlockId, place: SectionPlace) -> bool {
        let ids = self.section_ids(id);
        let (Some(&BlockKind::Heading { level, .. }), Some(&BlockKind::Heading { level: tl, .. })) =
            (self.kind_of(id), self.kind_of(target))
        else {
            return false;
        };
        let Some(tp) = self.path(target) else {
            return false;
        };
        if ids
            .iter()
            .any(|m| self.path(*m).is_some_and(|p| tp.starts_with(&p)))
        {
            return false;
        }
        let to = match place {
            SectionPlace::Inside => (tl + 1).min(9),
            _ => tl,
        };
        let delta = to as i32 - level as i32;
        let anchor = match place {
            SectionPlace::Before => None,
            _ => self
                .section_ids(target)
                .into_iter()
                .rev()
                .find(|t| !ids.contains(t)),
        };
        let before = self.doc.blocks.clone();
        let mut blocks: Vec<Block> = ids.iter().filter_map(|i| self.remove_subtree(*i)).collect();
        fn shift(list: &mut [Block], delta: i32) {
            for b in list {
                if let BlockKind::Heading { level, .. } = &mut b.kind {
                    *level = (*level as i32 + delta).clamp(1, 9) as u8;
                }
                shift(&mut b.children, delta);
            }
        }
        shift(&mut blocks, delta);
        match anchor {
            None => blocks
                .into_iter()
                .for_each(|b| self.insert_before(target, b)),
            Some(a) => self.insert_all_after(a, blocks),
        }
        if self.doc.blocks == before {
            self.doc.blocks = before;
            return false;
        }
        let after = std::mem::replace(&mut self.doc.blocks, before);
        self.checkpoint(EditKind::Other);
        self.doc.blocks = after;
        self.normalize();
        self.clear_block_sel();
        self.fix_selection();
        true
    }

    /// Whether `ids` (top-most blocks, document order) can be dropped beside `target` as a
    /// column of their own, as in Feishu: beside a block at the top level (the two become a
    /// row of columns) or one in a column of a row with a column to spare (a new column next
    /// to its own). Rows don't go inside rows, and a block doesn't go beside itself or
    /// what it holds.
    pub fn can_move_beside(&self, ids: &[BlockId], target: BlockId) -> bool {
        let Some(tp) = self.path(target) else {
            return false;
        };
        if ids.is_empty()
            || matches!(
                self.kind_of(target),
                None | Some(BlockKind::Grid | BlockKind::Column { .. })
            )
        {
            return false;
        }
        if ids.iter().any(|id| {
            matches!(
                self.kind_of(*id),
                None | Some(BlockKind::Grid | BlockKind::Column { .. })
            ) || self.path(*id).is_none_or(|p| tp.starts_with(&p))
        }) {
            return false;
        }
        match self.parent_of(target) {
            None => true,
            Some(col) if matches!(col.kind, BlockKind::Column { .. }) => {
                self.parent_of(col.id).is_some_and(|grid| {
                    // A column the move empties makes room.
                    let emptied = grid
                        .children
                        .iter()
                        .filter(|c| c.children.iter().all(|b| ids.contains(&b.id)))
                        .count();
                    matches!(grid.kind, BlockKind::Grid)
                        && grid.children.len() - emptied < MAX_COLUMNS
                })
            }
            _ => false,
        }
    }

    /// Drag and drop beside a block (see `can_move_beside`): `ids` move into a new column
    /// before or after `target`'s, made into a row first when it has none, as one edit.
    pub fn move_beside(&mut self, ids: &[BlockId], target: BlockId, before: bool) -> bool {
        self.hinted(&[ids, &[target]].concat(), None, |c| {
            c.move_beside_here(ids, target, before)
        })
    }

    fn move_beside_here(&mut self, ids: &[BlockId], target: BlockId, before: bool) -> bool {
        if !self.can_move_beside(ids, target) {
            return false;
        }
        self.checkpoint(EditKind::Other);
        let blocks: Vec<Block> = ids
            .iter()
            .filter_map(|id| self.remove_subtree(*id))
            .collect();
        self.place_beside(blocks, target, before);
        self.normalize();
        self.clear_block_sel();
        self.cell_sel = None;
        if let Some(&first) = ids.first() {
            self.sel = Selection::caret(Pos::new(first, 0));
        }
        self.fix_selection();
        true
    }

    /// `move_image_beside` without the checkpoint, the normalizing or the caret.
    fn place_image_beside(&mut self, image: BlockId, target: BlockId, before: bool) {
        let moved = self.remove_subtree(image).unwrap();
        self.place_beside(vec![moved], target, before);
    }

    /// `blocks` (already out of the document) as a new column beside `target`'s, or with
    /// `target` made into a row of two halves.
    fn place_beside(&mut self, blocks: Vec<Block>, target: BlockId, before: bool) {
        let column = self
            .parent_of(target)
            .filter(|c| matches!(c.kind, BlockKind::Column { .. }))
            .map(|b| b.id);
        let grid = column.and_then(|col| self.parent_of(col).map(|b| b.id));
        let new_column =
            Block::new(BlockKind::Column { ratio: 0.5 }, RichText::default()).with_children(blocks);
        if let (Some(grid), Some(column)) = (grid, column) {
            let g = self.block_mut(grid).unwrap();
            let at = g.children.iter().position(|c| c.id == column).unwrap() + usize::from(!before);
            let ratio = 1. / (g.children.len() as f32 + 1.);
            for col in &mut g.children {
                if let BlockKind::Column { ratio: r } = &mut col.kind {
                    *r *= 1. - ratio;
                }
            }
            let mut new_column = new_column;
            new_column.kind = BlockKind::Column { ratio };
            g.children.insert(at, new_column);
        } else {
            let grid = Block::new(BlockKind::Grid, RichText::default());
            let slot = self.block_mut(target).unwrap();
            let original = std::mem::replace(slot, grid);
            let old_column = Block::new(BlockKind::Column { ratio: 0.5 }, RichText::default())
                .with_children(vec![original]);
            slot.children = if before {
                vec![new_column, old_column]
            } else {
                vec![old_column, new_column]
            };
        }
    }

    /// The whole document swapped for `doc` (a version from elsewhere restored), as one edit that
    /// ⌘Z takes back; the caret goes to the start.
    pub fn replace_document(&mut self, doc: Document) {
        self.checkpoint(EditKind::Other);
        // The icon is file-level meta (see `restore`), so it stays as it is.
        self.doc.title = doc.title;
        self.doc.cover = doc.cover;
        self.doc.blocks = doc.blocks;
        if self.doc.blocks.is_empty() {
            self.doc.blocks.push(Block::text(""));
        }
        self.normalize();
        self.clear_block_sel();
        self.cell_sel = None;
        self.sel = Selection::caret(Pos::new(TITLE, 0));
        self.fix_selection();
    }

    /// New blocks (dropped files) placed relative to `target`, as one edit; into one
    /// that holds no children (a picture, code), after it.
    pub fn insert_blocks_at(&mut self, blocks: Vec<Block>, target: BlockId, place: DropPlace) {
        self.hinted(&[target], Some(1), |c| {
            c.insert_blocks_at_here(blocks, target, place)
        })
    }

    fn insert_blocks_at_here(&mut self, mut blocks: Vec<Block>, target: BlockId, place: DropPlace) {
        if blocks.is_empty() || self.path(target).is_none() {
            return;
        }
        self.pasted_comments(&mut blocks);
        let place = if place == DropPlace::FirstChild && !self.holds_dropped(target) {
            DropPlace::After
        } else {
            place
        };
        self.checkpoint(EditKind::Other);
        match place {
            DropPlace::Before => blocks
                .into_iter()
                .for_each(|b| self.insert_before(target, b)),
            DropPlace::After => self.insert_all_after(target, blocks),
            DropPlace::FirstChild => {
                if let Some(t) = self.block_mut(target) {
                    t.children.splice(0..0, blocks);
                }
            }
        }
        self.normalize();
    }

    pub fn column_ratios(&self, grid: BlockId) -> Vec<f32> {
        self.block(grid)
            .map(|g| {
                g.children
                    .iter()
                    .map(|c| {
                        if let BlockKind::Column { ratio } = c.kind {
                            ratio
                        } else {
                            0.
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The new column takes 1/(n+1), paid for by the
    /// columns that stay wider than 1/24 afterwards.
    pub fn add_column(&mut self, grid: BlockId, at: usize) -> Option<BlockId> {
        let n = self.block(grid)?.children.len();
        if n >= MAX_COLUMNS {
            return None;
        }
        self.checkpoint(EditKind::Other);
        let g = self.block_mut(grid)?;
        for c in g.children.iter_mut().filter(|c| c.children.is_empty()) {
            c.children.push(Block::text(""));
        }
        let m = 1. / (n as f32 + 1.);
        let ratio = |b: &Block| {
            if let BlockKind::Column { ratio } = b.kind {
                ratio
            } else {
                0.
            }
        };
        let eligible = |r: f32| r * (1. - m) > MIN_COLUMN_RATIO;
        let o: f32 = g.children.iter().map(ratio).filter(|&r| eligible(r)).sum();
        let i = if m < o { m / o } else { 0. };
        for c in g.children.iter_mut() {
            if let BlockKind::Column { ratio } = &mut c.kind {
                if eligible(*ratio) {
                    *ratio *= 1. - i;
                }
            }
        }
        let text = Block::text("");
        let tid = text.id;
        let col = Block::new(BlockKind::Column { ratio: m }, RichText::default())
            .with_children(vec![text]);
        g.children.insert(at.min(n), col);
        self.sel = Selection::caret(Pos::new(tid, 0));
        Some(tid)
    }

    /// Commit a column resize as one undo step.
    pub fn set_column_ratios(&mut self, grid: BlockId, ratios: &[f32]) {
        if self.column_ratios(grid) == ratios {
            return;
        }
        self.checkpoint(EditKind::Other);
        if let Some(g) = self.block_mut(grid) {
            for (c, &r) in g.children.iter_mut().zip(ratios) {
                if let BlockKind::Column { ratio } = &mut c.kind {
                    *ratio = r;
                }
            }
        }
    }

    /// Clicking below a column's content lands in its trailing empty
    /// paragraph, creating one if needed.
    pub fn focus_column_end(&mut self, col: BlockId) {
        let Some(c) = self.block(col) else { return };
        let reuse = c
            .children
            .last()
            .filter(|b| matches!(b.kind, BlockKind::Text) && b.text.is_empty())
            .map(|b| b.id);
        let id = match reuse {
            Some(id) => id,
            None => {
                self.checkpoint(EditKind::Other);
                let b = Block::text("");
                let id = b.id;
                if let Some(c) = self.block_mut(col) {
                    c.children.push(b);
                }
                id
            }
        };
        self.sel = Selection::caret(Pos::new(id, 0));
    }

    // ---- marks

    pub fn toggle_mark(&mut self, get: fn(&Marks) -> bool, set: fn(&mut Marks, bool)) {
        self.hinted(&self.sel_ends(), Some(1), |c| c.toggle_mark_here(get, set))
    }

    fn toggle_mark_here(&mut self, get: fn(&Marks) -> bool, set: fn(&mut Marks, bool)) {
        if self.sel.is_collapsed() && self.extra.iter().all(Selection::is_collapsed) {
            let p = self.sel.head;
            let mut m = self.pending_marks.clone().unwrap_or_else(|| {
                self.text_of(p.block)
                    .map(|t| t.marks_at(p.offset))
                    .unwrap_or_default()
            });
            let v = get(&m);
            set(&mut m, !v);
            self.pending_marks = Some(m);
            return;
        }
        let targets = self.mark_targets();
        if targets.is_empty() {
            return;
        }
        let all = targets
            .iter()
            .all(|(id, r)| self.text_of(*id).unwrap().all_marks(r.clone(), get));
        self.checkpoint_selections(EditKind::Other);
        for (id, r) in targets {
            self.text_mut(id).unwrap().update_marks(r, |m| set(m, !all));
        }
    }

    /// Apply a mark mutation to the selection (colors, links).
    pub fn apply_marks(&mut self, f: impl Fn(&mut Marks) + Copy) {
        self.hinted(&self.sel_ends(), Some(1), |c| c.apply_marks_here(f))
    }

    fn apply_marks_here(&mut self, f: impl Fn(&mut Marks) + Copy) {
        if !self.extra.is_empty()
            && self.sel.is_collapsed()
            && self.extra.iter().all(Selection::is_collapsed)
        {
            let p = self.sel.head;
            let mut m = self.pending_marks.take().unwrap_or_else(|| {
                self.text_of(p.block)
                    .map(|t| t.marks_at(p.offset))
                    .unwrap_or_default()
            });
            f(&mut m);
            self.pending_marks = Some(m);
            return;
        }
        let targets = self.mark_targets();
        if targets.is_empty() {
            return;
        }
        self.checkpoint_selections(EditKind::Other);
        for (id, r) in targets {
            self.text_mut(id).unwrap().update_marks(r, f);
        }
    }

    /// 格式刷 (#829): the format where the selection starts (where the caret is, none selected): its
    /// bold, italic, underline, strikethrough and colours, not inline code, a link or a comment; and
    /// the kind of its block (a heading's level, a list's type, a paragraph) when the whole block is
    /// taken, as Word takes a paragraph's format with its mark.
    pub fn pick_format(&self) -> Option<Brush> {
        let (s, e) = self.ordered();
        if s.block == TITLE || self.is_code(s.block) {
            return None;
        }
        let b = self.block(s.block)?;
        if !b.kind.has_text() {
            return None;
        }
        let first = if s == e {
            s.offset
        } else {
            b.text.text[s.offset..]
                .chars()
                .next()
                .map_or(s.offset, |c| s.offset + c.len_utf8())
        };
        let m = b.text.marks_at(first);
        let whole = s == e || s.offset == 0 && (e.block != s.block || e.offset >= b.text.len());
        let kind = (whole && paints_kind(&b.kind)).then(|| match &b.kind {
            BlockKind::Ordered { .. } => BlockKind::Ordered { seq: None },
            BlockKind::Todo { .. } => BlockKind::Todo { done: false },
            k => k.clone(),
        });
        Some(Brush {
            bold: m.bold,
            italic: m.italic,
            underline: m.underline,
            strike: m.strike,
            text_color: m.text_color,
            bg_color: m.bg_color,
            kind,
        })
    }

    /// 格式刷's stroke: the selection takes `brush`'s marks, and each block it touches its kind; a
    /// click with nothing selected paints the word there, or the whole block when the brush
    /// carries a kind (Word's). One undo step.
    pub fn paint_format(&mut self, brush: &Brush) {
        self.hinted(&self.sel_ends(), Some(1), |c| c.paint_format_here(brush))
    }

    fn paint_format_here(&mut self, brush: &Brush) {
        let us = self.units();
        let collapsed = self.sel.is_collapsed();
        let targets: Vec<(BlockId, Range<usize>)> = us
            .iter()
            .filter(|u| u.text && u.id != TITLE && !self.is_code(u.id))
            .filter_map(|u| {
                if !collapsed {
                    self.range_in(u.id, &us).map(|r| (u.id, r))
                } else if u.id != self.sel.head.block {
                    None
                } else if brush.kind.is_some() {
                    Some((u.id, 0..self.len_of(u.id)))
                } else {
                    self.text_of(u.id)
                        .map(|t| (u.id, word_at(&t.text, self.sel.head.offset)))
                }
            })
            .collect();
        if targets.is_empty() {
            return;
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let b = brush.clone();
        for (id, r) in &targets {
            if r.is_empty() {
                continue;
            }
            self.text_mut(*id).unwrap().update_marks(r.clone(), |m| {
                (m.bold, m.italic, m.underline, m.strike) =
                    (b.bold, b.italic, b.underline, b.strike);
                (m.text_color, m.bg_color) = (b.text_color.clone(), b.bg_color.clone());
            });
        }
        if let Some(kind) = &brush.kind {
            for (id, _) in &targets {
                if self.block(*id).is_some_and(|x| paints_kind(&x.kind) && std::mem::discriminant(&x.kind) != std::mem::discriminant(kind) || matches!((&x.kind, kind), (BlockKind::Heading { level: a, .. }, BlockKind::Heading { level: b, .. }) if a != b)) {
                    self.turn_one(*id, kind.clone());
                }
            }
            self.normalize();
        }
        self.fix_selection();
    }

    /// Apply to whole blocks (block menu → 颜色). Code keeps no marks, as with a text selection.
    pub fn apply_marks_to_blocks(&mut self, ids: &[BlockId], f: impl Fn(&mut Marks) + Copy) {
        self.checkpoint(EditKind::Other);
        for &id in ids {
            if !self.is_code(id) {
                if let Some(t) = self.text_mut(id) {
                    let len = t.len();
                    t.update_marks(0..len, f);
                }
            }
        }
    }

    // ---- comments (docs/design/comments.md 2)

    /// What a comment on the selection anchors: ranges of text that take marks,
    /// and whole blocks (`comments::whole_block`). Selected blocks give all the
    /// text in them; a caret or text selection in a code block gives the block.
    pub fn comment_targets(&self) -> Vec<(BlockId, Option<Range<usize>>)> {
        let mut out = vec![];
        let blocks = if self.block_sel.is_some() {
            self.block_sel_ids()
        } else if self.cell_sel.is_some() {
            self.cell_blocks()
        } else {
            vec![]
        };
        if !blocks.is_empty() {
            fn walk(b: &Block, out: &mut Vec<(BlockId, Option<Range<usize>>)>) {
                if crate::qdoc::comments::whole_block(&b.kind) {
                    out.push((b.id, None));
                    return;
                }
                if crate::qdoc::comments::marks_text(&b.kind) && !b.text.is_empty() {
                    out.push((b.id, Some(0..b.text.len())))
                }
                b.children.iter().for_each(|c| walk(c, out));
            }
            for id in blocks {
                if let Some(b) = self.block(id) {
                    walk(b, &mut out)
                }
            }
            return out;
        }
        let us = self.units();
        for u in &us {
            if !u.text || u.id == TITLE {
                continue;
            }
            let Some(r) = self.range_in(u.id, &us) else {
                continue;
            };
            if self.is_code(u.id) {
                out.push((u.id, None))
            } else if !r.is_empty() {
                out.push((u.id, Some(r)))
            }
        }
        out
    }

    /// Starts a thread on the selection (`comment_targets`) with `text` as its
    /// first reply; None when there is nothing to anchor. A comment is not an
    /// edit to undo: it stays outside the history (`Kept::trade`), and
    /// its anchor also goes into every undo / redo step where its words are, so
    /// undoing another edit doesn't drop it.
    pub fn add_comment(&mut self, author: &str, text: RichText) -> Option<String> {
        let targets = self.comment_targets();
        if targets.is_empty() {
            return None;
        }
        let quote: Vec<String> = targets
            .iter()
            .filter_map(|(id, r)| {
                let b = self.block(*id)?;
                Some(match r {
                    Some(r) => b.text.slice(r.clone()).plain_text(),
                    None => crate::qdoc::comments::block_label(b),
                })
            })
            .collect();
        let thread = crate::qdoc::model::Thread::new(quote.join("\n"), false, author, text);
        let id = thread.id.clone();
        let anchors: Vec<(BlockId, Option<Range<usize>>, String)> = targets
            .iter()
            .filter_map(|(b, r)| {
                let block = self.block(*b)?;
                Some((
                    *b,
                    r.clone(),
                    r.as_ref()
                        .map(|r| block.text.text[r.clone()].to_string())
                        .unwrap_or_default(),
                ))
            })
            .collect();
        mark_comment(&mut self.doc.blocks, &id, &anchors);
        let ids: Vec<BlockId> = anchors.iter().map(|a| a.0).collect();
        edit_steps(
            self.undo.iter_mut().chain(self.redo.iter_mut()),
            &mut Done::default(),
            &|b| holds(b, &ids),
            &mut |b| mark_comment(std::slice::from_mut(b), &id, &anchors),
        );
        self.doc.comments.push(thread);
        self.comments_changed();
        Some(id)
    }

    /// A 全文评论: a thread about the whole page, with no anchor.
    pub fn add_page_comment(&mut self, author: &str, text: RichText) -> String {
        let t = crate::qdoc::model::Thread::new(String::new(), true, author, text);
        let id = t.id.clone();
        self.doc.comments.push(t);
        self.comments_changed();
        id
    }

    fn thread_mut(&mut self, id: &str) -> Option<&mut crate::qdoc::model::Thread> {
        self.doc.comments.iter_mut().find(|t| t.id == id)
    }

    /// Adds a reply; its id, or None when the thread is gone.
    pub fn reply_comment(&mut self, id: &str, author: &str, text: RichText) -> Option<String> {
        let r = crate::qdoc::model::Reply::new(author, text);
        let rid = r.id.clone();
        self.thread_mut(id)?.replies.push(r);
        self.comments_changed();
        Some(rid)
    }

    pub fn edit_reply(&mut self, id: &str, reply: &str, text: RichText) -> bool {
        let Some(r) = self
            .thread_mut(id)
            .and_then(|t| t.replies.iter_mut().find(|r| r.id == reply))
        else {
            return false;
        };
        if r.text == text {
            return true;
        }
        r.text = text;
        r.edited = Some(crate::qbase::time::now_ms().max(r.at));
        self.comments_changed();
        true
    }

    /// Removes a reply; removing the first (the comment itself) or the last one
    /// left removes the thread, as Feishu does.
    pub fn delete_reply(&mut self, id: &str, reply: &str) -> bool {
        let Some(t) = self.doc.comments.iter().find(|t| t.id == id) else {
            return false;
        };
        match t.replies.iter().position(|r| r.id == reply) {
            None => false,
            Some(0) => self.delete_comment(id),
            Some(_) if t.replies.len() == 1 => self.delete_comment(id),
            Some(i) => {
                if let Some(t) = self.thread_mut(id) {
                    t.replies.remove(i);
                }
                self.comments_changed();
                true
            }
        }
    }

    /// 回应: `who`'s `emoji` on a reply, given or taken back.
    pub fn react_comment(&mut self, id: &str, reply: &str, who: &str, emoji: &str) -> bool {
        if !crate::qdoc::comments::valid_reaction(emoji) {
            return false;
        }
        let Some(r) = self
            .thread_mut(id)
            .and_then(|t| t.replies.iter_mut().find(|r| r.id == reply))
        else {
            return false;
        };
        r.toggle_reaction(who, emoji);
        self.comments_changed();
        true
    }

    /// 解决 (Some) or 重新打开 (None).
    pub fn solve_comment(&mut self, id: &str, by: Option<&str>) -> bool {
        let Some(t) = self.thread_mut(id) else {
            return false;
        };
        let solved = by.map(|by| crate::qdoc::model::Solved {
            by: by.to_string(),
            at: crate::qbase::time::now_ms(),
        });
        if t.solved.is_some() == solved.is_some() {
            return true;
        }
        t.solved = solved;
        self.comments_changed();
        true
    }

    /// Deletes a thread and takes its anchor off the text, in the history too.
    pub fn delete_comment(&mut self, id: &str) -> bool {
        let Some(i) = self.doc.comments.iter().position(|t| t.id == id) else {
            return false;
        };
        self.doc.comments.remove(i);
        crate::qdoc::comments::strip(&mut self.doc, |x| x == id);
        if let Some(m) = &mut self.pending_marks {
            m.comments.retain(|x| x != id);
        }
        for snapshot in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            if snapshot
                .doc
                .head
                .title
                .runs
                .iter()
                .any(|r| r.marks.comments.iter().any(|x| x == id))
            {
                crate::qdoc::comments::strip(&mut unshared(snapshot).doc.head, |x| x == id)
            }
        }
        let has = |b: &Block| {
            let mut n = false;
            each_block(std::slice::from_ref(b), &mut |b| {
                n |= b.comments.iter().any(|x| x == id)
                    || b.text
                        .runs
                        .iter()
                        .any(|r| r.marks.comments.iter().any(|x| x == id))
            });
            n
        };
        edit_steps(
            self.undo.iter_mut().chain(self.redo.iter_mut()),
            &mut Done::default(),
            &has,
            &mut |b| {
                crate::qdoc::comments::strip_blocks(std::slice::from_mut(b), &|x: &str| x == id)
            },
        );
        self.comments_changed();
        true
    }

    /// A thread as it is now, with where it is anchored: what `restore_comment` puts back after
    /// it, or one of its replies, was deleted (删除's 撤销).
    pub fn comment_snapshot(&self, id: &str) -> Option<RemovedComment> {
        let at = self.doc.comments.iter().position(|t| t.id == id)?;
        let history = self
            .undo
            .iter()
            .chain(self.redo.iter())
            .map(|s| comment_anchors(&mut |f| s.doc.each(f), id))
            .collect();
        Some(RemovedComment {
            thread: self.doc.comments[at].clone(),
            at,
            anchors: comment_anchors(&mut |f| self.doc.for_each_block(f), id),
            history,
            depth: (self.undo.len(), self.redo.len()),
        })
    }

    /// Puts a thread back as `comment_snapshot` saw it: its replies, its place in the list and its
    /// anchors on the words still there, and in the history as each step had them (undoing past the
    /// delete finds them as they were) while the history is as it was then.
    pub fn restore_comment(&mut self, r: RemovedComment) -> bool {
        let RemovedComment {
            thread,
            at,
            anchors,
            history,
            depth,
        } = r;
        if let Some(t) = self.thread_mut(&thread.id) {
            *t = thread;
        } else {
            let id = thread.id.clone();
            mark_comment(&mut self.doc.blocks, &id, &anchors);
            let same = depth == (self.undo.len(), self.redo.len());
            // each step its own anchors (a block shared is copied for each), or all the same ones
            let mut done = Done::default();
            for (i, snapshot) in self.undo.iter_mut().chain(self.redo.iter_mut()).enumerate() {
                let a = if same {
                    done.clear();
                    &history[i]
                } else {
                    &anchors
                };
                let ids: Vec<BlockId> = a.iter().map(|a| a.0).collect();
                edit_steps(
                    std::iter::once(snapshot),
                    &mut done,
                    &|b| holds(b, &ids),
                    &mut |b| mark_comment(std::slice::from_mut(b), &id, a),
                );
            }
            let at = at.min(self.doc.comments.len());
            self.doc.comments.insert(at, thread);
        }
        self.comments_changed();
        true
    }

    fn comments_changed(&mut self) {
        self.generation += 1;
        self.dirty = true;
        self.last_edit = None;
    }

    /// Pasted blocks keep no anchor of a thread that isn't this page's or that
    /// is anchored elsewhere still: copying commented words copies no comment
    /// (Feishu), cutting and pasting them moves it.
    pub fn pasted_comments(&self, blocks: &mut [Block]) {
        // nothing to look up without a comment pasted (the page's took ~1 ms in a million characters)
        let mut any = false;
        each_block(blocks, &mut |b| {
            any |=
                !b.comments.is_empty() || b.text.runs.iter().any(|r| !r.marks.comments.is_empty())
        });
        if !any {
            return;
        }
        let known: std::collections::HashSet<&str> =
            self.doc.comments.iter().map(|t| t.id.as_str()).collect();
        let here = crate::qdoc::comments::anchored(&self.doc);
        crate::qdoc::comments::strip_blocks(blocks, &|id: &str| {
            !known.contains(id) || here.contains(id)
        });
    }

    // ---- block selection (behavior-spec §4.4, §4.6, §5.4)

    pub fn in_block_mode(&self) -> bool {
        self.block_sel.is_some()
    }

    pub fn clear_block_sel(&mut self) {
        self.block_sel = None;
    }

    /// Enter block-selection mode on a single block (Esc, handle click).
    pub fn select_block(&mut self, id: BlockId) {
        if id == TITLE || self.block(id).is_none() {
            return;
        }
        self.block_sel = Some(BlockSel {
            anchor: id,
            head: id,
        });
        self.cell_sel = None;
    }

    /// What the block menu acts on (#665): the selected blocks when `id`'s handle was among
    /// them, else `id` alone, selected now.
    pub fn menu_targets(&mut self, id: BlockId) -> Vec<BlockId> {
        let ids = self.block_sel_ids();
        if ids.contains(&id) {
            return ids;
        }
        self.select_block(id);
        vec![id]
    }

    /// Block selection from `anchor` to `head` in the visible order (a marquee dragged from the
    /// page's margin, Feishu's 框选); either one missing or the title leaves things as they are.
    pub fn select_blocks(&mut self, anchor: BlockId, head: BlockId) {
        if [anchor, head]
            .iter()
            .any(|&id| id == TITLE || self.block(id).is_none())
        {
            return;
        }
        self.select_range(anchor, head);
    }

    fn select_range(&mut self, anchor: BlockId, head: BlockId) {
        self.block_sel = Some(BlockSel { anchor, head });
        self.cell_sel = None;
    }

    /// Blocks in document order. With `visible`, content hidden by folded
    /// headings is skipped. Grid columns are layout only and never listed.
    pub fn block_order(&self, visible: bool) -> Vec<BlockId> {
        fn walk(blocks: &[Block], visible: bool, out: &mut Vec<BlockId>) {
            let mut hide_below: Option<u8> = None;
            for b in blocks {
                if visible {
                    if let Some(level) = hide_below {
                        match b.kind {
                            BlockKind::Heading { level: l, .. } if l <= level => hide_below = None,
                            _ => continue,
                        }
                    }
                }
                if !matches!(b.kind, BlockKind::Column { .. }) {
                    out.push(b.id);
                }
                if let BlockKind::Heading { level, .. } = b.kind {
                    if b.folded {
                        hide_below = Some(level);
                    }
                }
                if !(visible && b.folded) {
                    walk(&b.children, visible, out);
                }
                if let BlockKind::Table(t) = &b.kind {
                    for row in &t.rows {
                        for cell in row {
                            walk(&cell.blocks, visible, out);
                        }
                    }
                }
            }
        }
        let mut out = vec![];
        walk(&self.doc.blocks, visible, &mut out);
        out
    }

    /// Nearest enclosing table, if any (block navigation stays inside it).
    /// Tab / Shift+Tab inside a table: caret to the end of the next / previous
    /// cell; Tab in the last cell appends a row. False outside tables.
    /// ↑/↓ out of a 表格 cell: the stop in the cell above / below, same
    /// column, or the first stop past the table. `None` when `us[i]` is in no
    /// table or the step stays inside its cell; `Some(None)` when nothing
    /// follows the table.
    pub fn cell_vertical(&self, us: &[Unit], i: usize, down: bool) -> Option<Option<usize>> {
        let p = self.path(us[i].id)?;
        let ci = p.iter().rposition(|s| matches!(s, Seg::Cell(..)))?;
        let Seg::Cell(r, c, _) = p[ci] else {
            return None;
        };
        let BlockKind::Table(t) = &block_at(&self.doc.blocks, &p[..ci])?.kind else {
            return None;
        };
        // In this table, and in cell `rc` when one is given.
        let inside = |id: BlockId, rc: Option<(usize, usize)>| {
            self.path(id).is_some_and(|q| {
                q.len() > ci
                    && q[..ci] == p[..ci]
                    && matches!(q[ci], Seg::Cell(qr, qc, _) if rc.is_none_or(|x| x == (qr, qc)))
            })
        };
        let next = if down { Some(i + 1) } else { i.checked_sub(1) };
        if next
            .and_then(|n| us.get(n))
            .is_some_and(|u| inside(u.id, Some((r, c))))
        {
            return None;
        }
        let tr = if down {
            Some(r + (t.rows[r][c].rowspan as usize).max(1)).filter(|&x| x < t.rows.len())
        } else {
            r.checked_sub(1)
        };
        let mut order: Box<dyn Iterator<Item = usize>> = if down {
            Box::new(i + 1..us.len())
        } else {
            Box::new((0..i).rev())
        };
        Some(match tr {
            Some(tr) => {
                let to = t.origin(tr, c);
                order.find(|&k| inside(us[k].id, Some(to)))
            }
            None => order.find(|&k| !inside(us[k].id, None)),
        })
    }

    pub fn cell_step(&mut self, forward: bool) -> bool {
        let h = self.sel.head;
        let Some(p) = self.path(h.block) else {
            return false;
        };
        let Some(i) = p.iter().rposition(|s| matches!(s, Seg::Cell(..))) else {
            return false;
        };
        let Seg::Cell(r, c, _) = p[i] else {
            return false;
        };
        let tpath = p[..i].to_vec();
        let Some(BlockKind::Table(t)) = block_at(&self.doc.blocks, &tpath).map(|b| &b.kind) else {
            return false;
        };
        let cells: Vec<(usize, usize)> = t.cells().map(|(ri, ci, _)| (ri, ci)).collect();
        let Some(k) = cells.iter().position(|x| *x == (r, c)) else {
            return false;
        };
        let target = if forward {
            cells.get(k + 1).copied()
        } else {
            k.checked_sub(1).map(|j| cells[j])
        };
        let (tr, tc) = match target {
            Some(x) => x,
            None if forward => {
                self.checkpoint(EditKind::Other);
                let Some(Block {
                    kind: BlockKind::Table(t),
                    ..
                }) = block_at_mut(&mut self.doc.blocks, &tpath)
                else {
                    return false;
                };
                let n = t.rows.len();
                t.insert_row(n);
                (n, 0)
            }
            None => return true,
        };
        let Some(BlockKind::Table(t)) = block_at(&self.doc.blocks, &tpath).map(|b| &b.kind) else {
            return false;
        };
        // The cell's last stop: its last block may be a container or hidden under a fold.
        let ids: Vec<BlockId> = t.rows[tr][tc].blocks.iter().map(|b| b.id).collect();
        let inside = inside_of(path_index(&self.doc.blocks), &ids);
        let Some(last) = units(&self.doc)
            .into_iter()
            .rev()
            .find(|u| inside(u.id))
            .map(|u| u.id)
        else {
            return true;
        };
        self.break_coalescing();
        self.sel = Selection::caret(Pos::new(last, self.len_of(last)));
        true
    }

    fn table_scope(&self, id: BlockId) -> Option<BlockId> {
        self.table_scope_at(&self.path(id)?)
    }

    fn table_scope_at(&self, p: &[Seg]) -> Option<BlockId> {
        let i = p.iter().rposition(|s| matches!(s, Seg::Cell(..)))?;
        block_at(&self.doc.blocks, &p[..i]).map(|b| b.id)
    }

    /// The table that holds `id` in its cells and itself sits in `scope`
    /// (the editing scope of a neighbouring block).
    fn enclosing_table_in(&self, id: BlockId, scope: Option<BlockId>) -> Option<BlockId> {
        let mut t = self.table_scope(id);
        while let Some(tid) = t {
            let outer = self.table_scope(tid);
            if outer == scope {
                return Some(tid);
            }
            t = outer;
        }
        None
    }

    /// `ids` without the blocks nested inside another of them.
    fn topmost_in(&self, ids: &[BlockId], paths: &HashMap<BlockId, Path>) -> Vec<BlockId> {
        let set: HashSet<&[Seg]> = ids
            .iter()
            .filter_map(|id| paths.get(id))
            .map(|p| p.as_slice())
            .collect();
        ids.iter()
            .filter(|id| {
                paths
                    .get(id)
                    .is_some_and(|p| !(1..p.len()).any(|n| set.contains(&p[..n])))
            })
            .copied()
            .collect()
    }

    /// The selected blocks in document order, top-most only. Passing over a
    /// folded heading also takes the blocks it hides.
    pub fn block_sel_ids(&self) -> Vec<BlockId> {
        // blocks of one list (the page's blocks listed took a frame ~2 ms in a million characters)
        if let Some(bs) = self.block_sel {
            if let (Some(pa), Some(ph)) = (self.path(bs.anchor), self.path(bs.head)) {
                if pa.len() == ph.len() && pa[..pa.len() - 1] == ph[..ph.len() - 1] {
                    if let Some((i, j)) = same_list(*pa.last().unwrap(), *ph.last().unwrap()) {
                        if let Some((list, _)) = siblings_at(&self.doc.blocks, &pa) {
                            if !self.is_hidden(bs.anchor) && (i == j || !self.is_hidden(bs.head)) {
                                // those from one to the other of the same list, shown, the last folding nothing after it
                                let (lo, hi) = (i.min(j), i.max(j));
                                if list.get(hi).is_some_and(|b| {
                                    !(b.folded && matches!(b.kind, BlockKind::Heading { .. }))
                                }) {
                                    return list[lo..=hi].iter().map(|b| b.id).collect();
                                }
                            }
                        }
                    }
                }
            }
        }
        self.block_sel_ids_listed()
    }

    /// `block_sel_ids` from the page's blocks in order.
    pub(crate) fn block_sel_ids_listed(&self) -> Vec<BlockId> {
        let Some(bs) = self.block_sel else {
            return vec![];
        };
        let vis = self.block_order(true);
        let (Some(a), Some(h)) = (
            vis.iter().position(|x| *x == bs.anchor),
            vis.iter().position(|x| *x == bs.head),
        ) else {
            return vec![];
        };
        let (s, e) = if a <= h { (a, h) } else { (h, a) };
        let all = self.block_order(false);
        let first = all.iter().position(|x| *x == vis[s]).unwrap();
        // Extend the end over anything hidden behind the last visible block.
        let next_vis = vis
            .get(e + 1)
            .and_then(|n| all.iter().position(|x| x == n))
            .unwrap_or(all.len());
        let paths = path_index(&self.doc.blocks);
        let last_path = &paths[&vis[e]];
        let mut end = all.iter().position(|x| *x == vis[e]).unwrap();
        while end + 1 < next_vis {
            // Only absorb hidden blocks; stop at anything outside the last
            // block's container (e.g. leaving a table cell).
            if !covers(&last_path[..last_path.len() - 1], &paths[&all[end + 1]]) {
                break;
            }
            end += 1;
        }
        self.topmost_in(&all[first..=end], &paths)
    }

    /// ↑ / ↓ (and ⌃P / ⌃N) in block mode. `extend` is Shift.
    /// ↓ past the last block focuses the trailing empty line, adding one if
    /// needed (the only way out of a final code block or table).
    pub fn trailing_line(&mut self) -> BlockId {
        self.hinted(
            &self
                .doc
                .blocks
                .last()
                .map(|b| b.id)
                .into_iter()
                .collect::<Vec<_>>(),
            Some(1),
            |c| c.trailing_line_here(),
        )
    }

    fn trailing_line_here(&mut self) -> BlockId {
        if let Some(last) = self.doc.blocks.last() {
            if matches!(last.kind, BlockKind::Text)
                && last.text.is_empty()
                && last.children.is_empty()
            {
                return last.id;
            }
        }
        self.checkpoint(EditKind::Other);
        let b = Block::text("");
        let id = b.id;
        self.doc.blocks.push(b);
        id
    }

    pub fn block_sel_move(&mut self, down: bool, extend: bool) {
        let Some(bs) = self.block_sel else { return };
        let scope = self.table_scope(bs.head);
        let paths = path_index(&self.doc.blocks);
        let vis: Vec<BlockId> = self
            .block_order(true)
            .into_iter()
            .filter(|id| paths.get(id).and_then(|p| self.table_scope_at(p)) == scope)
            .collect();
        let Some(i) = vis.iter().position(|x| *x == bs.head) else {
            return;
        };
        // Moving collapses onto the edge of the current range first.
        let ids = self.block_sel_ids();
        let next = if down {
            // Skip descendants of the selection when stepping down.
            let last = if extend {
                bs.head
            } else {
                *ids.last().unwrap_or(&bs.head)
            };
            let lp = paths.get(&last).cloned().unwrap_or_default();
            let li = vis.iter().position(|x| *x == last).unwrap_or(i);
            vis[li + 1..]
                .iter()
                .copied()
                .find(|id| paths.get(id).is_some_and(|p| extend || !covers(&lp, p)))
        } else {
            let first = if extend {
                bs.head
            } else {
                *ids.first().unwrap_or(&bs.head)
            };
            let fi = vis.iter().position(|x| *x == first).unwrap_or(i);
            fi.checked_sub(1).map(|k| vis[k])
        };
        match next {
            Some(n) if extend => self.select_range(bs.anchor, n),
            Some(n) => self.select_block(n),
            None if down && !extend && scope.is_none() => {
                let id = self.trailing_line();
                self.block_sel = None;
                self.sel = Selection::caret(Pos::new(id, 0));
            }
            None => {}
        }
    }

    /// ← selects the parent (or folds); → selects the first child (or unfolds).
    pub fn block_sel_horizontal(&mut self, right: bool) {
        let Some(bs) = self.block_sel else { return };
        let id = bs.head;
        let Some(b) = self.block(id) else { return };
        let foldable = self.can_fold(id);
        if right {
            if b.folded {
                self.toggle_fold(id);
            } else if let Some(c) = b
                .children
                .iter()
                .find(|c| !matches!(c.kind, BlockKind::Column { .. }))
                .or_else(|| b.children.first().and_then(|col| col.children.first()))
            {
                let c = c.id;
                self.select_block(c);
            }
        } else if foldable && !b.folded && b.kind.has_text() {
            self.toggle_fold(id);
            self.select_block(id);
        } else {
            let mut p = self
                .parent_of(id)
                .map(|p| (p.id, matches!(p.kind, BlockKind::Column { .. })));
            // Columns aren't selectable; go to the grid.
            if let Some((pid, true)) = p {
                p = self.parent_of(pid).map(|g| (g.id, false));
            }
            if let Some((pid, _)) = p {
                self.select_block(pid);
            }
        }
    }

    /// ⌘⇧↑ / ⌘⇧↓: select from the current top-level block (within the
    /// enclosing cell, callout, column or quote) to the start / end.
    pub fn block_sel_to_edge(&mut self, down: bool) {
        let cur = self
            .block_sel
            .map(|b| b.head)
            .unwrap_or(self.sel.head.block);
        if cur == TITLE {
            let first = self.doc.blocks.first().map(|b| b.id);
            let last = self.doc.blocks.last().map(|b| b.id);
            if let (Some(f), Some(l)) = (first, last) {
                self.select_range(f, l);
            }
            return;
        }
        let Some(p) = self.path(cur) else { return };
        // Container boundary: the deepest cell / callout / column / quote ancestor.
        let mut base = 0;
        for n in (1..p.len()).rev() {
            if matches!(p[n], Seg::Cell(..)) {
                base = n;
                break;
            }
            let anc = block_at(&self.doc.blocks, &p[..n]).unwrap();
            if matches!(
                anc.kind,
                BlockKind::Callout { .. } | BlockKind::Column { .. } | BlockKind::Quote
            ) {
                base = n;
                break;
            }
        }
        let top = block_at(&self.doc.blocks, &p[..=base]).unwrap().id;
        let siblings: Vec<BlockId> = match parent_path(&p[..=base]) {
            None => self.doc.blocks.iter().map(|b| b.id).collect(),
            Some(pp) => {
                let parent = block_at(&self.doc.blocks, pp).unwrap();
                match (p[base], &parent.kind) {
                    (Seg::Cell(r, c, _), BlockKind::Table(t)) => {
                        t.rows[r][c].blocks.iter().map(|b| b.id).collect()
                    }
                    _ => parent.children.iter().map(|b| b.id).collect(),
                }
            }
        };
        let edge = if down {
            *siblings.last().unwrap()
        } else {
            siblings[0]
        };
        self.select_range(top, edge);
    }

    /// Shift+↑ at the start of a block / Shift+↓ at its end: switch from a
    /// text selection to selecting blocks.
    pub fn extend_into_blocks(&mut self, down: bool) {
        let id = self.sel.head.block;
        if id == TITLE {
            return;
        }
        self.select_block(id);
        self.block_sel_move(down, true);
    }

    /// Paste over a block selection (#632, as Feishu does): the blocks go and an empty
    /// paragraph takes their place, the caret in it, so what is pasted next replaces them.
    /// Run it with the paste in one edit group, so they undo as one step.
    pub fn paste_over_block_sel(&mut self) {
        self.hinted(&self.sel_ends(), Some(1), |c| c.paste_over_block_sel_here())
    }

    fn paste_over_block_sel_here(&mut self) {
        let ids = self.block_sel_ids();
        let Some(&last) = ids.last() else { return };
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let p = Block::text("");
        let nid = p.id;
        self.insert_after(last, p);
        for id in ids.iter().rev() {
            self.remove_subtree(*id);
        }
        self.normalize();
        self.block_sel = None;
        self.sel = Selection::caret(Pos::new(nid, 0));
        self.fix_selection();
    }

    /// Backspace / Delete in block mode.
    pub fn delete_selected_blocks(&mut self) {
        self.hinted(&self.sel_ends(), Some(1), Self::delete_selected_blocks_here)
    }

    fn delete_selected_blocks_here(&mut self) {
        let ids = self.block_sel_ids();
        if ids.is_empty() {
            return;
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let us = self.units();
        let inside = inside_of(path_index(&self.doc.blocks), &ids);
        let first_unit = us.iter().position(|u| inside(u.id));
        let prev = first_unit.and_then(|i| {
            us[..i]
                .iter()
                .rev()
                .find(|u| u.id == TITLE || !inside(u.id))
        });
        for id in ids.iter().rev() {
            self.remove_subtree(*id);
        }
        self.normalize();
        self.block_sel = None;
        match prev.copied() {
            Some(u) if u.id == TITLE => {
                let first = self.doc.blocks[0].id;
                self.caret_to_start(first);
            }
            Some(u) if u.text => self.sel = Selection::caret(Pos::new(u.id, self.len_of(u.id))),
            Some(u) => {
                self.sel = Selection::caret(Pos::new(u.id, 0));
                self.select_block(u.id);
            }
            None => {
                let first = self.doc.blocks[0].id;
                self.caret_to_start(first);
            }
        }
        self.fix_selection();
    }

    fn caret_to_start(&mut self, id: BlockId) {
        let us = self.units();
        let inside = inside_of(path_index(&self.doc.blocks), &[id]);
        let target = us.iter().find(|u| inside(u.id)).map(|u| u.id).unwrap_or(id);
        self.sel = Selection::caret(Pos::new(target, 0));
    }

    /// Enter in block mode: caret to the end of the last selected text block,
    /// or a new paragraph after the selection.
    pub fn enter_from_block_sel(&mut self) {
        let ids = self.block_sel_ids();
        let Some(last) = ids.last().copied() else {
            return;
        };
        self.block_sel = None;
        let us = self.units();
        let inside = inside_of(path_index(&self.doc.blocks), &ids);
        let target = us.iter().rev().find(|u| u.text && inside(u.id));
        if let Some(u) = target {
            self.sel = Selection::caret(Pos::new(u.id, self.len_of(u.id)));
        } else {
            self.checkpoint(EditKind::Other);
            let b = Block::text("");
            let id = b.id;
            self.insert_after(last, b);
            self.sel = Selection::caret(Pos::new(id, 0));
        }
    }

    /// ⌘A: block text → enclosing cell / table / callout → whole document.
    pub fn select_all(&mut self) {
        if self.block_sel.is_none() {
            let (s, e) = self.ordered();
            if s.block == e.block && self.text_of(s.block).is_some() {
                let len = self.len_of(s.block);
                if len > 0 && !(s.offset == 0 && e.offset == len) {
                    self.sel = Selection {
                        anchor: Pos::new(s.block, 0),
                        head: Pos::new(s.block, len),
                    };
                    return;
                }
            }
        }
        let current: Vec<BlockId> = if self.block_sel.is_some() {
            self.block_sel_ids()
        } else {
            let (s, e) = self.ordered();
            if s.block == TITLE {
                vec![]
            } else if s.block == e.block {
                vec![s.block]
            } else {
                self.selected_blocks()
            }
        };
        let paths = path_index(&self.doc.blocks);
        let chains: Vec<Vec<Stop>> = current
            .iter()
            .filter_map(|id| paths.get(id))
            .map(|p| self.stop_chain(p))
            .collect();
        let candidates: Vec<Stop> = match chains.first() {
            Some(c) => c
                .iter()
                .filter(|s| chains.iter().all(|o| o.contains(s)))
                .cloned()
                .collect(),
            None => vec![Stop::Root],
        };
        for stop in candidates {
            let content = self.stop_content(&stop);
            if content != current && !content.is_empty() {
                // Ending on the last visible block still takes in what a
                // folded heading hides after it (block_sel_ids).
                let vis: HashSet<BlockId> = self.block_order(true).into_iter().collect();
                let mut shown = content.iter().filter(|id| vis.contains(id));
                if let Some(&first) = shown.next() {
                    self.select_range(first, shown.next_back().copied().unwrap_or(first));
                    return;
                }
            }
        }
    }

    /// Select-all stops from the block at `path` outward: tables, callouts,
    /// table cells, then the document root. Grids, columns and quotes are
    /// passed through.
    fn stop_chain(&self, path: &[Seg]) -> Vec<Stop> {
        let mut out = vec![];
        for n in (1..=path.len()).rev() {
            let b = block_at(&self.doc.blocks, &path[..n]).unwrap();
            if matches!(b.kind, BlockKind::Table(_) | BlockKind::Callout { .. }) {
                out.push(Stop::Block(b.id));
            }
            if n >= 2 {
                if let Seg::Cell(r, c, _) = path[n - 1] {
                    let t = block_at(&self.doc.blocks, &path[..n - 1]).unwrap().id;
                    out.push(Stop::Cell(t, r, c));
                }
            }
        }
        out.push(Stop::Root);
        out
    }

    fn stop_content(&self, s: &Stop) -> Vec<BlockId> {
        match *s {
            Stop::Root => self.doc.blocks.iter().map(|b| b.id).collect(),
            Stop::Block(id) => vec![id],
            Stop::Cell(t, r, c) => match self.block(t).map(|b| &b.kind) {
                Some(BlockKind::Table(tb)) => tb.rows[r][c].blocks.iter().map(|b| b.id).collect(),
                _ => vec![],
            },
        }
    }

    // ---- Markdown-style shortcuts (behavior-spec §2)

    /// Blocks in which live Markdown conversion runs: text, headings, lists
    /// and todos (paragraphs inside quotes are plain text blocks).
    fn markdown_enabled(&self, id: BlockId) -> bool {
        id != TITLE
            && self.kind_of(id).is_some_and(|k| {
                matches!(
                    k,
                    BlockKind::Text
                        | BlockKind::Heading { .. }
                        | BlockKind::Bullet
                        | BlockKind::Ordered { .. }
                        | BlockKind::Todo { .. }
                )
            })
    }

    fn parent_kind_is(&self, id: BlockId, f: fn(&BlockKind) -> bool) -> bool {
        self.parent_of(id).is_some_and(|p| f(&p.kind))
    }

    /// Line-start trigger for `prefix` (text before the caret, trigger
    /// character included). `enter` is true when the trigger is Enter.
    fn block_trigger(&self, id: BlockId, prefix: &str, enter: bool) -> Option<BlockKind> {
        let prefix = &ascii_marker(prefix);
        let cur = self.kind_of(id)?;
        let in_cell = self.is_in_table(id);
        let in_quote = self.parent_kind_is(id, |k| matches!(k, BlockKind::Quote));
        let in_callout = self.parent_kind_is(id, |k| matches!(k, BlockKind::Callout { .. }));
        let code = |lang: &str| -> Option<BlockKind> {
            (!lang.contains(char::is_whitespace) && !in_callout)
                .then(|| BlockKind::code(crate::qdoc::lang::resolve(lang)))
        };
        if enter {
            return prefix.strip_prefix("```").and_then(code);
        }
        let body = prefix.strip_suffix(' ')?;
        match body {
            "-" | "*" | "+" => return Some(BlockKind::Bullet),
            "[]" | "[ ]" | "【】" => return Some(BlockKind::Todo { done: false }),
            ">" | "|" | "》" if !in_cell && !in_quote => return Some(BlockKind::Quote),
            _ => {}
        }
        if !body.is_empty() && body.len() <= 9 && body.bytes().all(|c| c == b'#') {
            let level = body.len() as u8;
            if matches!(cur, BlockKind::Heading { level: l, .. } if *l == level) {
                return None;
            }
            return Some(BlockKind::Heading {
                level,
                seq_auto: false,
            });
        }
        if let Some(num) = body.strip_suffix('.').or_else(|| body.strip_suffix('。')) {
            if !num.is_empty() && num.bytes().all(|c| c.is_ascii_digit()) {
                let n: u32 = num.parse().ok()?;
                // On a heading, "1. " switches on heading auto-numbering instead
                // (not in Markdown, which can't keep it).
                if let BlockKind::Heading { level, .. } = cur {
                    return (!self.markdown).then_some(BlockKind::Heading {
                        level: *level,
                        seq_auto: true,
                    });
                }
                return Some(BlockKind::Ordered {
                    seq: (n != 1).then_some(n),
                });
            }
        }
        // "1.1. ", "1.1.1. " … on a heading switch auto-numbering on too and
        // keep the heading's level; the depth comes from the levels the page
        // uses, so missing outer headings fall back to its highest level.
        if let BlockKind::Heading { level, .. } = cur {
            if !self.markdown {
                if let Some(num) = body.strip_suffix('.').or_else(|| body.strip_suffix('。')) {
                    if num.contains('.')
                        && num.split('.').all(|part| {
                            !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit())
                        })
                    {
                        return Some(BlockKind::Heading {
                            level: *level,
                            seq_auto: true,
                        });
                    }
                }
            }
        }
        if let Some(lang) = body.strip_prefix("```") {
            return code(lang);
        }
        None
    }

    /// Called right after a space was typed.
    pub fn markdown_block_shortcut(&mut self) -> bool {
        self.typing.md_shortcuts && self.markdown_block_trigger(false)
    }

    /// Called on Enter before splitting ("```lang" + Enter makes a code block,
    /// "$$" + Enter makes a display equation).
    pub fn markdown_enter_shortcut(&mut self) -> bool {
        self.typing.md_shortcuts
            && (self.markdown_divider()
                || self.markdown_display_equation().is_some()
                || self.markdown_block_trigger(true))
    }

    /// A paragraph of only `$$` + Enter becomes a centred display equation
    /// (one undo step, so ⌘Z restores `$$`); returns the equation's position.
    pub fn markdown_display_equation(&mut self) -> Option<Pos> {
        let p = self.sel.head;
        if !self.typing.md_shortcuts
            || !self.sel.is_collapsed()
            || !self.markdown_enabled(p.block)
            || self.is_in_table(p.block)
            || self.parent_kind_is(p.block, |k| matches!(k, BlockKind::Callout { .. }))
        {
            return None;
        }
        let text = &self.text_of(p.block)?.text;
        if text != "$$" || p.offset != text.len() {
            return None;
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        self.turn_one(p.block, BlockKind::Text);
        let mut ins = RichText::default();
        ins.push(
            EQUATION,
            Marks {
                inline: Some(crate::qdoc::docxml::to_inline(InlineKind::Equation(
                    String::new(),
                ))),
                ..Marks::default()
            },
        );
        if let Some(b) = self.block_mut(p.block) {
            b.text = ins;
            b.align = Align::Center;
        }
        self.normalize();
        let eq = Pos::new(p.block, 0);
        self.sel = Selection::caret(Pos::new(p.block, EQUATION.len()));
        Some(eq)
    }

    fn markdown_block_trigger(&mut self, enter: bool) -> bool {
        let p = self.sel.head;
        if !self.sel.is_collapsed() || !self.markdown_enabled(p.block) {
            return false;
        }
        let prefix = self.text_of(p.block).unwrap().text[..p.offset].to_string();
        let Some(kind) = self.block_trigger(p.block, &prefix, enter) else {
            return false;
        };
        let heading = matches!(kind, BlockKind::Heading { .. });
        // The trigger character was its own undo step; the conversion is
        // another, so the first ⌘Z restores the literal prefix.
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let t = self.text_mut(p.block).unwrap();
        t.replace(0..p.offset, &RichText::default());
        if matches!(kind, BlockKind::Quote) {
            self.wrap_blocks(&[p.block], kind);
        } else {
            if matches!(kind, BlockKind::Code { .. }) {
                if let Some(b) = self.block_mut(p.block) {
                    b.text = RichText::plain(b.text.text.clone());
                }
            }
            self.turn_one(p.block, kind);
        }
        self.normalize();
        self.sel = Selection::caret(Pos::new(p.block, 0));
        if heading {
            self.continue_md_heading(p.block);
        }
        true
    }

    /// `---` (on the third dash) and `***` (on space or Enter) at the start of
    /// a line become a divider; text after the caret moves below it.
    pub fn markdown_divider(&mut self) -> bool {
        let p = self.sel.head;
        if !self.typing.md_shortcuts
            || !self.sel.is_collapsed()
            || !self.markdown_enabled(p.block)
            || self.is_in_table(p.block)
        {
            return false;
        }
        let in_callout = self.parent_kind_is(p.block, |k| matches!(k, BlockKind::Callout { .. }));
        let text = &self.text_of(p.block).unwrap().text;
        let head = text[..p.offset].trim_end_matches(' ');
        if in_callout || !matches!(head, "---" | "***") {
            return false;
        }
        let tail = self.text_mut(p.block).unwrap().split_off(p.offset);
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let id = p.block;
        let path = self.path(id).unwrap();
        let (list, i) = container_mut(&mut self.doc.blocks, &path).unwrap();
        let old = std::mem::replace(
            &mut list[i],
            Block::new(BlockKind::Divider, RichText::default()),
        );
        let mut nb = Block::new(BlockKind::Text, tail);
        nb.children = old.children;
        let nid = nb.id;
        list.insert(i + 1, nb);
        self.sel = Selection::caret(Pos::new(nid, 0));
        true
    }

    /// A URL followed by a typed space becomes a link (`http(s)://…`, `www.…`).
    pub fn autolink(&mut self) -> bool {
        let p = self.sel.head;
        if !self.sel.is_collapsed() || !self.markdown_enabled(p.block) {
            return false;
        }
        let Some(t) = self.text_of(p.block) else {
            return false;
        };
        let Some(before) = t.text[..p.offset].strip_suffix(' ') else {
            return false;
        };
        // after the last space, which may be wider than a byte (U+3000)
        let start = before
            .char_indices()
            .rfind(|(_, c)| c.is_whitespace())
            .map_or(0, |(i, c)| i + c.len_utf8());
        let word = before[start..]
            .trim_end_matches(|c: char| ".,;:!?)]}'\"。，；：！？）】、".contains(c));
        let lower = word.to_ascii_lowercase();
        let rest = ["https://", "http://", "www."]
            .iter()
            .find_map(|s| lower.strip_prefix(s));
        if !rest.is_some_and(|r| r.len() > 1 && r.contains(|c: char| c.is_alphanumeric())) {
            return false;
        }
        let range = start..start + word.len();
        if t.slice(range.clone())
            .runs
            .iter()
            .any(|r| r.marks.link.is_some() || r.marks.code || r.marks.inline.is_some())
        {
            return false;
        }
        let href = if lower.starts_with("www.") {
            format!("https://{word}")
        } else {
            word.to_string()
        };
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        self.text_mut(p.block)
            .unwrap()
            .update_marks(range, |m| m.link = Some(href.clone()));
        true
    }

    /// 中英文之间自动加空格 while typing: the `n` bytes just typed before the
    /// caret get a space between them and the character before them, and
    /// among themselves, where `spacing::text_gaps` puts one; not in code.
    /// Coalesces with the typing, so one 撤销 takes both.
    pub fn space_typed(&mut self, n: usize) -> bool {
        let p = self.sel.head;
        if !self.sel.is_collapsed() || self.is_code(p.block) {
            return false;
        }
        let Some(start) = p.offset.checked_sub(n) else {
            return false;
        };
        let Some(t) = self.text_of(p.block) else {
            return false;
        };
        let gaps: Vec<usize> = crate::qdoc::spacing::text_gaps(t)
            .into_iter()
            .filter(|g| (start..p.offset).contains(g))
            .collect();
        if gaps.is_empty() {
            return false;
        }
        self.checkpoint(EditKind::Typing);
        crate::qdoc::spacing::insert_spaces(self.text_mut(p.block).unwrap(), &gaps);
        self.sel = Selection::caret(Pos::new(p.block, p.offset + gaps.len()));
        true
    }

    /// Whether the caret's spot is code: a code block, or inline code at `offset` of `id`.
    fn code_at(&self, id: BlockId, offset: usize) -> bool {
        self.is_code(id) || self.text_of(id).is_some_and(|t| t.marks_at(offset).code)
    }

    /// 智能标点, right after `typed` went in before the caret: a straight quote becomes a curly one
    /// (opening after a space, a bracket or the line's start, else closing; an apostrophe in a
    /// word), `--` after a word a dash (`---` at a line's start is still a divider) and `...` an
    /// ellipsis. Not in code. Coalesces with the typing; ⌘Z right after brings the straight ones.
    pub fn smart_typed(&mut self, typed: &str) -> bool {
        let p = self.sel.head;
        if !self.typing.smart_punct
            || !self.sel.is_collapsed()
            || !matches!(typed, "\"" | "'" | "-" | ".")
            || p.block == TITLE
            || self.code_at(p.block, p.offset)
        {
            return false;
        }
        let Some(t) = self.text_of(p.block) else {
            return false;
        };
        let before = &t.text[..p.offset];
        let Some(head) = before.strip_suffix(typed) else {
            return false;
        };
        let prev = head.chars().last();
        let opens = prev.is_none_or(|c| c.is_whitespace() || "([{<（【「『《“‘—–".contains(c));
        let (from, with) = match typed {
            "\"" => (p.offset - 1, if opens { "“" } else { "”" }),
            "'" => (p.offset - 1, if opens { "‘" } else { "’" }),
            "-" if head.ends_with('-')
                && !head.trim_start_matches(['-', ' ']).is_empty()
                && !head.ends_with("--") =>
            {
                (p.offset - 2, "—")
            }
            "." if head.ends_with("..") && !head.ends_with("...") => (p.offset - 3, "…"),
            _ => return false,
        };
        self.checkpoint(EditKind::Typing);
        let marks = self.text_of(p.block).unwrap().marks_at(from);
        let mut r = RichText::default();
        r.push(with, marks);
        self.text_mut(p.block).unwrap().replace(from..p.offset, &r);
        self.sel = Selection::caret(Pos::new(p.block, from + with.len()));
        true
    }

    /// 输入算式得出结果 (#570), right after `typed` went in before the caret: an `=` after a sum brings its answer
    /// (`calc::answer`), the caret after it. Not in code, nor before a word or another `=`. ⌘Z takes the answer alone.
    pub fn calc_typed(&mut self, typed: &str) -> bool {
        let p = self.sel.head;
        if !self.typing.calc
            || !self.sel.is_collapsed()
            || !matches!(typed, "=" | "＝")
            || p.block == TITLE
            || self.code_at(p.block, p.offset)
        {
            return false;
        }
        let Some(t) = self.text_of(p.block) else {
            return false;
        };
        if t.text[p.offset..].starts_with(|c: char| c.is_alphanumeric() || matches!(c, '=' | '＝'))
        {
            return false;
        }
        let Some(n) = t.text[..p.offset]
            .strip_suffix(typed)
            .and_then(super::calc::answer)
        else {
            return false;
        };
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let marks = self.text_of(p.block).unwrap().marks_at(p.offset);
        let mut r = RichText::default();
        r.push(&n, marks);
        self.text_mut(p.block)
            .unwrap()
            .replace(p.offset..p.offset, &r);
        self.sel = Selection::caret(Pos::new(p.block, p.offset + n.len()));
        true
    }

    /// The closing bracket or quote of `typed`, when it opens a pair (`PAIRS`).
    fn closer(typed: &str) -> Option<char> {
        let mut cs = typed.chars();
        let c = cs.next()?;
        cs.next()
            .is_none()
            .then(|| PAIRS.iter().find(|(o, _)| *o == c).map(|(_, e)| *e))
            .flatten()
    }

    /// 自动配对括号和引号, before `typed` goes in: over a selection in one block an opening one
    /// wraps it (the selection kept inside); a closing one typed where the same one already
    /// follows the caret steps over it. True when it did all the typing; else the caller types it.
    pub fn pair_before(&mut self, typed: &str) -> bool {
        if !self.typing.auto_pair || self.sel.head.block == TITLE {
            return false;
        }
        let (a, b) = (self.sel.anchor, self.sel.head);
        if !self.sel.is_collapsed() {
            let Some(close) = Self::closer(typed) else {
                return false;
            };
            if a.block != b.block || self.text_of(a.block).is_none() {
                return false;
            }
            let (s, e) = (a.offset.min(b.offset), a.offset.max(b.offset));
            self.checkpoint(EditKind::Other);
            self.break_coalescing();
            let t = self.text_mut(a.block).unwrap();
            let (ms, me) = (t.marks_at(s), t.marks_at(e));
            let mut c = RichText::default();
            c.push(&close.to_string(), me);
            t.replace(e..e, &c);
            let mut o = RichText::default();
            o.push(typed, ms);
            t.replace(s..s, &o);
            let n = typed.len();
            self.sel = Selection {
                anchor: Pos::new(a.block, s + n),
                head: Pos::new(a.block, e + n),
            };
            return true;
        }
        let Some(t) = self.text_of(b.block) else {
            return false;
        };
        let mut cs = typed.chars();
        let (Some(c), None) = (cs.next(), cs.next()) else {
            return false;
        };
        let closes = PAIRS.iter().any(|(_, e)| *e == c);
        if closes && t.text[b.offset..].starts_with(c) {
            self.break_coalescing();
            self.sel = Selection::caret(Pos::new(b.block, b.offset + c.len_utf8()));
            return true;
        }
        false
    }

    /// 自动配对括号和引号, right after `typed` went in: an opening one gets its closing one after
    /// the caret, when the caret is at the end of a word's spot (a space, the line's end or a
    /// closing bracket next); a quote not after a letter or digit (an apostrophe stays one).
    pub fn pair_typed(&mut self, typed: &str) -> bool {
        let p = self.sel.head;
        if !self.typing.auto_pair || !self.sel.is_collapsed() || p.block == TITLE {
            return false;
        }
        let Some(close) = Self::closer(typed) else {
            return false;
        };
        let Some(t) = self.text_of(p.block) else {
            return false;
        };
        if !t.text[..p.offset].ends_with(typed) {
            return false;
        }
        let next = t.text[p.offset..].chars().next();
        if !next.is_none_or(|c| {
            c.is_whitespace()
                || PAIRS.iter().any(|(_, e)| *e == c)
                || "，。、；：！？,.;:!?".contains(c)
        }) {
            return false;
        }
        let quote = typed.chars().next().is_some_and(|o| o == close);
        if quote
            && t.text[..p.offset - typed.len()]
                .chars()
                .last()
                .is_some_and(|c| c.is_alphanumeric())
        {
            return false;
        }
        // In a word marked as inline code a backtick ends it, not a pair.
        if typed == "`" && self.code_at(p.block, p.offset) && !self.is_code(p.block) {
            return false;
        }
        let marks = t.marks_at(p.offset);
        self.checkpoint(EditKind::Typing);
        let mut r = RichText::default();
        r.push(&close.to_string(), marks);
        self.text_mut(p.block)
            .unwrap()
            .replace(p.offset..p.offset, &r);
        self.sel = Selection::caret(p);
        true
    }

    /// 自动配对括号和引号: Backspace between an empty pair takes both. True when it did.
    pub fn unpair_backspace(&mut self) -> bool {
        let p = self.sel.head;
        if !self.typing.auto_pair || !self.sel.is_collapsed() || p.block == TITLE {
            return false;
        }
        let Some(t) = self.text_of(p.block) else {
            return false;
        };
        let Some(o) = t.text[..p.offset].chars().last() else {
            return false;
        };
        let Some(&(_, e)) = PAIRS.iter().find(|(x, _)| *x == o) else {
            return false;
        };
        if !t.text[p.offset..].starts_with(e) {
            return false;
        }
        let (from, to) = (p.offset - o.len_utf8(), p.offset + e.len_utf8());
        self.checkpoint(EditKind::Delete);
        self.text_mut(p.block)
            .unwrap()
            .replace(from..to, &RichText::default());
        self.sel = Selection::caret(Pos::new(p.block, from));
        true
    }

    /// 整理本文空格: the spaces `space_typed` adds, everywhere in the document
    /// (title, folded and table text too; not code), as one undo step.
    /// Returns how many were added.
    pub fn space_document(&mut self) -> usize {
        let mut plan = vec![];
        let title = crate::qdoc::spacing::text_gaps(&self.doc.title);
        if !title.is_empty() {
            plan.push((TITLE, title));
        }
        self.doc.for_each_block(|b| {
            if b.kind.has_text() && !matches!(b.kind, BlockKind::Code { .. }) {
                let g = crate::qdoc::spacing::text_gaps(&b.text);
                if !g.is_empty() {
                    plan.push((b.id, g));
                }
            }
        });
        if plan.is_empty() {
            return 0;
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        for (id, gaps) in &plan {
            if let Some(t) = self.text_mut(*id) {
                crate::qdoc::spacing::insert_spaces(t, gaps);
            }
            // The selection stays on the characters it was on.
            for p in [&mut self.sel.anchor, &mut self.sel.head] {
                if p.block == *id {
                    p.offset += gaps.iter().filter(|g| **g < p.offset).count();
                }
            }
        }
        plan.iter().map(|(_, g)| g.len()).sum()
    }

    /// Inline Markdown, run after each typed character: the closing delimiter
    /// turns `**x**`, `__x__`, `*x*`, `_x_`, `***x***`, `~~x~~`, `~x~`
    /// (underline) and `` `x` `` into marks, in a fixed priority order.
    pub fn markdown_inline_shortcut(&mut self) -> bool {
        let p = self.sel.head;
        if !self.typing.md_shortcuts || !self.sel.is_collapsed() || !self.markdown_enabled(p.block)
        {
            return false;
        }
        let Some(t) = self.text_of(p.block) else {
            return false;
        };
        let before = &t.text[..p.offset];
        let after = &t.text[p.offset..];
        type Setter = fn(&mut Marks);
        // (delimiter, mark, needs whitespace/line boundary on both sides)
        let rules: [(&str, Setter, bool); 9] = [
            (
                "***",
                |m| {
                    m.bold = true;
                    m.italic = true
                },
                false,
            ),
            (
                "___",
                |m| {
                    m.bold = true;
                    m.italic = true
                },
                true,
            ),
            ("**", |m| m.bold = true, false),
            ("__", |m| m.bold = true, true),
            ("*", |m| m.italic = true, false),
            ("_", |m| m.italic = true, true),
            ("~~", |m| m.strike = true, false),
            ("~", |m| m.underline = true, true),
            ("`", |m| m.code = true, false),
        ];
        // `$x$` and `$$x$$` become an inline equation.
        for delim in ["$$", "$"] {
            if !before.ends_with(delim)
                || t.slice(0..p.offset)
                    .runs
                    .last()
                    .is_some_and(|r| r.marks.code)
            {
                continue;
            }
            let inner_end = before.len() - delim.len();
            let Some(open) = before[..inner_end].rfind(delim) else {
                continue;
            };
            let Some(src) = equation_between(t, open, inner_end, delim) else {
                continue;
            };
            self.make_equation(p.block, open..p.offset, open + delim.len(), src);
            self.sel = Selection::caret(Pos::new(p.block, open + EQUATION.len()));
            return true;
        }
        for (delim, set, bounded) in rules {
            if !before.ends_with(delim) {
                continue;
            }
            let inner_end = before.len() - delim.len();
            let Some(open) = before[..inner_end].rfind(delim) else {
                continue;
            };
            let inner = &before[open + delim.len()..inner_end];
            let dc = delim.chars().next().unwrap();
            if inner.is_empty()
                || inner.starts_with(char::is_whitespace)
                || inner.starts_with(dc)
                || inner.ends_with(dc)
            {
                continue;
            }
            // The delimiter run must be exactly this long on both ends.
            if before[..open].ends_with(dc) {
                continue;
            }
            if bounded
                && !(md_boundary(before[..open].chars().next_back())
                    && md_boundary(after.chars().next()))
            {
                continue;
            }
            // 2*3*4 with 输入算式得出结果 on: times, not slanted
            if self.typing.calc
                && delim == "*"
                && before[..open]
                    .trim_end()
                    .ends_with(|c: char| c.is_ascii_digit() || matches!(c, ')' | '）'))
                && inner.starts_with(|c: char| {
                    c.is_ascii_digit() || matches!(c, '(' | '（' | '√' | '-' | '.')
                })
            {
                continue;
            }
            if dc != '`' && t.slice(open..inner_end).runs.iter().any(|r| r.marks.code) {
                continue;
            }
            let mut core_inner = t.slice(open + delim.len()..inner_end);
            if core_inner.runs.iter().all(|r| {
                let mut m = r.marks.clone();
                set(&mut m);
                m == r.marks
            }) {
                // Already formatted this way: leave the text alone.
                continue;
            }
            let len = core_inner.len();
            core_inner.update_marks(0..len, set);
            self.checkpoint(EditKind::Other);
            self.break_coalescing();
            let t = self.text_mut(p.block).unwrap();
            t.replace(open..p.offset, &core_inner);
            let end = open + len;
            self.sel = Selection::caret(Pos::new(p.block, end));
            // Typing after the converted span continues unformatted.
            let mut m = self.text_of(p.block).unwrap().marks_at(end);
            m.bold = false;
            m.italic = false;
            m.underline = false;
            m.strike = false;
            m.code = false;
            self.pending_marks = Some(m);
            return true;
        }
        if equation_around(t, p.offset).is_some() {
            self.typed_in_equation = Some(p);
        }
        false
    }

    /// `$x$` / `$$x$$` typed delimiters first (#69): the caret typed between
    /// the pair and has now left it, so it becomes an equation by the rules of
    /// a typed closing `$`. While the caret stays inside, nothing happens.
    pub fn equation_on_leave(&mut self) -> bool {
        let Some(Pos { block, offset }) = self.typed_in_equation.take() else {
            return false;
        };
        if !self.markdown_enabled(block) {
            return false;
        }
        let Some(t) = self.text_of(block) else {
            return false;
        };
        let at = offset.min(t.len());
        if !t.text.is_char_boundary(at) {
            return false;
        }
        let Some((range, inner, src)) = equation_around(t, at) else {
            return false;
        };
        let head = self.sel.head;
        if self.sel.is_collapsed()
            && self.block_sel.is_none()
            && self.cell_sel.is_none()
            && head.block == block
            && equation_around(t, head.offset).is_some_and(|(r, ..)| r.start == range.start)
        {
            self.typed_in_equation = Some(head);
            return false;
        }
        let shrink = range.len() - EQUATION.len();
        self.make_equation(block, range.clone(), inner, src);
        // The selection stays on the characters it was on.
        for p in [&mut self.sel.anchor, &mut self.sel.head] {
            if p.block == block && p.offset >= range.end {
                p.offset -= shrink;
            } else if p.block == block && p.offset > range.start {
                p.offset = range.start + EQUATION.len();
            }
        }
        true
    }

    /// `range` of `block` (a `$` pair and what is between, which starts at
    /// `inner`) becomes an equation of `src`, as one undo step.
    fn make_equation(&mut self, block: BlockId, range: Range<usize>, inner: usize, src: String) {
        let t = self.text_of(block).unwrap();
        let mut marks = t.marks_at(inner);
        marks.inline = Some(crate::qdoc::docxml::to_inline(InlineKind::Equation(src)));
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let mut ins = RichText::default();
        ins.push(EQUATION, marks);
        self.text_mut(block).unwrap().replace(range, &ins);
    }

    // ---- paste

    /// Paste blocks at the caret. The first pasted paragraph joins the text
    /// before the caret and the text after the caret joins the last one.
    pub fn paste_blocks(&mut self, blocks: Vec<Block>) {
        self.hinted(&self.sel_ends(), Some(1), |c| c.paste_blocks_here(blocks))
    }

    fn paste_blocks_here(&mut self, blocks: Vec<Block>) {
        if blocks.is_empty() {
            return;
        }
        // One table pasted into a table fills its cells.
        if self.paste_table_matrix(&blocks) {
            return;
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let p = self.delete_selection_inner();
        let mut blocks: Vec<Block> = blocks.iter().map(|b| b.fresh_ids()).collect();
        self.pasted_comments(&mut blocks);
        let is_plain = |b: &Block| matches!(b.kind, BlockKind::Text) && b.children.is_empty();
        if p.block == TITLE {
            // Only the first block's text goes into the title; the rest
            // starts the body.
            let first = blocks.remove(0);
            let text = first.text.plain_text().replace('\n', " ");
            self.text_mut(TITLE)
                .unwrap()
                .insert_plain(p.offset, &text, Marks::default());
            self.sel = Selection::caret(Pos::new(TITLE, p.offset + text.len()));
            let mut prev = TITLE;
            for b in blocks {
                let id = b.id;
                self.insert_after(prev, b);
                prev = id;
            }
            if prev != TITLE {
                self.normalize();
                self.caret_to_end_of(prev);
            }
            return;
        }
        if self.is_code(p.block) {
            // Flattened to plain lines, two spaces per nesting level.
            fn flat(blocks: &[Block], depth: usize, out: &mut Vec<String>) {
                for b in blocks {
                    if b.kind.has_text() {
                        for line in b.text.plain_text().split('\n') {
                            out.push(format!("{}{line}", "  ".repeat(depth)));
                        }
                    }
                    if let BlockKind::Table(t) = &b.kind {
                        for (_, _, c) in t.cells() {
                            flat(&c.blocks, depth, out);
                        }
                    }
                    let nested = b.kind.has_text() && !b.kind.is_container();
                    flat(&b.children, depth + nested as usize, out);
                }
            }
            let mut lines = vec![];
            flat(&blocks, 0, &mut lines);
            let text = lines.join("\n");
            let t = self.text_mut(p.block).unwrap();
            t.insert_plain(p.offset, &text, Marks::default());
            self.sel = Selection::caret(Pos::new(p.block, p.offset + text.len()));
            return;
        }
        if self.is_in_table(p.block) {
            let n = blocks.len();
            blocks.retain(|b| !matches!(b.kind, BlockKind::Table(_)));
            if blocks.len() < n {
                self.notice = Some("当前位置不支持粘贴表格");
            }
            if blocks.is_empty() {
                return;
            }
        }
        let Some(cur) = self.block(p.block).cloned().filter(|b| b.kind.has_text()) else {
            // Caret on an atomic block: insert after it.
            let mut prev = p.block;
            let last = blocks.last().unwrap().id;
            for b in blocks {
                let id = b.id;
                self.insert_after(prev, b);
                prev = id;
            }
            self.normalize();
            self.caret_to_end_of(last);
            return;
        };
        let tail = self.text_mut(p.block).unwrap().split_off(p.offset);
        // First block merges into the head.
        let mut caret = Pos::new(p.block, p.offset);
        if is_plain(&blocks[0]) {
            let first = blocks.remove(0);
            let t = self.text_mut(p.block).unwrap();
            t.append(&first.text);
            caret = Pos::new(p.block, t.len());
        }
        let mut prev = p.block;
        let mut last_inserted = None;
        let head_empty = self.len_of(p.block) == 0;
        for b in blocks {
            let id = b.id;
            self.insert_after(prev, b);
            prev = id;
            last_inserted = Some(id);
        }
        if let Some(last) = last_inserted {
            let last_is_text = self
                .block(last)
                .is_some_and(|b| b.kind.has_text() && !matches!(b.kind, BlockKind::Code { .. }));
            if last_is_text {
                let len = self.len_of(last);
                self.text_mut(last).unwrap().append(&tail);
                caret = Pos::new(last, len);
                // Pasting a non-text first block into an empty paragraph replaces it.
                if head_empty && matches!(cur.kind, BlockKind::Text) && cur.children.is_empty() {
                    self.remove_subtree(p.block);
                }
            } else {
                if !tail.is_empty() {
                    let nb = Block::new(cur.kind.clone().reset_for_split(), tail);
                    self.insert_after(last, nb);
                }
                if head_empty && matches!(cur.kind, BlockKind::Text) && cur.children.is_empty() {
                    self.remove_subtree(p.block);
                }
                self.normalize();
                self.caret_to_end_of(last);
                return;
            }
        } else {
            self.text_mut(p.block).unwrap().append(&tail);
        }
        self.normalize();
        self.sel = Selection::caret(caret);
    }

    /// Put the caret at the end of the last text unit inside block `id`
    /// (or on it when atomic). Found in the tree, folds or not: blocks pasted
    /// after a folded heading get their caret all the same (`reveal_caret` opens it).
    pub fn caret_to_end_of(&mut self, id: BlockId) {
        fn last(b: &Block) -> Option<BlockId> {
            let inner = match &b.kind {
                BlockKind::Table(t) => t
                    .rows
                    .iter()
                    .flatten()
                    .rev()
                    .find_map(|c| c.blocks.iter().rev().find_map(last)),
                _ => b.children.iter().rev().find_map(last),
            };
            inner.or_else(|| {
                (!b.kind.is_container() && !matches!(b.kind, BlockKind::Table(_))).then_some(b.id)
            })
        }
        let target = self.block(id).and_then(last).unwrap_or(id);
        let len = self.len_of(target);
        self.sel = Selection::caret(Pos::new(target, len));
    }

    /// Paste plain text: newlines create paragraphs (or stay literal in code).
    pub fn paste_text(&mut self, s: &str) {
        self.hinted(&self.sel_ends(), Some(1), |c| c.paste_text_here(s))
    }

    fn paste_text_here(&mut self, s: &str) {
        let s = s.replace("\r\n", "\n").replace('\r', "\n");
        if !s.contains('\n') || self.is_code(self.sel.head.block) {
            self.break_coalescing();
            self.insert_text(&s);
            self.break_coalescing();
            return;
        }
        let blocks: Vec<Block> = s.split('\n').map(Block::text).collect();
        self.paste_blocks(blocks);
    }

    /// Paste plain text as Markdown (behavior-spec §2.5): nothing is parsed
    /// in code or the title, a non-empty target only gets the inline rules
    /// (one paragraph per line), and the target disables the rules for its
    /// own kind.
    pub fn paste_markdown(&mut self, s: &str) {
        let s = s.replace("\r\n", "\n").replace('\r', "\n");
        // copied out of a terminal (an agent's answer, a coloured log): the Markdown it was drawn from
        let s = crate::qdoc::paste::terminal_text(&s).unwrap_or(s);
        let id = self.sel.head.block;
        if id == TITLE || self.is_code(id) {
            return self.paste_text(&s);
        }
        let empty_target =
            self.sel.is_collapsed() && self.block_sel.is_none() && self.len_of(id) == 0;
        if !empty_target {
            // Lines of Markdown with structure in them (an AI's answer copied with its 复制 button)
            // keep it wherever they go, split around the caret as HTML's blocks are; a line or
            // lines of words take only inline rules (`# 1` typed into a sentence stays words).
            let lines = s.lines().filter(|l| !l.trim().is_empty()).count();
            if lines > 1 {
                let off = crate::qdoc::paste::Off {
                    quote: self.parent_kind_is(id, |k| matches!(k, BlockKind::Quote)),
                    code_divider: self
                        .parent_kind_is(id, |k| matches!(k, BlockKind::Callout { .. })),
                    ..Default::default()
                };
                let blocks = crate::qdoc::paste::markdown_to_blocks(&s, off);
                if blocks
                    .iter()
                    .any(|b| !matches!(b.kind, BlockKind::Text) || !b.children.is_empty())
                {
                    return self.paste_blocks(blocks);
                }
            }
            return self.paste_blocks(crate::qdoc::paste::markdown_inline_lines(&s));
        }
        let kind = self.kind_of(id).cloned();
        let off = crate::qdoc::paste::Off {
            bullet: matches!(kind, Some(BlockKind::Bullet)),
            ordered: matches!(kind, Some(BlockKind::Ordered { .. })),
            todo: matches!(kind, Some(BlockKind::Todo { .. })),
            quote: self.parent_kind_is(id, |k| matches!(k, BlockKind::Quote)),
            code_divider: self.parent_kind_is(id, |k| matches!(k, BlockKind::Callout { .. })),
            file: false,
            alt: false,
        };
        let blocks = crate::qdoc::paste::markdown_to_blocks(&s, off);
        if blocks.is_empty() {
            return self.paste_text(&s);
        }
        self.paste_blocks(blocks);
    }

    /// Selected content as blocks (for internal copy).
    pub fn selected_blocks_content(&self) -> Vec<Block> {
        let index = block_index(&self.doc);
        if self.block_sel.is_some() {
            return self
                .block_sel_ids()
                .iter()
                .filter_map(|id| index.get(id).map(|b| (*b).clone()))
                .collect();
        }
        let us = self.units();
        let pos = unit_positions(&us);
        let (s, e) = self.ordered_in(&us);
        let mut out = vec![];
        if s.block == e.block {
            if let Some(t) = self.text_of(s.block) {
                out.push(Block::new(BlockKind::Text, t.slice(s.offset..e.offset)));
            } else if let Some(b) = self.block(s.block) {
                out.push(b.clone());
            }
            return out;
        }
        let (si, ei) = (
            pos.get(&s.block).copied().unwrap_or(0),
            pos.get(&e.block).copied().unwrap_or(0),
        );
        // Selected part of a block's own text (cf. `range_in`).
        let range = |id: BlockId, len: usize| {
            let i = *pos.get(&id)?;
            (si..=ei).contains(&i).then_some(
                (if i == si { s.offset } else { 0 })..(if i == ei { e.offset } else { len }),
            )
        };
        for id in self.selected_blocks() {
            let Some(b) = index.get(&id) else { continue };
            let mut b = (*b).clone();
            if let Some(r) = range(id, b.text.len()) {
                b.text = b.text.slice(r);
            }
            // Trim children that fall after the selection end.
            prune_after(&mut b, e, &pos);
            out.push(b);
        }
        out
    }
}

/// The full-width spellings a Chinese input method types for a line-start
/// marker (`＃＃ `, `－ `, `—— `, `1． `, `＞ `, `···lang`), as the ASCII
/// `block_trigger` matches. Only the comparison sees it: the prefix is
/// removed either way, so ⌘Z still brings back what was typed.
/// Where inline Markdown may open or close: a line edge, whitespace or CJK
/// punctuation.
fn md_boundary(c: Option<char>) -> bool {
    c.is_none_or(|c| c.is_whitespace() || "，。；：！？、）】》”’".contains(c))
}

/// The equation source of `delim` at `open`, the text up to `close` and
/// `delim` again, when that reads as one: not empty, not an amount
/// (`$5 and $`), on boundaries, not in code or around an inline object.
fn equation_between(t: &RichText, open: usize, close: usize, delim: &str) -> Option<String> {
    let inner = &t.text[open + delim.len()..close];
    let money = delim == "$" && crate::qdoc::paste::is_money(inner);
    if money
        || inner.trim().is_empty()
        || inner.starts_with('$')
        || inner.ends_with('$')
        || inner.contains(EQUATION)
        || t.text[..open].ends_with('$')
        || !md_boundary(t.text[..open].chars().next_back())
        || !md_boundary(t.text[close + delim.len()..].chars().next())
        || t.slice(open..close + delim.len())
            .runs
            .iter()
            .any(|r| r.marks.code || r.marks.inline.is_some())
    {
        return None;
    }
    Some(crate::qdoc::paste::markdown_equation_source(inner))
}

/// The `$x$` / `$$x$$` around `offset` (strictly between the pair, on one
/// line) that `equation_between` reads as an equation: its range, where the
/// source starts, and the source.
fn equation_around(t: &RichText, offset: usize) -> Option<(Range<usize>, usize, String)> {
    let line = t.text[..offset].rfind('\n').map_or(0, |i| i + 1)
        ..t.text[offset..].find('\n').map_or(t.len(), |i| offset + i);
    ["$$", "$"].into_iter().find_map(|delim| {
        let open = line.start + t.text[line.start..offset].rfind(delim)?;
        let close = offset + t.text[offset..line.end].find(delim)?;
        if open + delim.len() > offset {
            return None;
        }
        Some((
            open..close + delim.len(),
            open + delim.len(),
            equation_between(t, open, close, delim)?,
        ))
    })
}

fn ascii_marker(prefix: &str) -> String {
    if prefix == "—— " {
        return "- ".into();
    }
    let (fence, rest) = match prefix
        .strip_prefix("···")
        .or_else(|| prefix.strip_prefix("｀｀｀"))
    {
        Some(rest) => ("```", rest),
        None => ("", prefix),
    };
    let ascii = |c| match c {
        '＃' => '#',
        '－' => '-',
        '＋' => '+',
        '＊' => '*',
        '＞' => '>',
        '｜' => '|',
        '．' => '.',
        c => c,
    };
    fence.chars().chain(rest.chars().map(ascii)).collect()
}

/// A column goes once its last block does, and the
/// others share its width in proportion.
pub const MAX_COLUMNS: usize = 10;

/// Pictures inserted together (#603) as a small gallery: rows of up to `per_row` side by side, each a
/// grid of equal columns, every picture as wide as its column; a lone picture left over stays as it is.
pub fn picture_rows(images: Vec<Block>, per_row: usize) -> Vec<Block> {
    let per_row = per_row.clamp(2, MAX_COLUMNS);
    if images.len() < 2
        || !images
            .iter()
            .all(|b| matches!(b.kind, BlockKind::Image { .. }))
    {
        return images;
    }
    let mut out = vec![];
    let mut rest = images.into_iter().peekable();
    while rest.peek().is_some() {
        let row: Vec<Block> = rest.by_ref().take(per_row).collect();
        if row.len() == 1 {
            out.extend(row);
            break;
        }
        let ratio = 1. / row.len() as f32;
        let columns = row
            .into_iter()
            .map(|mut b| {
                if let BlockKind::Image { width, height, .. } = &mut b.kind {
                    *width = None;
                    *height = None;
                }
                b.align = crate::qdoc::model::Align::Left;
                Block::new(BlockKind::Column { ratio }, RichText::default()).with_children(vec![b])
            })
            .collect();
        out.push(Block::new(BlockKind::Grid, RichText::default()).with_children(columns));
    }
    out
}
pub const MIN_COLUMN_RATIO: f32 = 1. / 24.;

fn drop_empty_columns(cols: &mut Vec<Block>) {
    let ratio = |b: &Block| {
        if let BlockKind::Column { ratio } = b.kind {
            ratio
        } else {
            0.
        }
    };
    let total: f32 = cols.iter().map(ratio).sum();
    let gone: f32 = cols
        .iter()
        .filter(|c| c.children.is_empty())
        .map(ratio)
        .sum();
    if cols.iter().all(|c| !c.children.is_empty()) {
        return;
    }
    cols.retain(|c| !c.children.is_empty());
    let left = total - gone;
    for c in cols.iter_mut() {
        if let BlockKind::Column { ratio } = &mut c.kind {
            if left > 0. {
                *ratio /= left;
            }
        }
    }
}

fn prune_after(b: &mut Block, end: Pos, pos: &HashMap<BlockId, usize>) {
    let ei = pos.get(&end.block).copied().unwrap_or(usize::MAX);
    fn walk(list: &mut Vec<Block>, ei: usize, end: Pos, pos: &HashMap<BlockId, usize>) {
        list.retain(|c| pos.get(&c.id).is_none_or(|i| *i <= ei));
        for c in list.iter_mut() {
            if c.id == end.block {
                c.text = c.text.slice(0..end.offset.min(c.text.len()));
            }
            walk(&mut c.children, ei, end, pos);
        }
    }
    walk(&mut b.children, ei, end, pos);
}

impl BlockKind {
    /// Kind for the second half when a block is split in the middle.
    pub fn reset_for_split(self) -> BlockKind {
        match self {
            BlockKind::Ordered { .. } => BlockKind::Ordered { seq: None },
            BlockKind::Todo { .. } => BlockKind::Todo { done: false },
            k => k,
        }
    }
}

#[derive(Clone, Copy)]
struct CopyMarker {
    n: u32,
    depth: usize,
}

impl CopyMarker {
    fn text(self) -> String {
        format!(
            "{}{} ",
            "  ".repeat(self.depth),
            ordered_marker(self.n, self.depth)
        )
    }
}

/// Number in the original sibling run, even when the copy starts partway through it.
/// One pass so that copying a long list doesn't walk back to its start for every item.
fn copy_markers(blocks: &[Block]) -> HashMap<BlockId, CopyMarker> {
    fn walk(blocks: &[Block], depth: usize, out: &mut HashMap<BlockId, CopyMarker>) {
        let mut n = 0u32;
        for b in blocks {
            if let BlockKind::Ordered { seq } = b.kind {
                n = seq.unwrap_or_else(|| n.saturating_add(1));
                out.insert(b.id, CopyMarker { n, depth });
            } else {
                n = 0;
            }
            walk(&b.children, depth + usize::from(b.kind.nests()), out);
            if let BlockKind::Table(t) = &b.kind {
                for (_, _, cell) in t.cells() {
                    walk(&cell.blocks, 0, out);
                }
            }
        }
    }
    let mut out = HashMap::new();
    walk(blocks, 0, &mut out);
    out
}

/// Ordered list numbering: number for each Ordered block given its siblings.
pub fn ordered_number(siblings: &[Block], index: usize) -> u32 {
    let mut n = 0u32;
    let mut i = index as isize;
    // Walk back to the start of the run of ordered items.
    while i >= 0 {
        match siblings[i as usize].kind {
            BlockKind::Ordered { seq } => {
                if let Some(s) = seq {
                    return s.saturating_add(n);
                }
                n += 1;
            }
            _ => break,
        }
        i -= 1;
    }
    n
}

/// Numbers of the auto-numbered headings (`seq="auto"`): "1." at the outer
/// depth, "1.2.3" below. Each container (page, callout, grid column, table
/// cell) counts on its own, and its depths are the heading levels it uses,
/// in order, so h2 + h4 number 1. / 1.1.
pub fn heading_orders(blocks: &[Block]) -> HashMap<BlockId, String> {
    fn gather<'a>(
        list: &'a [Block],
        run: &mut Vec<(BlockId, u8)>,
        containers: &mut Vec<&'a [Block]>,
    ) {
        for b in list {
            match &b.kind {
                BlockKind::Heading {
                    level,
                    seq_auto: true,
                } => run.push((b.id, *level)),
                BlockKind::Callout { .. } | BlockKind::Column { .. } => {
                    containers.push(&b.children);
                    continue;
                }
                BlockKind::Table(t) => t
                    .rows
                    .iter()
                    .flatten()
                    .for_each(|c| containers.push(&c.blocks)),
                _ => {}
            }
            gather(&b.children, run, containers);
        }
    }
    let mut out = HashMap::new();
    let mut containers = vec![blocks];
    while let Some(list) = containers.pop() {
        let mut run = vec![];
        gather(list, &mut run, &mut containers);
        let mut levels: Vec<u8> = run.iter().map(|r| r.1).collect();
        levels.sort_unstable();
        levels.dedup();
        let mut o: Vec<u32> = vec![];
        for (id, level) in run {
            let d = levels.iter().position(|l| *l == level).unwrap_or(0) + 1;
            if o.len() < d {
                o.resize(d, 1);
            } else {
                o.truncate(d);
                o[d - 1] += 1;
            }
            let s = if d == 1 {
                format!("{}.", o[0])
            } else {
                o.iter().map(u32::to_string).collect::<Vec<_>>().join(".")
            };
            out.insert(id, s);
        }
    }
    out
}

/// Marker text for an ordered item at nesting `depth` (1. → a. → i.).
pub fn ordered_marker(n: u32, depth: usize) -> String {
    match depth % 3 {
        0 => format!("{n}."),
        1 => format!("{}.", alpha(n)),
        _ => format!("{}.", roman(n)),
    }
}

fn alpha(mut n: u32) -> String {
    let mut s = vec![];
    while n > 0 {
        n -= 1;
        s.push((b'a' + (n % 26) as u8) as char);
        n /= 26;
    }
    s.iter().rev().collect()
}

fn roman(mut n: u32) -> String {
    const T: [(u32, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut s = String::new();
    for (v, r) in T {
        while n >= v {
            s.push_str(r);
            n -= v;
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(xml: &str) -> Core {
        Core::new(crate::qdoc::docxml::parse(xml).unwrap())
    }

    fn xml(c: &Core) -> String {
        crate::qdoc::docxml::serialize(&c.doc)
    }

    /// Times the steps of the history in a long document: FDL_BIG_DOC=<a DocxXML file>.
    #[test]
    #[ignore]
    fn big_doc_steps() {
        let Ok(p) = std::env::var("FDL_BIG_DOC") else {
            return;
        };
        let mut c =
            Core::new(crate::qdoc::docxml::parse(&std::fs::read_to_string(p).unwrap()).unwrap());
        let mut n = 0;
        c.doc.for_each_block(|_| n += 1);
        let t = Instant::now();
        let d = c.doc.clone();
        eprintln!("{n} blocks; a copy {:?}", t.elapsed());
        let t = Instant::now();
        assert!(d == c.doc);
        eprintln!("compared {:?}", t.elapsed());
        c.sel = Selection::caret(Pos::new(c.doc.blocks[c.doc.blocks.len() / 2].id, 0));
        for _ in 0..3 {
            let (g, t) = (c.generation, Instant::now());
            c.enter();
            let e = t.elapsed();
            let t = Instant::now();
            let ch = c.changes_since(g).unwrap();
            eprintln!(
                "enter {e:?}, then what changed {:?} ({} blocks)",
                t.elapsed(),
                ch.ids.len()
            );
        }
        let mid = c.doc.blocks.len() / 2;
        let last = c.doc.blocks.last().unwrap().id;
        let t = Instant::now();
        for _ in 0..10 {
            assert!(find_path(&c.doc.blocks, last).is_some())
        }
        eprintln!("find_path of the last block {:?}", t.elapsed() / 10);
        let t = Instant::now();
        c.paths.borrow_mut().fill(&c.doc.blocks);
        eprintln!("the path index {:?}", t.elapsed());
        let step = |c: &mut Core, what: &str, f: &dyn Fn(&mut Core)| {
            let (g, t) = (c.generation, Instant::now());
            f(c);
            let e = t.elapsed();
            let t = Instant::now();
            let ch = c.changes_since(g);
            eprintln!(
                "{what} {e:?}, then what changed {:?} ({:?} blocks)",
                t.elapsed(),
                ch.map(|c| c.ids.len())
            );
        };
        for k in 0..3 {
            let (a, b) = (
                c.doc.blocks[mid + 4 * k].id,
                c.doc.blocks[mid + 4 * k + 2].id,
            );
            c.sel = Selection {
                anchor: Pos::new(b, 0),
                head: Pos::new(a, 0),
            };
            step(&mut c, "delete across", &|c| c.backspace());
            let (a, b) = (c.doc.blocks[mid + 10].id, c.doc.blocks[mid + 11].id);
            step(&mut c, "move", &|c| c.move_block(a, b, true));
            c.sel = Selection::caret(Pos::new(c.doc.blocks[mid].id, 0));
            step(&mut c, "paste", &|c| c.paste_markdown("一\n\n二\n\n三"));
        }
        let t = Instant::now();
        c.undo();
        eprintln!("undo {:?}", t.elapsed());
        let t = Instant::now();
        c.redo();
        eprintln!("redo {:?}", t.elapsed());
    }

    #[test]
    fn word_at_finds_chinese_and_japanese_words() {
        let w = |s: &str, at: &str| {
            let r = word_at(s, s.find(at).unwrap());
            s[r].to_string()
        };
        // ObNote: upstream asserts ICU dictionary words (普通/文字); icu_segmenter not ported, one ideograph per word.
        assert_eq!(w("这是一段普通文字", "普"), "普");
        assert_eq!(w("段落 hello world 这是一段普通文字", "hello"), "hello");
        assert_eq!(w("中文和English混排", "Eng"), "English");
        assert_eq!(w("中文和English混排", "中"), "中");
        assert_eq!(w("我们今天去图书馆", "今"), "今");
        assert_eq!(w("安卓里面文本选取确实有较大问题", "选"), "选");
        assert_eq!(w("选区跟着滚动", "滚"), "滚");
        assert_eq!(w("日本語を勉強します", "勉"), "勉");
        assert_eq!(w("文字。下一句", "。"), "。");
        // Thai, Lao, Khmer, Burmese: UAX #29's words as before (ICU's dictionaries for them aren't carried)
        for (s, at) in [
            ("ทุกสองสัปดาห์", "สอง"),
            ("ພາສາລາວ", "ລາວ"),
            ("ភាសាខ្មែរ", "ខ្មែរ"),
            ("မြန်မာစာ", "စာ"),
            ("中文ทุกสอง", "ทุก"),
        ] {
            let i = s.find(at).unwrap();
            let r = word_at(s, i);
            let uax = s
                .split_word_bound_indices()
                .find(|(j, x)| i >= *j && i < j + x.len())
                .map(|(j, x)| j..j + x.len())
                .unwrap();
            assert_eq!(r, uax, "{s}");
        }
    }

    fn id(c: &Core, n: usize) -> BlockId {
        c.units()[n].id
    }

    #[test]
    fn typing_leaves_a_trail_of_the_blocks_it_changed() {
        let mut c = doc("<title>T</title><p>one</p><p>two</p>");
        let (one, two) = (id(&c, 1), id(&c, 2));
        let g0 = c.generation;
        assert_eq!(c.text_edits_since(g0), Some(&[][..]));
        c.sel = Selection::caret(Pos::new(one, 3));
        c.insert_text("x");
        c.backspace();
        c.sel = Selection::caret(Pos::new(two, 0));
        c.delete_forward();
        assert_eq!(c.text_edits_since(g0), Some(&[one, two][..]));
        let g1 = c.generation;
        c.replace_in_block(two, 0..0, "W");
        assert_eq!(
            c.text_edits_since(g1),
            Some(&[one, two][..]),
            "a later start is covered by the same trail"
        );
        // Anything else ends it: here a block split off.
        c.enter();
        assert_eq!(c.text_edits_since(g0), None);
        assert_eq!(c.text_edits_since(g1), None);
        // A copy keeps no trail, its generations being its own from then on.
        let g2 = c.generation;
        c.insert_text("y");
        assert!(c.text_edits_since(g2).is_some());
        assert_eq!(c.clone().text_edits_since(g2), None);
        // Typing over a selection that spans blocks is no text-only edit.
        c.sel = Selection {
            anchor: Pos::new(one, 0),
            head: Pos::new(two, 1),
        };
        let g3 = c.generation;
        c.insert_text("z");
        assert_eq!(c.text_edits_since(g3), None);
    }

    #[test]
    fn a_deleted_comment_comes_back_where_it_was() {
        let mut c = doc("<title>T</title><p>博士奖学金，三年</p><p>第二段</p>");
        let p = id(&c, 1);
        c.sel = Selection {
            anchor: Pos::new(p, 0),
            head: Pos::new(p, "博士奖学金，".len()),
        };
        let a = c.add_comment("eve", RichText::plain("这里")).unwrap();
        c.sel = Selection {
            anchor: Pos::new(id(&c, 2), 0),
            head: Pos::new(id(&c, 2), "第二".len()),
        };
        let b = c.add_comment("eve", RichText::plain("那里")).unwrap();
        c.reply_comment(&a, "bob", RichText::plain("好"));
        let before = xml(&c);
        let kept = c.comment_snapshot(&a).unwrap();
        assert!(c.delete_comment(&a));
        assert_ne!(xml(&c), before);
        assert!(c.restore_comment(kept));
        assert_eq!(
            xml(&c),
            before,
            "the thread, its replies, its place and its anchor"
        );
        assert_eq!(
            c.doc
                .comments
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            [a.as_str(), b.as_str()]
        );
        // a reply deleted comes back too
        let r = c.doc.comments[0].replies[1].id.clone();
        let kept = c.comment_snapshot(&a).unwrap();
        assert!(c.delete_reply(&a, &r));
        assert!(c.restore_comment(kept));
        assert_eq!(xml(&c), before);
    }

    #[test]
    fn paragraph_indent_skips_non_body_and_container_paragraphs() {
        let mut c = doc(
            "<title>T</title><h1>h</h1><ul><li>l<p>list child</p></li></ul>\
             <blockquote><p>q</p></blockquote>\
             <callout><p>c</p></callout><pre lang=\"plaintext\"><code>x</code></pre>\
             <table><tr><td><p>cell</p></td></tr></table><p>正文</p>",
        );
        let list_child = c
            .block_order(false)
            .into_iter()
            .find(|id| c.text_of(*id).is_some_and(|t| t.text == "list child"))
            .unwrap();
        assert!(matches!(c.kind_of(list_child), Some(BlockKind::Text)));
        assert!(!c.para_indent_scope(list_child));
        let body = c.block_order(false).into_iter().last().unwrap();
        for id in c.block_order(false) {
            assert_eq!(c.para_indent_scope(id), id == body);
        }
        // Only the plain paragraph at the end takes the indent.
        assert_eq!(c.indent_all_paragraphs(), 1);
        assert_eq!(xml(&c).matches(PARA_INDENT).count(), 1, "{}", xml(&c));
        assert!(
            xml(&c).ends_with(&format!("<p>{PARA_INDENT}正文</p>\n")),
            "{}",
            xml(&c)
        );
        // Typing right after the indent keeps the paragraph's styling.
        let mut c = doc("<title>T</title><p><b>粗</b>正文</p>");
        let p = id(&c, 1);
        assert_eq!(c.indent_all_paragraphs(), 1);
        c.sel = Selection::caret(Pos::new(p, PARA_INDENT.len()));
        c.insert_text("新");
        let t = c.text_of(p).unwrap();
        assert_eq!(t.text, format!("{PARA_INDENT}新粗正文"));
        let bold_at = |off: usize| {
            t.spans()
                .find(|(r, _)| r.contains(&off))
                .is_some_and(|(_, m)| m.bold)
        };
        assert!(bold_at(PARA_INDENT.len()));
        assert!(bold_at(PARA_INDENT.len() + "新".len()));
    }

    /// #625: Enter in an indented paragraph starts the next one indented,
    /// at its end and in its middle; an unindented one, a heading or a
    /// caret inside the indent don't.
    #[test]
    fn enter_carries_the_first_line_indent() {
        let mut c = doc("<title>T</title><p>\u{3000}\u{3000}一二</p><p>三</p>");
        let p = id(&c, 1);
        c.sel = Selection::caret(Pos::new(p, c.text_of(p).unwrap().text.len()));
        c.enter();
        let n = c.sel.head.block;
        assert_eq!(c.text_of(n).unwrap().text, PARA_INDENT);
        assert_eq!(c.sel.head.offset, PARA_INDENT.len());
        c.insert_text("新");
        assert_eq!(c.text_of(n).unwrap().text, format!("{PARA_INDENT}新"));
        // In the middle: the tail is indented.
        c.sel = Selection::caret(Pos::new(p, PARA_INDENT.len() + "一".len()));
        c.enter();
        assert_eq!(c.text_of(p).unwrap().text, format!("{PARA_INDENT}一"));
        assert_eq!(
            c.text_of(c.sel.head.block).unwrap().text,
            format!("{PARA_INDENT}二")
        );
        assert_eq!(c.sel.head.offset, PARA_INDENT.len());
        // Inside the indent, and in a paragraph without one: as before.
        c.sel = Selection::caret(Pos::new(p, "\u{3000}".len()));
        c.enter();
        assert!(!c
            .text_of(c.sel.head.block)
            .unwrap()
            .text
            .starts_with(PARA_INDENT));
        let q = c.doc.blocks.last().unwrap().id;
        c.sel = Selection::caret(Pos::new(q, "三".len()));
        c.enter();
        assert_eq!(c.text_of(c.sel.head.block).unwrap().text, "");
        assert!(c.undo());
    }

    #[test]
    fn indent_all_paragraphs_is_one_undo_step() {
        let mut c = doc("<title>T</title>\
             <p>一</p>\
             <p>\u{3000}\u{3000}二</p>\
             <h1>标题</h1>\
             <ul><li>列表项<p>列表里的段落</p></li></ul>\
             <blockquote><p>引用</p></blockquote>\
             <callout><p>高亮块</p></callout>\
             <table><tr><td><p>格</p></td></tr></table>\
             <pre lang=\"plaintext\"><code>f()</code></pre>");
        let before = xml(&c);
        assert_eq!(c.para_indent_count(), 2, "只有两句普通正文在范围内");
        // A selection inside an indented paragraph moves with its characters.
        c.sel = Selection {
            anchor: Pos::new(id(&c, 1), 0),
            head: Pos::new(id(&c, 1), 3),
        };
        assert_eq!(c.indent_all_paragraphs(), 1, "已缩进的那句不重复补");
        assert_eq!(
            c.sel,
            Selection {
                anchor: Pos::new(id(&c, 1), 0),
                head: Pos::new(id(&c, 1), 3 + PARA_INDENT.len())
            }
        );
        assert_eq!(c.indent_all_paragraphs(), 0);
        let mut texts = vec![];
        c.doc.for_each_block(|b| {
            if !b.text.text.is_empty() {
                texts.push(b.text.text.clone());
            }
        });
        let has = |s: &str| texts.iter().any(|t| t.as_str() == s);
        assert!(has("\u{3000}\u{3000}一"), "{texts:?}");
        assert!(has("\u{3000}\u{3000}二"), "{texts:?}");
        assert!(
            has("列表项") && has("列表里的段落") && has("引用") && has("高亮块") && has("格"),
            "{texts:?}"
        );
        assert!(c.undo());
        assert_eq!(xml(&c), before, "一次撤销退回全文缩进");
        assert!(!c.undo());
    }

    /// 右键: a click inside the selection keeps it, one outside replaces it.
    #[test]
    fn right_click_keeps_the_selection_it_lands_in() {
        let mut c = doc("<title>t</title><p>one two</p><p>three four</p>");
        let (a, b) = (id(&c, 1), id(&c, 2));
        // A caret has nothing to keep.
        c.sel = Selection::caret(Pos::new(a, 2));
        assert!(!c.selection_holds(Pos::new(a, 2)));
        // A selection across blocks: kept anywhere from its start to its end,
        // in the middle block's whole length included.
        c.sel = Selection {
            anchor: Pos::new(a, 4),
            head: Pos::new(b, 5),
        };
        assert!(c.selection_holds(Pos::new(a, 4)));
        assert!(c.selection_holds(Pos::new(a, 6)));
        assert!(c.selection_holds(Pos::new(b, 3)));
        assert!(!c.selection_holds(Pos::new(a, 1)));
        assert!(!c.selection_holds(Pos::new(b, 7)));
        // Whole blocks selected (handle click, Esc): kept on those blocks.
        c.clear_block_sel();
        c.select_block(a);
        assert!(c.selection_holds(Pos::new(a, 0)));
        assert!(!c.selection_holds(Pos::new(b, 0)));
    }

    #[test]
    fn a_renamed_picture_stays_renamed_after_undo() {
        let mut c = doc(
            r#"<title>t</title><p>x</p><img href="/lib/a.assets/i.png"/><img href="/lib/a.assets2/i.png"/>"#,
        );
        c.checkpoint(EditKind::Other);
        c.doc.blocks.remove(0);
        assert!(c.follow_assets(&[("/lib/a.assets".into(), "/lib/b.assets".into())]));
        for _ in 0..2 {
            assert!(c
                .asset_refs()
                .iter()
                .all(|s| !std::path::Path::new(s).starts_with("/lib/a.assets")));
            assert!(xml(&c).contains("b.assets") && xml(&c).contains("a.assets2"));
            c.undo();
        }
    }

    /// #220: a pasted web image relinked to its download, in tables too and
    /// across undo / redo, so stepping back never revives the expiring link.
    #[test]
    fn relink_image_rewrites_document_and_history() {
        let u = "https://f.cn/a?code=1";
        let mut c = doc(&format!("<title>t</title><p>x</p><img href=\"{u}\"/><table><tr><td><img href=\"{u}\"/></td></tr></table><img href=\"https://e/b.png\"/>"));
        c.checkpoint(EditKind::Other);
        c.doc.blocks.remove(0);
        c.checkpoint(EditKind::Other);
        c.doc.blocks.pop();
        assert!(c.undo());
        assert!(c.relink_image(u, "/lib/assets/a.png"));
        assert!(
            !xml(&c).contains(u)
                && xml(&c).matches("/lib/assets/a.png").count() == 2
                && xml(&c).contains("https://e/b.png")
        );
        assert!(c.redo());
        assert!(!xml(&c).contains(u));
        assert!(c.undo() && c.undo());
        assert!(!xml(&c).contains(u) && xml(&c).contains("<p>x</p>"));
        assert!(!c.relink_image(u, "/lib/assets/a.png"));
    }

    #[test]
    fn file_title_keeps_current_and_history_grapheme_boundaries() {
        for title in ["中文", "👩‍💻笔记", "e\u{301}cole"] {
            let mut c = doc("<title>abc</title><p>body</p>");
            c.sel = Selection::caret(Pos::new(TITLE, 1));
            c.checkpoint(EditKind::Other);
            c.receive_file_title(title);
            assert_eq!(c.sel.head.offset, 0);
            assert_eq!(c.undo.back().unwrap().sel.head.offset, 0);
            c.backspace();
            assert_eq!(c.doc.title.text, title);
            assert!(c.undo());
            assert_eq!(c.doc.title.text, title);
        }
    }

    #[test]
    fn unchanged_code_fold_keeps_pending_edit_generation_valid() {
        let mut c = doc("<title>T</title><p>a</p><pre lang=\"plaintext\"><code>x</code></pre>");
        let code = id(&c, 2);
        let generation = c.generation;
        for block in [code, TITLE, id(&c, 1)] {
            assert!(!c.set_code_folded(block, false));
            assert_eq!(c.generation, generation);
        }
        assert!(c.set_code_folded(code, true));
        let folded_generation = c.generation;
        assert!(folded_generation > generation);
        assert!(!c.set_code_folded(code, true));
        assert_eq!(c.generation, folded_generation);
    }

    /// A code block's fold is saved with the document, outside the edit history.
    #[test]
    fn code_folds_are_saved_not_undone() {
        let mut c = doc("<title>T</title><p>a</p><pre lang=\"plaintext\"><code>x</code></pre>");
        let code = id(&c, 2);
        c.sel = Selection::caret(Pos::new(code, 1));
        c.checkpoint(EditKind::Other);
        c.insert_text("y");
        assert!(c.set_code_folded(code, true));
        assert!(!c.set_code_folded(code, true));
        assert_eq!(
            c.block_sel_ids(),
            vec![code],
            "the caret leaves the hidden code"
        );
        assert!(
            xml(&c).contains("<pre lang=\"plaintext\" folded=\"true\"><code>xy</code></pre>"),
            "{}",
            xml(&c)
        );
        assert!(c.undo());
        assert!(
            xml(&c).contains("<pre lang=\"plaintext\" folded=\"true\"><code>x</code></pre>"),
            "{}",
            xml(&c)
        );
        assert!(!c.set_code_folded(id(&c, 1), true), "only code blocks");
        c.turn_into(&[code], BlockKind::Text);
        assert!(!c.block(code).unwrap().folded, "{}", xml(&c));
        let c = doc("<title>T</title><pre lang=\"plaintext\" folded=\"true\"><code>x</code></pre>");
        assert_eq!(
            c.sel.head.block, TITLE,
            "opening never starts inside folded code"
        );
    }

    #[test]
    fn outline_moves_whole_sections() {
        // #582: dragging B in the outline above A takes B's body and subsection along.
        let src =
            "<title>T</title><h1>A</h1><p>a</p><h1>B</h1><p>b</p><h2>B1</h2><p>b1</p><h1>C</h1>";
        let mut c = doc(src);
        let (a, b, cc) = (id(&c, 1), id(&c, 3), id(&c, 7));
        assert_eq!(c.section_ids(b).len(), 4);
        let flat = |c: &Core| xml(c).lines().map(str::trim).collect::<String>();
        assert!(c.move_section(b, a, SectionPlace::Before));
        assert!(
            flat(&c).contains("<h1>B</h1><p>b</p><h2>B1</h2><p>b1</p><h1>A</h1><p>a</p><h1>C</h1>"),
            "{}",
            flat(&c)
        );
        c.undo();
        assert_eq!(xml(&c), xml(&doc(src)));
        // Inside C: a level deeper, its subsection too.
        assert!(c.move_section(b, cc, SectionPlace::Inside));
        assert!(
            flat(&c).ends_with("<h1>C</h1><h2>B</h2><p>b</p><h3>B1</h3><p>b1</p>"),
            "{}",
            flat(&c)
        );
        // B1 out after B's section, up to B's level.
        let mut c = doc(src);
        let (b, b1) = (id(&c, 3), id(&c, 5));
        assert!(c.move_section(b1, b, SectionPlace::After));
        assert!(
            flat(&c).contains("<h1>B</h1><p>b</p><h1>B1</h1><p>b1</p><h1>C</h1>"),
            "{}",
            flat(&c)
        );
        // Not into itself.
        let mut c = doc(src);
        let (a, b, b1) = (id(&c, 1), id(&c, 3), id(&c, 5));
        assert!(!c.move_section(b, b1, SectionPlace::Inside));
        assert!(!c.move_section(a, a, SectionPlace::After));
    }

    #[test]
    fn blocks_dropped_beside_one_make_columns() {
        // B dragged to A's right (#569): a row of two halves, undone in one step.
        let src = "<title>T</title><p>a</p><p>b</p><p>c</p>";
        let mut c = doc(src);
        let (a, b, cc) = (id(&c, 1), id(&c, 2), id(&c, 3));
        assert!(c.move_beside(&[b], a, false));
        let flat = |c: &Core| xml(c).lines().map(str::trim).collect::<String>();
        let x = flat(&c);
        assert!(x.contains("<grid><column width-ratio=\"0.5\"><p>a</p></column><column width-ratio=\"0.5\"><p>b</p></column></grid><p>c</p>"), "{x}");
        // C beside B: a third column next to B's, the three a third each.
        assert!(c.move_beside(&[cc], b, false));
        assert_eq!(c.column_ratios(c.doc.blocks[0].id).len(), 3, "{}", xml(&c));
        assert!(!c.move_beside(&[a], a, true), "not beside itself");
        let grid = c.doc.blocks[0].id;
        assert!(!c.can_move_beside(&[grid], b), "rows don't go in rows");
        // B back out beside nothing but A's row: dragging the last block of a column out
        // takes the column away.
        c.undo();
        c.undo();
        assert_eq!(xml(&c), xml(&doc(src)));
        // Several blocks to the left of a heading.
        let mut c = doc("<title>T</title><h1>h</h1><p>x</p><p>y</p>");
        let (h, x, y) = (id(&c, 1), id(&c, 2), id(&c, 3));
        assert!(c.move_beside(&[x, y], h, true));
        assert!(flat(&c).contains("<grid><column width-ratio=\"0.5\"><p>x</p><p>y</p></column><column width-ratio=\"0.5\"><h1>h</h1></column></grid>"), "{}", xml(&c));
        // A column dragged out of a row of two dissolves the row.
        assert!(c.move_beside(&[h], x, false));
        assert!(
            c.doc
                .blocks
                .iter()
                .any(|b| matches!(b.kind, BlockKind::Grid)),
            "{}",
            xml(&c)
        );
    }

    #[test]
    fn block_menu_acts_on_the_selection() {
        // Three list items selected, the menu opened on the second: colours go on all (#665).
        let mut c = doc(
            "<title>T</title><ol><li>a</li></ol><ol><li>b</li></ol><ol><li>c</li></ol><p>d</p>",
        );
        let (a, b, cc, d) = (id(&c, 1), id(&c, 2), id(&c, 3), id(&c, 4));
        c.select_blocks(a, cc);
        assert_eq!(c.menu_targets(b), vec![a, b, cc]);
        assert_eq!(c.block_sel_ids(), vec![a, b, cc]);
        c.apply_marks_to_blocks(&[a, b, cc], |m| {
            m.text_color = Some(ColorName("red".into()))
        });
        c.set_block_bg(&[a, b, cc], Some(ColorName("yellow".into())));
        let x = xml(&c);
        assert_eq!(x.matches("red").count(), 3, "{x}");
        // A handle outside the selection takes just its block.
        assert_eq!(c.menu_targets(d), vec![d]);
        assert_eq!(c.block_sel_ids(), vec![d]);
    }

    #[test]
    fn paste_replaces_a_block_selection() {
        // ⌘A twice, then paste (#632): the whole body is replaced, in one undo step.
        let src = "<title>T</title><p>one</p><h1>two</h1><p>three</p>";
        let mut c = doc(src);
        c.sel = Selection::caret(Pos::new(id(&c, 1), 1));
        c.select_all();
        c.select_all();
        assert!(c.in_block_mode());
        c.begin_group();
        c.paste_over_block_sel();
        c.paste_markdown("new\nlines");
        c.end_group();
        let x = xml(&c);
        assert!(
            x.contains("new")
                && x.contains("lines")
                && !x.contains("one")
                && !x.contains("two")
                && !x.contains("three"),
            "{x}"
        );
        c.undo();
        assert_eq!(xml(&c), xml(&doc(src)));
        // One line over one selected block, and ⌘A once (the paragraph's text).
        let mut c = doc(src);
        c.select_block(id(&c, 2));
        c.begin_group();
        c.paste_over_block_sel();
        c.paste_text("x");
        c.end_group();
        let x = xml(&c);
        assert!(
            x.contains("<p>one</p>") && x.contains("<p>x</p>") && !x.contains("two"),
            "{x}"
        );
        let mut c = doc(src);
        c.sel = Selection::caret(Pos::new(id(&c, 1), 1));
        c.select_all();
        c.paste_text("y");
        assert!(
            xml(&c).contains("<p>y</p>") && !xml(&c).contains("one"),
            "{}",
            xml(&c)
        );
    }

    #[test]
    fn select_all_twice_deletes_a_folded_tail() {
        let mut c = doc("<title>T</title><h1>a</h1><h2 folded=\"true\">b</h2><p>hidden</p>");
        c.sel = Selection::caret(Pos::new(id(&c, 1), 0));
        c.select_all();
        c.select_all();
        assert_eq!(c.block_sel_ids().len(), 3);
        c.delete_selected_blocks();
        assert!(!xml(&c).contains("hidden"), "{}", xml(&c));
    }

    #[test]
    fn enter_on_a_folded_heading_never_hides_the_new_line() {
        let mut c =
            doc("<title>T</title><h1>a</h1><p>x</p><h1 folded=\"true\">b</h1><p>hidden</p>");
        let b = id(&c, 3);
        c.sel = Selection::caret(Pos::new(b, 1));
        c.enter();
        assert!(c.units().iter().any(|u| u.id == c.sel.head.block));
        assert!(c.block(b).unwrap().folded);
        assert!(
            xml(&c).ends_with("<p>hidden</p>\n<h1></h1>\n"),
            "{}",
            xml(&c)
        );
    }

    #[test]
    fn code_keeps_equations_as_source_and_never_holds_children() {
        let mut c = doc(
            "<title>T</title><p>e <latex>x^2</latex><ul><li>kid</li></ul></p><p>b <b>bold</b></p>",
        );
        let p = id(&c, 1);
        c.turn_into(
            &[p],
            BlockKind::Code {
                lang: "plaintext".into(),
                caption: None,
                wrap: false,
                show_code: false,
                raw: false,
                lines: true,
            },
        );
        assert!(
            xml(&c).starts_with(
                "<title>T</title>\n<pre lang=\"plaintext\"><code>e x^2</code></pre>\n<ul>"
            ),
            "{}",
            xml(&c)
        );
        // Deleting into code merges the tail as plain text, its children after the code block.
        let mut c = doc("<title>T</title><pre lang=\"plaintext\"><code>c</code></pre><p>b <b>bold</b><ul><li>kid</li></ul></p>");
        c.sel = Selection {
            anchor: Pos::new(id(&c, 1), 1),
            head: Pos::new(id(&c, 2), 2),
        };
        c.delete_selection();
        assert!(
            xml(&c).starts_with(
                "<title>T</title>\n<pre lang=\"plaintext\"><code>cbold</code></pre>\n<ul>"
            ),
            "{}",
            xml(&c)
        );
        // Nor does a drop open blocks that can't hold children.
        let mut c = doc("<title>T</title><hr/><p>a</p>");
        let (hr, a) = (id(&c, 1), id(&c, 2));
        assert!(!c.move_blocks(&[a], hr, DropPlace::FirstChild));
        // Found by the fuzzer: dropped files went in as a code block's or a divider's
        // children, which nothing shows or saves; they go after it.
        let mut c = doc("<title>T</title><pre lang=\"rust\"><code>c</code></pre><hr/>");
        let (code, hr) = (id(&c, 1), id(&c, 2));
        c.insert_blocks_at(vec![Block::text("x")], code, DropPlace::FirstChild);
        c.insert_blocks_at(vec![Block::text("y")], hr, DropPlace::FirstChild);
        assert_eq!(xml(&c), "<title>T</title>\n<pre lang=\"rust\"><code>c</code></pre>\n<p>x</p>\n<hr/>\n<p>y</p>\n");
    }

    /// Found by the fuzzer: ⌘B or a color with blocks selected (Esc, a marquee, cells) styled a
    /// code block among them, which saving then dropped.
    #[test]
    fn marks_on_selected_blocks_skip_code() {
        let mut c = doc("<title>T</title><p>a</p><pre lang=\"rust\"><code>fn</code></pre>");
        let (p, code) = (id(&c, 1), id(&c, 2));
        c.select_blocks(p, code);
        let ids = c.block_sel_ids();
        assert_eq!(ids, [p, code]);
        c.apply_marks_to_blocks(&ids, |m| m.bold = true);
        c.apply_marks_to_blocks(&ids, |m| m.text_color = Some(ColorName("red".into())));
        assert_eq!(xml(&c), "<title>T</title>\n<p><span text-color=\"red\"><b>a</b></span></p>\n<pre lang=\"rust\"><code>fn</code></pre>\n");
        assert!(c
            .block(code)
            .unwrap()
            .text
            .runs
            .iter()
            .all(|r| r.marks == Marks::default()));
    }

    /// 格式刷 (#829): a whole heading in blue painted over a highlighted paragraph makes it the same
    /// heading in blue, its highlight gone, in one undo step; part of a line takes its marks alone,
    /// and inline code and links stay where they were.
    #[test]
    fn format_painter_takes_marks_and_a_whole_blocks_kind() {
        let mut c = doc("<title>T</title><h2><span text-color=\"blue\">一、每天必做</span></h2><p>x</p><p><span background-color=\"yellow\">二、每周必做</span></p>");
        let (h, p) = (id(&c, 1), id(&c, 3));
        c.sel = Selection {
            anchor: Pos::new(h, 0),
            head: Pos::new(h, c.len_of(h)),
        };
        let brush = c.pick_format().unwrap();
        assert!(matches!(
            brush.kind,
            Some(BlockKind::Heading { level: 2, .. })
        ));
        c.sel = Selection {
            anchor: Pos::new(p, 0),
            head: Pos::new(p, c.len_of(p)),
        };
        c.paint_format(&brush);
        assert_eq!(xml(&c), "<title>T</title>\n<h2><span text-color=\"blue\">一、每天必做</span></h2>\n<p>x</p>\n<h2><span text-color=\"blue\">二、每周必做</span></h2>\n");
        c.undo();
        assert_eq!(c.kind_of(p), Some(&BlockKind::Text));
        // part of a line: its marks, not its kind
        let mut c = doc("<title>T</title><h1><b>粗</b>体</h1><p>甲<code>c</code><a href=\"https://a.com/\">链</a></p>");
        let (h, p) = (id(&c, 1), id(&c, 2));
        c.sel = Selection {
            anchor: Pos::new(h, 0),
            head: Pos::new(h, "粗".len()),
        };
        let brush = c.pick_format().unwrap();
        assert_eq!((brush.bold, brush.kind.is_none()), (true, true));
        c.sel = Selection {
            anchor: Pos::new(p, 0),
            head: Pos::new(p, c.len_of(p)),
        };
        c.paint_format(&brush);
        assert_eq!(c.kind_of(p), Some(&BlockKind::Text));
        let t = &c.block(p).unwrap().text;
        assert!(t.spans().all(|(_, m)| m.bold));
        assert!(t.spans().any(|(_, m)| m.code) && t.spans().any(|(_, m)| m.link.is_some()));
    }

    /// Found by the fuzzer: Markdown with a quote pasted on an empty folded heading left the
    /// caret on the quote itself (no place for a caret): the end of what was pasted was looked
    /// for among the blocks on screen, and the fold hid it.

    /// Found by the fuzzer: ⌘⇧↓ on blocks ending in a picture, with a folded heading next, put
    /// the heading above them; the fold hid the picture and the selection's end jumped to the
    /// document's first place (here a table cell), across the table's edge.
    #[test]
    fn a_selection_end_on_a_picture_a_fold_hides_stays_on_it() {
        let mut c = doc("<title>T</title><table><tr><td><p>c</p></td></tr></table><p>a</p><img src=\"x.png\"/><h1 folded=\"true\">H</h1><p>藏</p>");
        let [a, img, h] = [1, 2, 3].map(|i| c.doc.blocks[i].id);
        c.sel = Selection {
            anchor: Pos::new(a, 0),
            head: Pos::new(img, 0),
        };
        c.move_block(h, a, false);
        assert_eq!(
            c.sel,
            Selection {
                anchor: Pos::new(a, 0),
                head: Pos::new(img, 0)
            }
        );
        c.reveal_caret();
        assert!(c.units().iter().any(|u| u.id == img), "{}", xml(&c));
    }

    /// #237: the unused-asset sweep reads the disk, so an editor has to say
    /// what it can still bring back — the document, and the snapshots behind it.
    #[test]
    fn asset_refs_keep_a_picture_undo_can_bring_back() {
        let mut c = doc("<title>T</title><img src=\"/lib/.assets/a.png\"/><p>x</p>");
        assert_eq!(c.asset_refs(), ["/lib/.assets/a.png".to_string()]);
        c.delete_block(id(&c, 1));
        assert!(!c.asset_refs().is_empty(), "the picture is one Undo away");
        assert!(c.asset_refs().iter().any(|s| s.ends_with("a.png")));
        assert!(c.undo());
        assert_eq!(c.asset_refs(), ["/lib/.assets/a.png".to_string()]);
        // The cover is a file of the library's assets as much as a picture is.
        let c = doc("<title cover=\".assets/c.png\">T</title><p>x</p>");
        assert_eq!(c.asset_refs(), [".assets/c.png".to_string()]);
    }

    #[test]
    fn undo_keeps_folds_and_icon() {
        let mut c = doc("<title>T</title><h1>h</h1><p>a</p>");
        let h = id(&c, 1);
        c.sel = Selection::caret(Pos::new(id(&c, 2), 1));
        c.insert_text("b");
        c.toggle_fold(h);
        c.doc.icon = Some("🐱".into());
        c.undo();
        assert_eq!(c.text_of(id(&c, 1)).map(|t| t.text.as_str()), Some("h"));
        assert!(c.block(h).unwrap().folded);
        assert_eq!(c.doc.icon.as_deref(), Some("🐱"));
        assert!(xml(&c).contains("<p>a</p>"), "{}", xml(&c));
    }

    /// Side drops preserve images and captions across new/existing grids and undo.
    #[test]
    fn image_side_drop_creates_and_extends_grid() {
        for before in [false, true] {
            let mut c = doc("<img src=\"a.png\" caption=\"A\"/><p>Middle</p><img src=\"b.png\" caption=\"B\"/><img src=\"c.png\"/>");
            let (a, b, third) = (c.doc.blocks[0].id, c.doc.blocks[2].id, c.doc.blocks[3].id);
            let original = xml(&c);
            assert!(!c.move_image_beside(a, a, before));
            assert!(c.move_image_beside(b, a, before));
            let g = &c.doc.blocks[0];
            assert_eq!(g.children[usize::from(!before)].children[0].id, b);
            let pair = xml(&c);
            c.undo();
            assert_eq!(xml(&c), original);
            c.redo();
            assert_eq!(xml(&c), pair);
            assert!(c.move_image_beside(third, a, before));
            assert_eq!(c.doc.blocks[0].children.len(), 3);
            assert!(c.move_image_beside(b, third, before));
            assert_eq!(c.doc.blocks[0].children.len(), 3);
            let saved = xml(&c);
            assert_eq!(
                crate::qdoc::docxml::serialize(&crate::qdoc::docxml::parse(&saved).unwrap()),
                saved
            );
            assert_eq!(c.block(a).unwrap().id, a);
            assert_eq!(c.block(b).unwrap().id, b);
        }
    }

    /// Pictures dropped beside one make a row in their order, left or right, undone at once.
    #[test]
    fn dropped_images_beside_make_a_row() {
        for before in [false, true] {
            let mut c = doc("<img src=\"a.png\"/><p>after</p>");
            let a = c.doc.blocks[0].id;
            let original = xml(&c);
            let pics = crate::qdoc::docxml::parse(
                "<title></title><img src=\"x.png\"/><img src=\"y.png\"/>",
            )
            .unwrap()
            .blocks;
            let (x, y) = (pics[0].id, pics[1].id);
            assert!(!c.insert_images_beside(vec![Block::text("no")], a, before));
            assert!(c.insert_images_beside(pics, a, before));
            let row: Vec<BlockId> = c.doc.blocks[0]
                .children
                .iter()
                .map(|col| col.children[0].id)
                .collect();
            assert_eq!(row, if before { vec![x, y, a] } else { vec![a, x, y] });
            assert_eq!(c.sel.head.block, y);
            let saved = xml(&c);
            assert_eq!(
                crate::qdoc::docxml::serialize(&crate::qdoc::docxml::parse(&saved).unwrap()),
                saved
            );
            c.undo();
            assert_eq!(xml(&c), original);
        }
        // Not beside a paragraph.
        let mut c = doc("<p>text</p>");
        let p = c.doc.blocks[0].id;
        let pics = crate::qdoc::docxml::parse("<title></title><img src=\"x.png\"/>")
            .unwrap()
            .blocks;
        assert!(!c.insert_images_beside(pics, p, false));
    }

    #[test]
    fn move_blocks_reorders_nests_and_undoes() {
        let mut c = doc("<title>T</title><p>a</p><p>b</p><ul><li>c</li></ul>");
        let (a, b, li) = (id(&c, 1), id(&c, 2), id(&c, 3));
        assert!(c.move_blocks(&[a], b, DropPlace::After));
        assert!(
            xml(&c).starts_with("<title>T</title>\n<p>b</p>\n<p>a</p>"),
            "{}",
            xml(&c)
        );
        assert!(c.move_blocks(&[a, b], li, DropPlace::FirstChild));
        let li_el = c.block(li).unwrap();
        assert_eq!(
            li_el.children.iter().map(|x| x.id).collect::<Vec<_>>(),
            vec![a, b]
        );
        // Into its own subtree, or where it already is: nothing happens.
        assert!(!c.move_blocks(&[li], a, DropPlace::After));
        assert!(!c.move_blocks(&[b], a, DropPlace::After));
        c.undo();
        c.undo();
        assert!(
            xml(&c).starts_with("<title>T</title>\n<p>a</p>\n<p>b</p>"),
            "{}",
            xml(&c)
        );
    }

    #[test]
    fn can_fold_follows_feishu() {
        let c = doc(concat!(
            "<title>T</title><h2>h</h2><p>plain</p><p>parent<p>child</p></p><ul><li>leaf</li><li folded=\"true\">gone</li></ul>",
            "<callout emoji=\"💡\"><ul><li>x<ul><li>y</li></ul></li></ul></callout>",
            "<table><tbody><tr><td><h2>in cell</h2></td></tr></tbody></table>"
        ));
        fn walk(list: &[Block], t: &str) -> Option<BlockId> {
            list.iter().find_map(|b| {
                let rows = match &b.kind {
                    BlockKind::Table(tb) => tb
                        .rows
                        .iter()
                        .flat_map(|r| r.iter())
                        .find_map(|cell| walk(&cell.blocks, t)),
                    _ => None,
                };
                (b.text.text == t)
                    .then_some(b.id)
                    .or(rows)
                    .or_else(|| walk(&b.children, t))
            })
        }
        let find = |t: &str| walk(&c.doc.blocks, t).unwrap();
        assert!(c.can_fold(find("h")));
        assert!(!c.can_fold(find("plain")));
        assert!(c.can_fold(find("parent")));
        assert!(!c.can_fold(find("leaf")));
        // A list item stays foldable while marked folded, even with no children.
        assert!(c.can_fold(find("gone")));
        assert!(!c.can_fold(find("x")));
        assert!(!c.can_fold(find("in cell")));
    }

    #[test]
    fn undo_history_is_bounded() {
        let mut c = doc("<title>T</title><p>a</p>");
        for _ in 0..UNDO_STEPS + 10 {
            c.checkpoint(EditKind::Other);
        }
        assert_eq!(c.undo.len(), UNDO_STEPS);
        // Huge steps: memory wins, down to the minimum.
        for _ in 0..UNDO_MIN_STEPS + 5 {
            c.push_undo(Snapshot {
                doc: Kept::default(),
                sel: c.sel,
                bytes: UNDO_BYTES / 4,
                generation: None,
            });
        }
        assert_eq!(c.undo.len(), UNDO_MIN_STEPS);
        assert!(c.undo());
    }

    #[test]
    fn unfolding_to_a_heading_is_saved() {
        let mut c = doc("<title>T</title><h1 folded=\"true\">A</h1><h2>B</h2><p>b1</p>");
        let b = c.doc.blocks[1].id;
        c.dirty = false;
        c.unfold_to(b);
        assert!(c.dirty);
        assert_eq!(
            xml(&c),
            "<title>T</title>\n<h1>A</h1>\n<h2>B</h2>\n<p>b1</p>\n"
        );
        // Nothing hidden: nothing to save.
        c.dirty = false;
        c.unfold_to(b);
        assert!(!c.dirty);
    }

    #[test]
    fn folding_moves_hidden_caret_and_enter_skips_section() {
        let mut c = doc("<title>T</title><h1>A</h1><p>a1</p><h2>B</h2><p>b1</p><h1>C</h1>");
        let (a, b1) = (id(&c, 1), id(&c, 4));
        c.sel = Selection::caret(Pos::new(b1, 1));
        c.toggle_fold(a);
        assert!(c.dirty);
        assert_eq!(c.sel.head, Pos::new(a, 1));
        assert_eq!(c.units().len(), 3);
        c.enter();
        assert_eq!(xml(&c), "<title>T</title>\n<h1 folded=\"true\">A</h1>\n<p>a1</p>\n<h2>B</h2>\n<p>b1</p>\n<h1></h1>\n<h1>C</h1>\n");
    }

    #[test]
    fn undo_into_a_folded_block_puts_the_caret_on_the_fold() {
        // fuzz seed 1470: a selection inside a cell taken before an edit; the block holding one end
        // folded after it; undo put that end back in the hidden block (folds stay outside the
        // history), out of the cell's units, so the selection crossed the table's edge
        let mut c = doc("<title>T</title><p>top</p><table><tbody><tr><td><p>A<p>B</p></p><p>C</p></td></tr></tbody></table>");
        let (a, b, cc) = (id(&c, 2), id(&c, 3), id(&c, 4));
        c.sel = Selection {
            anchor: Pos::new(b, 0),
            head: Pos::new(cc, 1),
        };
        c.insert_text("x");
        c.toggle_fold(a);
        assert!(c.undo());
        assert_eq!(
            c.sel,
            Selection::caret(Pos::new(a, 1)),
            "the caret on the folded block, not in what it hides"
        );
        let us = c.units();
        assert!(
            us.iter().any(|u| u.id == a && u.scope.is_some()),
            "still in the cell"
        );
        assert!(c.redo());
        assert_eq!(c.sel, Selection::caret(Pos::new(a, 1)));
        // with nothing hidden the selection comes back as it was
        let mut c = doc("<title>T</title><p>top</p><table><tbody><tr><td><p>A<p>B</p></p><p>C</p></td></tr></tbody></table>");
        let (b, cc) = (id(&c, 3), id(&c, 4));
        c.sel = Selection {
            anchor: Pos::new(b, 0),
            head: Pos::new(cc, 1),
        };
        c.insert_text("x");
        assert!(c.undo());
        assert_eq!(
            c.sel,
            Selection {
                anchor: Pos::new(b, 0),
                head: Pos::new(cc, 1)
            }
        );
    }

    #[test]
    fn backspace_at_body_start_stays_in_body() {
        // Text, empty or not, never goes into the title, and no undo step is spent.
        for body in ["abc", ""] {
            let mut c = doc(&format!("<title>T</title><p>{body}</p>"));
            let b = id(&c, 1);
            c.sel = Selection::caret(Pos::new(b, 0));
            let steps = c.undo.len();
            c.backspace();
            c.delete_to_start();
            assert_eq!(xml(&c), format!("<title>T</title>\n<p>{body}</p>\n"));
            assert_eq!(c.sel.head, Pos::new(b, 0));
            assert_eq!(c.undo.len(), steps);
        }
        // An empty first line goes when text follows, caret moves down.
        let mut c = doc("<title>T</title><p></p><h2>x</h2>");
        c.sel = Selection::caret(Pos::new(id(&c, 1), 0));
        c.backspace();
        assert_eq!(xml(&c), "<title>T</title>\n<h2>x</h2>\n");
        assert_eq!(c.sel.head, Pos::new(id(&c, 1), 0));
        // Formatted blocks first turn into a paragraph, then stay put.
        for src in [
            "<ul><li>a</li></ul>",
            "<h1>a</h1>",
            "<blockquote><p>a</p></blockquote>",
            "<checkbox done=\"false\">a</checkbox>",
        ] {
            let mut c = doc(&format!("<title>T</title>{src}"));
            let first = c.units()[1].id;
            c.sel = Selection::caret(Pos::new(first, 0));
            c.backspace();
            assert_eq!(xml(&c), "<title>T</title>\n<p>a</p>\n", "{src}");
            c.backspace();
            assert_eq!(xml(&c), "<title>T</title>\n<p>a</p>\n", "{src}");
            assert_ne!(c.sel.head.block, TITLE);
        }
        // 退格键回到标题 brings the old merge back.
        let mut c = doc("<title>T</title><p>a</p>");
        c.backspace_to_title = true;
        c.sel = Selection::caret(Pos::new(id(&c, 1), 0));
        c.backspace();
        assert_eq!(c.doc.title.text, "Ta");
        assert_eq!(c.sel.head, Pos::new(TITLE, 1));
        // Delete at the end of the title still pulls the body up.
        let mut c = doc("<title>T</title><p>a</p><p>b</p>");
        c.sel = Selection::caret(Pos::new(TITLE, 1));
        c.delete_forward();
        assert_eq!(xml(&c), "<title>Ta</title>\n<p>b</p>\n");
    }

    #[test]
    fn enter_splits_and_backspace_merges() {
        let mut c = doc("<title>T</title><p>hello world</p>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, 5));
        c.enter();
        assert_eq!(c.units().len(), 3);
        assert_eq!(c.text_of(c.sel.head.block).unwrap().text, " world");
        c.backspace();
        assert_eq!(xml(&c), "<title>T</title>\n<p>hello world</p>\n");
        assert_eq!(c.sel.head, Pos::new(b, 5));
    }

    #[test]
    fn code_enter_keeps_indent_and_down_leaves_last_block() {
        let mut c = doc("<title>T</title><pre lang=\"py\"><code>def f():\n    x</code></pre>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, c.len_of(b)));
        c.enter();
        c.insert_text("y");
        assert!(
            xml(&c).contains("<pre lang=\"python\"><code>def f():\n    x\n    y</code></pre>"),
            "{}",
            xml(&c)
        );
        let t = c.trailing_line();
        assert_ne!(t, b);
        assert_eq!(c.trailing_line(), t);
        assert!(xml(&c).ends_with("</pre>\n<p></p>\n"), "{}", xml(&c));
    }

    #[test]
    fn copy_text_has_no_markdown_marks() {
        let mut c = doc("<title>T</title><h2>Head</h2><p>a <b>b</b></p><ul><li>one</li></ul>");
        let us = c.units();
        assert!(c.copied().is_none());
        let marks = |t: &str| ["#", "- ", "**", "*", "`"].iter().any(|m| t.contains(m));
        // Inside one block: the text as it reads.
        c.sel = Selection {
            anchor: Pos::new(us[2].id, 0),
            head: Pos::new(us[2].id, 3),
        };
        assert_eq!(c.copied().unwrap().0, "a b");
        // Across blocks, from the title, or blocks selected: still the plain text.
        c.sel = Selection {
            anchor: Pos::new(us[1].id, 0),
            head: Pos::new(us[3].id, 3),
        };
        let t = c.copied().unwrap().0;
        assert!(
            !marks(&t) && t.contains("Head") && t.contains("a b") && t.contains("one"),
            "{t:?}"
        );
        c.sel = Selection {
            anchor: Pos::new(TITLE, 0),
            head: Pos::new(us[2].id, 1),
        };
        assert_eq!(c.copied().unwrap().0, "T\nHead\na");
        c.select_block(us[1].id);
        c.block_sel_move(true, true);
        c.block_sel_move(true, true);
        let (t, blocks) = c.copied().unwrap();
        assert!(
            !marks(&t) && t.contains("Head") && t.contains("a b") && t.contains("one"),
            "{t:?}"
        );
        assert_eq!(blocks.len(), 3);
    }

    #[test]
    fn caret_on_picture_copies_and_cuts_it() {
        let mut c = doc("<title>T</title><p>a</p><img href=\"x.png\"/><p>b</p>");
        let us = c.units();
        c.sel = Selection::caret(Pos::new(us[2].id, 0));
        let (_, blocks) = c.copied().expect("a clicked picture is selected");
        assert!(matches!(
            blocks[..],
            [Block {
                kind: BlockKind::Image { .. },
                ..
            }]
        ));
        assert!(c.caret_on_atomic());
        c.backspace();
        assert_eq!(c.doc.blocks.len(), 2);
        c.sel = Selection::caret(Pos::new(us[1].id, 1));
        assert!(!c.caret_on_atomic() && c.copied().is_none());
    }

    #[test]
    fn backspace_stays_inside_table_cells() {
        let src = "<title>T</title><p>ab</p><table><tr><td><p>x</p></td><td><p></p><p>y</p></td></tr></table>";
        let mut c = doc(src);
        let us = c.units();
        // Start of the first cell: nothing happens, however often.
        c.sel = Selection::caret(Pos::new(us[2].id, 0));
        c.backspace();
        c.backspace();
        assert_eq!(xml(&c), xml(&doc(src)));
        assert!(!c.in_block_mode());
        // An empty first line of a cell goes; the next one takes the caret.
        c.sel = Selection::caret(Pos::new(us[3].id, 0));
        c.backspace();
        assert_eq!(c.sel.head, Pos::new(us[4].id, 0));
        assert!(xml(&c).contains("<td><p>y</p></td>"), "{}", xml(&c));
        // Then it stays put too.
        c.backspace();
        assert!(
            xml(&c).contains("<td><p>x</p></td><td><p>y</p></td>"),
            "{}",
            xml(&c)
        );
        assert_eq!(c.sel.head, Pos::new(us[4].id, 0));
        assert!(!c.in_block_mode());
        // Delete at the end of a cell doesn't pull the next one in.
        c.sel = Selection::caret(Pos::new(us[2].id, 1));
        c.delete_forward();
        assert!(
            xml(&c).contains("<td><p>x</p></td><td><p>y</p></td>"),
            "{}",
            xml(&c)
        );
    }

    #[test]
    fn backspace_in_empty_cell_selects_then_deletes_table() {
        let mut c = doc("<title>T</title><p>ab</p><table><tr><td><p>x</p></td><td><p></p></td></tr></table><p>cd</p>");
        let us = c.units();
        c.sel = Selection::caret(Pos::new(us[3].id, 0));
        c.backspace();
        assert!(c.in_block_mode());
        assert!(xml(&c).contains("<table>"), "{}", xml(&c));
        c.delete_selected_blocks();
        assert!(!xml(&c).contains("<table>"), "{}", xml(&c));
        // A nested table goes first, leaving the outer one.
        let mut c = doc("<title>T</title><table><tr><td><table><tr><td><p></p></td></tr></table></td><td><p>y</p></td></tr></table>");
        let us = c.units();
        c.sel = Selection::caret(Pos::new(us[1].id, 0));
        c.backspace();
        c.delete_selected_blocks();
        assert_eq!(xml(&c).matches("<table>").count(), 1, "{}", xml(&c));
    }

    #[test]
    fn backspace_after_table_selects_then_deletes_it() {
        let mut c = doc("<title>T</title><p>ab</p><table><tr><td><p>x</p></td><td><p></p></td></tr></table><p></p>");
        let last = c.units().last().unwrap().id;
        c.sel = Selection::caret(Pos::new(last, 0));
        // Empty line goes, table is selected.
        c.backspace();
        assert!(c.in_block_mode());
        assert!(xml(&c).contains("<table>"), "{}", xml(&c));
        assert!(!xml(&c).ends_with("<p></p>\n"), "{}", xml(&c));
        // Next Backspace (block mode) removes the table, caret lands on "ab".
        c.delete_selected_blocks();
        assert!(!xml(&c).contains("<table>"), "{}", xml(&c));
        assert_eq!(c.text_of(c.sel.head.block).unwrap().text, "ab");
        assert_eq!(c.sel.head.offset, 2);
        // And deletion keeps going through the text.
        c.backspace();
        assert_eq!(c.text_of(c.sel.head.block).unwrap().text, "a");

        // A non-empty line after the table stays; only the table is selected.
        let mut c = doc("<title>T</title><table><tr><td><p>x</p></td></tr></table><p>keep</p>");
        let last = c.units().last().unwrap().id;
        c.sel = Selection::caret(Pos::new(last, 0));
        c.backspace();
        assert!(c.in_block_mode());
        c.delete_selected_blocks();
        assert_eq!(xml(&c), "<title>T</title>\n<p>keep</p>\n");
    }

    #[test]
    fn a_table_caption_survives_editing_saving_and_reopening() {
        let mut c = doc("<title>T</title><table><tr><td><p>a</p></td></tr></table><p>b</p>");
        let t = c.doc.blocks[0].id;
        // 编辑表注:界面按 Typing 检查点后直接改表字段。
        c.checkpoint(EditKind::Typing);
        let Some(b) = c.block_mut(t) else { panic!() };
        let BlockKind::Table(tt) = &mut b.kind else {
            panic!("table expected")
        };
        tt.caption = Some("材料 $x^2$".into());
        let saved = xml(&c);
        assert!(saved.contains("<table caption=\"材料 $x^2$\">"), "{saved}");
        // 保存后重开:表注仍在,原样再存一次一个字节都不变。
        let mut c2 = doc(&saved);
        let t2 = c2.doc.blocks[0].id;
        let BlockKind::Table(t2t) = &c2.doc.blocks[0].kind else {
            panic!()
        };
        assert_eq!(t2t.caption.as_deref(), Some("材料 $x^2$"));
        assert_eq!(xml(&c2), saved);
        // 清空表注等于没有:不写属性,读回是 None。
        c2.checkpoint(EditKind::Typing);
        let BlockKind::Table(t3) = &mut c2.block_mut(t2).unwrap().kind else {
            panic!()
        };
        t3.caption = None;
        assert!(!xml(&c2).contains("caption="), "{}", xml(&c2));
        // 撤销回到有表注的版本。
        assert!(c2.undo());
        assert!(xml(&c2).contains("caption=\"材料 $x^2$\""));
        // 最初那次编辑也只是一步撤销。
        assert!(c.undo());
        assert!(!xml(&c).contains("caption="));
    }

    #[test]
    fn delete_before_table_selects_it() {
        let mut c = doc("<title>T</title><p>ab</p><table><tr><td><p>x</p></td></tr></table>");
        let a = id(&c, 1);
        c.sel = Selection::caret(Pos::new(a, 2));
        c.delete_forward();
        assert!(c.in_block_mode());
        c.delete_selected_blocks();
        assert!(!xml(&c).contains("<table>"), "{}", xml(&c));
    }

    #[test]
    fn tab_steps_through_table_cells() {
        let mut c =
            doc("<title>T</title><table><tr><td><p></p></td><td><p></p></td></tr></table><p></p>");
        let a = id(&c, 1);
        c.sel = Selection::caret(Pos::new(a, 0));
        c.insert_text("a");
        assert!(c.cell_step(true));
        c.insert_text("b");
        assert!(c.cell_step(true));
        c.insert_text("c");
        assert!(c.cell_step(false));
        assert!(c.cell_step(false));
        c.insert_text("X");
        let out = xml(&c);
        assert!(out.contains("<td><p>aX</p></td>"), "{out}");
        assert!(out.contains("<td><p>b</p></td>"), "{out}");
        assert!(out.contains("<td><p>c</p></td>"), "{out}");
        assert_eq!(out.matches("<tr>").count(), 2, "{out}");
        let p = c.units().last().unwrap().id;
        c.sel = Selection::caret(Pos::new(p, 0));
        assert!(!c.cell_step(true));
    }

    #[test]
    fn up_down_keep_the_table_column() {
        let row = |r: usize| {
            format!(
                "<tr>{}</tr>",
                ["A", "B", "C"]
                    .map(|k| format!("<td><p>{k}{r}</p></td>"))
                    .concat()
            )
        };
        let c = doc(&format!(
            "<title>T</title><p>before</p><table>{}{}{}</table><p>after</p>",
            row(1),
            row(2),
            row(3)
        ));
        let us = c.units();
        let at = |name: &str| {
            us.iter()
                .position(|u| c.text_of(u.id).is_some_and(|t| t.text == name))
                .unwrap()
        };
        let name = |k: Option<usize>| k.map(|k| c.text_of(us[k].id).unwrap().text.clone());
        assert_eq!(
            name(c.cell_vertical(&us, at("B2"), false).unwrap()).as_deref(),
            Some("B1")
        );
        assert_eq!(
            name(c.cell_vertical(&us, at("B2"), true).unwrap()).as_deref(),
            Some("B3")
        );
        assert_eq!(
            name(c.cell_vertical(&us, at("C1"), false).unwrap()).as_deref(),
            Some("before")
        );
        assert_eq!(
            name(c.cell_vertical(&us, at("A3"), true).unwrap()).as_deref(),
            Some("after")
        );
        assert_eq!(c.cell_vertical(&us, at("before"), true), None);
        let c = doc("<title>T</title><table><tr><td><p>a</p></td><td><p>b</p></td></tr></table>");
        let us = c.units();
        assert_eq!(c.cell_vertical(&us, 1, true), Some(None));
        // A cell holding two paragraphs steps between them first.
        let c = doc("<title>T</title><table><tr><td><p>x</p><p>y</p></td></tr><tr><td><p>z</p></td></tr></table>");
        let us = c.units();
        assert_eq!(c.cell_vertical(&us, 1, true), None);
        assert_eq!(c.cell_vertical(&us, 2, true), Some(Some(3)));
        assert_eq!(c.cell_vertical(&us, 3, false), Some(Some(2)));
    }

    #[test]
    fn typed_url_becomes_link() {
        let mut c = doc("<title>T</title><p></p>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, 0));
        c.insert_text("见 www.a.com/x).");
        c.insert_text(" ");
        assert!(c.autolink());
        c.insert_text("https:// ");
        assert!(!c.autolink());
        assert!(
            xml(&c)
                .contains("<p>见 <a href=\"https://www.a.com/x\">www.a.com/x</a>). https:// </p>"),
            "{}",
            xml(&c)
        );
    }

    /// 中英文之间自动加空格 (#293): typing, IME commits of several characters,
    /// code blocks left alone; 整理本文空格 over title, folded, table and nested
    /// text in one undo step, the caret kept on its character.
    /// Types `s` a character at a time as the view does, with `c.typing`'s options.
    fn type_like_view(c: &mut Core, s: &str) {
        for ch in s.chars() {
            let t = ch.to_string();
            if c.pair_before(&t) {
                c.markdown_inline_shortcut();
                continue;
            }
            c.insert_text(&t);
            c.smart_typed(&t);
            c.calc_typed(&t);
            c.pair_typed(&t);
            if t == " " {
                let _ = c.markdown_block_shortcut() || c.markdown_divider();
            } else if t == "-" {
                c.markdown_divider();
            }
            c.markdown_inline_shortcut();
        }
    }

    /// #570: `=` after a sum, when the option is on; ⌘Z takes the answer, not the sum.
    #[test]
    fn a_sum_typed_gets_its_answer() {
        let text = |c: &Core, n| c.text_of(id(c, n)).unwrap().text.clone();
        let sheet = |on: bool| {
            let mut c = doc("<title>T</title><p></p><p>了</p><pre><code></code></pre>");
            c.typing.calc = on;
            c.sel = Selection::caret(Pos::new(id(&c, 1), 0));
            c
        };
        let mut c = sheet(false);
        type_like_view(&mut c, "1+2=");
        assert_eq!(text(&c, 1), "1+2=", "off until turned on");
        for pairs in [false, true] {
            let mut c = sheet(true);
            c.typing.auto_pair = pairs;
            type_like_view(&mut c, "3.14*2.5+(144)^0.5=");
            assert_eq!(text(&c, 1), "3.14*2.5+(144)^0.5=19.85");
            assert_eq!(c.sel.head.offset, text(&c, 1).len());
            c.undo();
            assert_eq!(text(&c, 1), "3.14*2.5+(144)^0.5=");
        }
        let mut c = sheet(true);
        type_like_view(&mut c, "2*3*4= 好 *5* 3*a* 4*5=");
        assert_eq!(text(&c, 1), "2*3*4=24 好 5 3a 4*5=20");
        assert!(
            xml(&c).contains("<p>2*3*4=24 好 <em>5</em> 3<em>a</em> 4*5=20</p>"),
            "still slanted: {}",
            xml(&c)
        );
        c.sel = Selection::caret(Pos::new(id(&c, 2), 0));
        type_like_view(&mut c, "1+2=");
        assert_eq!(text(&c, 2), "1+2=了", "before a word: as typed");
        let code = c
            .doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::Code { .. }))
            .unwrap()
            .id;
        c.sel = Selection::caret(Pos::new(code, 0));
        type_like_view(&mut c, "1+2=");
        assert_eq!(c.text_of(code).unwrap().text, "1+2=");
    }

    /// #570: the Chinese `＝`, a second `=`, the title, bold words, a selection typed over, and an `=` that isn't typed.
    #[test]
    fn a_sum_is_answered_once_and_only_in_the_text() {
        let sheet = || {
            let mut c = doc("<title>T</title><p></p><p><b>3*4</b></p><ul><li></li></ul>");
            c.typing.calc = true;
            c.sel = Selection::caret(Pos::new(id(&c, 1), 0));
            c
        };
        let text = |c: &Core, b| c.text_of(b).unwrap().text.clone();
        let mut c = sheet();
        let p = id(&c, 1);
        type_like_view(&mut c, "（1＋2）×3＝");
        assert_eq!(text(&c, p), "（1＋2）×3＝9");
        type_like_view(&mut c, "=");
        assert_eq!(text(&c, p), "（1＋2）×3＝9=", "the answer is no sum");
        assert!(!c.calc_typed("x") && !c.calc_typed(""));
        // `==` is typed as it is
        let mut c = sheet();
        type_like_view(&mut c, "1+2=");
        c.undo();
        type_like_view(&mut c, "=");
        assert_eq!(text(&c, id(&c, 1)), "1+2==");
        // the title keeps to its words
        let mut c = sheet();
        c.sel = Selection::caret(Pos::new(TITLE, 1));
        type_like_view(&mut c, " 1+2=");
        assert_eq!(c.doc.title.text, "T 1+2=");
        // bold goes on into the answer
        let mut c = sheet();
        let b = id(&c, 2);
        c.sel = Selection::caret(Pos::new(b, 3));
        type_like_view(&mut c, "=");
        assert_eq!(text(&c, b), "3*4=12");
        assert!(xml(&c).contains("<b>3*4=12</b>"), "{}", xml(&c));
        // over a selection
        c.sel = Selection {
            anchor: Pos::new(b, 3),
            head: Pos::new(b, 6),
        };
        assert!(!c.calc_typed("="), "a selection is not a caret");
        type_like_view(&mut c, "=");
        assert_eq!(text(&c, b), "3*4=12");
    }

    #[test]
    fn typing_options() {
        let text = |c: &Core, n| c.text_of(id(c, n)).unwrap().text.clone();
        // Markdown shortcuts off: what is typed stays as typed.
        let mut c = doc("<title>T</title><p></p>");
        c.sel = Selection::caret(Pos::new(id(&c, 1), 0));
        c.typing.md_shortcuts = false;
        type_like_view(&mut c, "# a **b** `c`");
        assert_eq!(xml(&c), "<title>T</title>\n<p># a **b** `c`</p>\n");
        assert!(!c.markdown_enter_shortcut());
        // On (the default): a heading with its marks.
        let mut c = doc("<title>T</title><p></p>");
        c.sel = Selection::caret(Pos::new(id(&c, 1), 0));
        type_like_view(&mut c, "# a **b**");
        assert_eq!(xml(&c), "<title>T</title>\n<h1>a <b>b</b></h1>\n");

        // Smart punctuation: curly quotes, an apostrophe, a dash after a word, an ellipsis; a divider still.
        let mut c = doc("<title>T</title><p></p><p></p><pre><code></code></pre>");
        c.typing.smart_punct = true;
        c.sel = Selection::caret(Pos::new(id(&c, 1), 0));
        type_like_view(&mut c, "\"Don't\" she said -- 'yes'...");
        assert_eq!(text(&c, 1), "“Don’t” she said — ‘yes’…");
        c.sel = Selection::caret(Pos::new(id(&c, 2), 0));
        type_like_view(&mut c, "---");
        assert!(xml(&c).contains("<hr/>"), "{}", xml(&c));
        let code = c
            .doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::Code { .. }))
            .unwrap()
            .id;
        c.sel = Selection::caret(Pos::new(code, 0));
        type_like_view(&mut c, "x = \"a\" -- 1...");
        assert_eq!(c.text_of(code).unwrap().text, "x = \"a\" -- 1...");
        // ⌘Z right after brings the straight quote back... with the typing it coalesced into.
        let mut c = doc("<title>T</title><p>a</p>");
        c.typing.smart_punct = true;
        c.sel = Selection::caret(Pos::new(id(&c, 1), 1));
        type_like_view(&mut c, " \"");
        assert_eq!(text(&c, 1), "a “");

        // Auto pairs: brackets and quotes close, a closing one steps over, Backspace takes an empty pair,
        // a selection is wrapped, an apostrophe stays one, a pair before a word isn't made.
        let mut c = doc("<title>T</title><p></p><p>word</p><p>it</p>");
        c.typing.auto_pair = true;
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, 0));
        type_like_view(&mut c, "f(x) 「好」 [");
        assert_eq!(text(&c, 1), "f(x) 「好」 []");
        assert_eq!(c.sel.head.offset, "f(x) 「好」 [".len());
        c.unpair_backspace();
        assert_eq!(text(&c, 1), "f(x) 「好」 ");
        let w = id(&c, 2);
        c.sel = Selection {
            anchor: Pos::new(w, 0),
            head: Pos::new(w, 4),
        };
        type_like_view(&mut c, "(");
        assert_eq!(text(&c, 2), "(word)");
        assert_eq!((c.sel.anchor.offset, c.sel.head.offset), (1, 5));
        c.sel = Selection::caret(Pos::new(w, 0));
        type_like_view(&mut c, "\"");
        assert_eq!(text(&c, 2), "\"(word)", "before a word: no pair");
        let i = id(&c, 3);
        c.sel = Selection::caret(Pos::new(i, 2));
        type_like_view(&mut c, "'s");
        assert_eq!(text(&c, 3), "it's");
        // Inline code typed with pairs on still turns into code.
        let mut c = doc("<title>T</title><p></p>");
        c.typing.auto_pair = true;
        c.sel = Selection::caret(Pos::new(id(&c, 1), 0));
        type_like_view(&mut c, "a `x` b");
        assert_eq!(xml(&c), "<title>T</title>\n<p>a <code>x</code> b</p>\n");

        // Code indent: what a level is.
        for (n, unit) in [(0, "\t"), (2, "  "), (4, "    ")] {
            let t = Typing {
                code_indent: n,
                ..Default::default()
            };
            assert_eq!(t.indent(), unit);
        }
    }

    #[test]
    fn cjk_spacing_typed_and_whole_document() {
        let mut c = doc("<title>T</title><p>用</p><pre lang=\"go\"><code>中a</code></pre>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, "用".len()));
        for s in ["i", "Phone", "拍了3张", " ", "a"] {
            c.insert_text(s);
            c.space_typed(s.len());
        }
        assert_eq!(c.text_of(b).unwrap().text, "用 iPhone 拍了 3 张 a");
        assert_eq!(c.sel.head.offset, c.text_of(b).unwrap().len());
        let code = id(&c, 2);
        c.sel = Selection::caret(Pos::new(code, "中a".len()));
        c.insert_text("文");
        assert!(!c.space_typed("文".len()));
        assert_eq!(c.text_of(code).unwrap().text, "中a文");

        let mut c = doc("<title>标题v2</title><h2 folded=\"true\">折叠a</h2><p>藏b</p><table><tr><td><p>格c</p></td></tr></table><ul><li>一<ul><li>二d</li></ul></li></ul><pre><code>码e</code></pre>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, "折叠a".len()));
        let before = xml(&c);
        assert_eq!(c.space_document(), 5);
        let after = xml(&c);
        for t in ["标题 v2", "折叠 a", "藏 b", "格 c", "二 d", "码e"] {
            assert!(after.contains(t), "{t}: {after}");
        }
        assert_eq!(c.sel.head.offset, "折叠 a".len());
        assert_eq!(c.space_document(), 0);
        c.undo();
        assert_eq!(xml(&c), before);
    }

    #[test]
    fn list_enter_on_empty_exits() {
        let mut c = doc("<title>T</title><ul><li>a</li></ul>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, 1));
        c.enter();
        c.enter();
        assert!(
            xml(&c).contains("<ul>\n  <li>a</li>\n</ul>\n<p></p>"),
            "{}",
            xml(&c)
        );
    }

    #[test]
    fn markdown_shortcuts() {
        let mut c = doc("<title>T</title><p></p>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, 0));
        for ch in ["#", "#", " "] {
            c.insert_text(ch);
        }
        assert!(c.markdown_block_shortcut());
        assert!(matches!(
            c.kind_of(b),
            Some(BlockKind::Heading { level: 2, .. })
        ));
        c.insert_text("a**b*");
        assert!(!c.markdown_inline_shortcut());
        c.insert_text("*");
        assert!(c.markdown_inline_shortcut());
        assert_eq!(xml(&c), "<title>T</title>\n<h2>a<b>b</b></h2>\n");
        c.undo();
        assert_eq!(c.text_of(b).unwrap().text, "a**b**");
    }

    #[test]
    fn a_divider_in_a_cell_has_a_line_after_it() {
        // #602: the paragraph after a divider put in a cell is in that cell, not the next one
        let mut c = doc("<title>T</title><table><colgroup><col width=\"100\"/><col width=\"100\"/></colgroup><tbody><tr><td><p>a</p></td><td><p>b</p></td></tr></tbody></table>");
        let a = c.units().iter().find(|u| c.is_in_table(u.id)).unwrap().id;
        c.sel = Selection::caret(Pos::new(a, 1));
        let d = c.insert_block(Block::new(BlockKind::Divider, RichText::default()));
        let p = c.ensure_paragraph_after(d);
        assert_eq!(c.cell_of(p), c.cell_of(a));
        assert!(
            xml(&c).contains("<td><p>a</p><hr/><p></p></td><td><p>b</p></td>"),
            "{}",
            xml(&c)
        );
    }

    #[test]
    fn selected_cells_turn_into_equations() {
        // 转为公式 on the cell toolbar: each selected cell's words become an equation, in one undo step
        let src = "<title>T</title><table><colgroup><col width=\"100\"/><col width=\"100\"/><col width=\"100\"/></colgroup><tbody><tr><td><p>a+b</p></td><td><p>x^2</p><p></p></td><td><p>keep</p></td></tr></tbody></table>";
        let mut c = doc(src);
        let table = c.doc.blocks[0].id;
        c.select_cells(crate::qdoc::editor::table_ops::CellSel {
            table,
            anchor: (0, 0),
            head: (0, 1),
            kind: crate::qdoc::editor::table_ops::CellSelKind::Range,
        });
        assert_eq!(c.cells_to_equations(), 2);
        let out = xml(&c);
        assert!(out.contains("<td><p><latex>a+b</latex></p></td><td><p><latex>x^2</latex></p><p></p></td><td><p>keep</p></td>"), "{out}");
        c.undo();
        assert!(
            xml(&c).contains("<td><p>a+b</p></td><td><p>x^2</p><p></p></td>"),
            "{}",
            xml(&c)
        );
    }

    #[test]
    fn equations_in_table_cells() {
        // a cell's paragraph takes an equation as the page's does: `$…$` typed, the selection turned
        let src = "<title>T</title><table><colgroup><col width=\"100\"/><col width=\"100\"/></colgroup><tbody><tr><td><p></p></td><td><p>a+b</p></td></tr></tbody></table>";
        let mut c = doc(src);
        let cells: Vec<BlockId> = c
            .units()
            .iter()
            .filter(|u| c.is_in_table(u.id))
            .map(|u| u.id)
            .collect();
        assert_eq!(cells.len(), 2);
        c.sel = Selection::caret(Pos::new(cells[0], 0));
        c.insert_text("$x^2$");
        assert!(c.markdown_inline_shortcut());
        c.sel = Selection {
            anchor: Pos::new(cells[1], 0),
            head: Pos::new(cells[1], 3),
        };
        assert!(c.selection_to_equation().is_some());
        let out = xml(&c);
        assert!(
            out.contains("<td><p><latex>x^2</latex></p></td><td><p><latex>a+b</latex></p></td>"),
            "{out}"
        );
        // and back from DocxXML (ObNote: upstream also round-trips Markdown; markdown.rs not ported)
        assert_eq!(
            crate::qdoc::docxml::serialize(&crate::qdoc::docxml::parse(&out).unwrap()),
            out
        );
    }

    #[test]
    fn markdown_equations() {
        for (typed_text, src) in [
            ("x $a^2$", Some("a^2")),
            ("x $$b$$", Some("b")),
            ("x$a$", None),
            ("$ $", None),
            ("价格：$5", None),
            ("QPS：$1000 / 30 = 33$", Some("1000 / 30 = 33")),
            ("外推：$1 \\\\times 2 = 2$", Some("1 \\times 2 = 2")),
        ] {
            let mut c = doc("<title>T</title><p></p>");
            let b = id(&c, 1);
            c.sel = Selection::caret(Pos::new(b, 0));
            typed(&mut c, typed_text);
            let t = c.text_of(b).unwrap().text.clone();
            match src {
                Some(src) => {
                    let at = t.rfind(EQUATION).unwrap();
                    assert_eq!(
                        c.equation_source(Pos::new(b, at)).as_deref(),
                        Some(src),
                        "{typed_text}"
                    );
                    assert_eq!(c.sel.head.offset, t.len());
                }
                None => assert!(!t.contains(EQUATION), "{typed_text}"),
            }
        }
    }

    /// #69: `$$` (or `$$$$`) typed first, the caret moved between them and the
    /// source typed there: an equation once the caret leaves, not before.
    #[test]
    fn equation_delimiters_first() {
        for (pair, inside, source) in [("$$", 1, "X_t"), ("$$$$", 2, "\\frac{a}{b}")] {
            for after in ["", " cd"] {
                let mut c = doc("<title>T</title><p></p>");
                let b = id(&c, 1);
                c.sel = Selection::caret(Pos::new(b, 0));
                typed(&mut c, &format!("ab {pair}{after}"));
                c.sel = Selection::caret(Pos::new(b, 3 + inside));
                typed(&mut c, source);
                assert!(!c.equation_on_leave(), "still inside");
                assert!(!c.text_of(b).unwrap().text.contains(EQUATION));
                let raw = c.text_of(b).unwrap().text.clone();
                c.sel = Selection::caret(Pos::new(b, raw.len()));
                assert!(c.equation_on_leave());
                assert_eq!(
                    c.equation_source(Pos::new(b, 3)).as_deref(),
                    Some(source.replace("\\\\", "\\").as_str())
                );
                assert_eq!(c.text_of(b).unwrap().text, format!("ab {EQUATION}{after}"));
                assert_eq!(
                    c.sel.head.offset,
                    c.text_of(b).unwrap().len(),
                    "the caret stays after the text"
                );
                assert!(!c.equation_on_leave(), "once");
                c.undo();
                assert_eq!(c.text_of(b).unwrap().text, raw);
            }
        }
        // Left by moving before the pair: the caret keeps its place.
        let mut c = doc("<title>T</title><p></p>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, 0));
        typed(&mut c, "ab $$");
        c.sel = Selection::caret(Pos::new(b, 4));
        typed(&mut c, "y");
        c.sel = Selection::caret(Pos::new(b, 1));
        assert!(c.equation_on_leave());
        assert_eq!(c.sel.head.offset, 1);
        assert_eq!(c.equation_source(Pos::new(b, 3)).as_deref(), Some("y"));
    }

    /// What the typed closing `$` leaves alone stays text this way too: an
    /// amount, no boundary, an empty pair, a pair nobody typed in.
    #[test]
    fn equation_delimiters_first_rules() {
        for (text, inside, typed_in) in [("$$", 1, "5 and 6 "), ("x$$", 2, "a"), ("$ $", 1, "")] {
            let mut c = doc("<title>T</title><p></p>");
            let b = id(&c, 1);
            c.sel = Selection::caret(Pos::new(b, 0));
            typed(&mut c, text);
            c.sel = Selection::caret(Pos::new(b, inside));
            typed(&mut c, typed_in);
            let len = c.text_of(b).unwrap().len();
            c.sel = Selection::caret(Pos::new(b, len));
            assert!(!c.equation_on_leave(), "{text} {typed_in}");
            assert!(
                !c.text_of(b).unwrap().text.contains(EQUATION),
                "{text} {typed_in}"
            );
        }
        let mut c = doc("<title>T</title><p>$a$ b</p>");
        let b = id(&c, 1);
        // The caret only passing through: nothing typed between the pair.
        c.sel = Selection::caret(Pos::new(b, 1));
        assert!(!c.equation_on_leave());
        c.sel = Selection::caret(Pos::new(b, 5));
        assert!(!c.equation_on_leave());
    }

    #[test]
    fn equation_edits_coalesce() {
        let mut c = doc("<title>T</title><p>ab</p>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, 1));
        let p = c.insert_equation("").unwrap();
        c.break_coalescing();
        for s in ["x", "x^", "x^2"] {
            c.set_equation_source(p, s);
        }
        assert_eq!(c.equation_source(p).as_deref(), Some("x^2"));
        c.undo();
        assert_eq!(c.equation_source(p).as_deref(), Some(""));
        c.undo();
        assert_eq!(c.text_of(b).unwrap().text, "ab");
    }

    #[test]
    fn tab_indents_under_previous() {
        let mut c = doc("<title>T</title><ul><li>a</li><li>b</li><li>c</li></ul>");
        let b = id(&c, 2);
        c.sel = Selection::caret(Pos::new(b, 0));
        c.indent();
        assert_eq!(c.doc.blocks.len(), 2);
        assert_eq!(c.doc.blocks[0].children.len(), 1);
        c.outdent();
        assert_eq!(c.doc.blocks.len(), 3);
    }

    #[test]
    fn cross_block_delete() {
        let mut c = doc("<title>T</title><p>abc</p><hr/><h1>def</h1>");
        let a = id(&c, 1);
        let d = id(&c, 3);
        c.sel = Selection {
            anchor: Pos::new(a, 1),
            head: Pos::new(d, 2),
        };
        c.backspace();
        assert_eq!(xml(&c), "<title>T</title>\n<p>af</p>\n");
    }

    #[test]
    fn ordered_numbering() {
        let c = doc("<title>T</title><ol><li>a</li><li>b</li></ol><p>x</p><ol><li seq=\"5\">c</li><li>d</li></ol>");
        let bl = &c.doc.blocks;
        assert_eq!(ordered_number(bl, 1), 2);
        assert_eq!(ordered_number(bl, 4), 6);
        assert_eq!(ordered_marker(3, 1), "c.");
        assert_eq!(ordered_marker(4, 2), "iv.");
    }

    #[test]
    fn paste_multiline() {
        let mut c = doc("<title>T</title><p>xy</p>");
        let a = id(&c, 1);
        c.sel = Selection::caret(Pos::new(a, 1));
        c.paste_text("1\n2\n3");
        assert_eq!(
            xml(&c),
            "<title>T</title>\n<p>x1</p>\n<p>2</p>\n<p>3y</p>\n"
        );
        assert_eq!(c.sel.head.offset, 1);
    }

    #[test]
    fn paste_images_at_selection_undo_and_round_trip() {
        for (body, range, before, after) in [
            ("前后", 3..3, "前", "后"),
            ("前删除后", 3..9, "前", "后"),
            ("", 0..0, "", ""),
        ] {
            let mut c = doc(&format!("<title>T</title><p>{body}</p>"));
            let p = id(&c, 1);
            c.sel = Selection {
                anchor: Pos::new(p, range.start),
                head: Pos::new(p, range.end),
            };
            let original = xml(&c);
            let selection = c.sel;
            let images = crate::qdoc::docxml::parse(
                "<title></title><img src=\"a.png\"/><img src=\"b.png\"/><p></p>",
            )
            .unwrap();
            c.paste_blocks(images.blocks);
            let blocks = &c.doc.blocks;
            let first = usize::from(!before.is_empty());
            assert_eq!(blocks.len(), first + 3);
            if first > 0 {
                assert_eq!(blocks[0].text.text, before);
            }
            assert!(matches!(&blocks[first].kind, BlockKind::Image { src, .. } if src == "a.png"));
            assert!(
                matches!(&blocks[first + 1].kind, BlockKind::Image { src, .. } if src == "b.png")
            );
            assert_eq!(blocks[first + 2].text.text, after);
            assert_eq!(c.sel, Selection::caret(Pos::new(blocks[first + 2].id, 0)));
            let pasted = xml(&c);
            assert_eq!(xml(&doc(&pasted)), pasted);
            assert!(c.undo());
            assert_eq!(xml(&c), original);
            assert_eq!(c.sel, selection);
            assert!(c.redo());
            assert_eq!(xml(&c), pasted);
        }
    }

    #[test]
    fn paste_blocks_into_code_flattens() {
        let mut c = doc("<title>T</title><pre lang=\"python\"><code></code></pre>");
        c.sel = Selection::caret(Pos::new(id(&c, 1), 0));
        let src = crate::qdoc::docxml::parse(
            "<title>x</title><ul><li><b>a</b><ul><li>b</li></ul></li></ul><p>c</p>",
        )
        .unwrap();
        c.paste_blocks(src.blocks);
        assert_eq!(c.text_of(id(&c, 1)).unwrap().text, "a\n  b\nc");
    }

    #[test]
    fn paste_table_into_table() {
        let mut c = doc("<title>T</title><table><tbody><tr><td><p>1</p></td><td><p>2</p></td></tr></tbody></table>");
        let cell = id(&c, 2);
        c.sel = Selection::caret(Pos::new(cell, 0));
        let src = crate::qdoc::docxml::parse("<title>x</title><table><tbody><tr><td><p>a</p></td><td><p>b</p></td></tr><tr><td><p>c</p></td><td><p>d</p></td></tr></tbody></table>").unwrap();
        c.paste_blocks(src.blocks);
        let t = c.doc.blocks.iter().find_map(|b| match &b.kind {
            BlockKind::Table(t) => Some(t.clone()),
            _ => None,
        });
        let t = t.unwrap();
        let cells: Vec<String> = t
            .cells()
            .map(|(_, _, c)| c.blocks[0].text.text.clone())
            .collect();
        assert_eq!((t.rows.len(), t.ncols()), (2, 3));
        assert_eq!(cells, ["1", "a", "b", "", "c", "d"]);
        assert!(c.cell_sel.is_some());
        // Anything else with a table drops it, with a notice.
        let mut c = doc("<title>T</title><table><tbody><tr><td><p>1</p></td></tr></tbody></table>");
        c.sel = Selection::caret(Pos::new(id(&c, 1), 1));
        let src = crate::qdoc::docxml::parse(
            "<title>x</title><p>p</p><table><tbody><tr><td><p>a</p></td></tr></tbody></table>",
        )
        .unwrap();
        c.paste_blocks(src.blocks);
        assert_eq!(c.notice, Some("当前位置不支持粘贴表格"));
        assert_eq!(c.text_of(id(&c, 1)).unwrap().text, "1p");
    }

    fn typed(c: &mut Core, s: &str) {
        for ch in s.chars() {
            c.insert_text(&ch.to_string());
            if ch == ' ' {
                c.markdown_block_shortcut();
            }
            if ch == '-' || ch == ' ' {
                c.markdown_divider();
            }
            c.markdown_inline_shortcut();
        }
    }

    #[test]
    fn markdown_block_triggers() {
        let cases = [
            ("- ", "<ul>\n  <li></li>\n</ul>"),
            ("+ ", "<ul>\n  <li></li>\n</ul>"),
            ("3. ", "<ol>\n  <li seq=\"3\"></li>\n</ol>"),
            ("1。 ", "<ol>\n  <li></li>\n</ol>"),
            ("【】 ", "<checkbox"),
            ("> ", "<blockquote>"),
            ("```rust ", "<pre lang=\"rust\""),
            ("--- ", "<hr/>"),
            ("*** ", "<hr/>"),
        ];
        for (input, want) in cases {
            let mut c = doc("<title>T</title><p></p>");
            let b = id(&c, 1);
            c.sel = Selection::caret(Pos::new(b, 0));
            typed(&mut c, input);
            assert!(xml(&c).contains(want), "{input:?} -> {}", xml(&c));
        }
        // Full-width markers from a Chinese input method, then a half-width space.
        for (input, want) in [
            ("＃ ", "<h1>"),
            ("＃＃＃ ", "<h3>"),
            ("－ ", "<ul>\n  <li></li>\n</ul>"),
            ("＋ ", "<ul>\n  <li></li>\n</ul>"),
            ("＊ ", "<ul>\n  <li></li>\n</ul>"),
            ("—— ", "<ul>\n  <li></li>\n</ul>"),
            ("1． ", "<ol>\n  <li></li>\n</ol>"),
            ("3． ", "<ol>\n  <li seq=\"3\"></li>\n</ol>"),
            ("＞ ", "<blockquote>"),
            ("｜ ", "<blockquote>"),
            ("···rust ", "<pre lang=\"rust\""),
        ] {
            let mut c = doc("<title>T</title><p></p>");
            let b = id(&c, 1);
            c.sel = Selection::caret(Pos::new(b, 0));
            typed(&mut c, input);
            assert!(xml(&c).contains(want), "{input:?} -> {}", xml(&c));
            assert!(
                !xml(&c).contains(input.trim_end()),
                "{input:?} -> {}",
                xml(&c)
            );
        }
        // Not a marker: full-width text stays as typed.
        for input in ["＃标题 ", "——破折号 ", "中＃ ", "1．5 ", "· ", "·· "] {
            let mut c = doc("<title>T</title><p></p>");
            c.sel = Selection::caret(Pos::new(id(&c, 1), 0));
            typed(&mut c, input);
            assert_eq!(
                xml(&c),
                format!("<title>T</title>\n<p>{input}</p>\n"),
                "{input:?}"
            );
        }
        // "[x] " stays literal.
        let mut c = doc("<title>T</title><p></p>");
        c.sel = Selection::caret(Pos::new(id(&c, 1), 0));
        typed(&mut c, "[x] ");
        assert!(xml(&c).contains("<p>[x] </p>"), "{}", xml(&c));
    }

    #[test]
    fn markdown_display_equation_trigger() {
        // `$$` + Enter on an empty paragraph becomes a centred display equation.
        let mut c = doc("<title>T</title><p></p>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, 0));
        typed(&mut c, "$$");
        let p = c.markdown_display_equation().expect("triggers on $$");
        assert_eq!(p, Pos::new(b, 0));
        assert_eq!(c.sel, Selection::caret(Pos::new(b, EQUATION.len())));
        assert_eq!(c.equation_source(p).as_deref(), Some(""));
        assert_eq!(c.block(b).unwrap().align, Align::Center);
        assert_eq!(c.block(b).unwrap().kind, BlockKind::Text);
        // Undo restores the literal `$$` paragraph and its alignment.
        assert!(c.undo());
        assert_eq!(xml(&c), "<title>T</title>\n<p>$$</p>\n");
        assert_eq!(c.block(b).unwrap().align, Align::Left);
        // Also triggered via `markdown_enter_shortcut`, then edited and round-tripped.
        assert!(c.markdown_enter_shortcut());
        c.set_equation_source(Pos::new(b, 0), "E = mc^2");
        let out_xml = xml(&c);
        assert_eq!(
            out_xml,
            "<title>T</title>\n<p align=\"center\"><latex>E = mc^2</latex></p>\n"
        );
        let reparsed_xml = crate::qdoc::docxml::parse(&out_xml).unwrap();
        assert_eq!(crate::qdoc::docxml::serialize(&reparsed_xml), out_xml);
        // ObNote: upstream also round-trips Markdown here; markdown.rs not ported.
    }

    #[test]
    fn markdown_display_equation_guards() {
        // Code block: `$$` + Enter must not trigger.
        let mut c = doc("<title>T</title><pre lang=\"rust\">$$</pre>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, 2));
        assert_eq!(c.markdown_display_equation(), None);
        assert!(!c.markdown_enter_shortcut());
        assert_eq!(c.text_of(b).unwrap().text, "$$");
        // Table cell: must not trigger.
        let mut c = doc("<title>T</title><table><tr><td><p>$$</p></td></tr></table>");
        let cell = c.units().into_iter().find(|u| u.id != TITLE).unwrap().id;
        c.sel = Selection::caret(Pos::new(cell, 2));
        assert_eq!(c.markdown_display_equation(), None);
        assert!(!c.markdown_enter_shortcut());
        // Callout: must not trigger.
        let mut c = doc("<title>T</title><callout><p>$$</p></callout>");
        let inside = c.units().into_iter().find(|u| u.id != TITLE).unwrap().id;
        c.sel = Selection::caret(Pos::new(inside, 2));
        assert_eq!(c.markdown_display_equation(), None);
        assert!(!c.markdown_enter_shortcut());
        // Non-empty paragraph (extra text before or after `$$`): must not trigger.
        for (src, off) in [
            ("<title>T</title><p>$$x</p>", 2),
            ("<title>T</title><p>x$$</p>", 3),
        ] {
            let mut c = doc(src);
            c.sel = Selection::caret(Pos::new(id(&c, 1), off));
            assert_eq!(c.markdown_display_equation(), None, "{src}");
        }
        // Disabled when md_shortcuts is off.
        let mut c = doc("<title>T</title><p>$$</p>");
        c.typing.md_shortcuts = false;
        c.sel = Selection::caret(Pos::new(id(&c, 1), 2));
        assert_eq!(c.markdown_display_equation(), None);
    }

    #[test]
    fn markdown_full_width_markers() {
        // Typed in front of existing text: the text stays, ⌘Z brings back the marker as typed.
        let mut c = doc("<title>T</title><p>a<b>bc</b></p>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, 0));
        typed(&mut c, "＃＃ ");
        assert_eq!(xml(&c), "<title>T</title>\n<h2>a<b>bc</b></h2>\n");
        c.undo();
        assert_eq!(xml(&c), "<title>T</title>\n<p>＃＃ a<b>bc</b></p>\n");
        // Mid-paragraph is not a line start.
        let mut c = doc("<title>T</title><p>中文</p>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, "中".len()));
        typed(&mut c, "＞ ");
        assert_eq!(xml(&c), "<title>T</title>\n<p>中＞ 文</p>\n");
        // "···lang" + Enter, like "```lang" + Enter; the text after the caret stays.
        let mut c = doc("<title>T</title><p>x</p>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, 0));
        typed(&mut c, "···java");
        assert!(c.markdown_enter_shortcut());
        assert!(
            matches!(c.kind_of(b), Some(BlockKind::Code { lang, .. }) if lang == "Java"),
            "{}",
            xml(&c)
        );
        assert_eq!(c.text_of(b).unwrap().text, "x");
        let mut c = doc("<title>T</title><p></p>");
        c.sel = Selection::caret(Pos::new(id(&c, 1), 0));
        typed(&mut c, "··java");
        assert!(!c.markdown_enter_shortcut());
        // Not in a table cell, as with "| ".
        let mut c = doc("<title>T</title><table><tr><td></td></tr></table>");
        let cell = c.units().into_iter().find(|u| u.id != TITLE).unwrap().id;
        c.sel = Selection::caret(Pos::new(cell, 0));
        typed(&mut c, "｜ ");
        assert_eq!(c.text_of(cell).unwrap().text, "｜ ");
    }

    #[test]
    fn markdown_in_list_and_heading() {
        // Triggers also convert non-text blocks.
        let mut c = doc("<title>T</title><ul><li></li></ul>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, 0));
        typed(&mut c, "## ");
        assert!(matches!(
            c.kind_of(b),
            Some(BlockKind::Heading {
                level: 2,
                seq_auto: false
            })
        ));
        typed(&mut c, "1. ");
        assert!(matches!(
            c.kind_of(b),
            Some(BlockKind::Heading {
                level: 2,
                seq_auto: true
            })
        ));
    }

    /// "1.1. ", "1.1.1. " … at a heading's start switch auto-numbering on at
    /// any depth, keep the level and the text; elsewhere the prefix stays.
    #[test]
    fn multilevel_heading_shortcuts() {
        for (level, prefix) in [
            (2u8, "1.1. "),
            (3, "1.1.1. "),
            (4, "1.1.1.1. "),
            (2, "1.1。 "),
            (2, "1．1． "),
        ] {
            let mut c = doc(&format!("<title>T</title><h{level}>内容</h{level}>"));
            let b = id(&c, 1);
            c.sel = Selection::caret(Pos::new(b, 0));
            typed(&mut c, prefix);
            assert!(
                matches!(c.kind_of(b), Some(BlockKind::Heading { level: l, seq_auto: true }) if *l == level),
                "{prefix:?}"
            );
            assert_eq!(c.text_of(b).unwrap().text, "内容");
            assert!(c.undo());
            assert!(matches!(
                c.kind_of(b),
                Some(BlockKind::Heading {
                    seq_auto: false,
                    ..
                })
            ));
            assert_eq!(
                c.text_of(b).unwrap().text,
                format!("{prefix}内容"),
                "{prefix:?}"
            );
            assert!(c.undo());
            assert_eq!(c.text_of(b).unwrap().text, "内容");
        }
        // Only headings trigger; a body paragraph keeps the prefix as typed.
        for prefix in ["1.1. ", "1.1.1. ", "1..1. ", "1.1 ", "1.1.2 "] {
            let mut c = doc("<title>T</title><p></p>");
            let b = id(&c, 1);
            c.sel = Selection::caret(Pos::new(b, 0));
            typed(&mut c, prefix);
            assert!(matches!(c.kind_of(b), Some(BlockKind::Text)), "{prefix:?}");
            assert_eq!(c.text_of(b).unwrap().text, prefix);
        }
        // The single-level "1. " still turns a heading's numbering on.
        let mut c = doc("<title>T</title><h2></h2>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, 0));
        typed(&mut c, "1. ");
        assert!(matches!(
            c.kind_of(b),
            Some(BlockKind::Heading {
                level: 2,
                seq_auto: true
            })
        ));
    }

    /// Markdown can't keep heading auto-numbering, so there "1. " and "1.1. "
    /// stay as typed.
    #[test]
    fn markdown_headings_keep_typed_numbers() {
        for prefix in ["1. ", "1.1. "] {
            let mut c = doc("<title>T</title><h2></h2>");
            c.markdown = true;
            let b = id(&c, 1);
            c.sel = Selection::caret(Pos::new(b, 0));
            typed(&mut c, prefix);
            assert!(
                matches!(
                    c.kind_of(b),
                    Some(BlockKind::Heading {
                        level: 2,
                        seq_auto: false
                    })
                ),
                "{prefix:?}"
            );
            assert_eq!(c.text_of(b).unwrap().text, prefix);
        }
    }

    /// The numbers fall back to the highest heading level the page uses: one
    /// auto-numbered h3 is "1.", while h2 + h4 are "1." and "1.1".
    #[test]
    fn multilevel_numbering_falls_back_to_the_used_levels() {
        let mut c = doc("<title>T</title><h3></h3>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, 0));
        typed(&mut c, "1.1. ");
        assert_eq!(
            heading_orders(&c.doc.blocks).get(&b).map(String::as_str),
            Some("1.")
        );
        let mut c = doc("<title>T</title><h2 seq=\"auto\"></h2><h4></h4>");
        let ids: Vec<BlockId> = c
            .block_order(false)
            .into_iter()
            .filter(|id| matches!(c.kind_of(*id), Some(BlockKind::Heading { .. })))
            .collect();
        c.sel = Selection::caret(Pos::new(ids[1], 0));
        typed(&mut c, "1.1.1. ");
        let orders = heading_orders(&c.doc.blocks);
        assert_eq!(orders.get(&ids[0]).map(String::as_str), Some("1."));
        assert_eq!(
            orders.get(&ids[1]).map(String::as_str),
            Some("1.1"),
            "{orders:?}"
        );
    }

    #[test]
    fn markdown_inline_rules() {
        let cases = [
            ("a __b__ ", "<b>b</b>"),
            ("a_b_c", "a_b_c"),
            ("_i_", "<em>i</em>"),
            ("***x***", "<b><em>x</em></b>"),
            ("~~s~~", "<del>s</del>"),
            ("~u~", "<u>u</u>"),
            ("`c`", "<code>c</code>"),
            ("a * x*", "a * x*"),
        ];
        for (input, want) in cases {
            let mut c = doc("<title>T</title><p></p>");
            c.sel = Selection::caret(Pos::new(id(&c, 1), 0));
            typed(&mut c, input);
            assert!(xml(&c).contains(want), "{input:?} -> {}", xml(&c));
        }
    }

    #[test]
    fn toggle_turn_into_quote() {
        let mut c = doc("<title>T</title><p>a</p><p>b</p>");
        let (a, b) = (id(&c, 1), id(&c, 2));
        c.toggle_turn_into(&[a, b], BlockKind::Quote);
        assert_eq!(c.doc.blocks.len(), 1);
        assert_eq!(c.doc.blocks[0].children.len(), 2);
        c.toggle_turn_into(&[a, b], BlockKind::Quote);
        assert_eq!(xml(&c), "<title>T</title>\n<p>a</p>\n<p>b</p>\n");
    }

    /// Found by the edit fuzzer: blocks first in one cell and second in the next were taken
    /// for neighbours (the same place in their cells) and wrapped as one group: a panic.
    #[test]
    fn turn_into_a_quote_across_cells_wraps_each_cells_own() {
        let mut c = doc("<title>T</title><table><tr><td><p>a</p></td><td><p>b</p><p>c</p></td></tr><tr><td><p>d</p><p>e</p></td><td><p>f</p></td></tr></table>");
        let ids = |c: &Core, cell: (usize, usize), i: usize| match &c.doc.blocks[0].kind {
            BlockKind::Table(t) => t.rows[cell.0][cell.1].blocks[i].id,
            _ => unreachable!(),
        };
        let (b, e) = (ids(&c, (0, 1), 0), ids(&c, (1, 0), 1));
        c.turn_into(&[b, e], BlockKind::Quote);
        assert_eq!(xml(&c), "<title>T</title>\n<table>\n  <colgroup><col width=\"100\"/><col width=\"100\"/></colgroup>\n  <tbody>\n    <tr><td><p>a</p></td><td><blockquote><p>b</p></blockquote><p>c</p></td></tr>\n    <tr><td><p>d</p><blockquote><p>e</p></blockquote></td><td><p>f</p></td></tr>\n  </tbody>\n</table>\n");
    }

    #[test]
    fn heading_numbers() {
        let c = doc(concat!(
            "<title>T</title><h2 seq=\"auto\">a</h2><h4 seq=\"auto\">b</h4><h4 seq=\"auto\">c</h4>",
            "<h2 seq=\"auto\">d</h2><h2>e</h2><callout><h3 seq=\"auto\">f</h3></callout><h4 seq=\"auto\">g</h4>"
        ));
        let o = heading_orders(&c.doc.blocks);
        let n = |i| o.get(&id(&c, i)).map(String::as_str);
        assert_eq!(
            [n(1), n(2), n(3), n(4), n(5), n(6), n(7)],
            [
                Some("1."),
                Some("1.1"),
                Some("1.2"),
                Some("2."),
                None,
                Some("1."),
                Some("2.1")
            ]
        );
    }

    #[test]
    fn block_selection() {
        let mut c = doc("<title>T</title><p>a</p><ul><li>b<ul><li>c</li></ul></li></ul><p>d</p>");
        let (a, b, cc, d) = (id(&c, 1), id(&c, 2), id(&c, 3), id(&c, 4));
        c.select_block(a);
        c.block_sel_move(true, false);
        assert_eq!(c.block_sel_ids(), vec![b]);
        // Plain ↓ from a parent skips over its children.
        c.block_sel_move(true, false);
        assert_eq!(c.block_sel_ids(), vec![d]);
        c.block_sel_move(false, true);
        assert_eq!(c.block_sel_ids(), vec![cc, d]);
        c.block_sel_horizontal(false);
        assert_eq!(c.block_sel_ids(), vec![b]);
        c.select_range(a, cc);
        assert_eq!(c.block_sel_ids(), vec![a, b]);
        c.delete_selected_blocks();
        assert_eq!(xml(&c), "<title>T</title>\n<p>d</p>\n");
        assert_eq!(c.sel.head, Pos::new(d, 0));
    }

    /// 框选: a marquee's range either way round; the title or a block gone leaves things as they are.
    #[test]
    fn select_blocks_takes_a_range() {
        let mut c = doc("<title>T</title><p>a</p><p>b</p><p>c</p><p>d</p>");
        let (a, b, cc, d) = (id(&c, 1), id(&c, 2), id(&c, 3), id(&c, 4));
        c.select_blocks(cc, a);
        assert_eq!(c.block_sel_ids(), vec![a, b, cc]);
        c.select_blocks(TITLE, d);
        assert_eq!(c.block_sel_ids(), vec![a, b, cc]);
        c.select_blocks(b, d);
        c.delete_selected_blocks();
        assert_eq!(xml(&c), "<title>T</title>\n<p>a</p>\n");
    }

    #[test]
    fn selected_text_keeps_equations() {
        let mut c = doc("<title>T</title><p>ab</p>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, 1));
        let p = c.insert_equation("X_t").unwrap();
        c.sel = Selection {
            anchor: Pos::new(b, 0),
            head: Pos::new(b, p.offset + EQUATION.len() + 1),
        };
        assert_eq!(c.selected_text(), "aX_tb");
    }

    #[test]
    fn selection_to_equation() {
        let mut c = doc("<title>T</title><p>a <b>x^2</b><code>+1</code> b</p><p>c</p><pre lang=\"plaintext\"><code>y</code></pre>");
        let (b, cb, code) = (id(&c, 1), id(&c, 2), id(&c, 3));
        let before = xml(&c);
        c.sel = Selection {
            anchor: Pos::new(b, 7),
            head: Pos::new(b, 2),
        };
        assert_eq!(c.selection_equation_source().as_deref(), Some("x^2+1"));
        let p = c.selection_to_equation().unwrap();
        assert_eq!(p, Pos::new(b, 2));
        assert_eq!(c.equation_source(p).as_deref(), Some("x^2+1"));
        assert_eq!(c.sel, Selection::caret(Pos::new(b, 2 + EQUATION.len())));
        let after = xml(&c);
        // (bold like the text it was: its first run's marks, links and code aside)
        assert!(
            after.contains("<p>a <b><latex>x^2+1</latex></b> b</p>"),
            "{after}"
        );
        // ObNote: upstream also round-trips Markdown here; markdown.rs not ported.
        // The equation itself, across blocks, blank, in code: refused.
        for (a, h) in [
            (Pos::new(b, 2), Pos::new(b, 2 + EQUATION.len())),
            (Pos::new(b, 0), Pos::new(cb, 1)),
            (Pos::new(b, 1), Pos::new(b, 2)),
            (Pos::new(code, 0), Pos::new(code, 1)),
        ] {
            c.sel = Selection { anchor: a, head: h };
            assert!(c.selection_to_equation().is_none());
        }
        assert_eq!(xml(&c), after);
        c.undo();
        assert_eq!(xml(&c), before);
    }

    #[test]
    fn backspace_after_inline_equation_selects_before_deleting() {
        let mut c = doc("<title>T</title><p>a<latex>E=mc^2</latex>b</p>");
        let b = id(&c, 1);
        let before = xml(&c);
        let undo_len = c.undo.len();
        // Caret right after the equation (`a` + U+FFFC = 1 + 3 = 4).
        c.sel = Selection::caret(Pos::new(b, 1 + EQUATION.len()));
        c.backspace();
        // First Backspace selects the equation without changing the document or pushing an undo step.
        assert_eq!(xml(&c), before);
        assert_eq!(c.undo.len(), undo_len);
        assert_eq!(
            c.sel,
            Selection {
                anchor: Pos::new(b, 1 + EQUATION.len()),
                head: Pos::new(b, 1)
            }
        );
        // Second Backspace deletes the selected equation; one undo brings it back.
        c.backspace();
        assert_eq!(xml(&c), "<title>T</title>\n<p>ab</p>\n");
        assert_eq!(c.sel, Selection::caret(Pos::new(b, 1)));
        assert!(c.undo());
        assert_eq!(xml(&c), before);
        // Other inline objects (e.g. a doc mention) still delete in one Backspace as before.
        let mut c2 = doc("<title>T</title><p>a</p>");
        let b2 = id(&c2, 1);
        c2.sel = Selection::caret(Pos::new(b2, 1));
        c2.insert_doc_link(&InlineDocLink {
            id: "d1".into(),
            title: "Note".into(),
        });
        assert_eq!(c2.sel.head.offset, 1 + EQUATION.len());
        c2.backspace();
        assert_eq!(xml(&c2), "<title>T</title>\n<p>a</p>\n");
    }

    #[test]
    fn select_all_escalates() {
        let mut c = doc("<title>T</title><p>x</p><callout><p>ab</p></callout>");
        let (x, ab) = (id(&c, 1), id(&c, 2));
        let callout = c.doc.blocks[1].id;
        c.sel = Selection::caret(Pos::new(ab, 1));
        c.select_all();
        assert_eq!(c.selected_text(), "ab");
        c.select_all();
        assert_eq!(c.block_sel_ids(), vec![callout]);
        c.select_all();
        assert_eq!(c.block_sel_ids(), vec![x, callout]);
    }

    #[test]
    fn block_mode_enter() {
        let mut c = doc("<title>T</title><p>ab</p><hr/>");
        let (ab, hr) = (id(&c, 1), id(&c, 2));
        c.select_range(ab, hr);
        c.enter_from_block_sel();
        assert_eq!(c.sel.head, Pos::new(ab, 2));
        c.select_block(hr);
        c.enter_from_block_sel();
        assert_eq!(c.units().len(), 4);
    }

    /// ⌥← / ⌥→ in a text field land where the editor's do.
    #[test]
    fn words_are_moved_past_whole_words() {
        let s = "rename this file";
        assert_eq!(next_word(s, 0), 6);
        assert_eq!(next_word(s, 6), 11);
        assert_eq!(prev_word(s, 11), 7);
        assert_eq!(prev_word(s, 6), 0);
        // Runs of spaces are skipped, not stopped in.
        assert_eq!(next_word("rename  this", 6), 12);
        assert_eq!(prev_word("  this", 6), 2);
        // Chinese has no spaces between words: a stop per character, as in the
        // editor.
        assert_eq!(next_word("中文标题", 0), 3);
        assert_eq!(prev_word("中文标题", 12), 9);
    }
}

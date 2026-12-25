// Ported from Quiet (s1dashu/quiet-md @36fbe1d, MIT © 2026 s1dashu):
// crates/core/src/editor/multi.rs. Adapted for ObNote (namespace crate::qdoc,
// edition 2021, stubbed neighbours; see THIRD_PARTY.md and
// src/qdoc/mod.rs). Upstream sync is manual.
//! Body text selections. The last input range owns the primary caret.
use super::*;

impl Core {
    pub fn selections(&self) -> Vec<Selection> {
        self.extra.iter().copied().chain([self.sel]).collect()
    }

    pub fn set_selections(&mut self, mut ranges: Vec<Selection>) {
        self.extra.clear();
        if self.block_sel.is_some() || self.cell_sel.is_some() {
            return;
        }
        let units = self.units();
        let index: HashMap<_, _> = units
            .iter()
            .enumerate()
            .filter(|(_, u)| u.text && u.scope.is_none())
            .map(|(i, u)| (u.id, i))
            .collect();
        let fix = |p: &mut Pos| {
            index.get(&p.block)?;
            let t = &self.text_of(p.block)?.text;
            p.offset = t.floor_char_boundary(p.offset.min(t.len()));
            Some(())
        };
        ranges.retain_mut(|s| fix(&mut s.anchor).is_some() && fix(&mut s.head).is_some());
        let Some(primary) = ranges.last().copied() else {
            return;
        };
        let key = |p: Pos| (index[&p.block], p.offset);
        let reverse = key(primary.anchor) > key(primary.head);
        for s in &mut ranges {
            if key(s.anchor) > key(s.head) {
                std::mem::swap(&mut s.anchor, &mut s.head);
            }
        }
        ranges.sort_by_key(|s| key(s.anchor));
        // Adjacent non-empty ranges can belong to different wrapped rows.
        let mut merged: Vec<Selection> = Vec::new();
        for s in ranges {
            let overlaps = merged.last().is_some_and(|last| {
                key(s.anchor) < key(last.head)
                    || (s.anchor == last.head && (s.is_collapsed() || last.is_collapsed()))
            });
            if overlaps {
                let last = merged.last_mut().unwrap();
                if key(s.head) > key(last.head) {
                    last.head = s.head;
                }
            } else {
                merged.push(s);
            }
        }
        let start = key(primary.anchor).min(key(primary.head));
        let i = merged
            .iter()
            .rposition(|s| key(s.anchor) <= start)
            .unwrap_or(0);
        self.sel = merged.remove(i);
        if reverse {
            std::mem::swap(&mut self.sel.anchor, &mut self.sel.head);
        }
        self.extra = merged;
    }

    pub fn add_caret(&mut self, pos: Pos) {
        let mut all = self.selections();
        let caret = Selection::caret(pos);
        if let Some(i) = all.iter().position(|s| *s == caret) {
            all.remove(i);
        } else {
            all.push(caret);
        }
        self.set_selections(all);
    }

    pub fn add_next_occurrence(&mut self) {
        let (a, b) = self.ordered();
        if a.block != b.block {
            return;
        }
        let Some(t) = self.text_of(a.block) else {
            return;
        };
        if a == b {
            let at = if a.offset == t.len() {
                prev_grapheme(&t.text, a.offset)
            } else {
                a.offset
            };
            let r = word_at(&t.text, at);
            if r.is_empty() || t.text[r.clone()].contains('\u{fffc}') {
                return;
            }
            self.sel = Selection {
                anchor: Pos::new(a.block, r.start),
                head: Pos::new(a.block, r.end),
            };
            self.set_selections(self.selections());
            return;
        }
        let Some(needle) = t.text.get(a.offset..b.offset) else {
            return;
        };
        let whole_word = word_at(&t.text, a.offset) == (a.offset..b.offset);
        if needle.contains('\u{fffc}') {
            return;
        }
        let us = self.units();
        let Some(i) = self.unit_index(&us, b.block) else {
            return;
        };
        let mut all = self.selections();
        for n in i..=i + us.len() {
            let u = us[n % us.len()];
            if !u.text || u.scope.is_some() {
                continue;
            }
            let Some(t) = self.text_of(u.id) else {
                continue;
            };
            let from = if n == i { b.offset } else { 0 };
            for (k, _) in t.text[from..].match_indices(needle) {
                let r = from + k..from + k + needle.len();
                if whole_word && word_at(&t.text, r.start) != r {
                    continue;
                }
                if self.extra.iter().any(|s| {
                    self.selection_range(*s, u.id, &us)
                        .is_some_and(|x| x.start < r.end && r.start < x.end)
                }) {
                    continue;
                }
                if u.id == a.block && r.start < b.offset && a.offset < r.end {
                    continue;
                }
                all.push(Selection {
                    anchor: Pos::new(u.id, r.start),
                    head: Pos::new(u.id, r.end),
                });
                self.set_selections(all);
                return;
            }
        }
    }

    pub fn selection_range(&self, s: Selection, id: BlockId, us: &[Unit]) -> Option<Range<usize>> {
        let (a, b) = (s.anchor, s.head);
        if a.block == b.block {
            return (id == a.block).then_some(a.offset.min(b.offset)..a.offset.max(b.offset));
        }
        let (i, j, k) = (
            self.unit_index(us, a.block)?,
            self.unit_index(us, b.block)?,
            self.unit_index(us, id)?,
        );
        if !(i.min(j)..=i.max(j)).contains(&k) {
            return None;
        }
        let (a, b) = if i < j { (a, b) } else { (b, a) };
        Some(
            (if id == a.block { a.offset } else { 0 })..if id == b.block {
                b.offset
            } else {
                self.len_of(id)
            },
        )
    }

    fn sorted_ranges(&self, us: &[Unit]) -> Vec<(Selection, bool)> {
        let index: HashMap<_, _> = us.iter().enumerate().map(|(i, u)| (u.id, i)).collect();
        let key = |p: Pos| (index.get(&p.block).copied(), p.offset);
        let mut ranges: Vec<_> = self.extra.iter().map(|s| (*s, false)).collect();
        let (anchor, head) = self.ordered_in(us);
        ranges.push((Selection { anchor, head }, true));
        ranges.sort_by_key(|(s, _)| key(s.anchor));
        ranges
    }

    fn fragments(&self) -> Vec<Vec<(BlockId, Range<usize>)>> {
        let us = self.units();
        self.sorted_ranges(&us)
            .into_iter()
            .map(|(s, _)| {
                if s.anchor.block == s.head.block {
                    return vec![(s.head.block, s.anchor.offset..s.head.offset)];
                }
                us.iter()
                    .filter(|u| u.text)
                    .filter_map(|u| self.selection_range(s, u.id, &us).map(|r| (u.id, r)))
                    .collect()
            })
            .collect()
    }

    pub(super) fn mark_targets(&self) -> Vec<(BlockId, Range<usize>)> {
        self.fragments()
            .into_iter()
            .flatten()
            .filter(|(id, r)| !r.is_empty() && *id != TITLE && !self.is_code(*id))
            .collect()
    }

    pub fn multi_text(&self) -> Option<String> {
        if self.extra.is_empty() || self.selections().iter().all(Selection::is_collapsed) {
            return None;
        }
        Some(
            self.fragments()
                .into_iter()
                .map(|v| {
                    v.into_iter()
                        .filter_map(|(id, r)| Some(self.text_of(id)?.slice(r).plain_text()))
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }

    pub fn multi_delete(&mut self, boundary: fn(&str, usize) -> usize) {
        let mut ranges = self.selections();
        for s in &mut ranges {
            if s.is_collapsed() {
                if let Some(t) = self.text_of(s.head.block) {
                    s.head.offset = boundary(&t.text, s.head.offset);
                }
            }
        }
        if ranges.iter().all(Selection::is_collapsed) {
            return;
        }
        self.checkpoint_selections(EditKind::Other);
        self.set_selections(ranges);
        self.replace_many("", false);
    }

    pub fn multi_insert(&mut self, text: &str, paste: bool) {
        // One checkpoint for all ranges. Consecutive keystrokes share the
        // normal typing interval, but never coalesce with single-caret input.
        self.checkpoint_selections(if paste || text.is_empty() {
            EditKind::Other
        } else {
            EditKind::MultiTyping
        });
        self.replace_many(text, paste);
    }

    fn replace_many(&mut self, text: &str, paste: bool) {
        let ranges = self.sorted_ranges(&self.units());
        let lines: Vec<_> = text.split('\n').collect();
        let distribute = paste && lines.len() == ranges.len();
        let pending = self.pending_marks.take();
        self.extra.clear();
        // Walk forwards, mapping the surviving suffix of each edited block
        // onto its new position. A cross-block deletion joins that suffix too.
        let mut tail: Option<(Pos, Pos)> = None;
        let mut primary = self.sel;
        let mut others = Vec::new();
        for (i, (s, main)) in ranges.into_iter().enumerate() {
            let map = |p: Pos| match tail {
                Some((old, new)) if p.block == old.block => {
                    Pos::new(new.block, new.offset + p.offset.saturating_sub(old.offset))
                }
                _ => p,
            };
            self.sel = Selection {
                anchor: map(s.anchor),
                head: map(s.head),
            };
            let part = if distribute { lines[i] } else { text };
            if !part.is_empty() {
                self.pending_marks.clone_from(&pending);
                self.insert_text_inner(part);
            } else if !self.sel.is_collapsed() {
                self.delete_selection_inner();
            }
            tail = Some((s.head, self.sel.head));
            if main {
                primary = self.sel;
            } else {
                others.push(self.sel);
            }
        }
        others.push(primary);
        self.set_selections(others);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_cursor_occurrences_wrap_and_undo_together() {
        let mut c = Core::new(
            crate::qdoc::docxml::parse("<p>Harbor 海风 Harbor</p><p>Harbor</p>").unwrap(),
        );
        let last = c.doc.blocks[1].id;
        c.sel = Selection::caret(Pos::new(last, 2));
        for _ in 0..4 {
            c.add_next_occurrence();
        }
        assert_eq!(c.multi_text().as_deref(), Some("Harbor\nHarbor\nHarbor"));
        let before = c.selections();
        c.multi_insert("灯塔", false);
        c.multi_insert("！", false);
        assert_eq!(c.doc.blocks[0].text.text, "灯塔！ 海风 灯塔！");
        assert_eq!(c.doc.blocks[1].text.text, "灯塔！");
        let after = c.selections();
        assert!(c.undo());
        assert_eq!(c.selections(), before);
        assert_eq!(c.doc.blocks[0].text.text, "Harbor 海风 Harbor");
        assert!(c.redo());
        assert_eq!(c.selections(), after);
        c.multi_delete(prev_grapheme);
        assert_eq!(c.doc.blocks[0].text.text, "灯塔 海风 灯塔");
        assert_eq!(c.doc.blocks[1].text.text, "灯塔");
    }

    #[test]
    fn multi_cursor_cross_block_paste_remaps_the_surviving_tail() {
        let mut c = Core::new(crate::qdoc::docxml::parse("<p>abc</p><p>defgh</p>").unwrap());
        let (a, b) = (c.doc.blocks[0].id, c.doc.blocks[1].id);
        let first = Selection {
            anchor: Pos::new(b, 1),
            head: Pos::new(a, 1),
        };
        let last = Selection {
            anchor: Pos::new(b, 3),
            head: Pos::new(b, 4),
        };
        c.set_selections(vec![last, last, first]);
        assert_eq!(c.multi_text().as_deref(), Some("bc\nd\ng"));
        c.multi_insert("猫\nY", true);
        assert_eq!(c.doc.blocks.len(), 1);
        assert_eq!(c.doc.blocks[0].text.text, "a猫efYh");
        assert_eq!(c.sel.head, Pos::new(a, 4));
        assert_eq!(c.extra[0].head, Pos::new(a, 7));
        assert!(c.undo());
        assert_eq!(c.sel, first);
        assert_eq!(c.extra, [last]);
    }

    #[test]
    fn multi_cursor_undo_inside_a_single_cursor_group() {
        let mut c = Core::new(crate::qdoc::docxml::parse("<p>abc</p>").unwrap());
        let id = c.doc.blocks[0].id;
        c.sel = Selection::caret(Pos::new(id, 3));
        c.add_caret(Pos::new(id, 0));
        c.multi_insert("x", false);
        c.begin_group();
        assert!(c.undo());
        assert_eq!(c.extra.len(), 1);
        c.enter();
        c.end_group();
        assert!(c.extra.is_empty());
        assert!(c.undo());
        assert_eq!(c.extra, [Selection::caret(Pos::new(id, 3))]);
    }

    #[test]
    fn multi_cursor_adjacent_rows_and_overlapping_ranges() {
        let mut c = Core::new(crate::qdoc::docxml::parse("<p>abcd</p>").unwrap());
        let id = c.doc.blocks[0].id;
        let span = |a, b| Selection {
            anchor: Pos::new(id, a),
            head: Pos::new(id, b),
        };
        c.set_selections(vec![span(0, 2), span(1, 3), span(3, 4)]);
        assert_eq!(c.multi_text().as_deref(), Some("abc\nd"));
        c.toggle_mark(|m| m.bold, |m, v| m.bold = v);
        assert!(c.doc.blocks[0].text.all_marks(0..4, |m| m.bold));
        c.multi_insert("", false);
        assert!(c.extra.is_empty());
        assert!(c.doc.blocks[0].text.is_empty());
        assert!(c.undo());
        assert_eq!(c.multi_text().as_deref(), Some("abc\nd"));
    }
}

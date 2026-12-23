//! Reading-mode cross-block text selection (L3). A selection is an
//! anchor point and a head point, each a (block index, byte offset
//! into that block's plain text); blocks are the markdown parser's
//! block list, so the same indices drive highlight ranges during
//! render and copy-text assembly on Ctrl/Cmd+C. Pure logic here;
//! mouse handling and highlighting live in main.rs. Code blocks and
//! table cells still render outside InteractiveText and cannot
//! start/extend a selection (documented limitation).

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SelPoint {
    pub block: usize,
    pub offset: usize,
}

impl SelPoint {
    pub fn new(block: usize, offset: usize) -> SelPoint {
        SelPoint { block, offset }
    }
}

/// Ordered (start, end) of an anchor/head pair.
pub fn ordered(anchor: SelPoint, head: SelPoint) -> (SelPoint, SelPoint) {
    if anchor <= head {
        (anchor, head)
    } else {
        (head, anchor)
    }
}

pub fn is_dragged(anchor: SelPoint, head: SelPoint) -> bool {
    anchor != head
}

/// Highlight range inside block `block` (whose plain text is
/// `text_len` bytes) for the selection, or None when the block is
/// outside it. Middle blocks are fully covered; the end block's
/// range ends at the head offset even when that is mid-block.
pub fn range_for_block(
    anchor: SelPoint,
    head: SelPoint,
    block: usize,
    text_len: usize,
) -> Option<Range<usize>> {
    let (start, end) = ordered(anchor, head);
    if block < start.block || block > end.block {
        return None;
    }
    let from = if block == start.block {
        start.offset.min(text_len)
    } else {
        0
    };
    let to = if block == end.block {
        end.offset.min(text_len)
    } else {
        text_len
    };
    if from >= to {
        // Zero-width at a block edge (drag just entered the block):
        // no highlight yet, but the block is part of the selection.
        return None;
    }
    Some(from..to)
}

/// Assemble copy text from per-block plain texts: first block from
/// its start offset, middle blocks whole, last block to its end
/// offset, joined by blank lines. Blocks with no plain text
/// (properties/embed/image) contribute nothing and no separator.
pub fn assemble_copy(block_texts: &[String], anchor: SelPoint, head: SelPoint) -> String {
    let (start, end) = ordered(anchor, head);
    let mut parts: Vec<String> = Vec::new();
    for block in start.block..=end.block {
        let Some(text) = block_texts.get(block) else {
            continue;
        };
        if text.is_empty() {
            continue;
        }
        let from = if block == start.block {
            start.offset.min(text.len())
        } else {
            0
        };
        let to = if block == end.block {
            end.offset.min(text.len())
        } else {
            text.len()
        };
        if from > to {
            continue;
        }
        let slice = text.get(from..to).unwrap_or("");
        if !slice.is_empty() || start.block == end.block {
            parts.push(slice.to_string());
        }
    }
    parts.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts() -> Vec<String> {
        vec![
            "标题".into(),
            "第一段文字".into(),
            String::new(), // embed/properties: no plain text
            "- 列表项".into(),
            "结尾段".into(),
        ]
    }

    #[test]
    fn range_for_block_endpoints_and_middle() {
        let anchor = SelPoint::new(1, 3);
        let head = SelPoint::new(4, 3);
        assert_eq!(range_for_block(anchor, head, 0, 6), None);
        assert_eq!(range_for_block(anchor, head, 1, 15), Some(3..15));
        assert_eq!(range_for_block(anchor, head, 3, 10), Some(0..10));
        assert_eq!(range_for_block(anchor, head, 4, 9), Some(0..3));
        assert_eq!(range_for_block(anchor, head, 5, 9), None);
        // Reverse drag (head above anchor) orders the same.
        assert_eq!(range_for_block(head, anchor, 1, 15), Some(3..15));
        // Same-block selection.
        assert_eq!(
            range_for_block(SelPoint::new(1, 3), SelPoint::new(1, 9), 1, 15),
            Some(3..9)
        );
        // Offsets clamp to the block text.
        assert_eq!(
            range_for_block(SelPoint::new(1, 0), SelPoint::new(1, 999), 1, 15),
            Some(0..15)
        );
    }

    #[test]
    fn assemble_copy_across_blocks() {
        let texts = texts();
        // From mid-paragraph through the list to mid-final.
        let copy = assemble_copy(&texts, SelPoint::new(1, 3), SelPoint::new(4, 3));
        assert_eq!(copy, "一段文字\n\n- 列表项\n\n结");
        // Reverse direction copies in document order.
        let copy = assemble_copy(&texts, SelPoint::new(4, 3), SelPoint::new(1, 3));
        assert_eq!(copy, "一段文字\n\n- 列表项\n\n结");
        // Single block.
        assert_eq!(
            assemble_copy(&texts, SelPoint::new(1, 0), SelPoint::new(1, 6)),
            "第一"
        );
        // Whole note (select-all shape).
        let copy = assemble_copy(&texts, SelPoint::new(0, 0), SelPoint::new(4, 9));
        assert_eq!(copy, "标题\n\n第一段文字\n\n- 列表项\n\n结尾段");
    }
}

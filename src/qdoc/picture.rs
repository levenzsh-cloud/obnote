// Ported from Quiet (s1dashu/quiet-md @36fbe1d, MIT © 2026 s1dashu):
// crates/core/src/picture.rs. Only picture_row: the rest is UI sizing / image headers.
// See THIRD_PARTY.md and src/qdoc/mod.rs. Upstream sync is manual.

use crate::qdoc::model::{Block, BlockKind};

/// A grid whose every column holds pictures and nothing else: a row of pictures, made by
/// dropping one beside another or by inserting several at once.
pub fn picture_row(grid: &Block) -> bool {
    matches!(grid.kind, BlockKind::Grid)
        && grid.children.len() >= 2
        && grid.children.iter().all(|c| {
            matches!(c.kind, BlockKind::Column { .. })
                && !c.children.is_empty()
                && c.children
                    .iter()
                    .all(|b| matches!(b.kind, BlockKind::Image { .. }))
        })
}

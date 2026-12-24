//! Rendering performance discipline (P0 渲染三件套, see
//! docs/rendering.md): visible-window virtualization helpers and
//! env-gated frame-build timing. Ideas adapted from studying
//! Winc's damage/visible-row discipline (GPL-3.0 — concepts only,
//! no code copied).

use std::ops::Range;
use std::sync::OnceLock;
use std::time::Instant;

/// OBNOTE_PERF=1 enables per-frame build timing on stderr:
/// `[perf] editor lines=10000 els=42 us=1234`. Off by default;
/// the check is a cached atomic read on the render path.
pub fn perf_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("OBNOTE_PERF").is_ok_and(|v| v != "0"))
}

pub fn perf_start() -> Option<Instant> {
    perf_enabled().then(Instant::now)
}

pub fn perf_log(kind: &str, detail: &str, start: Option<Instant>) {
    if let Some(start) = start {
        eprintln!("[perf] {kind} {detail} us={}", start.elapsed().as_micros());
    }
}

/// Indices of items intersecting the viewport, expanded by
/// `buffer` px on both sides. `items` is (y, height) pairs with
/// non-decreasing y and bottoms (editor line geometry / reading block
/// estimates). Returns an empty range anchored at the first item
/// below the window when nothing intersects, so callers can still
/// compute spacer heights. O(log n) via binary search on item
/// bottoms / tops.
pub fn visible_range(
    items: &[(f32, f32)],
    view_top: f32,
    view_h: f32,
    buffer: f32,
) -> Range<usize> {
    let win_top = view_top - buffer;
    let win_bottom = view_top + view_h.max(0.) + buffer;
    // First item whose bottom is below win_top.
    let start = items.partition_point(|(y, h)| y + h <= win_top);
    // First item whose top is at/after win_bottom.
    let end = items.partition_point(|(y, _)| *y < win_bottom);
    start.min(end)..end.max(start)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(n: usize, h: f32) -> Vec<(f32, f32)> {
        (0..n).map(|i| (i as f32 * h, h)).collect()
    }

    #[test]
    fn visible_range_covers_viewport_plus_buffer() {
        let it = items(1000, 20.);
        // Viewport 1000..1800, buffer 200 -> 800..2000 -> lines 40..100.
        assert_eq!(visible_range(&it, 1000., 800., 200.), 40..100);
    }

    #[test]
    fn visible_range_at_document_edges() {
        let it = items(100, 20.);
        assert_eq!(visible_range(&it, 0., 800., 200.), 0..50);
        // Scrolled to the very bottom (past the end).
        let r = visible_range(&it, 2000., 800., 200.);
        assert_eq!(r, 90..100);
        // Scrolled far past the end: empty, anchored at len.
        assert_eq!(visible_range(&it, 99999., 800., 200.), 100..100);
    }

    #[test]
    fn visible_range_handles_zero_height_and_tall_items() {
        // Widget covered lines inherit the widget height in items
        // (bottoms non-decreasing); zero-height panel at top too.
        let it = vec![(0., 100.), (0., 100.), (0., 100.), (100., 20.), (120., 20.)];
        assert_eq!(visible_range(&it, 0., 50., 0.), 0..3);
        assert_eq!(visible_range(&it, 110., 10., 0.), 3..4);
        assert_eq!(visible_range(&it, 50., 10., 0.), 0..3);
        let it = vec![(0., 0.), (0., 20.), (20., 20.)];
        assert_eq!(visible_range(&it, 0., 10., 0.), 1..2);
        assert!(visible_range(&[], 0., 800., 200.).is_empty());
    }

    #[test]
    fn fast_hash_distinguishes_content() {
        assert_ne!(fast_hash(b"hello world"), fast_hash(b"hello worle"));
        assert_ne!(fast_hash(b"abc"), fast_hash(b"abcd"));
        assert_eq!(fast_hash(b""), fast_hash(b""));
        let long = vec![b'x'; 100_000];
        let mut long2 = long.clone();
        long2[99_999] = b'y';
        assert_ne!(fast_hash(&long), fast_hash(&long2));
    }

    #[test]
    fn visible_range_is_bounded_for_long_documents() {
        // 10k lines, 900px viewport: built elements stay O(viewport).
        let it = items(10_000, 23.);
        let r = visible_range(&it, 115_000., 900., 800.);
        assert!(r.len() < 120, "window {} lines", r.len());
    }
}

/// Fast content hash for geometry cache keys (FNV-1a over 8-byte
/// chunks). Not cryptographic; collisions would show stale
/// geometry, so length is mixed in and keys also include
/// width/font/mode/caret/fold state.
/// Continue an FNV-1a hash over another chunk (streaming form
/// of `fast_hash` for writers that cannot hold the whole input).
pub fn fast_hash_mix(mut hash: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash ^ (bytes.len() as u64)
}

pub fn fast_hash(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325 ^ (bytes.len() as u64);
    let mut chunks = bytes.chunks_exact(8);
    for chunk in &mut chunks {
        hash ^= u64::from_le_bytes(chunk.try_into().unwrap());
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    for &b in chunks.remainder() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

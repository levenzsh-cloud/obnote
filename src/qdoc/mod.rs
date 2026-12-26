//! Quiet .xml block-document engine, ported from Quiet
//! (s1dashu/quiet-md @36fbe1d, MIT © 2026 s1dashu; see THIRD_PARTY.md).
//!
//! First slice of the block-editor pilot: the GUI-independent core only
//! (`model` + `docxml` + `props` + `editor/{core,multi,table_ops,find,
//! calc,json}`), mirroring upstream `crates/core/src/` file for file so
//! upstream sync stays a manual cherry-pick. No UI yet; nothing in the
//! app reads `.xml` documents through this yet.
//!
//! Neighbours not ported, and how each degrades (never silently losing
//! data):
//! - `board_model`: verbatim scene-JSON stub; board blocks round-trip
//!   byte for byte, uneditable for now.
//! - `paste` + `palette`: taken whole in the rich-paste slice (HTML and
//!   Markdown clipboard import); `emoji` is a stub (225KB table skipped).
//! - `comments`: anchor bookkeeping subset; threads round-trip through
//!   `docxml` in full, quote/merge/sidecar logic dropped.
//! - `lang`, `spacing`: taken whole (small; round-trip/shortcut
//!   correctness depends on them). `picture`: `picture_row` only.
//! - `markdown` (4,623 lines), `vim`, `fuzz_tests`, `board*`: not
//!   ported. DataTable blocks point at `crate::qbase::table_model`
//!   (already ported); time at `crate::qbase::time`.
//!
//! Adaptations: namespace `crate::qdoc::*`; edition 2021 (let-chains
//! rewritten); `rustc_hash` -> std HashMap/HashSet, `web_time::Instant`
//! -> std, ICU CJK word segmentation dropped (`word_at` falls back to
//! UAX #29 single ideographs); `unicode-segmentation` and `quick-xml`
//! are new pinned dependencies (grapheme/word boundaries and the XML
//! reader are not worth reimplementing badly).

// Ported code carries upstream's full surface; the UI slice will wire
// most of it up. Dead code is expected until then, not a smell to chase
// by deleting upstream API.
#![allow(dead_code)]

pub mod board_model;
pub mod comments;
pub mod docxml;
pub mod editor;
pub mod emoji;
pub mod lang;
pub mod model;
pub mod palette;
pub mod paste;
pub mod picture;
pub mod props;
pub mod spacing;

#[cfg(test)]
mod roundtrip_tests;

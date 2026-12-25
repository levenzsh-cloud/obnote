// Ported from Quiet (s1dashu/quiet-md @36fbe1d, MIT © 2026 s1dashu):
// crates/core/src/editor/mod.rs, minus vim/vim_tests/fuzz_tests (vim is
// a later slice; the fuzzer drives vim, board, paste and comments
// surfaces that are stubbed or absent here). `multi` is declared inside
// core.rs upstream (`#[path = "multi.rs"]`), as here. See THIRD_PARTY.md.

//! The editing core: every structural change to a document goes through
//! [`core::Core`].

mod calc;
pub mod core;
pub mod find;
pub mod json;
pub mod table_ops;

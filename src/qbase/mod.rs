//! 多维表 (multidimensional table) engine, ported from Quiet
//! (s1dashu/quiet-md @36fbe1d, MIT © 2026 s1dashu; see THIRD_PARTY.md).
//!
//! A `.sqlite` file is one base: real SQL tables under their own names
//! plus `_tables/_fields/_views/_meta` bookkeeping, self-describing so
//! `sqlite3` or an agent can read/edit it directly. This is a second data
//! source beside `.base` (row-is-a-note): here row-is-a-record and the
//! data lives in the table file. The two never convert or double-write.
//!
//! Dropped vs upstream: folder tables (overlap `.base`), obsidian_base
//! reading, web serve/remote/vfs, block-Document helpers. Upstream sync
//! is manual; module layout mirrors upstream `crates/core/src/{table,
//! table_model,time,order_key,paths}` to keep cherry-picking feasible.

pub mod order_key;
pub mod paths;
pub mod table;
pub mod table_model;
pub mod time;

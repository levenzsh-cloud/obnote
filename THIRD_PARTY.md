# Third-party code

## Quiet (多维表 engine)

`src/qbase/` is ported from [Quiet](https://github.com/s1dashu/quiet-md)
(`crates/core/src/{table,table_model,time,order_key,paths}` at commit
`36fbe1d`), used under the MIT License:

> MIT License
>
> Copyright (c) 2026 s1dashu
>
> Permission is hereby granted, free of charge, to any person obtaining a copy
> of this software and associated documentation files (the "Software"), to deal
> in the Software without restriction, including without limitation the rights
> to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
> copies of the Software, and to permit persons to whom the Software is
> furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all
> copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
> IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
> FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
> AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
> LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
> OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
> SOFTWARE.

Adaptations for ObNote (each ported file also carries a header note):
namespace `crate::qbase::*`; dropped folder tables (overlap `.base`),
`obsidian_base` reading, web serve/remote/vfs and block-Document helpers;
let-chains rewritten for edition 2021; `uuid` replaced by `getrandom`;
write-journal hook replaced by stamp-based external-change detection;
in-file README rebranded ObNote (format unchanged, Quiet files open as-is).
Upstream sync is manual; module layout mirrors upstream to keep
cherry-picking feasible. The fractional-indexing order keys
(`src/qbase/order_key.rs`) derive from a CC0 work.

## Dependencies

Rust crates are declared in `Cargo.toml`/`Cargo.lock` and checked by
cargo-deny in CI. Notable: `rusqlite` (MIT) with bundled SQLite
(public domain) for the 多维表 file format.

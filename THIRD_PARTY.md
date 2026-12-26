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

## Quiet (.xml block-document engine)

`src/qdoc/` is ported from [Quiet](https://github.com/s1dashu/quiet-md)
(`crates/core/src/{model,docxml,props}.rs` and
`crates/core/src/editor/{core,multi,table_ops,find,calc,json}.rs` at
commit `36fbe1d`, plus the test fixture
`crates/core/tests/fixtures/all-blocks.xml`), used under the MIT License
(same copyright and permission notice as the Quiet section above).
Each ported file carries a header note; module layout mirrors upstream
to keep cherry-picking feasible. Upstream sync is manual.

Adaptations for ObNote: namespace `crate::qdoc::*` (DataTable blocks
point at the already-ported `crate::qbase::table_model`, time at
`crate::qbase::time`); let-chains rewritten for edition 2021;
`rustc_hash`/`web_time`/`uuid` replaced by std/`getrandom`; ICU CJK
word segmentation dropped (`word_at` falls back to UAX #29);
quick-xml 0.41 instead of upstream's 0.37 (entity references arrive as
their own events and are resolved back into text; attribute values are
unescaped, not normalized, as upstream). New pinned dependencies:
`quick-xml` and `unicode-segmentation` (both already in the tree
transitively).

Dropped vs upstream, and how each degrades (never silently losing
data): `editor/{vim,vim_tests}` (later slice) and `editor/fuzz_tests`
(drives vim/board/paste/comments surfaces not ported); `markdown.rs`
(.md reading/writing is a separate decision; four upstream tests that
asserted Markdown round-trips were dropped or trimmed, listed in the
commit); `paste.rs` was a plain-text degradation until the rich-paste slice,
which took it whole (HTML + Markdown clipboard import, ~3.8k lines
with its tests) together with `palette.rs` (colour matching);
`emoji.rs` keeps only the id -> character columns of the 225KB
emoji-mart TSV (`src/qdoc/emoji_ids.tsv`, 29KB; picker
names/keywords dropped). New pinned dependencies for the HTML
parser: `html5ever`, `markup5ever_rcdom`, `unicode-width`
(MIT/Apache-2.0). Copy-out HTML (`src/clip_html.rs`) and the
platform clipboard flavours (`src/clipboard_html.rs`) are ObNote's
own: upstream's depend on image/vfs modules not ported and on a
vendored GPUI fork with an HTML clipboard field stock GPUI lacks; `board*` replaced by a
verbatim scene-JSON stub in `src/qdoc/board_model.rs` (board blocks
round-trip byte for byte, uneditable for now); `comments.rs` reduced
to the anchor bookkeeping subset in `src/qdoc/comments.rs` (threads
themselves round-trip through `docxml` in full; quote/merge/sidecar
dropped). Taken whole because they are small and round-trip/shortcut
correctness depends on them: `lang.rs`, `spacing.rs`; from
`picture.rs` only `picture_row`.

## image crate

`image` 0.25 (MIT/Apache-2.0) is a direct dependency for pasted
image validation/normalization (TIFF/BMP → PNG) and crop
re-encoding (`src/image_ops.rs`), features limited to
png/jpeg/gif/webp/bmp/tiff. It was already in the dependency tree
via GPUI's platform crates at the same version.

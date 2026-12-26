# AppView split (foundation P1, phase 1)

`src/main.rs` went from 21,901 lines to ~1,900 by mechanically moving
`impl AppView` method groups into `src/app/` domain modules. Zero
behavior change: same methods, same fields, same persistence formats.
Visibility was widened to `pub(crate)` where a moved method is called
across modules; trait-impl methods keep trait visibility.

Layout:

- `src/main.rs` — crate root: module declarations, shared types
  (Theme, view enums, menu/confirm/drag state), the `AppView` struct
  definition (174 fields), small free helpers, `main()`, guard tests.
  Child modules can see the root's private items, so fields did not
  need widening.
- `src/app/init.rs` — construction, settings/workspace persistence,
  index+watcher startup.
- `src/app/sync.rs` — plugin tick, external-change polling and
  reconciliation, rename/link rewriting, conflict banner.
- `src/app/nav.rs` — focus model, snippets, open/history/link
  navigation.
- `src/app/actions.rs` — command dispatch, templates.
- `src/app/editor.rs` — mode, editor lifecycle, autosave, caret
  geometry.
- `src/app/input.rs` — registry rebuild, settings text input, drag
  and slider handling.
- `src/app/menus.rs`, `menu_actions.rs`, `tree.rs` — context menus,
  menu action execution, file-tree operations.
- `src/app/find.rs`, `drag.rs`, `keys.rs` — find/replace, tab/tree
  dragging, palette items and the global key handler.
- `src/app/sidebar.rs`, `tabs.rs`, `render_editor.rs`,
  `render_leaf.rs`, `render_right.rs`, `render_overlays.rs`,
  `render_root.rs` — rendering by surface.
- `src/app/settings_ui.rs`, `plugin_settings.rs`, `palette.rs` —
  settings pages, community-plugin page/approval modal, palette.
- `src/app/ime.rs` — `EntityInputHandler` bridge.
- `src/app/plugin_ui.rs` — plugin host wiring and effects.
- `src/app/widgets.rs`, `helpers.rs` — shared free functions
  (re-exported at the crate root for existing `crate::` users).

Structural guard tests that scan source text now read `src/main.rs`
plus `src/app/*.rs` concatenated, with the same assertions.

## Remaining monoliths / phase 2 candidates

- `AppView` still has 174 fields in one struct. Grouping them into
  per-domain sub-structs (sidebar/editor/overlay/plugin state) is
  the next step; it touches every field access, so it was kept out
  of this zero-behavior phase.
- Largest modules: `render_editor.rs` (~2,000), `init.rs` (~1,780,
  mostly the constructor), `plugin_settings.rs` (~1,560).
- Caret blink still re-renders the root view; true partial redraw
  needs a root shell with a cached main view, which this split now
  makes practical (render surfaces are separate modules).

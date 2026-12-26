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

## Phase 2: field grouping

`AppView`'s 175 fields are grouped into 12 per-domain sub-structs;
the top level now has 12 fields. Accesses were mechanically
rewritten (`self.x` -> `self.<domain>.x`, ~3,460 sites), zero
behavior change, test count unchanged.

| field | struct | fields | contents |
| --- | --- | --- | --- |
| `core` | `CoreState` | 10 | index, registry, settings, focus, window size, status/toast |
| `space` | `SpaceState` | 8 | layout tree, focused leaf, nav history, bookmarks |
| `sidebar` | `SidebarState` | 29 | sidebars, file tree, search, collapse animation |
| `tabs` | `TabsState` | 6 | tab drag, measured rects, fade |
| `edit` | `EditState` | 27 | editors, geometry caches, caret, folds, find |
| `overlays` | `OverlaysState` | 12 | menus, confirm, palette, snippets |
| `prefs` | `PrefsState` | 18 | settings/market modals, hotkeys, themes |
| `sync` | `SyncState` | 7 | index channel, watcher, conflicts |
| `plugins` | `PluginsState` | 29 | plugin runtime, approval, schedules, market |
| `data` | `DataState` | 15 | properties, .base/qbase/qdoc states, graph, canvas |
| `assist` | `AssistState` | 2 | AI sidebar, MCP |
| `shell` | `ShellState` | 12 | welcome, update check, vault switcher |

(`edit`/`space` avoid colliding with the imported `EditorState` /
settings `WorkspaceState` types.)

Caret blink was re-evaluated: it is already true partial redraw.
The blink loop toggles shared `CaretState` and notifies only the
isolated `CaretLayer` entity; the `AppView` tree is not rebuilt
(`src/app/init.rs`). No root shell is needed for blink; a cached
main view would only matter for other high-frequency notifies.

## Remaining monoliths

- Largest modules: `render_editor.rs` (~2,000), `init.rs` (~1,780,
  mostly the constructor), `plugin_settings.rs` (~1,560).
- The 12 group structs still live in `src/main.rs`; moving each
  next to its domain module is cosmetic and deferred.

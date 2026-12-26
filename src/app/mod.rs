//! AppView implementation split by domain (mechanical move from
//! main.rs; behavior unchanged). Types and AppView fields stay in
//! the crate root, visible to these child modules.

pub(crate) mod actions;
pub(crate) mod drag;
pub(crate) mod editor;
pub(crate) mod find;
pub(crate) mod helpers;
pub(crate) mod ime;
pub(crate) mod init;
pub(crate) mod input;
pub(crate) mod keys;
pub(crate) mod menu_actions;
pub(crate) mod menus;
pub(crate) mod nav;
pub(crate) mod palette;
pub(crate) mod plugin_settings;
pub(crate) mod plugin_ui;
pub(crate) mod render_editor;
pub(crate) mod render_leaf;
pub(crate) mod render_overlays;
pub(crate) mod render_right;
pub(crate) mod render_root;
pub(crate) mod settings_ui;
pub(crate) mod sidebar;
pub(crate) mod sync;
pub(crate) mod tabs;
pub(crate) mod tree;
pub(crate) mod widgets;

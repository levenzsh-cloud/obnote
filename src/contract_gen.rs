//! @generated 由 scripts/gen-contract.py 从 docs/contract.json 生成，勿手改；改 contract 后重跑生成器。
//!
//! 宿主方法表（方法名 → 所需权限，含兼容别名）、声明式内部兼容轨
//! 白名单、事件→权限、apiVersion 支持范围。权限复检、静态权限扫描、
//! 声明式校验都读这张表，不再各自维护副本。

#![allow(dead_code)] // 完整 contract 表面：部分表供校验/文档/未来入口使用

use crate::plugin::Permission;

/// 宿主当前实现的插件 API 版本（主, 次）。1.x 只加不改。
pub const API_VERSION_CURRENT: (u32, u32) = (1, 2);
/// 宿主仍可运行的最低插件 API 版本；manifest 缺省 apiVersion
/// （旧插件）按此版本处理。低于此版本或主版本不同则拒载。
pub const API_VERSION_MIN_SUPPORTED: (u32, u32) = (1, 0);

/// 全部 host 方法（含别名）→ 所需权限；None = 无需权限。
pub const HOST_METHOD_PERMISSIONS: &[(&str, Option<Permission>)] = &[
    ("vault.listNotes", Some(Permission::VaultRead)),
    ("vault.readNote", Some(Permission::VaultRead)),
    ("vault.createNote", Some(Permission::VaultWrite)),
    ("vault.updateNote", Some(Permission::VaultWrite)),
    ("vault.deleteNote", Some(Permission::VaultWrite)),
    ("vault.renameNote", Some(Permission::VaultWrite)),
    ("vault.search", Some(Permission::VaultRead)),
    ("data.query", Some(Permission::VaultRead)),
    ("data.getProperties", Some(Permission::VaultRead)),
    ("data.setProperty", Some(Permission::VaultWrite)),
    ("editor.getActiveNote", Some(Permission::EditorRead)),
    ("editor.getSelection", Some(Permission::EditorRead)),
    ("editor.insertText", Some(Permission::EditorWrite)),
    ("editor.replaceSelection", Some(Permission::EditorWrite)),
    ("editor.setCursor", Some(Permission::EditorWrite)),
    ("editor.getBlocks", Some(Permission::EditorRead)),
    ("editor.insertBlock", Some(Permission::EditorWrite)),
    ("editor.updateBlock", Some(Permission::EditorWrite)),
    ("editor.deleteBlock", Some(Permission::EditorWrite)),
    ("editor.moveBlock", Some(Permission::EditorWrite)),
    ("ui.notice", None),
    ("ui.setStatusBar", None),
    ("ui.openNote", None),
    ("ui.openView", None),
    ("ui.setViewTitle", None),
    ("storage.get", None),
    ("storage.set", None),
    ("secrets.get", Some(Permission::Secrets)),
    ("secrets.set", Some(Permission::Secrets)),
    ("secrets.delete", Some(Permission::Secrets)),
    ("net.fetch", Some(Permission::Network)),
    ("network.fetch", Some(Permission::Network)),
    ("clipboard.read", Some(Permission::Clipboard)),
    ("clipboard.write", Some(Permission::Clipboard)),
    ("ai.complete", Some(Permission::AiInvoke)),
    ("ai.invoke", Some(Permission::AiInvoke)),
    ("i18n.t", None),
    ("log", None),
];

/// 规范方法名（不含别名），顺序同 contract。
pub const HOST_METHODS: &[&str] = &[
    "vault.listNotes",
    "vault.readNote",
    "vault.createNote",
    "vault.updateNote",
    "vault.deleteNote",
    "vault.renameNote",
    "vault.search",
    "data.query",
    "data.getProperties",
    "data.setProperty",
    "editor.getActiveNote",
    "editor.getSelection",
    "editor.insertText",
    "editor.replaceSelection",
    "editor.setCursor",
    "editor.getBlocks",
    "editor.insertBlock",
    "editor.updateBlock",
    "editor.deleteBlock",
    "editor.moveBlock",
    "ui.notice",
    "ui.setStatusBar",
    "ui.openNote",
    "ui.openView",
    "ui.setViewTitle",
    "storage.get",
    "storage.set",
    "secrets.get",
    "secrets.set",
    "secrets.delete",
    "net.fetch",
    "clipboard.read",
    "clipboard.write",
    "ai.complete",
    "i18n.t",
    "log",
];

/// 声明式内部兼容轨可调用的 host 方法白名单（contract 中
/// declarative=true 的规范方法；别名不在白名单内）。
pub const DECLARATIVE_HOST_METHODS: &[&str] = &[
    "vault.listNotes",
    "vault.readNote",
    "vault.createNote",
    "vault.updateNote",
    "vault.deleteNote",
    "vault.renameNote",
    "vault.search",
    "data.query",
    "data.getProperties",
    "data.setProperty",
    "editor.getActiveNote",
    "editor.getSelection",
    "editor.insertText",
    "editor.replaceSelection",
    "editor.setCursor",
    "ui.notice",
    "ui.setStatusBar",
    "ui.openNote",
    "ui.openView",
    "ui.setViewTitle",
    "storage.get",
    "storage.set",
    "net.fetch",
    "clipboard.read",
    "clipboard.write",
    "ai.complete",
    "i18n.t",
    "log",
];

/// 已弃用方法（名, 弃用起始版本, 计划移除版本）；当前为空表时
/// 表示无弃用方法。弃用节奏见 docs/plugin-sdk.md「apiVersion 与弃用策略」。
pub const DEPRECATED_HOST_METHODS: &[(&str, &str, &str)] = &[];

/// 宿主事件 → 订阅所需权限。
pub const EVENT_PERMISSIONS: &[(&str, Permission)] = &[
    ("noteChanged", Permission::VaultRead),
    ("noteCreated", Permission::VaultRead),
    ("noteDeleted", Permission::VaultRead),
    ("activeNoteChanged", Permission::EditorRead),
];

/// 宿主组件表（TSX 组件名 → Schema 节点 type）。schema_ui 分发、
/// TSX prelude 导出、d.ts 声明与 SDK 组件表都以此为准，
/// gen-contract --check 校验四处不漂移。
pub const COMPONENTS: &[(&str, &str)] = &[
    ("View", "column"),
    ("Column", "column"),
    ("Row", "row"),
    ("Card", "card"),
    ("Text", "text"),
    ("Heading", "heading"),
    ("Button", "button"),
    ("Input", "input"),
    ("Textarea", "textarea"),
    ("Toggle", "toggle"),
    ("Checkbox", "checkbox"),
    ("Select", "select"),
    ("List", "list"),
    ("Table", "table"),
    ("Badge", "badge"),
    ("Progress", "progress"),
    ("Divider", "divider"),
    ("Image", "image"),
    ("Calendar", "calendar"),
    ("Menu", "menu"),
    ("DatePicker", "date-picker"),
    ("Editable", "editable"),
    ("Markdown", "markdown"),
    ("Composer", "composer"),
    ("VirtualList", "virtual-list"),
];

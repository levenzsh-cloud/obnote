//! Persisted settings + workspace state, stored in `<vault>/.obnote/`.
//! Settings apply immediately in the UI; workspace state (sidebar widths,
//! split tree, focus) is restored on the next launch.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::workspace::Node;

pub const SIDEBAR_MIN: f32 = 180.;
pub const SIDEBAR_MAX: f32 = 480.;
pub const LEFT_DEFAULT: f32 = 260.;
pub const RIGHT_DEFAULT: f32 = 280.;

pub fn clamp_sidebar(w: f32) -> f32 {
    w.clamp(SIDEBAR_MIN, SIDEBAR_MAX)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeKind {
    Dark,
    Light,
}

/// Default view mode for newly opened notes (Obsidian: Editing +
/// Live Preview out of the box). Legacy `"editing"` still parses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DefaultMode {
    #[serde(rename = "reading")]
    Reading,
    #[serde(rename = "live-preview", alias = "editing", alias = "livepreview")]
    LivePreview,
    #[serde(rename = "source")]
    Source,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkFormat {
    Wikilink,
    Markdown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    // Editor
    pub editor_font_size: f32,
    pub readable_line_length: bool,
    pub line_width: f32,
    pub default_mode: DefaultMode,
    /// One-time migration marker: pre-S-batch installs persisted
    /// `"reading"` as the factory default; on first load after the
    /// upgrade it flips to Live Preview once, then the user's own
    /// explicit choice (including Reading) is respected forever.
    #[serde(default)]
    pub default_mode_migrated: bool,
    pub show_properties: bool,
    // Appearance
    pub theme: ThemeKind,
    /// Accent color as 0xRRGGBB.
    pub accent: u32,
    pub ui_font_size: f32,
    pub show_ribbon: bool,
    pub show_status_bar: bool,
    // Files & links
    /// Folder (relative to vault) for new notes; "" = vault root.
    pub new_note_folder: String,
    pub attachment_folder: String,
    pub link_format: LinkFormat,
    /// Show non-Markdown attachments in the file tree (P2).
    #[serde(default = "default_true")]
    pub show_attachments: bool,
    /// Active theme pack id (P5): builtin "dark"/"light"/"warm-paper"/
    /// "ink-green"/"minimal-blue" or a custom pack in .obnote/themes/.
    #[serde(default = "default_theme_id")]
    pub theme_id: String,
    /// True once the user picks an accent: it then overrides the
    /// theme pack's accent. Choosing a theme clears it.
    #[serde(default)]
    pub accent_override: bool,
    /// Enabled snippet ids (builtin or .obnote/snippets/*.json).
    #[serde(default)]
    pub enabled_snippets: Vec<String>,
    /// Plugin market registry catalog URL (P5).
    #[serde(default = "default_registry_url")]
    pub market_registry_url: String,
    /// Developer mode: hot-reload enabled plugins on file change.
    #[serde(default)]
    pub plugin_dev_hot_reload: bool,
    // Plugins
    pub inspiration_enabled: bool,
    pub core_graph_enabled: bool,
    #[serde(default = "default_true")]
    pub core_canvas_enabled: bool,
    pub core_daily_enabled: bool,
    /// Core Templates plugin (L3).
    #[serde(default = "default_true")]
    pub core_templates_enabled: bool,
    /// Folder (relative to vault) holding template notes.
    #[serde(default = "default_template_folder")]
    pub template_folder: String,
    /// Apply `default_template` to every newly created note.
    #[serde(default)]
    pub template_on_new_note: bool,
    /// Template rel path used for new notes ("" = none chosen).
    #[serde(default)]
    pub default_template: String,
    /// Enabled third-party plugin ids. Enablement alone never runs code:
    /// vault trust + permission approval (outside the vault) gate loads.
    #[serde(default)]
    pub enabled_plugins: Vec<String>,
    /// Paused plugin schedules, "plugin-id:schedule-id".
    #[serde(default)]
    pub paused_schedules: Vec<String>,
}

fn default_true() -> bool {
    true
}

fn default_theme_id() -> String {
    "dark".to_string()
}

fn default_template_folder() -> String {
    "模板".to_string()
}

fn default_registry_url() -> String {
    crate::market::DEFAULT_REGISTRY_URL.to_string()
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            editor_font_size: 16.,
            readable_line_length: true,
            line_width: 700.,
            default_mode: DefaultMode::LivePreview,
            default_mode_migrated: true,
            show_properties: true,
            theme: ThemeKind::Dark,
            accent: 0xa882ff,
            ui_font_size: 13.,
            show_ribbon: true,
            show_status_bar: true,
            new_note_folder: String::new(),
            attachment_folder: "附件".to_string(),
            link_format: LinkFormat::Wikilink,
            show_attachments: true,
            theme_id: default_theme_id(),
            accent_override: false,
            enabled_snippets: Vec::new(),
            market_registry_url: default_registry_url(),
            plugin_dev_hot_reload: false,
            inspiration_enabled: true,
            core_graph_enabled: true,
            core_canvas_enabled: true,
            core_daily_enabled: true,
            core_templates_enabled: true,
            template_folder: default_template_folder(),
            template_on_new_note: false,
            default_template: String::new(),
            enabled_plugins: Vec::new(),
            paused_schedules: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceState {
    pub left_width: f32,
    pub right_width: f32,
    pub left_visible: bool,
    pub right_visible: bool,
    pub layout: Option<Node>,
    pub focused_leaf: u64,
    /// Current left-dock view: "files" | "search" | "bookmarks" |
    /// "assets". Missing/unknown (legacy workspace.json) = files.
    #[serde(default = "default_left_view")]
    pub left_view: String,
    /// Current right-dock view: "outline" | "links" | "tags" |
    /// "ai" | "review". Missing/unknown = outline.
    #[serde(default = "default_right_view")]
    pub right_view: String,
    /// Collapsed file-tree folders (rel paths); every folder not
    /// listed is expanded. Missing (legacy) = all expanded.
    #[serde(default)]
    pub collapsed_dirs: Vec<String>,
    /// File-tree sort: false = by name, true = by mtime.
    #[serde(default)]
    pub sort_by_mtime: bool,
    /// Per-leaf back/forward history stacks, keyed by leaf id
    /// (JSON object keys are strings). Missing (legacy) = empty;
    /// stacks are truncated to the cap on load and on save.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub histories: std::collections::BTreeMap<String, crate::workspace::NavHistory>,
}

fn default_left_view() -> String {
    "files".to_string()
}

fn default_right_view() -> String {
    "outline".to_string()
}

impl Default for WorkspaceState {
    fn default() -> Self {
        WorkspaceState {
            left_width: LEFT_DEFAULT,
            right_width: RIGHT_DEFAULT,
            left_visible: true,
            right_visible: true,
            layout: None,
            focused_leaf: 1,
            left_view: default_left_view(),
            right_view: default_right_view(),
            collapsed_dirs: Vec::new(),
            sort_by_mtime: false,
            histories: std::collections::BTreeMap::new(),
        }
    }
}

pub fn config_dir(vault_root: &Path) -> PathBuf {
    vault_root.join(".obnote")
}

fn load_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_json<T: Serialize>(vault_root: &Path, file_name: &str, value: &T) {
    // Atomic + confined write through vaultfs (temp file + rename,
    // symlink components refused), same as note saves.
    if let Ok(json) = serde_json::to_string_pretty(value) {
        let rel = format!(".obnote/{file_name}");
        let _ = crate::vaultfs::atomic_write(vault_root, &rel, json.as_bytes());
    }
}

impl Settings {
    pub fn load(vault_root: &Path) -> Settings {
        let path = config_dir(vault_root).join("settings.json");
        let existed = path.exists();
        let mut s: Settings = load_json(&path);
        s.editor_font_size = s.editor_font_size.clamp(13., 22.);
        s.line_width = s.line_width.clamp(480., 1000.);
        s.ui_font_size = s.ui_font_size.clamp(12., 15.);
        if existed && s.migrate_default_mode() {
            // Persist the marker immediately so a later explicit
            // Reading choice is never flipped again.
            s.save(vault_root);
        }
        s
    }

    /// Returns true when the migration marker was newly set.
    pub fn migrate_default_mode(&mut self) -> bool {
        if self.default_mode_migrated {
            return false;
        }
        if self.default_mode == DefaultMode::Reading {
            self.default_mode = DefaultMode::LivePreview;
        }
        self.default_mode_migrated = true;
        true
    }

    pub fn save(&self, vault_root: &Path) {
        save_json(vault_root, "settings.json", self);
    }
}

impl WorkspaceState {
    pub fn load(vault_root: &Path) -> WorkspaceState {
        let mut w: WorkspaceState = load_json(&config_dir(vault_root).join("workspace.json"));
        w.left_width = clamp_sidebar(w.left_width);
        w.right_width = clamp_sidebar(w.right_width);
        for hist in w.histories.values_mut() {
            hist.truncate();
        }
        w.histories.retain(|_, h| h.can_back() || h.can_forward());
        w
    }

    pub fn save(&self, vault_root: &Path) {
        save_json(vault_root, "workspace.json", self);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_width_clamps() {
        assert_eq!(clamp_sidebar(100.), SIDEBAR_MIN);
        assert_eq!(clamp_sidebar(999.), SIDEBAR_MAX);
        assert_eq!(clamp_sidebar(300.), 300.);
    }

    #[test]
    fn default_mode_is_live_preview_and_migrates_once() {
        assert_eq!(Settings::default().default_mode, DefaultMode::LivePreview);
        // Legacy persisted "reading" without marker flips once.
        let mut s: Settings =
            serde_json::from_str(r#"{"default_mode":"reading"}"#).unwrap();
        assert!(s.migrate_default_mode());
        assert_eq!(s.default_mode, DefaultMode::LivePreview);
        // User explicitly picks Reading after migration: respected.
        s.default_mode = DefaultMode::Reading;
        assert!(!s.migrate_default_mode());
        assert_eq!(s.default_mode, DefaultMode::Reading);
        // Legacy "editing" alias parses as Live Preview, untouched.
        let mut s: Settings =
            serde_json::from_str(r#"{"default_mode":"editing"}"#).unwrap();
        assert_eq!(s.default_mode, DefaultMode::LivePreview);
        assert!(s.migrate_default_mode());
        assert_eq!(s.default_mode, DefaultMode::LivePreview);
        // Source survives migration.
        let mut s: Settings =
            serde_json::from_str(r#"{"default_mode":"source"}"#).unwrap();
        assert!(s.migrate_default_mode());
        assert_eq!(s.default_mode, DefaultMode::Source);
    }

    #[test]
    fn settings_and_workspace_round_trip() {
        let dir = std::env::temp_dir().join(format!("obnote-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut s = Settings::default();
        s.theme = ThemeKind::Light;
        s.editor_font_size = 18.;
        s.inspiration_enabled = false;
        s.new_note_folder = "收集箱".into();
        s.save(&dir);
        assert_eq!(Settings::load(&dir), s);

        let mut w = WorkspaceState::default();
        w.left_width = 340.;
        w.left_visible = false;
        w.left_view = "search".into();
        w.right_view = "tags".into();
        w.collapsed_dirs = vec!["项目".into(), "知识库/子".into()];
        w.sort_by_mtime = true;
        w.histories.insert(
            "1".into(),
            crate::workspace::NavHistory {
                back: vec!["a.md".into(), "b.md".into()],
                forward: vec!["c.md".into()],
            },
        );
        w.save(&dir);
        assert_eq!(WorkspaceState::load(&dir), w);

        // Missing/corrupt config falls back to defaults.
        let empty = dir.join("nope");
        assert_eq!(Settings::load(&empty), Settings::default());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn workspace_legacy_format_falls_back_to_defaults() {
        // Pre-L-batch workspace.json: no view/collapsed/sort fields,
        // layout leaf without per-tab modes.
        let legacy = r#"{
            "left_width": 300.0, "right_width": 280.0,
            "left_visible": true, "right_visible": false,
            "layout": {"kind":"leaf","id":1,"tabs":["a.md"],"active":0},
            "focused_leaf": 1
        }"#;
        let w: WorkspaceState = serde_json::from_str(legacy).unwrap();
        assert_eq!(w.left_width, 300.);
        assert!(!w.right_visible);
        assert_eq!(w.left_view, "files");
        assert_eq!(w.right_view, "outline");
        assert!(w.collapsed_dirs.is_empty());
        assert!(!w.sort_by_mtime);
        let leaf = w.layout.as_ref().unwrap().leaf(1).unwrap();
        assert_eq!(leaf.active_mode(), None);
        // Expanded-state round trip through JSON text.
        let mut w2 = w.clone();
        w2.collapsed_dirs = vec!["项目".into()];
        w2.left_view = "bookmarks".into();
        let json = serde_json::to_string(&w2).unwrap();
        let back: WorkspaceState = serde_json::from_str(&json).unwrap();
        assert_eq!(back, w2);
    }

    #[test]
    fn history_persistence_round_trip_and_truncation() {
        // Legacy workspace.json without histories loads empty.
        let legacy = r#"{"left_width":300.0,"right_width":280.0,
            "left_visible":true,"right_visible":true,"layout":null,
            "focused_leaf":1}"#;
        let w: WorkspaceState = serde_json::from_str(legacy).unwrap();
        assert!(w.histories.is_empty());
        // Oversized stacks truncate to the cap on load (most
        // recent kept), empty stacks are dropped.
        let dir = std::env::temp_dir().join(format!("obnote-hist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut w = WorkspaceState::default();
        w.histories.insert(
            "1".into(),
            crate::workspace::NavHistory {
                back: (0..150).map(|i| format!("n{i}.md")).collect(),
                forward: (0..120).map(|i| format!("f{i}.md")).collect(),
            },
        );
        w.histories
            .insert("2".into(), crate::workspace::NavHistory::default());
        w.save(&dir);
        let loaded = WorkspaceState::load(&dir);
        let hist = &loaded.histories["1"];
        assert_eq!(hist.back.len(), 100);
        assert_eq!(hist.back.first().unwrap(), "n50.md");
        assert_eq!(hist.back.last().unwrap(), "n149.md");
        assert_eq!(hist.forward.len(), 100);
        assert!(!loaded.histories.contains_key("2"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

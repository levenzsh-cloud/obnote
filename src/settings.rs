//! Persisted settings + workspace state, stored in `<vault>/.obnote/`.
//! Settings apply immediately in the UI; workspace state (sidebar widths,
//! split tree, focus) is restored on the next launch.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::workspace::Node;

/// Narrowest width a sidebar can be *stored* at. Obsidian has no
/// 180px floor: you can drag a sidebar all the way shut. Dragging
/// below `SIDEBAR_COLLAPSE_AT` collapses it (hidden, width kept for
/// restore); releasing between the threshold and the old floor
/// keeps that narrow width.
pub const SIDEBAR_MIN: f32 = 80.;
pub const SIDEBAR_COLLAPSE_AT: f32 = 80.;
/// Sanity ceiling for a *stored* width (corrupt workspace.json);
/// the real drag maximum is geometric — see `sidebar_max_width`.
/// Obsidian has no fixed cap: a sidebar can be dragged until it
/// meets the opposite sidebar and the center is squeezed away.
pub const SIDEBAR_STORED_MAX: f32 = 10000.;
pub const LEFT_DEFAULT: f32 = 260.;
pub const RIGHT_DEFAULT: f32 = 280.;

pub fn clamp_sidebar(w: f32) -> f32 {
    if w.is_finite() {
        w.clamp(SIDEBAR_MIN, SIDEBAR_STORED_MAX)
    } else {
        LEFT_DEFAULT
    }
}

/// Widest a sidebar may be dragged in this window: everything
/// except the ribbon and the opposite sidebar's current width
/// (0 when the opposite side is collapsed, so it can reach the
/// window edge). The center pane may be squeezed to nothing.
pub fn sidebar_max_width(win_w: f32, ribbon_w: f32, other_w: f32) -> f32 {
    (win_w - ribbon_w - other_w.max(0.)).max(0.)
}

/// Live width while dragging a sidebar divider: follows the pointer
/// with no lower floor (0 = fully shut), capped at the geometric
/// maximum for the current window.
pub fn sidebar_drag_width(start_w: f32, delta: f32, max_w: f32) -> f32 {
    (start_w + delta).clamp(0., max_w.max(0.))
}

/// Display widths when the stored sidebars no longer fit (window
/// shrank after a drag-to-max): shrink both proportionally for
/// display only, so growing the window back restores the stored
/// widths untouched.
pub fn fit_sidebar_widths(left: f32, right: f32, win_w: f32, ribbon_w: f32) -> (f32, f32) {
    let avail = (win_w - ribbon_w).max(0.);
    let total = left.max(0.) + right.max(0.);
    if total <= avail || total <= 0. {
        (left.max(0.), right.max(0.))
    } else {
        let scale = avail / total;
        (left.max(0.) * scale, right.max(0.) * scale)
    }
}

/// Whether releasing the divider at this live width collapses the
/// sidebar instead of keeping the width.
pub fn sidebar_collapses_at(width: f32) -> bool {
    width < SIDEBAR_COLLAPSE_AT
}

/// Resizable modal defaults + bounds (settings / market). Stored
/// size is the user's drag result; render clamps it to the window.
pub const SETTINGS_MODAL_DEFAULT: (f32, f32) = (900., 640.);
pub const MARKET_MODAL_DEFAULT: (f32, f32) = (880., 640.);
pub const MODAL_MIN_W: f32 = 640.;
pub const MODAL_MIN_H: f32 = 420.;
pub const MODAL_MAX_W: f32 = 1600.;
pub const MODAL_MAX_H: f32 = 1200.;

/// Clamp a stored/dragged modal size: absolute min/max first, then
/// fit inside the window with a margin (window wins on tiny
/// windows so the modal never overflows the screen).
pub fn clamp_modal_size(w: f32, h: f32, win_w: f32, win_h: f32) -> (f32, f32) {
    let w = w
        .clamp(MODAL_MIN_W, MODAL_MAX_W)
        .min((win_w - 32.).max(320.));
    let h = h
        .clamp(MODAL_MIN_H, MODAL_MAX_H)
        .min((win_h - 32.).max(320.));
    (w, h)
}

/// Top-left position of a draggable modal. `None` (never dragged,
/// or double-click recenter) centers it; a dragged position is
/// persisted in workspace.json and restored on reopen. The modal
/// is kept fully inside the window when it fits, so its title bar
/// (the drag zone) can never be lost off-screen; a modal larger
/// than the window pins to the top-left.
pub fn modal_pos(
    stored: Option<(f32, f32)>,
    modal_w: f32,
    modal_h: f32,
    win_w: f32,
    win_h: f32,
) -> (f32, f32) {
    let (x, y) = stored.unwrap_or(((win_w - modal_w) / 2., (win_h - modal_h) / 2.));
    clamp_modal_pos(x, y, modal_w, modal_h, win_w, win_h)
}

pub fn clamp_modal_pos(
    x: f32,
    y: f32,
    modal_w: f32,
    modal_h: f32,
    win_w: f32,
    win_h: f32,
) -> (f32, f32) {
    (
        x.clamp(0., (win_w - modal_w).max(0.)),
        y.clamp(0., (win_h - modal_h).max(0.)),
    )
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

/// Which editor is the default (设置→编辑器「默认编辑器」).
/// Markdown = the original .md editor (Live Preview/reading/source);
/// Block = Quiet-style block editor over .xml 富文档. Block default
/// makes new notes .xml and offers .md files a conversion copy —
/// the original .md is never rewritten (md→块→md cannot round-trip
/// comments/exact formatting/HTML/footnotes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DefaultEditor {
    #[serde(rename = "markdown")]
    #[default]
    Markdown,
    #[serde(rename = "block")]
    Block,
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
    /// Default editor family; legacy settings.json without the
    /// field keeps the Markdown editor (serde default on struct).
    #[serde(default)]
    pub default_editor: DefaultEditor,
    pub show_properties: bool,
    // Appearance
    pub theme: ThemeKind,
    /// Accent color as 0xRRGGBB.
    pub accent: u32,
    pub ui_font_size: f32,
    pub show_ribbon: bool,
    pub show_status_bar: bool,
    /// App language for plugin localizations ("zh" | "en"). The
    /// host UI itself is not fully translated yet; plugin string
    /// tables (contributes.localizations) follow this.
    #[serde(default = "default_language")]
    pub language: String,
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

fn default_language() -> String {
    "zh".to_string()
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
            default_editor: DefaultEditor::Markdown,
            show_properties: true,
            theme: ThemeKind::Dark,
            accent: 0xa882ff,
            ui_font_size: 13.,
            show_ribbon: true,
            show_status_bar: true,
            language: default_language(),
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
    /// Drag-resized settings modal size (double-click handle resets).
    #[serde(default = "default_settings_modal_w")]
    pub settings_modal_w: f32,
    #[serde(default = "default_settings_modal_h")]
    pub settings_modal_h: f32,
    /// Drag-resized plugin-market modal size.
    #[serde(default = "default_market_modal_w")]
    pub market_modal_w: f32,
    #[serde(default = "default_market_modal_h")]
    pub market_modal_h: f32,
    /// Dragged modal top-left positions; None = centered (the
    /// default, and what double-clicking the title restores).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_modal_pos: Option<(f32, f32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub market_modal_pos: Option<(f32, f32)>,
}

fn default_settings_modal_w() -> f32 {
    SETTINGS_MODAL_DEFAULT.0
}
fn default_settings_modal_h() -> f32 {
    SETTINGS_MODAL_DEFAULT.1
}
fn default_market_modal_w() -> f32 {
    MARKET_MODAL_DEFAULT.0
}
fn default_market_modal_h() -> f32 {
    MARKET_MODAL_DEFAULT.1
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
            settings_modal_w: SETTINGS_MODAL_DEFAULT.0,
            settings_modal_h: SETTINGS_MODAL_DEFAULT.1,
            market_modal_w: MARKET_MODAL_DEFAULT.0,
            market_modal_h: MARKET_MODAL_DEFAULT.1,
            settings_modal_pos: None,
            market_modal_pos: None,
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
        w.settings_modal_w = w.settings_modal_w.clamp(MODAL_MIN_W, MODAL_MAX_W);
        w.settings_modal_h = w.settings_modal_h.clamp(MODAL_MIN_H, MODAL_MAX_H);
        w.market_modal_w = w.market_modal_w.clamp(MODAL_MIN_W, MODAL_MAX_W);
        w.market_modal_h = w.market_modal_h.clamp(MODAL_MIN_H, MODAL_MAX_H);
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
    fn modal_size_clamps_to_bounds_and_window() {
        assert_eq!(clamp_modal_size(900., 640., 1440., 900.), (900., 640.));
        assert_eq!(
            clamp_modal_size(100., 100., 1440., 900.),
            (MODAL_MIN_W, MODAL_MIN_H)
        );
        assert_eq!(clamp_modal_size(9999., 9999., 1440., 900.), (1408., 868.));
        // Tiny window wins over the minimum.
        assert_eq!(clamp_modal_size(900., 640., 600., 500.), (568., 468.));
        // Legacy workspace.json without modal fields gets defaults.
        let legacy = r#"{"left_width":300.0,"right_width":280.0,
            "left_visible":true,"right_visible":true,"layout":null,
            "focused_leaf":1}"#;
        let w: WorkspaceState = serde_json::from_str(legacy).unwrap();
        assert_eq!(
            (w.settings_modal_w, w.settings_modal_h),
            SETTINGS_MODAL_DEFAULT
        );
        assert_eq!((w.market_modal_w, w.market_modal_h), MARKET_MODAL_DEFAULT);
    }

    #[test]
    fn sidebar_width_clamps() {
        assert_eq!(clamp_sidebar(10.), SIDEBAR_MIN);
        // No 480 cap any more: a dragged-to-max width survives.
        assert_eq!(clamp_sidebar(999.), 999.);
        assert_eq!(clamp_sidebar(300.), 300.);
        // Narrow-but-kept widths survive a reload (no 180 floor).
        assert_eq!(clamp_sidebar(120.), 120.);
        // Corrupt values are contained.
        assert_eq!(clamp_sidebar(f32::NAN), LEFT_DEFAULT);
        assert_eq!(clamp_sidebar(1e9), SIDEBAR_STORED_MAX);
    }

    #[test]
    fn sidebar_drag_collapses_below_threshold() {
        // Drag follows the pointer all the way to 0, capped at the
        // geometric max (window - ribbon - opposite sidebar).
        let max = sidebar_max_width(1440., 44., 280.);
        assert_eq!(max, 1116.);
        assert_eq!(sidebar_drag_width(260., -100., max), 160.);
        assert_eq!(sidebar_drag_width(260., -400., max), 0.);
        assert_eq!(sidebar_drag_width(260., 4000., max), max);
        // Opposite side collapsed: drag reaches the window edge.
        assert_eq!(sidebar_max_width(1440., 44., 0.), 1396.);
        assert_eq!(sidebar_max_width(300., 44., 280.), 0.);
        // Release below the threshold collapses; at/above keeps.
        assert!(sidebar_collapses_at(0.));
        assert!(sidebar_collapses_at(79.));
        assert!(!sidebar_collapses_at(SIDEBAR_COLLAPSE_AT));
        assert!(!sidebar_collapses_at(120.));
    }

    #[test]
    fn sidebar_display_fit_shrinks_proportionally() {
        // Fits: unchanged.
        assert_eq!(fit_sidebar_widths(260., 280., 1440., 44.), (260., 280.));
        // Window shrank below stored total: proportional display
        // shrink, center squeezed to 0, nothing overflows.
        let (l, r) = fit_sidebar_widths(1116., 280., 1000., 44.);
        assert!((l + r - 956.).abs() < 0.01);
        assert!(l > r);
        // One side collapsed, other dragged to max, then shrink.
        assert_eq!(fit_sidebar_widths(1396., 0., 1000., 44.), (956., 0.));
    }

    #[test]
    fn modal_position_centers_clamps_and_persists() {
        // Never dragged: centered.
        assert_eq!(modal_pos(None, 900., 640., 1440., 900.), (270., 130.));
        // Dragged inside: kept as-is.
        assert_eq!(
            modal_pos(Some((40., 30.)), 900., 640., 1440., 900.),
            (40., 30.)
        );
        // Dragged past an edge: clamped fully inside the window.
        assert_eq!(
            modal_pos(Some((9999., -50.)), 900., 640., 1440., 900.),
            (540., 0.)
        );
        // Window shrank under a persisted position: re-clamped.
        assert_eq!(
            modal_pos(Some((500., 200.)), 900., 640., 1000., 700.),
            (100., 60.)
        );
        // Legacy workspace.json without positions = centered.
        let legacy = r#"{"left_width":300.0,"right_width":280.0,
            "left_visible":true,"right_visible":true,"layout":null,
            "focused_leaf":1}"#;
        let w: WorkspaceState = serde_json::from_str(legacy).unwrap();
        assert_eq!(w.settings_modal_pos, None);
        assert_eq!(w.market_modal_pos, None);
    }

    #[test]
    fn default_mode_is_live_preview_and_migrates_once() {
        assert_eq!(Settings::default().default_mode, DefaultMode::LivePreview);
        // Legacy persisted "reading" without marker flips once.
        let mut s: Settings = serde_json::from_str(r#"{"default_mode":"reading"}"#).unwrap();
        assert!(s.migrate_default_mode());
        assert_eq!(s.default_mode, DefaultMode::LivePreview);
        // User explicitly picks Reading after migration: respected.
        s.default_mode = DefaultMode::Reading;
        assert!(!s.migrate_default_mode());
        assert_eq!(s.default_mode, DefaultMode::Reading);
        // Legacy "editing" alias parses as Live Preview, untouched.
        let mut s: Settings = serde_json::from_str(r#"{"default_mode":"editing"}"#).unwrap();
        assert_eq!(s.default_mode, DefaultMode::LivePreview);
        assert!(s.migrate_default_mode());
        assert_eq!(s.default_mode, DefaultMode::LivePreview);
        // Source survives migration.
        let mut s: Settings = serde_json::from_str(r#"{"default_mode":"source"}"#).unwrap();
        assert!(s.migrate_default_mode());
        assert_eq!(s.default_mode, DefaultMode::Source);
    }

    #[test]
    fn default_editor_defaults_markdown_and_persists_block() {
        // Factory + legacy settings.json (no field) = Markdown editor,
        // so existing installs see no behavior change.
        assert_eq!(Settings::default().default_editor, DefaultEditor::Markdown);
        let legacy: Settings = serde_json::from_str(r#"{"default_mode":"source"}"#).unwrap();
        assert_eq!(legacy.default_editor, DefaultEditor::Markdown);
        // Block choice round-trips through JSON.
        let mut s = Settings::default();
        s.default_editor = DefaultEditor::Block;
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains(r#""default_editor":"block""#));
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.default_editor, DefaultEditor::Block);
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
        w.left_width = 1116.; // dragged-to-max width persists
        w.settings_modal_pos = Some((40., 30.));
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

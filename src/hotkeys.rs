//! Rebindable global hotkeys (L3). Every app-level shortcut is a
//! named command with a default binding; user overrides persist to
//! `<vault>/.obnote/hotkeys.json` as `{ "version": 1, "bindings":
//! { "<command-id>": "mod+shift+f" | null } }` where `mod` is the
//! platform modifier (Cmd on macOS, Ctrl elsewhere) and `null`
//! unbinds the command. Missing/corrupt file, unknown command ids
//! and unparseable bindings all fall back to defaults, so a hand-
//! edited file can never wedge startup. Routing, conflict detection
//! and display labels are pure functions here for unit tests; the
//! settings UI and key dispatch live in main.rs.

use std::collections::BTreeMap;
use std::path::Path;

/// One key combination. `secondary` is the platform modifier
/// (Cmd/Ctrl); `key` is the GPUI key name, lowercased ("p", "tab",
/// "left", ",", "\\", "f2", …).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Binding {
    pub key: String,
    pub secondary: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Binding {
    pub fn new(key: &str, secondary: bool, shift: bool, alt: bool) -> Binding {
        Binding {
            key: key.to_lowercase(),
            secondary,
            shift,
            alt,
        }
    }

    /// File form: `mod+shift+f`, `alt+e`, `mod+alt+left`.
    pub fn to_file_string(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if self.secondary {
            parts.push("mod");
        }
        if self.alt {
            parts.push("alt");
        }
        if self.shift {
            parts.push("shift");
        }
        let mut out = parts.join("+");
        if !out.is_empty() {
            out.push('+');
        }
        out.push_str(&self.key);
        out
    }

    /// Human label for menus/tooltips/settings. macOS uses the
    /// glyph form (⌘⇧F, ⌥E); elsewhere Ctrl+Shift+F / Alt+E.
    pub fn display(&self, mac: bool) -> String {
        let key = key_display(&self.key);
        if mac {
            let mut out = String::new();
            if self.secondary {
                out.push('⌘');
            }
            if self.alt {
                out.push('⌥');
            }
            if self.shift {
                out.push('⇧');
            }
            out.push_str(&key);
            out
        } else {
            let mut parts: Vec<String> = Vec::new();
            if self.secondary {
                parts.push("Ctrl".into());
            }
            if self.alt {
                parts.push("Alt".into());
            }
            if self.shift {
                parts.push("Shift".into());
            }
            parts.push(key);
            parts.join("+")
        }
    }
}

fn key_display(key: &str) -> String {
    match key {
        "tab" => "Tab".into(),
        "enter" => "Enter".into(),
        "left" => "←".into(),
        "right" => "→".into(),
        "up" => "↑".into(),
        "down" => "↓".into(),
        "space" => "Space".into(),
        "backspace" => "⌫".into(),
        "delete" => "Del".into(),
        "home" => "Home".into(),
        "end" => "End".into(),
        "pageup" => "PgUp".into(),
        "pagedown" => "PgDn".into(),
        other if other.len() == 1 => other.to_uppercase(),
        other => {
            // f2 -> F2, anything else title-cased as-is.
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        }
    }
}

/// Parse the file form. Accepts `mod`/`cmd`/`ctrl`/`control` for the
/// platform modifier so hand-edited files from either OS still load.
pub fn parse_binding(text: &str) -> Option<Binding> {
    let mut secondary = false;
    let mut shift = false;
    let mut alt = false;
    let mut key: Option<String> = None;
    for part in text.split('+') {
        let part = part.trim().to_lowercase();
        match part.as_str() {
            "mod" | "cmd" | "command" | "ctrl" | "control" | "meta" | "platform" => {
                secondary = true
            }
            "shift" => shift = true,
            "alt" | "option" | "opt" => alt = true,
            "" => return None,
            other => {
                if key.is_some() {
                    return None;
                }
                key = Some(other.to_string());
            }
        }
    }
    let key = key?;
    let binding = Binding::new(&key, secondary, shift, alt);
    if is_bindable(&binding) {
        Some(binding)
    } else {
        None
    }
}

/// A binding must carry the platform modifier or Alt (Shift alone
/// would eat typing), and the key itself must not be a modifier,
/// Escape (closes layers), or a bare text key.
pub fn is_bindable(binding: &Binding) -> bool {
    if !binding.secondary && !binding.alt {
        return false;
    }
    !matches!(
        binding.key.as_str(),
        "" | "escape"
            | "shift"
            | "control"
            | "alt"
            | "platform"
            | "meta"
            | "command"
            | "function"
            | "capslock"
    )
}

/// Build a binding from a recorded keystroke, or None while the user
/// is still holding only modifiers / pressed an unbindable combo.
pub fn record(key: &str, secondary: bool, shift: bool, alt: bool) -> Option<Binding> {
    let binding = Binding::new(key, secondary, shift, alt);
    if is_bindable(&binding) {
        Some(binding)
    } else {
        None
    }
}

/// Rebindable commands: (id, title, default binding in file form;
/// "" = unbound by default). Order is the settings-page order.
pub const COMMANDS: &[(&str, &str, &str)] = &[
    ("palette", "打开命令面板", "mod+p"),
    ("quick-switcher", "快速切换笔记", "mod+o"),
    ("settings", "打开设置", "mod+,"),
    ("new-note", "新建笔记", "mod+n"),
    ("new-tab", "新建标签页", "mod+t"),
    ("close-tab", "关闭标签页", "mod+w"),
    ("cycle-tab", "切换到下一个标签页", "mod+tab"),
    ("cycle-tab-back", "切换到上一个标签页", "mod+shift+tab"),
    ("toggle-edit", "切换编辑/阅读模式", "mod+e"),
    ("toggle-left", "切换左侧边栏", "mod+\\"),
    ("toggle-right", "切换右侧边栏", ""),
    ("split-right", "向右分屏", "mod+alt+\\"),
    ("split-down", "向下分屏", "mod+alt+-"),
    ("close-split", "关闭当前分屏", "mod+alt+w"),
    ("graph", "打开图谱", "mod+g"),
    ("local-graph", "打开局部图谱", "mod+shift+g"),
    ("new-canvas", "新建 Canvas", ""),
    ("find", "在笔记中查找", "mod+f"),
    ("replace", "查找和替换", "mod+h"),
    ("global-search", "全局搜索", "mod+shift+f"),
    ("insert-link", "插入链接", "mod+k"),
    ("insert-template", "插入模板", "alt+e"),
    ("ai-sidebar", "打开 AI 侧边栏", "mod+shift+a"),
    ("history-back", "后退", "mod+alt+left"),
    ("history-forward", "前进", "mod+alt+right"),
];

pub fn command_title(id: &str) -> Option<&'static str> {
    COMMANDS
        .iter()
        .find(|(cid, _, _)| *cid == id)
        .map(|(_, t, _)| *t)
}

pub fn default_binding(id: &str) -> Option<Binding> {
    COMMANDS
        .iter()
        .find(|(cid, _, _)| *cid == id)
        .and_then(|(_, _, def)| {
            if def.is_empty() {
                None
            } else {
                parse_binding(def)
            }
        })
}

/// Fixed editor/system keys a rebind may not steal (they are handled
/// by the editor input path, not the global router). Binding one of
/// these is blocked outright in the settings UI.
pub const FIXED: &[(&str, &str)] = &[
    ("mod+c", "复制"),
    ("mod+x", "剪切"),
    ("mod+v", "粘贴"),
    ("mod+a", "全选"),
    ("mod+z", "撤销"),
    ("mod+shift+z", "重做"),
    ("mod+b", "粗体"),
    ("mod+i", "斜体"),
    ("mod+enter", "切换任务状态"),
    ("mod+s", "保存"),
    ("mod+y", "重做"),
];

#[derive(Debug, Clone, PartialEq)]
pub enum Conflict {
    /// Another rebindable command currently owns this combination;
    /// the UI offers to steal it (the other command unbinds).
    Command(String),
    /// A fixed editor key; binding is refused.
    Fixed(&'static str),
}

/// User overrides on top of the defaults. Only deviations are stored
/// (and persisted), so "reset" is just dropping the override.
/// A plugin-contributed rebindable command (id is
/// `plugin:<plugin-id>:<command-id>`; default = manifest suggestion,
/// already collision-filtered by `set_dynamic`).
#[derive(Debug, Clone, PartialEq)]
pub struct DynamicCommand {
    pub id: String,
    pub title: String,
    pub default: Option<Binding>,
    /// Context condition (when.rs); the app evaluates it at
    /// dispatch. Two dynamic commands may share one key when
    /// their `when` clauses differ.
    pub when: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Hotkeys {
    overrides: BTreeMap<String, Option<Binding>>,
    dynamic: Vec<DynamicCommand>,
}

impl Hotkeys {
    pub fn effective(&self, id: &str) -> Option<Binding> {
        match self.overrides.get(id) {
            Some(binding) => binding.clone(),
            None => self
                .dynamic
                .iter()
                .find(|d| d.id == id)
                .map(|d| d.default.clone())
                .unwrap_or_else(|| default_binding(id)),
        }
    }

    /// Register plugin commands with suggested bindings. A suggestion
    /// colliding with a fixed key, a built-in's effective binding, or
    /// an earlier plugin suggestion is dropped (command stays
    /// unbound until the user binds it) — a plugin can never steal
    /// an existing shortcut by installing.
    pub fn set_dynamic(&mut self, commands: Vec<DynamicCommand>) {
        // (binding, when) pairs already owned. Built-ins own their
        // key unconditionally; a dynamic suggestion may share a key
        // with an earlier dynamic one only when both carry
        // different `when` clauses (dispatch picks the matching
        // context) — otherwise the suggestion is dropped, never
        // stolen.
        let mut taken: Vec<(Binding, Option<String>)> = Vec::new();
        for (cid, _, _) in COMMANDS {
            if let Some(b) = self.effective(cid) {
                taken.push((b, None));
            }
        }
        let mut out = Vec::new();
        for mut cmd in commands {
            if let Some(b) = &cmd.default {
                let fixed = FIXED
                    .iter()
                    .any(|(f, _)| parse_binding(f).as_ref() == Some(b));
                let collides = taken.iter().any(|(owned, owned_when)| {
                    owned == b
                        && !(owned_when.is_some() && cmd.when.is_some() && owned_when != &cmd.when)
                });
                // A user override for this command wins over the
                // suggestion, so a colliding suggestion is harmless
                // then; still drop it as the *default*.
                if fixed || collides {
                    cmd.default = None;
                } else {
                    taken.push((b.clone(), cmd.when.clone()));
                }
            }
            out.push(cmd);
        }
        self.dynamic = out;
    }

    /// The `when` clause registered for a dynamic command id.
    pub fn when_of(&self, id: &str) -> Option<&str> {
        self.dynamic
            .iter()
            .find(|d| d.id == id)
            .and_then(|d| d.when.as_deref())
    }

    pub fn dynamic(&self) -> &[DynamicCommand] {
        &self.dynamic
    }

    pub fn title_of(&self, id: &str) -> Option<String> {
        command_title(id).map(|t| t.to_string()).or_else(|| {
            self.dynamic
                .iter()
                .find(|d| d.id == id)
                .map(|d| d.title.clone())
        })
    }

    pub fn is_custom(&self, id: &str) -> bool {
        self.overrides.contains_key(id)
    }

    /// Set (or clear, with None) a command's binding. Setting it
    /// back to the default drops the override entirely.
    pub fn set(&mut self, id: &str, binding: Option<Binding>) {
        let default = self
            .dynamic
            .iter()
            .find(|d| d.id == id)
            .map(|d| d.default.clone())
            .unwrap_or_else(|| default_binding(id));
        if binding == default {
            self.overrides.remove(id);
        } else {
            self.overrides.insert(id.to_string(), binding);
        }
    }

    pub fn reset(&mut self, id: &str) {
        self.overrides.remove(id);
    }

    pub fn reset_all(&mut self) {
        self.overrides.clear();
    }

    /// All command ids (built-in + dynamic) for conflict scans.
    fn all_ids(&self) -> Vec<String> {
        COMMANDS
            .iter()
            .map(|(cid, _, _)| cid.to_string())
            .chain(self.dynamic.iter().map(|d| d.id.clone()))
            .collect()
    }

    /// What currently owns `binding` (other than command `id` itself)?
    pub fn conflict(&self, id: &str, binding: &Binding) -> Option<Conflict> {
        for (fixed, label) in FIXED {
            if parse_binding(fixed).as_ref() == Some(binding) {
                return Some(Conflict::Fixed(label));
            }
        }
        for cid in self.all_ids() {
            if cid != id && self.effective(&cid).as_ref() == Some(binding) {
                return Some(Conflict::Command(cid));
            }
        }
        None
    }

    /// Route a keystroke to a command id. Exact modifier match:
    /// Shift/Alt variants never fall through to the unshifted
    /// binding (mod+shift+p is not the palette).
    #[allow(dead_code)] // single-candidate convenience; dispatch uses route_all
    pub fn route(&self, key: &str, secondary: bool, shift: bool, alt: bool) -> Option<String> {
        self.route_all(key, secondary, shift, alt)
            .into_iter()
            .next()
    }

    /// Every command bound to this keystroke, built-ins first.
    /// Normally one; `when`-scoped plugin keybindings may share a
    /// key, and the app dispatches the first whose context matches.
    pub fn route_all(&self, key: &str, secondary: bool, shift: bool, alt: bool) -> Vec<String> {
        if !secondary && !alt {
            return Vec::new();
        }
        let pressed = Binding::new(key, secondary, shift, alt);
        self.all_ids()
            .into_iter()
            .filter(|cid| self.effective(cid).as_ref() == Some(&pressed))
            .collect()
    }

    /// Display label for a command's current binding ("" = unbound).
    pub fn label(&self, id: &str, mac: bool) -> String {
        self.effective(id)
            .map(|b| b.display(mac))
            .unwrap_or_default()
    }

    pub fn to_json(&self) -> String {
        let bindings: BTreeMap<&str, Option<String>> = self
            .overrides
            .iter()
            .map(|(id, b)| (id.as_str(), b.as_ref().map(|b| b.to_file_string())))
            .collect();
        serde_json::json!({ "version": 1, "bindings": bindings }).to_string()
    }

    /// Parse persisted overrides; anything unrecognized (unknown id,
    /// bad binding string, wrong shape) is skipped, never fatal.
    pub fn from_json(text: &str) -> Hotkeys {
        let mut hotkeys = Hotkeys::default();
        let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
            return hotkeys;
        };
        let Some(bindings) = value.get("bindings").and_then(|b| b.as_object()) else {
            return hotkeys;
        };
        for (id, raw) in bindings {
            if command_title(id).is_none() && !id.starts_with("plugin:") {
                continue;
            }
            match raw {
                serde_json::Value::Null => hotkeys.set(id, None),
                serde_json::Value::String(s) => {
                    if let Some(binding) = parse_binding(s) {
                        hotkeys.set(id, Some(binding));
                    }
                }
                _ => {}
            }
        }
        hotkeys
    }

    pub fn load(vault_root: &Path) -> Hotkeys {
        std::fs::read_to_string(vault_root.join(".obnote").join("hotkeys.json"))
            .map(|text| Hotkeys::from_json(&text))
            .unwrap_or_default()
    }

    pub fn save(&self, vault_root: &Path) {
        let _ = crate::vaultfs::atomic_write(
            vault_root,
            ".obnote/hotkeys.json",
            self.to_json().as_bytes(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_route_like_the_old_hardcoded_table() {
        let hk = Hotkeys::default();
        assert_eq!(
            hk.route("p", true, false, false),
            Some("palette".to_string())
        );
        assert_eq!(
            hk.route("o", true, false, false),
            Some("quick-switcher".to_string())
        );
        assert_eq!(
            hk.route(",", true, false, false),
            Some("settings".to_string())
        );
        assert_eq!(
            hk.route("\\", true, false, false),
            Some("toggle-left".to_string())
        );
        assert_eq!(
            hk.route("n", true, false, false),
            Some("new-note".to_string())
        );
        assert_eq!(
            hk.route("t", true, false, false),
            Some("new-tab".to_string())
        );
        assert_eq!(
            hk.route("w", true, false, false),
            Some("close-tab".to_string())
        );
        assert_eq!(
            hk.route("tab", true, false, false),
            Some("cycle-tab".to_string())
        );
        assert_eq!(
            hk.route("tab", true, true, false),
            Some("cycle-tab-back".to_string())
        );
        assert_eq!(hk.route("g", true, false, false), Some("graph".to_string()));
        assert_eq!(
            hk.route("e", true, false, false),
            Some("toggle-edit".to_string())
        );
        assert_eq!(hk.route("f", true, false, false), Some("find".to_string()));
        assert_eq!(
            hk.route("h", true, false, false),
            Some("replace".to_string())
        );
        assert_eq!(
            hk.route("f", true, true, false),
            Some("global-search".to_string())
        );
        assert_eq!(
            hk.route("k", true, false, false),
            Some("insert-link".to_string())
        );
        assert_eq!(
            hk.route("a", true, true, false),
            Some("ai-sidebar".to_string())
        );
        assert_eq!(
            hk.route("\\", true, false, true),
            Some("split-right".to_string())
        );
        assert_eq!(
            hk.route("-", true, false, true),
            Some("split-down".to_string())
        );
        assert_eq!(
            hk.route("w", true, false, true),
            Some("close-split".to_string())
        );
        assert_eq!(
            hk.route("left", true, false, true),
            Some("history-back".to_string())
        );
        assert_eq!(
            hk.route("right", true, false, true),
            Some("history-forward".to_string())
        );
        assert_eq!(
            hk.route("e", false, false, true),
            Some("insert-template".to_string())
        );
        // Shift/Alt variants do not fall through.
        assert_eq!(hk.route("p", true, true, false), None);
        assert_eq!(hk.route("o", true, true, false), None);
        assert_eq!(hk.route("h", true, true, false), None);
        assert_eq!(hk.route("left", true, false, false), None);
        assert_eq!(hk.route("p", false, false, false), None);
        assert_eq!(hk.route("e", false, false, false), None);
    }

    #[test]
    fn rebind_reroutes_and_unbind_silences() {
        let mut hk = Hotkeys::default();
        hk.set("palette", parse_binding("mod+shift+p"));
        assert_eq!(hk.route("p", true, false, false), None);
        assert_eq!(
            hk.route("p", true, true, false),
            Some("palette".to_string())
        );
        assert!(hk.is_custom("palette"));
        hk.set("graph", None);
        assert_eq!(hk.route("g", true, false, false), None);
        // Back to default drops the override.
        hk.set("palette", parse_binding("mod+p"));
        assert!(!hk.is_custom("palette"));
        hk.reset("graph");
        assert_eq!(hk.route("g", true, false, false), Some("graph".to_string()));
        hk.set("graph", None);
        hk.reset_all();
        assert_eq!(hk, Hotkeys::default());
    }

    #[test]
    fn conflict_detection_commands_and_fixed() {
        let hk = Hotkeys::default();
        // mod+p belongs to the palette.
        assert_eq!(
            hk.conflict("graph", &parse_binding("mod+p").unwrap()),
            Some(Conflict::Command("palette".to_string()))
        );
        // Own current binding is not a conflict.
        assert_eq!(
            hk.conflict("palette", &parse_binding("mod+p").unwrap()),
            None
        );
        // Fixed editor keys are refused.
        assert_eq!(
            hk.conflict("graph", &parse_binding("mod+c").unwrap()),
            Some(Conflict::Fixed("复制"))
        );
        // mod+shift+g belongs to the local graph.
        assert_eq!(
            hk.conflict("graph", &parse_binding("mod+shift+g").unwrap()),
            Some(Conflict::Command("local-graph".to_string()))
        );
        // Free combination.
        assert_eq!(
            hk.conflict("graph", &parse_binding("mod+shift+j").unwrap()),
            None
        );
        // After unbinding the owner the combination frees up.
        let mut hk = hk;
        hk.set("palette", None);
        assert_eq!(hk.conflict("graph", &parse_binding("mod+p").unwrap()), None);
    }

    #[test]
    fn record_rejects_modifiers_and_bare_keys() {
        assert_eq!(record("p", false, false, false), None);
        assert_eq!(record("p", false, true, false), None);
        assert_eq!(record("shift", true, true, false), None);
        assert_eq!(record("escape", true, false, false), None);
        assert_eq!(
            record("P", true, true, false),
            Some(Binding::new("p", true, true, false))
        );
        assert_eq!(
            record("e", false, false, true),
            Some(Binding::new("e", false, false, true))
        );
    }

    #[test]
    fn persistence_round_trip_and_legacy_fallback() {
        let mut hk = Hotkeys::default();
        hk.set("palette", parse_binding("mod+shift+p"));
        hk.set("graph", None);
        hk.set("toggle-right", parse_binding("mod+alt+\\"));
        let json = hk.to_json();
        assert_eq!(Hotkeys::from_json(&json), hk);
        // Missing/corrupt/foreign content falls back to defaults.
        assert_eq!(Hotkeys::from_json(""), Hotkeys::default());
        assert_eq!(Hotkeys::from_json("not json"), Hotkeys::default());
        assert_eq!(Hotkeys::from_json("{}"), Hotkeys::default());
        let foreign = r#"{"bindings":{"nope":"mod+x","graph":"bogus++","find":"ctrl+shift+f"}}"#;
        let hk = Hotkeys::from_json(foreign);
        assert_eq!(hk.effective("graph"), default_binding("graph"));
        assert_eq!(hk.effective("find"), parse_binding("mod+shift+f"));
        // File round trip through a temp vault.
        let dir = std::env::temp_dir().join(format!("obnote-hotkeys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(Hotkeys::load(&dir), Hotkeys::default());
        hk.save(&dir);
        assert_eq!(Hotkeys::load(&dir), hk);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dynamic_plugin_commands_route_and_never_steal() {
        let mut hk = Hotkeys::default();
        hk.set_dynamic(vec![
            DynamicCommand {
                id: "plugin:daily-quote:open".into(),
                title: "每日一句".into(),
                default: parse_binding("mod+shift+j"),
                when: None,
            },
            DynamicCommand {
                id: "plugin:evil:steal".into(),
                title: "偷快捷键".into(),
                default: parse_binding("mod+p"),
                when: None,
            },
            DynamicCommand {
                id: "plugin:evil:fixed".into(),
                title: "固定键".into(),
                default: parse_binding("mod+c"),
                when: None,
            },
        ]);
        assert_eq!(
            hk.route("j", true, true, false),
            Some("plugin:daily-quote:open".to_string())
        );
        // Suggestions colliding with palette / fixed copy are dropped.
        assert_eq!(hk.effective("plugin:evil:steal"), None);
        assert_eq!(hk.effective("plugin:evil:fixed"), None);
        assert_eq!(
            hk.route("p", true, false, false),
            Some("palette".to_string())
        );
        // User can rebind a plugin command; override persists by id.
        hk.set("plugin:daily-quote:open", parse_binding("mod+shift+q"));
        assert_eq!(
            hk.route("q", true, true, false),
            Some("plugin:daily-quote:open".to_string())
        );
        let json = hk.to_json();
        let mut back = Hotkeys::from_json(&json);
        back.set_dynamic(hk.dynamic().to_vec());
        assert_eq!(
            back.effective("plugin:daily-quote:open"),
            parse_binding("mod+shift+q")
        );
        // Conflict scan sees dynamic owners.
        assert_eq!(
            hk.conflict("graph", &parse_binding("mod+shift+q").unwrap()),
            Some(Conflict::Command("plugin:daily-quote:open".to_string()))
        );
    }

    #[test]
    fn display_labels_follow_platform() {
        let hk = Hotkeys::default();
        assert_eq!(hk.label("palette", true), "⌘P");
        assert_eq!(hk.label("palette", false), "Ctrl+P");
        assert_eq!(hk.label("global-search", true), "⌘⇧F");
        assert_eq!(hk.label("global-search", false), "Ctrl+Shift+F");
        assert_eq!(hk.label("insert-template", true), "⌥E");
        assert_eq!(hk.label("insert-template", false), "Alt+E");
        assert_eq!(hk.label("history-back", false), "Ctrl+Alt+←");
        assert_eq!(hk.label("toggle-right", false), "");
        assert_eq!(
            parse_binding("mod+shift+f").unwrap().to_file_string(),
            "mod+shift+f"
        );
    }

    #[test]
    fn when_scoped_keybindings_may_share_a_key() {
        let mut hk = Hotkeys::default();
        hk.set_dynamic(vec![
            DynamicCommand {
                id: "plugin:a:one".into(),
                title: "A".into(),
                default: parse_binding("mod+shift+j"),
                when: Some("view == 'markdown'".into()),
            },
            DynamicCommand {
                id: "plugin:b:two".into(),
                title: "B".into(),
                default: parse_binding("mod+shift+j"),
                when: Some("view == 'canvas'".into()),
            },
            // Same key, same when: second suggestion dropped.
            DynamicCommand {
                id: "plugin:c:three".into(),
                title: "C".into(),
                default: parse_binding("mod+shift+j"),
                when: Some("view == 'markdown'".into()),
            },
            // Same key, no when: dropped (would shadow the others).
            DynamicCommand {
                id: "plugin:d:four".into(),
                title: "D".into(),
                default: parse_binding("mod+shift+j"),
                when: None,
            },
        ]);
        assert_eq!(
            hk.route_all("j", true, true, false),
            vec!["plugin:a:one".to_string(), "plugin:b:two".to_string()]
        );
        assert_eq!(hk.effective("plugin:c:three"), None);
        assert_eq!(hk.effective("plugin:d:four"), None);
        assert_eq!(hk.when_of("plugin:b:two"), Some("view == 'canvas'"));
    }
}

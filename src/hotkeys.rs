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
    COMMANDS.iter().find(|(cid, _, _)| *cid == id).map(|(_, t, _)| *t)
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
    Command(&'static str),
    /// A fixed editor key; binding is refused.
    Fixed(&'static str),
}

/// User overrides on top of the defaults. Only deviations are stored
/// (and persisted), so "reset" is just dropping the override.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Hotkeys {
    overrides: BTreeMap<String, Option<Binding>>,
}

impl Hotkeys {
    pub fn effective(&self, id: &str) -> Option<Binding> {
        match self.overrides.get(id) {
            Some(binding) => binding.clone(),
            None => default_binding(id),
        }
    }

    pub fn is_custom(&self, id: &str) -> bool {
        self.overrides.contains_key(id)
    }

    /// Set (or clear, with None) a command's binding. Setting it
    /// back to the default drops the override entirely.
    pub fn set(&mut self, id: &str, binding: Option<Binding>) {
        if binding == default_binding(id) {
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

    /// What currently owns `binding` (other than command `id` itself)?
    pub fn conflict(&self, id: &str, binding: &Binding) -> Option<Conflict> {
        for (fixed, label) in FIXED {
            if parse_binding(fixed).as_ref() == Some(binding) {
                return Some(Conflict::Fixed(label));
            }
        }
        for (cid, _, _) in COMMANDS {
            if *cid != id && self.effective(cid).as_ref() == Some(binding) {
                return Some(Conflict::Command(cid));
            }
        }
        None
    }

    /// Route a keystroke to a command id. Exact modifier match:
    /// Shift/Alt variants never fall through to the unshifted
    /// binding (mod+shift+p is not the palette).
    pub fn route(
        &self,
        key: &str,
        secondary: bool,
        shift: bool,
        alt: bool,
    ) -> Option<&'static str> {
        if !secondary && !alt {
            return None;
        }
        let pressed = Binding::new(key, secondary, shift, alt);
        COMMANDS
            .iter()
            .find(|(cid, _, _)| self.effective(cid).as_ref() == Some(&pressed))
            .map(|(cid, _, _)| *cid)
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
            if command_title(id).is_none() {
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
        assert_eq!(hk.route("p", true, false, false), Some("palette"));
        assert_eq!(hk.route("o", true, false, false), Some("quick-switcher"));
        assert_eq!(hk.route(",", true, false, false), Some("settings"));
        assert_eq!(hk.route("\\", true, false, false), Some("toggle-left"));
        assert_eq!(hk.route("n", true, false, false), Some("new-note"));
        assert_eq!(hk.route("t", true, false, false), Some("new-tab"));
        assert_eq!(hk.route("w", true, false, false), Some("close-tab"));
        assert_eq!(hk.route("tab", true, false, false), Some("cycle-tab"));
        assert_eq!(hk.route("tab", true, true, false), Some("cycle-tab-back"));
        assert_eq!(hk.route("g", true, false, false), Some("graph"));
        assert_eq!(hk.route("e", true, false, false), Some("toggle-edit"));
        assert_eq!(hk.route("f", true, false, false), Some("find"));
        assert_eq!(hk.route("h", true, false, false), Some("replace"));
        assert_eq!(hk.route("f", true, true, false), Some("global-search"));
        assert_eq!(hk.route("k", true, false, false), Some("insert-link"));
        assert_eq!(hk.route("a", true, true, false), Some("ai-sidebar"));
        assert_eq!(hk.route("\\", true, false, true), Some("split-right"));
        assert_eq!(hk.route("-", true, false, true), Some("split-down"));
        assert_eq!(hk.route("w", true, false, true), Some("close-split"));
        assert_eq!(hk.route("left", true, false, true), Some("history-back"));
        assert_eq!(hk.route("right", true, false, true), Some("history-forward"));
        assert_eq!(hk.route("e", false, false, true), Some("insert-template"));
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
        assert_eq!(hk.route("p", true, true, false), Some("palette"));
        assert!(hk.is_custom("palette"));
        hk.set("graph", None);
        assert_eq!(hk.route("g", true, false, false), None);
        // Back to default drops the override.
        hk.set("palette", parse_binding("mod+p"));
        assert!(!hk.is_custom("palette"));
        hk.reset("graph");
        assert_eq!(hk.route("g", true, false, false), Some("graph"));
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
            Some(Conflict::Command("palette"))
        );
        // Own current binding is not a conflict.
        assert_eq!(hk.conflict("palette", &parse_binding("mod+p").unwrap()), None);
        // Fixed editor keys are refused.
        assert_eq!(
            hk.conflict("graph", &parse_binding("mod+c").unwrap()),
            Some(Conflict::Fixed("复制"))
        );
        // Free combination.
        assert_eq!(hk.conflict("graph", &parse_binding("mod+shift+g").unwrap()), None);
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
        assert_eq!(parse_binding("mod+shift+f").unwrap().to_file_string(), "mod+shift+f");
    }
}

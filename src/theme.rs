//! Theme packs (P5): design-token JSON + snippets + Obsidian CSS
//! variable import.
//!
//! A theme pack is data, not CSS: `{id, name, base: "dark"|"light",
//! tokens: {bgPrimary: "#1e1e1e", …}, radius, density, fontFamily}`.
//! Tokens merge over the built-in dark/light base, so a pack only
//! declares what it changes. Snippets are small token-override files
//! layered on top. Precedence (highest wins):
//!
//!   snippet overrides  >  user accent override (settings picker)
//!   > theme pack tokens  >  built-in dark/light base
//!
//! Choosing a theme clears the accent override so the pack's own
//! accent shows; picking an accent afterwards overrides the pack.
//! UI font size stays a user setting and always wins over density.
//! Plugin Schema UI renders from the same resolved tokens
//! (`schema_theme()` in main), so plugins follow the theme for free.
//!
//! Obsidian `theme.css` import is a subset: only `--variable: value`
//! declarations for the mapped variables below are read (hex / rgb()
//! colors); selectors, layout rules and animations are ignored —
//! ObNote has no DOM/CSS engine and does not pretend otherwise.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::settings::ThemeKind;

/// Every color token the UI consumes. Names are the JSON/CSS-facing
/// contract; keep stable.
pub const TOKEN_NAMES: &[&str] = &[
    "bgPrimary",
    "bgPrimaryAlt",
    "bgSecondary",
    "headerBg",
    "bgHover",
    "bgActive",
    "border",
    "text",
    "textMuted",
    "textFaint",
    "accent",
    "accentDeep",
    "modalBg",
    "modalBorder",
    "codeBg",
    "codeFg",
    "inlineCodeBg",
    "inlineCodeFg",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ThemePack {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    /// Which built-in base the tokens merge over.
    pub base: ThemeKind,
    /// token name -> "#rrggbb" (partial; missing = base value).
    #[serde(default)]
    pub tokens: BTreeMap<String, String>,
    /// Corner radius scale in px (cards/modals); 0 = base default.
    #[serde(default)]
    pub radius: f32,
    /// Density multiplier for row padding (1.0 = default).
    #[serde(default)]
    pub density: f32,
    #[serde(default)]
    pub font_family: Option<String>,
}

impl Default for ThemePack {
    fn default() -> Self {
        ThemePack {
            id: String::new(),
            name: String::new(),
            author: String::new(),
            description: String::new(),
            base: ThemeKind::Dark,
            tokens: BTreeMap::new(),
            radius: 0.,
            density: 0.,
            font_family: None,
        }
    }
}

/// A snippet: named token overrides layered over the active theme.
/// Stored as `.obnote/snippets/<id>.json`; `radius`/`density` are
/// pseudo-tokens with numeric string values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Snippet {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub tokens: BTreeMap<String, String>,
}

impl Default for Snippet {
    fn default() -> Self {
        Snippet {
            id: String::new(),
            name: String::new(),
            tokens: BTreeMap::new(),
        }
    }
}

/// Fully resolved tokens the UI renders with (0xRRGGBB colors).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedTheme {
    pub bg_primary: u32,
    pub bg_primary_alt: u32,
    pub bg_secondary: u32,
    pub header_bg: u32,
    pub bg_hover: u32,
    pub bg_active: u32,
    pub border: u32,
    pub text: u32,
    pub text_muted: u32,
    pub text_faint: u32,
    pub accent: u32,
    pub accent_deep: u32,
    pub modal_bg: u32,
    pub modal_border: u32,
    pub code_bg: u32,
    pub code_fg: u32,
    pub inline_code_bg: u32,
    pub inline_code_fg: u32,
    pub scrim: f32,
    pub radius: f32,
    pub density: f32,
}

pub fn parse_color(raw: &str) -> Option<u32> {
    let s = raw.trim();
    if let Some(hex) = s.strip_prefix('#') {
        return match hex.len() {
            3 => {
                let v = u32::from_str_radix(hex, 16).ok()?;
                let (r, g, b) = ((v >> 8) & 0xf, (v >> 4) & 0xf, v & 0xf);
                Some((r * 17) << 16 | (g * 17) << 8 | b * 17)
            }
            6 => u32::from_str_radix(hex, 16).ok(),
            8 => u32::from_str_radix(&hex[..6], 16).ok(),
            _ => None,
        };
    }
    if let Some(inner) = s
        .strip_prefix("rgb(")
        .or_else(|| s.strip_prefix("rgba("))
        .and_then(|x| x.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner.split(',').collect();
        if parts.len() >= 3 {
            let mut rgb = 0u32;
            for part in &parts[..3] {
                let n: f32 = part.trim().trim_end_matches('%').parse().ok()?;
                let n = if part.contains('%') { n * 2.55 } else { n };
                rgb = (rgb << 8) | (n.round().clamp(0., 255.) as u32);
            }
            return Some(rgb);
        }
    }
    None
}

fn base_tokens(kind: ThemeKind) -> BTreeMap<&'static str, u32> {
    let pairs: &[(&str, u32)] = match kind {
        ThemeKind::Dark => &[
            ("bgPrimary", 0x1e1e1e),
            ("bgPrimaryAlt", 0x1a1a1a),
            ("bgSecondary", 0x262626),
            ("headerBg", 0x262626),
            ("bgHover", 0x2e2e2e),
            ("bgActive", 0x363636),
            ("border", 0x333333),
            ("text", 0xdadada),
            ("textMuted", 0x9a9a9a),
            ("textFaint", 0x6e6e6e),
            ("accent", 0xa882ff),
            ("accentDeep", 0x7c3aed),
            ("modalBg", 0x2a2a2a),
            ("modalBorder", 0x404040),
            ("codeBg", 0x161616),
            ("codeFg", 0xb8e0b0),
            ("inlineCodeBg", 0x2d2d2d),
            ("inlineCodeFg", 0xe8b4f0),
        ],
        ThemeKind::Light => &[
            ("bgPrimary", 0xffffff),
            ("bgPrimaryAlt", 0xf2f2f2),
            ("bgSecondary", 0xf6f6f6),
            ("headerBg", 0xf2f2f2),
            ("bgHover", 0xececec),
            ("bgActive", 0xe2e2e2),
            ("border", 0xdedede),
            ("text", 0x2e3338),
            ("textMuted", 0x6f6f6f),
            ("textFaint", 0xa3a3a3),
            ("accent", 0xa882ff),
            ("accentDeep", 0x7c3aed),
            ("modalBg", 0xffffff),
            ("modalBorder", 0xd8d8d8),
            ("codeBg", 0xf6f6f6),
            ("codeFg", 0x3a7d44),
            ("inlineCodeBg", 0xf0f0f0),
            ("inlineCodeFg", 0xb04a8a),
        ],
    };
    pairs.iter().copied().collect()
}

fn pack(id: &str, name: &str, base: ThemeKind, tokens: &[(&str, &str)], radius: f32) -> ThemePack {
    ThemePack {
        id: id.into(),
        name: name.into(),
        author: "ObNote".into(),
        description: String::new(),
        base,
        tokens: tokens
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        radius,
        density: 1.0,
        font_family: None,
    }
}

/// Built-in themes: the stock dark/light plus three designed packs.
pub fn builtin_themes() -> Vec<ThemePack> {
    vec![
        pack("dark", "ObNote 深色", ThemeKind::Dark, &[], 8.),
        pack("light", "ObNote 浅色", ThemeKind::Light, &[], 8.),
        // Warm paper: cream surfaces, ink-brown text, terracotta accent.
        pack(
            "warm-paper",
            "暖纸",
            ThemeKind::Light,
            &[
                ("bgPrimary", "#faf6ef"),
                ("bgPrimaryAlt", "#f3ecdf"),
                ("bgSecondary", "#f6f0e4"),
                ("headerBg", "#f3ecdf"),
                ("bgHover", "#efe5d3"),
                ("bgActive", "#e7dbc4"),
                ("border", "#e3d7c3"),
                ("text", "#3d3428"),
                ("textMuted", "#7a6f5d"),
                ("textFaint", "#a89a83"),
                ("accent", "#c0562f"),
                ("accentDeep", "#a8431f"),
                ("modalBg", "#fffdf8"),
                ("modalBorder", "#e3d7c3"),
                ("codeBg", "#f3ecdf"),
                ("codeFg", "#5d6b3a"),
                ("inlineCodeBg", "#f0e6d2"),
                ("inlineCodeFg", "#a8431f"),
            ],
            10.,
        ),
        // Ink green: deep green-black surfaces, jade accent.
        pack(
            "ink-green",
            "墨绿",
            ThemeKind::Dark,
            &[
                ("bgPrimary", "#14201b"),
                ("bgPrimaryAlt", "#101a16"),
                ("bgSecondary", "#1a2921"),
                ("headerBg", "#1a2921"),
                ("bgHover", "#22352a"),
                ("bgActive", "#2b4234"),
                ("border", "#2a3d31"),
                ("text", "#dce8dd"),
                ("textMuted", "#93a897"),
                ("textFaint", "#64766a"),
                ("accent", "#7fc8a9"),
                ("accentDeep", "#2e7d5b"),
                ("modalBg", "#1c2b22"),
                ("modalBorder", "#33473a"),
                ("codeBg", "#0f1813"),
                ("codeFg", "#a8d8b9"),
                ("inlineCodeBg", "#22352a"),
                ("inlineCodeFg", "#e8c88a"),
            ],
            8.,
        ),
        // Minimal blue: cool white/grey, restrained blue accent.
        pack(
            "minimal-blue",
            "极简蓝",
            ThemeKind::Light,
            &[
                ("bgPrimary", "#ffffff"),
                ("bgPrimaryAlt", "#f4f6f9"),
                ("bgSecondary", "#f7f9fc"),
                ("headerBg", "#f4f6f9"),
                ("bgHover", "#edf1f7"),
                ("bgActive", "#e0e8f2"),
                ("border", "#e2e8f0"),
                ("text", "#1f2937"),
                ("textMuted", "#64748b"),
                ("textFaint", "#9fb0c3"),
                ("accent", "#2563eb"),
                ("accentDeep", "#1d4ed8"),
                ("modalBg", "#ffffff"),
                ("modalBorder", "#dbe3ee"),
                ("codeBg", "#f4f6f9"),
                ("codeFg", "#166534"),
                ("inlineCodeBg", "#eef2f8"),
                ("inlineCodeFg", "#7c3aed"),
            ],
            6.,
        ),
    ]
}

pub fn builtin_snippets() -> Vec<Snippet> {
    vec![
        Snippet {
            id: "compact".into(),
            name: "紧凑密度".into(),
            tokens: [("density".to_string(), "0.8".to_string())]
                .into_iter()
                .collect(),
        },
        Snippet {
            id: "soft-corners".into(),
            name: "大圆角".into(),
            tokens: [("radius".to_string(), "14".to_string())]
                .into_iter()
                .collect(),
        },
        Snippet {
            id: "high-contrast".into(),
            name: "高对比文字".into(),
            tokens: [
                ("textMuted".to_string(), "#b8b8b8".to_string()),
                ("textFaint".to_string(), "#8a8a8a".to_string()),
            ]
            .into_iter()
            .collect(),
        },
    ]
}

/// Resolve a pack + accent override + snippets into concrete tokens.
/// Unknown token names and unparseable colors are ignored (a broken
/// theme must never break the UI).
pub fn resolve(
    pack: &ThemePack,
    accent_override: Option<u32>,
    snippets: &[Snippet],
) -> ResolvedTheme {
    let mut colors = base_tokens(pack.base);
    let mut radius = if pack.radius > 0. { pack.radius } else { 8. };
    let mut density = if pack.density > 0. { pack.density } else { 1.0 };
    let apply = |tokens: &BTreeMap<String, String>,
                 colors: &mut BTreeMap<&'static str, u32>,
                 radius: &mut f32,
                 density: &mut f32| {
        for (name, value) in tokens {
            match name.as_str() {
                "radius" => {
                    if let Ok(n) = value.parse::<f32>() {
                        *radius = n.clamp(0., 24.);
                    }
                }
                "density" => {
                    if let Ok(n) = value.parse::<f32>() {
                        *density = n.clamp(0.6, 1.6);
                    }
                }
                _ => {
                    if let Some(key) = TOKEN_NAMES.iter().find(|t| **t == name.as_str()) {
                        if let Some(color) = parse_color(value) {
                            colors.insert(key, color);
                        }
                    }
                }
            }
        }
    };
    apply(&pack.tokens, &mut colors, &mut radius, &mut density);
    if let Some(accent) = accent_override {
        colors.insert("accent", accent);
    }
    for snippet in snippets {
        apply(&snippet.tokens, &mut colors, &mut radius, &mut density);
    }
    let get = |name: &str| colors.get(name).copied().unwrap_or(0);
    ResolvedTheme {
        bg_primary: get("bgPrimary"),
        bg_primary_alt: get("bgPrimaryAlt"),
        bg_secondary: get("bgSecondary"),
        header_bg: get("headerBg"),
        bg_hover: get("bgHover"),
        bg_active: get("bgActive"),
        border: get("border"),
        text: get("text"),
        text_muted: get("textMuted"),
        text_faint: get("textFaint"),
        accent: get("accent"),
        accent_deep: get("accentDeep"),
        modal_bg: get("modalBg"),
        modal_border: get("modalBorder"),
        code_bg: get("codeBg"),
        code_fg: get("codeFg"),
        inline_code_bg: get("inlineCodeBg"),
        inline_code_fg: get("inlineCodeFg"),
        scrim: match pack.base {
            ThemeKind::Dark => 0.45,
            ThemeKind::Light => 0.25,
        },
        radius,
        density,
    }
}

impl ThemePack {
    pub fn validate(&self) -> Result<(), String> {
        if self.id.is_empty()
            || !self
                .id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "-_.".contains(c))
        {
            return Err(format!("主题 id 不合法：{:?}", self.id));
        }
        if self.name.trim().is_empty() {
            return Err("主题缺少 name".into());
        }
        for (name, value) in &self.tokens {
            if !TOKEN_NAMES.contains(&name.as_str()) {
                return Err(format!("未知 token：{name}"));
            }
            if parse_color(value).is_none() {
                return Err(format!("token {name} 颜色无法解析：{value}"));
            }
        }
        Ok(())
    }
}

/// Custom themes in `<vault>/.obnote/themes/*.json` (broken files are
/// skipped with the file left untouched).
pub fn load_custom_themes(vault_root: &Path) -> Vec<ThemePack> {
    let dir = vault_root.join(".obnote").join("themes");
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            if path.extension().map(|e| e == "json").unwrap_or(false) {
                if let Ok(text) = std::fs::read_to_string(&path) {
                    if let Ok(pack) = serde_json::from_str::<ThemePack>(&text) {
                        if pack.validate().is_ok() {
                            out.push(pack);
                        }
                    }
                }
            }
        }
    }
    out
}

pub fn load_custom_snippets(vault_root: &Path) -> Vec<Snippet> {
    let dir = vault_root.join(".obnote").join("snippets");
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            if path.extension().map(|e| e == "json").unwrap_or(false) {
                if let Ok(text) = std::fs::read_to_string(&path) {
                    if let Ok(snippet) = serde_json::from_str::<Snippet>(&text) {
                        if !snippet.id.is_empty() {
                            out.push(snippet);
                        }
                    }
                }
            }
        }
    }
    out
}

/// Obsidian CSS variable -> ObNote token. Only this subset is imported.
const CSS_VAR_MAP: &[(&str, &str)] = &[
    ("--background-primary", "bgPrimary"),
    ("--background-primary-alt", "bgPrimaryAlt"),
    ("--background-secondary", "bgSecondary"),
    ("--background-secondary-alt", "headerBg"),
    ("--background-modifier-hover", "bgHover"),
    ("--background-modifier-active-hover", "bgActive"),
    ("--background-modifier-border", "border"),
    ("--text-normal", "text"),
    ("--text-muted", "textMuted"),
    ("--text-faint", "textFaint"),
    ("--text-accent", "accent"),
    ("--interactive-accent", "accentDeep"),
    ("--background-modifier-form-field", "modalBg"),
    ("--code-background", "codeBg"),
    ("--code-normal", "codeFg"),
    ("--code-string", "inlineCodeFg"),
];

/// Import an Obsidian `theme.css`: scan `--var: value;` declarations,
/// map the supported subset, infer dark/light from bgPrimary
/// luminance. Returns (pack, mapped count, ignored count).
pub fn import_obsidian_css(
    css: &str,
    id: &str,
    name: &str,
) -> Result<(ThemePack, usize, usize), String> {
    let mut tokens = BTreeMap::new();
    let mut ignored = 0usize;
    for decl in css.split(';') {
        let Some((var, value)) = decl.split_once(':') else {
            continue;
        };
        // The variable may be preceded by a selector/brace on the same
        // chunk; take the last `--…` token before the colon.
        let Some(start) = var.rfind("--") else {
            continue;
        };
        let var = var[start..].trim();
        let value = value.trim().trim_end_matches('}').trim();
        match CSS_VAR_MAP.iter().find(|(v, _)| *v == var) {
            Some((_, token)) => {
                if parse_color(value).is_some() {
                    tokens.insert(token.to_string(), value.to_string());
                } else {
                    ignored += 1;
                }
            }
            None => ignored += 1,
        }
    }
    if tokens.is_empty() {
        return Err("未找到可映射的 CSS 变量（支持子集见 docs/plugin-sdk.md 主题节）".into());
    }
    let base = tokens
        .get("bgPrimary")
        .and_then(|v| parse_color(v))
        .map(|c| {
            let (r, g, b) = ((c >> 16) & 0xff, (c >> 8) & 0xff, c & 0xff);
            if (r * 299 + g * 587 + b * 114) / 1000 > 140 {
                ThemeKind::Light
            } else {
                ThemeKind::Dark
            }
        })
        .unwrap_or(ThemeKind::Dark);
    // Header/modal follow the surfaces when the theme didn't set them.
    if !tokens.contains_key("headerBg") {
        if let Some(bg) = tokens.get("bgSecondary").cloned() {
            tokens.insert("headerBg".into(), bg);
        }
    }
    if !tokens.contains_key("modalBg") {
        if let Some(bg) = tokens.get("bgPrimary").cloned() {
            tokens.insert("modalBg".into(), bg);
        }
    }
    if !tokens.contains_key("inlineCodeBg") {
        if let Some(bg) = tokens.get("bgPrimaryAlt").cloned() {
            tokens.insert("inlineCodeBg".into(), bg);
        }
    }
    let mapped = tokens.len();
    Ok((
        ThemePack {
            id: id.to_string(),
            name: name.to_string(),
            author: "Obsidian 主题导入".into(),
            description: "由 Obsidian theme.css 变量子集导入".into(),
            base,
            tokens,
            radius: 8.,
            density: 1.0,
            font_family: None,
        },
        mapped,
        ignored,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_themes_resolve_and_validate() {
        for pack in builtin_themes() {
            pack.validate().unwrap();
            let r = resolve(&pack, None, &[]);
            assert_ne!(r.bg_primary, 0);
            assert!(r.radius > 0.);
        }
        let warm = builtin_themes()
            .into_iter()
            .find(|p| p.id == "warm-paper")
            .unwrap();
        assert_eq!(resolve(&warm, None, &[]).bg_primary, 0xfaf6ef);
        assert_eq!(resolve(&warm, None, &[]).accent, 0xc0562f);
    }

    #[test]
    fn precedence_snippet_over_accent_over_pack() {
        let warm = builtin_themes()
            .into_iter()
            .find(|p| p.id == "warm-paper")
            .unwrap();
        // User accent override beats pack accent…
        assert_eq!(resolve(&warm, Some(0x112233), &[]).accent, 0x112233);
        // …but a snippet beats both, and radius/density pseudo-tokens apply.
        let snippet = Snippet {
            id: "s".into(),
            name: "s".into(),
            tokens: [
                ("accent".to_string(), "#445566".to_string()),
                ("radius".to_string(), "14".to_string()),
                ("density".to_string(), "0.8".to_string()),
                ("bogus".to_string(), "#000000".to_string()),
            ]
            .into_iter()
            .collect(),
        };
        let r = resolve(&warm, Some(0x112233), &[snippet]);
        assert_eq!(r.accent, 0x445566);
        assert_eq!(r.radius, 14.);
        assert!((r.density - 0.8).abs() < 0.001);
    }

    #[test]
    fn color_parsing_forms() {
        assert_eq!(parse_color("#abc"), Some(0xaabbcc));
        assert_eq!(parse_color("#A882FF"), Some(0xa882ff));
        assert_eq!(parse_color("rgb(37, 99, 235)"), Some(0x2563eb));
        assert_eq!(parse_color("rgba(0,0,0,0.5)"), Some(0));
        assert_eq!(parse_color("var(--x)"), None);
        assert_eq!(parse_color("red"), None);
    }

    #[test]
    fn css_import_maps_subset_and_infers_base() {
        let css = r#"
            .theme-dark {
              --background-primary: #20242a;
              --background-secondary: #262b33;
              --text-normal: #e6e6e6;
              --text-accent: rgb(122, 162, 247);
              --interactive-accent: #7aa2f7;
              --font-text: "Some Font";
              --radius-m: 8px;
            }
            .workspace { color: var(--text-normal); }
        "#;
        let (pack, mapped, ignored) = import_obsidian_css(css, "imported", "导入主题").unwrap();
        assert_eq!(pack.base, ThemeKind::Dark);
        assert!(mapped >= 5);
        assert!(ignored >= 2);
        let r = resolve(&pack, None, &[]);
        assert_eq!(r.bg_primary, 0x20242a);
        assert_eq!(r.accent, 0x7aa2f7);
        assert_eq!(r.header_bg, 0x262b33);
        pack.validate().unwrap();
        assert!(import_obsidian_css(".a{color:red}", "x", "x").is_err());
    }
}

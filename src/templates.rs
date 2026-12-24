//! Core Templates plugin (L3): notes in a configured folder act as
//! templates. Inserting one replaces `{{title}}` / `{{date}}` /
//! `{{time}}` (Obsidian syntax, optional inner spaces, optional
//! `{{date:YYYY-MM-DD}}` / `{{time:HH:mm}}` format) and drops the
//! result at the caret as one undo step. Listing + rendering are
//! pure/testable here; the picker UI and settings live in main.rs.

use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub struct TemplateInfo {
    /// Vault-relative path, e.g. "模板/周报.md".
    pub rel: String,
    /// Display name: path relative to the template folder, no .md.
    pub name: String,
}

/// All `.md` files under `<vault>/<folder>` (recursive, hidden
/// entries skipped), sorted by display name. Empty folder setting
/// or a missing folder yields an empty list, never an error.
pub fn list_templates(vault_root: &Path, folder: &str) -> Vec<TemplateInfo> {
    let folder = folder.trim().trim_matches('/');
    if folder.is_empty() {
        return Vec::new();
    }
    let base = vault_root.join(folder);
    let mut out = Vec::new();
    fn walk(dir: &Path, base: &Path, folder: &str, out: &mut Vec<TemplateInfo>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                walk(&path, base, folder, out);
            } else if name.to_lowercase().ends_with(".md") {
                if let Ok(rel) = path.strip_prefix(base) {
                    let rel = rel.to_string_lossy().replace('\\', "/");
                    out.push(TemplateInfo {
                        name: rel.trim_end_matches(".md").to_string(),
                        rel: format!("{folder}/{rel}"),
                    });
                }
            }
        }
    }
    walk(&base, &base, folder, &mut out);
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DateTimeParts {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

/// Format with Obsidian-style tokens: YYYY MM DD HH mm ss.
/// Other characters pass through literally.
pub fn format_parts(fmt: &str, p: &DateTimeParts) -> String {
    let mut out = String::with_capacity(fmt.len());
    let mut rest = fmt;
    while !rest.is_empty() {
        let (token, value): (&str, Option<String>) = if let Some(r) = rest.strip_prefix("YYYY") {
            rest = r;
            ("YYYY", Some(format!("{:04}", p.year)))
        } else if let Some(r) = rest.strip_prefix("MM") {
            rest = r;
            ("MM", Some(format!("{:02}", p.month)))
        } else if let Some(r) = rest.strip_prefix("DD") {
            rest = r;
            ("DD", Some(format!("{:02}", p.day)))
        } else if let Some(r) = rest.strip_prefix("HH") {
            rest = r;
            ("HH", Some(format!("{:02}", p.hour)))
        } else if let Some(r) = rest.strip_prefix("mm") {
            rest = r;
            ("mm", Some(format!("{:02}", p.minute)))
        } else if let Some(r) = rest.strip_prefix("ss") {
            rest = r;
            ("ss", Some(format!("{:02}", p.second)))
        } else {
            ("", None)
        };
        match value {
            Some(v) => {
                let _ = token;
                out.push_str(&v);
            }
            None => {
                let ch = rest.chars().next().unwrap();
                out.push(ch);
                rest = &rest[ch.len_utf8()..];
            }
        }
    }
    out
}

/// Replace template variables. Unknown `{{...}}` placeholders are
/// left untouched so a template can document its own syntax.
pub fn render(template: &str, title: &str, now: &DateTimeParts) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let inner = after[..end].trim();
        let (name, fmt) = match inner.split_once(':') {
            Some((n, f)) => (n.trim().to_lowercase(), Some(f.trim())),
            None => (inner.to_lowercase(), None),
        };
        match name.as_str() {
            "title" => out.push_str(title),
            "date" => out.push_str(&format_parts(fmt.unwrap_or("YYYY-MM-DD"), now)),
            "time" => out.push_str(&format_parts(fmt.unwrap_or("HH:mm"), now)),
            _ => {
                out.push_str("{{");
                out.push_str(&after[..end]);
                out.push_str("}}");
            }
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

/// Expand a plugin snippet body: template variables first
/// (`{{title}}`/`{{date}}`/`{{time}}`), then `$0` marks the final
/// caret (removed from the text; `$$` is a literal `$`). Returns
/// (text, caret byte offset within text); without `$0` the caret
/// lands at the end.
pub fn expand_snippet(body: &str, title: &str, now: &DateTimeParts) -> (String, usize) {
    let rendered = render(body, title, now);
    let mut out = String::with_capacity(rendered.len());
    let mut caret: Option<usize> = None;
    let mut rest = rendered.as_str();
    while let Some(pos) = rest.find('$') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 1..];
        if let Some(stripped) = after.strip_prefix('$') {
            out.push('$');
            rest = stripped;
        } else if let Some(stripped) = after.strip_prefix('0') {
            if caret.is_none() {
                caret = Some(out.len());
            }
            rest = stripped;
        } else {
            out.push('$');
            rest = after;
        }
    }
    out.push_str(rest);
    let caret = caret.unwrap_or(out.len());
    (out, caret)
}

/// Characters a snippet trigger may contain (and that the editor
/// scans back over to find the typed trigger prefix).
pub fn is_trigger_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '/' | ':' | ';' | '.')
}

/// The trigger prefix typed immediately before `caret`, if any:
/// a run of trigger chars bounded by whitespace/start of text.
/// Returns (start byte offset, typed text). CJK text before the
/// caret is a boundary, so `/date` after Chinese still triggers.
pub fn trigger_prefix(text: &str, caret: usize) -> Option<(usize, String)> {
    let caret = caret.min(text.len());
    if !text.is_char_boundary(caret) {
        return None;
    }
    let mut start = caret;
    for (i, c) in text[..caret].char_indices().rev() {
        if is_trigger_char(c) {
            start = i;
        } else {
            break;
        }
    }
    if start == caret {
        return None;
    }
    Some((start, text[start..caret].to_string()))
}

/// Current local date/time. Pure std has no timezone database, so
/// ask the OS `date` (macOS/Linux) and fall back to UTC civil time
/// when it is unavailable (Windows) — a template insert is a rare,
/// user-initiated action, the spawn cost is irrelevant.
pub fn now_parts() -> DateTimeParts {
    if let Ok(output) = std::process::Command::new("date")
        .arg("+%Y %m %d %H %M %S")
        .output()
    {
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            let fields: Vec<i64> = text
                .split_whitespace()
                .filter_map(|f| f.parse().ok())
                .collect();
            if fields.len() == 6 {
                return DateTimeParts {
                    year: fields[0],
                    month: fields[1] as u32,
                    day: fields[2] as u32,
                    hour: fields[3] as u32,
                    minute: fields[4] as u32,
                    second: fields[5] as u32,
                };
            }
        }
    }
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    utc_parts(secs)
}

/// UTC civil-from-days (Howard Hinnant's algorithm) for a Unix
/// timestamp; also the testable core of the fallback path.
pub fn utc_parts(unix_secs: i64) -> DateTimeParts {
    let days = unix_secs.div_euclid(86400);
    let day_secs = unix_secs.rem_euclid(86400);
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    DateTimeParts {
        year: if m <= 2 { y + 1 } else { y },
        month: m as u32,
        day: d as u32,
        hour: (day_secs / 3600) as u32,
        minute: ((day_secs % 3600) / 60) as u32,
        second: (day_secs % 60) as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts() -> DateTimeParts {
        DateTimeParts {
            year: 2026,
            month: 12,
            day: 23,
            hour: 9,
            minute: 5,
            second: 7,
        }
    }

    #[test]
    fn renders_title_date_time_and_formats() {
        let now = parts();
        assert_eq!(
            render("# {{title}}\n创建于 {{date}} {{time}}", "周报", &now),
            "# 周报\n创建于 2026-12-23 09:05"
        );
        assert_eq!(render("{{ title }}", "x", &now), "x");
        assert_eq!(
            render("{{date:YYYY年MM月DD日}}", "x", &now),
            "2026年12月23日"
        );
        assert_eq!(render("{{time:HH:mm:ss}}", "x", &now), "09:05:07");
        assert_eq!(render("{{DATE}}", "x", &now), "2026-12-23");
        // Unknown placeholders and unclosed braces survive verbatim.
        assert_eq!(
            render("{{author}} {{title}", "x", &now),
            "{{author}} {{title}"
        );
        assert_eq!(render("无变量", "x", &now), "无变量");
        assert_eq!(render("{{title}}{{title}}", "ab", &now), "abab");
    }

    #[test]
    fn utc_parts_known_timestamps() {
        assert_eq!(
            utc_parts(0),
            DateTimeParts {
                year: 1970,
                month: 1,
                day: 1,
                hour: 0,
                minute: 0,
                second: 0
            }
        );
        // 2026-12-23T09:05:07Z
        assert_eq!(utc_parts(1798016707), parts());
    }

    #[test]
    fn lists_templates_recursively_sorted() {
        let dir = std::env::temp_dir().join(format!("obnote-templates-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("模板/工作")).unwrap();
        std::fs::write(dir.join("模板/日记.md"), "{{date}}").unwrap();
        std::fs::write(dir.join("模板/工作/周报.md"), "# {{title}}").unwrap();
        std::fs::write(dir.join("模板/说明.txt"), "no").unwrap();
        std::fs::write(dir.join("模板/.hidden.md"), "no").unwrap();
        let list = list_templates(&dir, "模板");
        assert_eq!(
            list,
            vec![
                TemplateInfo {
                    rel: "模板/工作/周报.md".into(),
                    name: "工作/周报".into()
                },
                TemplateInfo {
                    rel: "模板/日记.md".into(),
                    name: "日记".into()
                },
            ]
        );
        assert!(list_templates(&dir, "").is_empty());
        assert!(list_templates(&dir, "不存在").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn snippet_expansion_caret_and_escape() {
        let now = DateTimeParts {
            year: 2026,
            month: 12,
            day: 24,
            hour: 9,
            minute: 5,
            second: 3,
        };
        let (text, caret) = expand_snippet("> [!note] {{title}}\n> $0", "周报", &now);
        assert_eq!(text, "> [!note] 周报\n> ");
        assert_eq!(caret, text.len());
        let (text, caret) = expand_snippet("a $0 b $$ c $x", "t", &now);
        assert_eq!(text, "a  b $ c $x");
        assert_eq!(caret, 2);
        let (text, caret) = expand_snippet("{{date}}", "t", &now);
        assert_eq!(text, "2026-12-24");
        assert_eq!(caret, text.len());
        // Only the first $0 counts.
        let (text, caret) = expand_snippet("$0-$0", "t", &now);
        assert_eq!(text, "-");
        assert_eq!(caret, 0);
    }

    #[test]
    fn trigger_prefix_scans_back_to_boundary() {
        assert_eq!(trigger_prefix("hello /da", 9), Some((6, "/da".to_string())));
        assert_eq!(
            trigger_prefix("中文/date", 11),
            Some((6, "/date".to_string()))
        );
        assert_eq!(trigger_prefix("hello ", 6), None);
        assert_eq!(trigger_prefix("", 0), None);
        assert_eq!(trigger_prefix(";todo", 5), Some((0, ";todo".to_string())));
    }
}

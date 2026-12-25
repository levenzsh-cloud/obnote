//! P6 release plumbing: version, crash log, diagnostics, update
//! check, recent-vault store, first-run vault creation.
//!
//! Everything user-facing here is deliberately boring and local:
//! - crash log appends to `<user-config>/obnote/crash.log`;
//! - diagnostics are assembled on demand and redacted before the
//!   user copies them anywhere;
//! - update check only *queries* the GitHub releases API and tells
//!   the user; it never downloads or installs anything.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::plugin_host::user_config_dir;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPO: &str = "levenzsh-cloud/obnote";

// ---------------------------------------------------------------------
// Crash log + diagnostics
// ---------------------------------------------------------------------

pub fn crash_log_path() -> PathBuf {
    user_config_dir().join("crash.log")
}

/// Install a panic hook that appends to the crash log (and still
/// prints to stderr via the default hook). Best-effort: a failed
/// write must never mask the original panic.
pub fn install_crash_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // The hook itself must never panic (a hook panic aborts
        // with "failed to initiate panic" and hides the cause).
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            write_crash_log(info);
        }));
        default_hook(info);
    }));
}

fn write_crash_log(info: &std::panic::PanicHookInfo<'_>) {
    let location = info
        .location()
        .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
        .unwrap_or_else(|| "unknown".into());
    let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
        s.to_string()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".into()
    };
    append_crash_log(&format!(
        "[{}] obnote {VERSION} panic at {location}: {payload}",
        unix_now()
    ));
}

fn append_crash_log(line: &str) {
    let path = crash_log_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(f, "{}", redact(line));
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Redact anything that looks like a credential before it reaches a
/// log file or the clipboard: `sk-…` keys, bearer tokens, and
/// `key=value` / `"key": "value"` pairs for sensitive field names.
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev_was_sensitive_key = false;
    for token in text.split_inclusive(|c: char| c.is_whitespace()) {
        let trimmed = token.trim();
        let lower = trimmed.to_ascii_lowercase();
        let sensitive = prev_was_sensitive_key
            || trimmed.starts_with("sk-")
            || lower.starts_with("bearer")
            || [
                "api_key", "apikey", "api-key", "token", "secret", "password",
            ]
            .iter()
            .any(|k| lower.contains(k) && (lower.contains('=') || lower.contains(':')));
        // `token: value` / `Bearer value`: the value is the next token.
        prev_was_sensitive_key = lower == "bearer"
            || [
                "api_key:",
                "apikey:",
                "api-key:",
                "token:",
                "secret:",
                "password:",
            ]
            .iter()
            .any(|k| lower.ends_with(k));
        if sensitive && (trimmed.len() > 8 || !lower.contains('=') && !lower.contains(':')) {
            // Keep the field name, drop the value.
            let cut = token
                .find(|c| c == '=' || c == ':')
                .map(|i| i + 1)
                .unwrap_or(0);
            out.push_str(&token[..cut]);
            out.push_str(" [redacted]");
            if token.ends_with(|c: char| c.is_whitespace()) {
                out.push(' ');
            }
        } else {
            out.push_str(token);
        }
    }
    out
}

/// Last `max_lines` lines of the crash log, redacted. Empty string
/// when there is no log yet.
pub fn crash_log_tail(max_lines: usize) -> String {
    let Ok(text) = std::fs::read_to_string(crash_log_path()) else {
        return String::new();
    };
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    redact(&lines[start..].join("\n"))
}

/// Human-readable diagnostics block for bug reports. Contains no
/// vault contents and no credentials.
pub fn diagnostics(vault_root: &Path, note_count: usize) -> String {
    let tail = crash_log_tail(20);
    format!(
        "ObNote {VERSION}\n\
         OS: {} ({})\n\
         Arch: {}\n\
         Vault: {} ({} notes)\n\
         Config dir: {}\n\
         Secret storage: {}\n\
         Crash log: {}\n{}",
        std::env::consts::OS,
        os_version_hint(),
        std::env::consts::ARCH,
        vault_root.display(),
        note_count,
        user_config_dir().display(),
        crate::secrets::storage_label(),
        crash_log_path().display(),
        if tail.is_empty() {
            "--- crash log tail: (empty) ---".to_string()
        } else {
            format!("--- crash log tail ---\n{tail}")
        }
    )
}

fn os_version_hint() -> String {
    // Cheap, dependency-free hints only; exact OS build numbers are
    // not worth a platform crate.
    #[cfg(target_os = "linux")]
    {
        if let Ok(text) = std::fs::read_to_string("/etc/os-release") {
            for line in text.lines() {
                if let Some(v) = line.strip_prefix("PRETTY_NAME=") {
                    return v.trim_matches('"').to_string();
                }
            }
        }
        "linux".into()
    }
    #[cfg(not(target_os = "linux"))]
    {
        std::env::consts::OS.to_string()
    }
}

// ---------------------------------------------------------------------
// Update check (query only, never auto-install)
// ---------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct ReleaseInfo {
    pub tag: String,
    pub name: String,
    pub html_url: String,
    pub published_at: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UpdateStatus {
    UpToDate { latest: String },
    Available(ReleaseInfo),
}

/// Parse a GitHub `GET /repos/{owner}/{repo}/releases/latest`
/// response body and compare against the running version.
pub fn parse_latest_release(body: &str, current: &str) -> Result<UpdateStatus, String> {
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("解析更新响应失败：{e}"))?;
    let tag = v
        .get("tag_name")
        .and_then(|t| t.as_str())
        .ok_or("更新响应缺少 tag_name")?
        .to_string();
    if version_newer(&tag, current) {
        Ok(UpdateStatus::Available(ReleaseInfo {
            name: v
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or(&tag)
                .to_string(),
            html_url: v
                .get("html_url")
                .and_then(|u| u.as_str())
                .unwrap_or("")
                .to_string(),
            published_at: v
                .get("published_at")
                .and_then(|p| p.as_str())
                .unwrap_or("")
                .to_string(),
            tag,
        }))
    } else {
        Ok(UpdateStatus::UpToDate { latest: tag })
    }
}

/// Semver-ish compare: strips a leading `v`, compares numeric
/// dot segments, ignores pre-release suffixes for ordering of the
/// numeric part (a pre-release of a newer version still counts).
pub fn version_newer(candidate: &str, current: &str) -> bool {
    fn parts(s: &str) -> Vec<u64> {
        s.trim()
            .trim_start_matches('v')
            .split(['-', '+'])
            .next()
            .unwrap_or("")
            .split('.')
            .map(|p| p.parse::<u64>().unwrap_or(0))
            .collect()
    }
    let (a, b) = (parts(candidate), parts(current));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x > y;
        }
    }
    false
}

/// Blocking query; call from a worker thread. Returns a user-facing
/// Chinese status line. Never downloads anything.
pub fn check_for_update() -> Result<UpdateStatus, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let mut response = ureq::get(&url)
        .header("User-Agent", &format!("obnote/{VERSION}"))
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("检查更新失败（网络）：{e}"))?;
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("读取更新响应失败：{e}"))?;
    parse_latest_release(&body, VERSION)
}

// ---------------------------------------------------------------------
// Recent vaults + first-run creation
// ---------------------------------------------------------------------

#[derive(Debug, Default, Serialize, Deserialize)]
struct RecentFile {
    #[serde(default)]
    vaults: Vec<String>,
}

fn recent_path() -> PathBuf {
    user_config_dir().join("recent-vaults.json")
}

/// Existing recent vault directories, most recent first.
pub fn recent_vaults() -> Vec<PathBuf> {
    let file: RecentFile = std::fs::read_to_string(recent_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    file.vaults
        .into_iter()
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .collect()
}

fn write_recent(vaults: Vec<String>) {
    let dir = user_config_dir();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(text) = serde_json::to_string_pretty(&RecentFile { vaults }) {
        let _ = std::fs::write(recent_path(), text);
    }
}

pub fn remember_vault(path: &Path) {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut vaults: Vec<String> = recent_vaults()
        .into_iter()
        .map(|p| p.to_string_lossy().into_owned())
        .filter(|p| p != &canonical.to_string_lossy())
        .collect();
    vaults.insert(0, canonical.to_string_lossy().into_owned());
    vaults.truncate(8);
    write_recent(vaults);
}

/// Drop `path` from the recent list (vault switcher "remove").
/// Only the list entry goes; the folder and its notes are untouched.
pub fn forget_vault(path: &Path) {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let vaults: Vec<String> = recent_vaults()
        .into_iter()
        .map(|p| p.to_string_lossy().into_owned())
        .filter(|p| p != &canonical.to_string_lossy() && p != &path.to_string_lossy())
        .collect();
    write_recent(vaults);
}

/// The bundled sample vault, when running from a source checkout or
/// a package that ships it next to the executable.
pub fn sample_vault_path() -> Option<PathBuf> {
    let candidates = [
        PathBuf::from("sample-vault"),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("sample-vault"),
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|d| d.join("sample-vault")))
            .unwrap_or_default(),
        // macOS .app bundle: Contents/Resources/sample-vault
        std::env::current_exe()
            .ok()
            .and_then(|exe| {
                exe.parent()
                    .and_then(|d| d.parent())
                    .map(|d| d.join("Resources/sample-vault"))
            })
            .unwrap_or_default(),
    ];
    candidates.into_iter().find(|p| p.is_dir())
}

const WELCOME_NOTE: &str = "---\ntags: [入门]\ncreated: {DATE}\n---\n\n# 欢迎使用 ObNote\n\n这是你的新 Vault——一个普通文件夹，笔记是纯 Markdown 文件，数据完全属于你自己。\n\n## 快速开始\n\n- 按 `Ctrl/Cmd+P` 打开命令面板，`Ctrl/Cmd+O` 快速切换笔记\n- 用 `[[双链]]` 把笔记连成网络，右侧面板显示反向链接\n- 在正文里写 `#标签` 即可归类\n- 右侧 AI 侧边栏可以带引用地问整个 Vault（设置 → AI 配置模型）\n\n相关：[[示例项目]]\n";

const SAMPLE_PROJECT: &str = "---\ntags: [项目]\nstatus: 进行中\npriority: 1\ndue: {DATE}\ndone: false\n---\n\n# 示例项目\n\n带 Properties 的笔记可以在数据库视图里以表格/看板呈现：\n命令面板运行「新建数据库」，或打开示例 Vault 里的项目数据库。\n\n- [ ] 第一个任务\n- [ ] 第二个任务\n\n回到 [[欢迎使用 ObNote]]。\n";

fn today_string() -> String {
    // Civil date from unix days (Howard Hinnant's algorithm); UTC is
    // fine for a seed note's `created` field.
    let days = (unix_now() / 86_400) as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let doe = days.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// Create a new vault at `path` with seed notes. Refuses to seed
/// into a non-empty directory (never overwrite user files); an
/// existing empty directory is fine.
pub fn create_vault(path: &Path) -> Result<PathBuf, String> {
    if path.exists() {
        let mut entries = std::fs::read_dir(path).map_err(|e| format!("读取目录失败：{e}"))?;
        if entries.next().is_some() {
            return Err(format!(
                "目录已存在且非空：{}（新建 Vault 需要空目录，或改用「打开已有文件夹」）",
                path.display()
            ));
        }
    } else {
        std::fs::create_dir_all(path).map_err(|e| format!("创建目录失败：{e}"))?;
    }
    let date = today_string();
    let notes: [(&str, &str); 2] = [
        ("欢迎使用 ObNote.md", WELCOME_NOTE),
        ("项目/示例项目.md", SAMPLE_PROJECT),
    ];
    for (rel, template) in notes {
        let target = path.join(rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
        }
        std::fs::write(&target, template.replace("{DATE}", &date))
            .map_err(|e| format!("写入示例笔记失败：{e}"))?;
    }
    let _ = std::fs::create_dir_all(path.join(".obnote"));
    Ok(std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()))
}

/// Default location offered in the welcome screen.
pub fn default_new_vault_path() -> PathBuf {
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("Documents/ObNote Vault")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_compare() {
        assert!(version_newer("v0.2.0", "0.1.0"));
        assert!(version_newer("0.1.1", "0.1.0"));
        assert!(version_newer("1.0.0", "0.9.9"));
        assert!(!version_newer("v0.1.0", "0.1.0"));
        assert!(!version_newer("v0.0.9", "0.1.0"));
        assert!(version_newer("v0.2.0-beta.1", "0.1.0"));
    }

    #[test]
    fn parse_release_response() {
        let body = r#"{"tag_name":"v0.2.0","name":"ObNote 0.2","html_url":"https://example.invalid/r","published_at":"2026-12-24T00:00:00Z"}"#;
        match parse_latest_release(body, "0.1.0").unwrap() {
            UpdateStatus::Available(info) => {
                assert_eq!(info.tag, "v0.2.0");
                assert_eq!(info.html_url, "https://example.invalid/r");
            }
            other => panic!("expected Available, got {other:?}"),
        }
        let body = r#"{"tag_name":"v0.1.0"}"#;
        assert_eq!(
            parse_latest_release(body, "0.1.0").unwrap(),
            UpdateStatus::UpToDate {
                latest: "v0.1.0".into()
            }
        );
        assert!(parse_latest_release("not json", "0.1.0").is_err());
        assert!(parse_latest_release("{}", "0.1.0").is_err());
    }

    #[test]
    fn redact_hides_credentials() {
        let out = redact("api_key=sk-abcdef123456 token: xyz987654321 normal text");
        assert!(!out.contains("sk-abcdef"));
        assert!(!out.contains("xyz987654321"));
        assert!(out.contains("normal text"));
        assert!(out.contains("[redacted]"));
    }

    #[test]
    fn create_vault_seeds_and_refuses_nonempty() {
        let base = std::env::temp_dir().join(format!("obnote-p6-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let vault = base.join("vault");
        let created = create_vault(&vault).unwrap();
        assert!(created.join("欢迎使用 ObNote.md").is_file());
        assert!(created.join("项目/示例项目.md").is_file());
        let welcome = std::fs::read_to_string(created.join("欢迎使用 ObNote.md")).unwrap();
        assert!(!welcome.contains("{DATE}"));
        // Second run into the same (now non-empty) dir must refuse.
        assert!(create_vault(&vault).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn today_string_shape() {
        let s = today_string();
        assert_eq!(s.len(), 10);
        assert_eq!(&s[4..5], "-");
        assert_eq!(&s[7..8], "-");
    }
}

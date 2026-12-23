//! Safe, confined writes inside a vault.
//!
//! Every vault write in ObNote goes through this module:
//! - paths are vault-relative and lexically confined (`..`, absolute paths
//!   and NUL are rejected before touching the disk);
//! - no existing path component may be a symlink, so a crafted vault
//!   cannot redirect a write outside itself;
//! - writes are atomic (temp file in the same directory + rename), so a
//!   crash mid-save never leaves a torn note.
//!
//! The vault root itself may be a symlink (the user chose it); components
//! below it may not.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Normalize a vault-relative path (`/` separators) or reject it.
pub fn normalize_rel(rel: &str) -> Result<String, String> {
    if rel.contains('\0') {
        return Err("路径包含 NUL".into());
    }
    let mut parts: Vec<&str> = Vec::new();
    let normalized = rel.replace('\\', "/");
    for part in normalized.split('/') {
        match part {
            "" | "." => {}
            ".." => return Err(format!("路径越出 Vault：{rel}")),
            p => parts.push(p),
        }
    }
    if parts.is_empty() {
        return Err("路径为空".into());
    }
    Ok(parts.join("/"))
}

/// Absolute path for `rel` under `root`, after confinement checks.
/// Existing components below the root must not be symlinks.
pub fn confined_path(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let rel = normalize_rel(rel)?;
    let mut path = root.to_path_buf();
    for part in rel.split('/') {
        path.push(part);
        if let Ok(meta) = std::fs::symlink_metadata(&path) {
            if meta.file_type().is_symlink() {
                return Err(format!("拒绝跟随符号链接写入：{rel}"));
            }
        }
    }
    Ok(path)
}

/// Create parent directories of `rel` (each new component is a real
/// directory; existing symlink components are rejected).
fn ensure_parent(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let path = confined_path(root, rel)?;
    if let Some(parent) = path.parent() {
        // Check each ancestor below root before creating anything.
        let mut cur = root.to_path_buf();
        if let Ok(rest) = parent.strip_prefix(root) {
            for comp in rest.components() {
                if let Component::Normal(name) = comp {
                    cur.push(name);
                    if let Ok(meta) = std::fs::symlink_metadata(&cur) {
                        if meta.file_type().is_symlink() {
                            return Err(format!("拒绝跟随符号链接写入：{rel}"));
                        }
                        if !meta.is_dir() {
                            return Err(format!("路径组件不是文件夹：{rel}"));
                        }
                    } else {
                        std::fs::create_dir(&cur)
                            .map_err(|e| format!("创建文件夹失败 {rel}：{e}"))?;
                    }
                }
            }
        }
    }
    Ok(path)
}

/// Atomically write `bytes` to vault-relative `rel`.
pub fn atomic_write(root: &Path, rel: &str, bytes: &[u8]) -> Result<(), String> {
    let path = ensure_parent(root, rel)?;
    let parent = path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| root.to_path_buf());
    let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut tmp_name = OsString::from(".obnote-tmp-");
    tmp_name.push(format!("{}-{n}", std::process::id()));
    let tmp = parent.join(tmp_name);
    let write_tmp = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()
    })();
    if let Err(e) = write_tmp {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("写入失败 {rel}：{e}"));
    }
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("写入失败 {rel}：{e}")
    })
}

/// Create a vault-relative directory (parents included), confined.
pub fn create_dir(root: &Path, rel: &str) -> Result<(), String> {
    let path = ensure_parent(root, &format!("{}/.keep", normalize_rel(rel)?))?;
    let dir = path.parent().unwrap().to_path_buf();
    if dir.exists() {
        return Ok(());
    }
    std::fs::create_dir(&dir).map_err(|e| format!("创建文件夹失败 {rel}：{e}"))
}

/// Rename/move a vault-relative file, confined on both ends.
/// Fails if the destination already exists.
pub fn rename(root: &Path, from_rel: &str, to_rel: &str) -> Result<(), String> {
    let from = confined_path(root, from_rel)?;
    let to = ensure_parent(root, to_rel)?;
    if to.exists() {
        return Err(format!("目标已存在：{to_rel}"));
    }
    std::fs::rename(&from, &to).map_err(|e| format!("重命名失败 {from_rel} → {to_rel}：{e}"))
}

/// Content hash used to recognize our own writes when the watcher echoes
/// them back. Not cryptographic; collisions only cost a redundant refresh.
pub fn content_hash(bytes: &[u8]) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::Hasher;
    let mut h = DefaultHasher::new();
    h.write(bytes);
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_vault(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "obnote-vaultfs-{tag}-{}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn atomic_write_and_confinement() {
        let root = temp_vault("atomic");
        atomic_write(&root, "a/b/笔记.md", "你好".as_bytes()).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("a/b/笔记.md")).unwrap(),
            "你好"
        );
        // Overwrite replaces atomically, no temp files left behind.
        atomic_write(&root, "a/b/笔记.md", "新内容".as_bytes()).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("a/b/笔记.md")).unwrap(),
            "新内容"
        );
        let leftovers: Vec<_> = std::fs::read_dir(root.join("a/b"))
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with(".obnote-tmp"))
            .collect();
        assert!(leftovers.is_empty());

        assert!(atomic_write(&root, "../escape.md", b"x").is_err());
        assert!(atomic_write(&root, "a/../../escape.md", b"x").is_err());
        assert!(normalize_rel("/etc/passwd").is_ok()); // leading / is stripped, stays inside
        assert_eq!(normalize_rel("/etc/passwd").unwrap(), "etc/passwd");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlink_escape() {
        let root = temp_vault("symlink");
        let outside = temp_vault("outside");
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        assert!(atomic_write(&root, "link/evil.md", b"x").is_err());
        assert!(!outside.join("evil.md").exists());
        // A symlinked note file itself is also refused.
        std::fs::write(outside.join("target.md"), "原").unwrap();
        std::os::unix::fs::symlink(outside.join("target.md"), root.join("note.md")).unwrap();
        assert!(atomic_write(&root, "note.md", b"x").is_err());
        assert_eq!(
            std::fs::read_to_string(outside.join("target.md")).unwrap(),
            "原"
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }
}

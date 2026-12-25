//! Vault file watching with debounce and a polling fallback.
//!
//! Primary path: `notify` (inotify / FSEvents / ReadDirectoryChangesW).
//! If the platform watcher cannot start, a 1-second polling thread diffs
//! (mtime, size) snapshots instead — same event shape either way.
//!
//! Raw events are coalesced over a 200ms window into batches of changed
//! absolute paths; the UI thread reconciles each batch against the
//! resident index (see `VaultIndex::reconcile_paths`), which also
//! suppresses echoes of our own saves by content hash.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, SystemTime};

pub const DEBOUNCE: Duration = Duration::from_millis(200);
pub const POLL_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WatchMode {
    Notify,
    Polling,
}

pub struct WatcherHandle {
    pub mode: WatchMode,
    /// Debounced batches of changed absolute paths.
    pub batches: Receiver<Vec<PathBuf>>,
    // Kept alive for the lifetime of the handle.
    _watcher: Option<notify::RecommendedWatcher>,
    _stop: Sender<()>,
}

/// Start watching `root` recursively. Never fails hard: if `notify`
/// cannot start, falls back to polling.
pub fn start(root: &Path) -> WatcherHandle {
    let (batch_tx, batch_rx) = channel::<Vec<PathBuf>>();
    let (stop_tx, stop_rx) = channel::<()>();
    let (raw_tx, raw_rx) = channel::<Vec<PathBuf>>();

    let notify_watcher = start_notify(root, raw_tx.clone());
    let mode = if notify_watcher.is_some() {
        WatchMode::Notify
    } else {
        WatchMode::Polling
    };

    if mode == WatchMode::Polling {
        let root = root.to_path_buf();
        std::thread::Builder::new()
            .name("obnote-watch-poll".into())
            .spawn(move || poll_loop(&root, raw_tx))
            .ok();
    }

    // Debounce aggregator: collect paths until 200ms of quiet.
    std::thread::Builder::new()
        .name("obnote-watch-debounce".into())
        .spawn(move || debounce_loop(raw_rx, batch_tx, stop_rx))
        .ok();

    WatcherHandle {
        mode,
        batches: batch_rx,
        _watcher: notify_watcher,
        _stop: stop_tx,
    }
}

fn start_notify(root: &Path, raw_tx: Sender<Vec<PathBuf>>) -> Option<notify::RecommendedWatcher> {
    use notify::{EventKind, RecursiveMode, Watcher};
    let root_owned = root.to_path_buf();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if res.is_err() {
            // Platform watcher error (e.g. Windows buffer overflow):
            // events were lost. Send the root as a full-rescan signal
            // instead of silently dropping the change.
            let _ = raw_tx.send(vec![root_owned.clone()]);
            return;
        }
        if let Ok(event) = res {
            // Access events (reads) are noise; everything else may
            // change the index.
            if matches!(event.kind, EventKind::Access(_)) {
                return;
            }
            if !event.paths.is_empty() {
                let _ = raw_tx.send(event.paths);
            }
        }
    })
    .ok()?;
    watcher.watch(root, RecursiveMode::Recursive).ok()?;
    Some(watcher)
}

fn debounce_loop(
    raw_rx: Receiver<Vec<PathBuf>>,
    batch_tx: Sender<Vec<PathBuf>>,
    stop_rx: Receiver<()>,
) {
    loop {
        // Block for the first event of a batch.
        let first = match raw_rx.recv_timeout(Duration::from_millis(500)) {
            Ok(paths) => paths,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if stop_rx.try_recv().is_ok() {
                    return;
                }
                continue;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        };
        let mut batch: Vec<PathBuf> = first;
        // Coalesce until 200ms of quiet.
        while let Ok(paths) = raw_rx.recv_timeout(DEBOUNCE) {
            batch.extend(paths);
        }
        batch.sort();
        batch.dedup();
        if batch_tx.send(batch).is_err() {
            return;
        }
    }
}

/// (mtime, size) per vault-relative path, notes and folders.
pub type Snapshot = BTreeMap<String, (Option<SystemTime>, u64, bool)>; // is_dir

pub fn take_snapshot(root: &Path) -> Snapshot {
    let mut snap = Snapshot::new();
    snapshot_dir(root, root, &mut snap);
    snap
}

fn snapshot_dir(root: &Path, dir: &Path, snap: &mut Snapshot) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.filter_map(|e| e.ok()) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            snap.insert(rel, (None, 0, true));
            snapshot_dir(root, &path, snap);
        } else if name.ends_with(".md") || name.ends_with(".xml") {
            let meta = entry.metadata().ok();
            snap.insert(
                rel,
                (
                    meta.as_ref().and_then(|m| m.modified().ok()),
                    meta.map(|m| m.len()).unwrap_or(0),
                    false,
                ),
            );
        }
    }
}

/// Changed absolute paths between two snapshots (created/modified/deleted).
pub fn diff_snapshots(root: &Path, old: &Snapshot, new: &Snapshot) -> Vec<PathBuf> {
    let mut changed = Vec::new();
    for (rel, meta) in new {
        if old.get(rel) != Some(meta) {
            changed.push(root.join(rel));
        }
    }
    for rel in old.keys() {
        if !new.contains_key(rel) {
            changed.push(root.join(rel));
        }
    }
    changed.sort();
    changed
}

fn poll_loop(root: &Path, raw_tx: Sender<Vec<PathBuf>>) {
    let mut snap = take_snapshot(root);
    loop {
        std::thread::sleep(POLL_INTERVAL);
        let next = take_snapshot(root);
        let changed = diff_snapshots(root, &snap, &next);
        snap = next;
        if !changed.is_empty() && raw_tx.send(changed).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::tests::{count_notes_on_disk, temp_vault, write};
    use crate::index::VaultIndex;
    use std::collections::HashMap;

    #[test]
    fn polling_diff_detects_changes() {
        let root = temp_vault("poll");
        write(&root, "a.md", "# A\n");
        let snap1 = take_snapshot(&root);
        write(&root, "b.md", "# B\n");
        write(&root, "a.md", "# A 改过，内容变长\n");
        let snap2 = take_snapshot(&root);
        let changed = diff_snapshots(&root, &snap1, &snap2);
        assert_eq!(changed.len(), 2, "{changed:?}");
        std::fs::remove_file(root.join("b.md")).unwrap();
        let snap3 = take_snapshot(&root);
        let changed = diff_snapshots(&root, &snap2, &snap3);
        assert_eq!(changed, vec![root.join("b.md")]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// External-change reconciliation against a copy of sample-vault:
    /// modify / create / delete / rename on disk, feed the paths through
    /// the same reconcile the watcher drives, assert the index follows.
    #[test]
    fn external_changes_reconcile_against_sample_copy() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("sample-vault");
        let root = temp_vault("external");
        copy_dir(&src, &root);
        let mut index = VaultIndex::build(&root);
        assert_eq!(index.len(), count_notes_on_disk(&root));
        let no_self: HashMap<String, u64> = HashMap::new();

        // External modify.
        let target = root.join("收集箱.md");
        let mut content = std::fs::read_to_string(&target).unwrap();
        content.push_str("\n外部追加 #外部标签 [[欢迎使用 obnote]]\n");
        std::fs::write(&target, &content).unwrap();
        let report = index.reconcile_paths(&[target.clone()], &no_self);
        assert_eq!(report.modified, vec!["收集箱.md".to_string()]);
        assert!(index.tag_counts().iter().any(|(t, _)| t == "外部标签"));
        assert!(index
            .backlinks("欢迎使用 obnote.md")
            .iter()
            .any(|(r, _)| r == "收集箱.md"));

        // External create.
        write(&root, "新文件夹/外部新建.md", "# 外部\n\n[[收集箱]]\n");
        let report = index.reconcile_paths(
            &[root.join("新文件夹"), root.join("新文件夹/外部新建.md")],
            &no_self,
        );
        assert_eq!(report.created, vec!["新文件夹/外部新建.md".to_string()]);
        assert!(index.dirs.contains("新文件夹"));
        assert!(index
            .backlinks("收集箱.md")
            .iter()
            .any(|(r, _)| r == "新文件夹/外部新建.md"));

        // External rename (same content, one batch) is detected as rename.
        std::fs::rename(
            root.join("新文件夹/外部新建.md"),
            root.join("新文件夹/改名后.md"),
        )
        .unwrap();
        let report = index.reconcile_paths(
            &[
                root.join("新文件夹/外部新建.md"),
                root.join("新文件夹/改名后.md"),
            ],
            &no_self,
        );
        assert_eq!(
            report.renamed,
            vec![(
                "新文件夹/外部新建.md".to_string(),
                "新文件夹/改名后.md".to_string()
            )]
        );
        assert!(index.contains("新文件夹/改名后.md"));

        // External delete.
        std::fs::remove_file(root.join("新文件夹/改名后.md")).unwrap();
        let report = index.reconcile_paths(&[root.join("新文件夹/改名后.md")], &no_self);
        assert_eq!(report.deleted, vec!["新文件夹/改名后.md".to_string()]);
        assert!(!index.contains("新文件夹/改名后.md"));

        // Self-write echo suppression: our own save must not be reported
        // as an external modification.
        let own_content = "# 收集箱\n\n自己保存的内容\n";
        crate::vaultfs::atomic_write(&root, "收集箱.md", own_content.as_bytes()).unwrap();
        index.upsert_content("收集箱.md", own_content);
        let mut self_writes = HashMap::new();
        self_writes.insert(
            "收集箱.md".to_string(),
            crate::vaultfs::content_hash(own_content.as_bytes()),
        );
        let report = index.reconcile_paths(&[target], &self_writes);
        assert!(report.is_empty(), "{report:?}");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Real notify watcher: an external write arrives as a debounced
    /// batch and reconciles into the index.
    #[test]
    fn notify_watcher_delivers_external_change() {
        let root = temp_vault("notify");
        write(&root, "a.md", "# A\n");
        let mut index = VaultIndex::build(&root);
        let watcher = start(&root);
        // Give the platform watcher a moment to arm.
        std::thread::sleep(Duration::from_millis(300));
        write(&root, "外部.md", "# 外部写入\n\n[[a]]\n");
        // Windows may split one write into several debounced batches
        // (parent-dir event first, file event later, AV scanning delays),
        // so reconcile batches as they arrive — exactly what the UI
        // drain loop does — until the create shows up or we time out.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut seen_batches: Vec<Vec<PathBuf>> = Vec::new();
        let mut created = false;
        while !created && std::time::Instant::now() < deadline {
            let wait = deadline
                .saturating_duration_since(std::time::Instant::now())
                .min(Duration::from_millis(500));
            match watcher.batches.recv_timeout(wait) {
                Ok(batch) => {
                    seen_batches.push(batch.clone());
                    let report = index.reconcile_paths(&batch, &HashMap::new());
                    created = report.created.contains(&"外部.md".to_string());
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!(created, "mode={:?} batches={seen_batches:?}", watcher.mode);
        assert_eq!(index.backlinks("a.md").len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Root path in a batch = full rescan (watcher lost events):
    /// creates, modifies and deletes since the index was built are
    /// all picked up, unchanged notes stay quiet.
    #[test]
    fn root_batch_triggers_full_rescan() {
        let root = temp_vault("rescan");
        write(&root, "a.md", "# A\n");
        write(&root, "gone.md", "# G\n");
        let mut index = VaultIndex::build(&root);
        write(&root, "a.md", "# A 改过\n");
        write(&root, "new.md", "# N\n");
        std::fs::remove_file(root.join("gone.md")).unwrap();
        let report = index.reconcile_paths(&[root.clone()], &HashMap::new());
        assert_eq!(report.created, vec!["new.md".to_string()]);
        assert_eq!(report.modified, vec!["a.md".to_string()]);
        assert_eq!(report.deleted, vec!["gone.md".to_string()]);
        // Second rescan with no changes is empty.
        let report = index.reconcile_paths(&[root.clone()], &HashMap::new());
        assert!(report.is_empty(), "{report:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Event paths whose spelling differs from the root (symlink alias
    /// here; 8.3 short vs long names on Windows) must still resolve to
    /// a vault-relative path instead of being silently dropped.
    #[cfg(unix)]
    #[test]
    fn rel_of_resolves_through_symlink_alias() {
        let root = temp_vault("alias");
        write(&root, "a.md", "# A\n");
        let index = VaultIndex::build(&root);
        let alias = root.with_file_name(format!(
            "{}-alias",
            root.file_name().unwrap().to_string_lossy()
        ));
        let _ = std::fs::remove_file(&alias);
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        assert_eq!(index.rel_of(&alias.join("a.md")).as_deref(), Some("a.md"));
        // Deleted file under the alias: parent canonicalization path.
        assert_eq!(
            index.rel_of(&alias.join("deleted.md")).as_deref(),
            Some("deleted.md")
        );
        let _ = std::fs::remove_file(&alias);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn copy_dir(src: &Path, dst: &Path) {
        std::fs::create_dir_all(dst).unwrap();
        for entry in std::fs::read_dir(src).unwrap().filter_map(|e| e.ok()) {
            let path = entry.path();
            let name = entry.file_name();
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            if path.is_dir() {
                copy_dir(&path, &dst.join(&name));
            } else {
                std::fs::copy(&path, dst.join(&name)).unwrap();
            }
        }
    }
}

//! Resident in-memory vault index.
//!
//! Opening a vault walks it once and builds this index; afterwards the
//! file tree, search, outline, backlinks, tags, quick switcher and graph
//! all read from memory (zero disk reads). The watcher (see
//! [`crate::watcher`]) and the editor feed incremental updates through
//! [`VaultIndex::upsert_content`] / [`VaultIndex::remove`] /
//! [`VaultIndex::reconcile_paths`], so the index stays in lock-step with
//! the disk without rescanning.
//!
//! Link resolution rules (Obsidian-like, deterministic):
//! 1. exact vault-relative path (`知识库/双链与图谱`, `.md` optional);
//! 2. path relative to the linking note's folder;
//! 3. path-suffix match (`子目录/笔记` matching `a/子目录/笔记.md`);
//! 4. unique-or-ambiguous basename (title) match;
//! 5. frontmatter `aliases` match.
//! Ambiguity at any step resolves to the shortest path, then
//! lexicographically smallest — stable across runs.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::assets::{AssetKind, Attachment};
use crate::properties::{property_map, PropValue};
use crate::vault::{
    extract_headings, extract_tags, split_frontmatter, word_count, Heading, TreeNode,
};
use crate::vaultfs::content_hash;

/// Notes larger than this are indexed by metadata only (no full text in
/// memory, excluded from full-text search) and flagged `truncated`.
pub const MAX_INDEXED_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum LinkKind {
    Wiki,
    Markdown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LinkRef {
    /// Raw target as written, alias/anchor stripped, `.md` kept if written.
    pub target: String,
    pub alias: Option<String>,
    pub anchor: Option<String>,
    pub kind: LinkKind,
}

#[derive(Debug, Clone)]
pub struct NoteEntry {
    pub rel_path: String,
    /// File name without `.md`.
    pub title: String,
    /// Raw frontmatter pairs (P2 Properties UI reads these).
    #[allow(dead_code)]
    pub frontmatter: Vec<(String, String)>,
    /// Typed properties parsed conservatively (P2 data layer).
    pub props: BTreeMap<String, PropValue>,
    pub aliases: Vec<String>,
    /// Deduped, order of first appearance (frontmatter tags first).
    pub tags: Vec<String>,
    pub outlinks: Vec<LinkRef>,
    pub headings: Vec<Heading>,
    pub word_count: usize,
    pub mtime: Option<SystemTime>,
    pub size: u64,
    /// Full text for search/reading; `None` when `truncated` or a stub
    /// entry created before the background build finished.
    pub content: Option<String>,
    pub truncated: bool,
    pub hash: u64,
}

impl NoteEntry {
    #[allow(dead_code)] // used by tests and future plugin API
    pub fn content_str(&self) -> &str {
        self.content.as_deref().unwrap_or("")
    }
}

#[derive(Debug, Clone)]
pub struct SearchHit {
    pub rel_path: String,
    pub title: String,
    pub hits: usize,
    pub title_hit: bool,
    pub snippet: String,
}

/// What a reconcile pass changed; the UI uses this to refresh open
/// editors, tabs and panels.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ReconcileReport {
    pub created: Vec<String>,
    pub modified: Vec<String>,
    pub deleted: Vec<String>,
    /// (old_rel, new_rel) pairs matched by content hash within one batch.
    pub renamed: Vec<(String, String)>,
    pub dirs_changed: bool,
}

impl ReconcileReport {
    pub fn is_empty(&self) -> bool {
        self.created.is_empty()
            && self.modified.is_empty()
            && self.deleted.is_empty()
            && self.renamed.is_empty()
            && !self.dirs_changed
    }
}

#[derive(Debug, Clone)]
pub struct VaultIndex {
    pub root: PathBuf,
    pub name: String,
    pub tree: Vec<TreeNode>,
    /// rel_path -> entry, sorted by path.
    pub entries: BTreeMap<String, NoteEntry>,
    /// Non-Markdown files (images/PDF/audio/video/other), P2 assets.
    pub attachments: Vec<Attachment>,
    /// `.base` database definition files (rel paths).
    pub bases: BTreeSet<String>,
    /// `.canvas` JSON Canvas files (rel paths).
    pub canvases: BTreeSet<String>,
    /// `.sqlite` 多维表 files (rel paths; second data source beside .base).
    pub qbases: BTreeSet<String>,
    /// `.xml` 富文档 files (rel paths; block-editor pilot, beside .md).
    pub qdocs: BTreeSet<String>,
    /// All folders (rel paths), including empty ones, for the file tree.
    pub dirs: BTreeSet<String>,
    /// False while the background build is still running (stub entries).
    pub ready: bool,
    /// Bumped on every index mutation; UI caches key on it.
    pub generation: u64,
    backlinks: BTreeMap<String, Vec<String>>,
    /// title/alias -> rel_paths (shortest first), for O(1) resolution.
    by_title: HashMap<String, Vec<String>>,
    by_alias: HashMap<String, Vec<String>>,
    tag_counts: Vec<(String, usize)>,
    graph: Option<BTreeMap<String, Vec<String>>>,
}

impl VaultIndex {
    /// Empty index for `root` (UI shows before the background build).
    pub fn empty(root: &Path) -> VaultIndex {
        VaultIndex {
            root: root.to_path_buf(),
            name: vault_name(root),
            tree: Vec::new(),
            entries: BTreeMap::new(),
            attachments: Vec::new(),
            bases: BTreeSet::new(),
            canvases: BTreeSet::new(),
            qbases: BTreeSet::new(),
            qdocs: BTreeSet::new(),
            dirs: BTreeSet::new(),
            ready: false,
            generation: 0,
            backlinks: BTreeMap::new(),
            by_title: HashMap::new(),
            by_alias: HashMap::new(),
            tag_counts: Vec::new(),
            graph: None,
        }
    }

    /// Path-only scan: tree + stub entries, no file contents read. Fast
    /// enough for the UI thread so tabs/layout restore immediately;
    /// [`VaultIndex::build`] on a background thread replaces it.
    pub fn scan_paths(root: &Path) -> VaultIndex {
        let mut index = VaultIndex::empty(root);
        let mut rels = Vec::new();
        let mut others = Vec::new();
        walk_vault(root, root, &mut index.dirs, &mut rels, &mut others);
        index.set_other_files(&others);
        for rel in rels {
            let meta = std::fs::metadata(root.join(&rel)).ok();
            index.entries.insert(
                rel.clone(),
                NoteEntry {
                    title: title_of(&rel),
                    rel_path: rel,
                    frontmatter: Vec::new(),
                    props: BTreeMap::new(),
                    aliases: Vec::new(),
                    tags: Vec::new(),
                    outlinks: Vec::new(),
                    headings: Vec::new(),
                    word_count: 0,
                    mtime: meta.as_ref().and_then(|m| m.modified().ok()),
                    size: meta.map(|m| m.len()).unwrap_or(0),
                    content: None,
                    truncated: false,
                    hash: 0,
                },
            );
        }
        index.rebuild_lookup_maps();
        index.rebuild_tree();
        index
    }

    /// Full build: walk once, read and parse every note.
    pub fn build(root: &Path) -> VaultIndex {
        let mut index = VaultIndex::empty(root);
        let mut rels = Vec::new();
        let mut others = Vec::new();
        walk_vault(root, root, &mut index.dirs, &mut rels, &mut others);
        index.set_other_files(&others);
        for rel in rels {
            if let Some(entry) = read_entry(root, &rel) {
                index.entries.insert(rel, entry);
            }
        }
        index.ready = true;
        index.rebuild_derived();
        index.rebuild_tree();
        index
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn contains(&self, rel: &str) -> bool {
        self.entries.contains_key(rel)
    }

    /// Any indexed file (note, .base, attachment) — tab retention.
    pub fn contains_file(&self, rel: &str) -> bool {
        self.entries.contains_key(rel)
            || self.bases.contains(rel)
            || self.canvases.contains(rel)
            || self.qbases.contains(rel)
            || self.qdocs.contains(rel)
            || self.attachments.iter().any(|a| a.rel_path == rel)
    }

    fn set_other_files(&mut self, others: &[String]) {
        self.attachments.clear();
        self.bases.clear();
        self.canvases.clear();
        self.qbases.clear();
        self.qdocs.clear();
        for rel in others {
            self.upsert_other_file(rel);
        }
    }

    /// Register/refresh one non-Markdown file (.base or attachment).
    pub fn upsert_other_file(&mut self, rel: &str) {
        if rel.ends_with(".base") {
            self.bases.insert(rel.to_string());
            self.note_parent_dirs(rel);
            return;
        }
        if rel.ends_with(".canvas") {
            self.canvases.insert(rel.to_string());
            self.note_parent_dirs(rel);
            return;
        }
        if rel.ends_with(".sqlite") {
            self.qbases.insert(rel.to_string());
            self.note_parent_dirs(rel);
            return;
        }
        if rel.ends_with(".xml") {
            // 富文档是索引条目（entries），不是附件类文件。
            self.upsert_from_disk(rel);
            return;
        }
        if !AssetKind::is_attachment(rel) {
            return;
        }
        let meta = std::fs::metadata(self.root.join(rel)).ok();
        let att = Attachment {
            rel_path: rel.to_string(),
            name: rel.rsplit('/').next().unwrap_or(rel).to_string(),
            kind: AssetKind::from_path(rel),
            size: meta.as_ref().map(|m| m.len()).unwrap_or(0),
            mtime: meta
                .as_ref()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64),
        };
        match self.attachments.iter_mut().find(|a| a.rel_path == rel) {
            Some(slot) => *slot = att,
            None => {
                self.attachments.push(att);
                self.attachments.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
            }
        }
        self.note_parent_dirs(rel);
    }

    pub fn remove_other_file(&mut self, rel: &str) -> bool {
        if rel.ends_with(".xml") {
            return self.remove(rel).is_some();
        }
        let before = self.attachments.len();
        self.attachments.retain(|a| a.rel_path != rel);
        let removed = self.attachments.len() != before
            || self.bases.remove(rel)
            || self.canvases.remove(rel)
            || self.qbases.remove(rel);
        if removed {
            self.rebuild_tree();
            self.rebuild_derived();
        }
        removed
    }

    /// Resolve an attachment/.base embed target: exact path, then
    /// relative to the linking note's folder, then shortest basename.
    pub fn resolve_asset(&self, target: &str, from_rel: Option<&str>) -> Option<String> {
        let target = target.trim().trim_start_matches('/');
        if target.is_empty() {
            return None;
        }
        if self.contains_file(target) {
            return Some(target.to_string());
        }
        if let Some(from) = from_rel {
            if let Some((dir, _)) = from.rsplit_once('/') {
                let cand = format!("{dir}/{target}");
                if self.contains_file(&cand) {
                    return Some(cand);
                }
            }
        }
        let base = target.rsplit('/').next().unwrap_or(target);
        let mut cands: Vec<&str> = self
            .attachments
            .iter()
            .map(|a| a.rel_path.as_str())
            .chain(self.bases.iter().map(|b| b.as_str()))
            .chain(self.canvases.iter().map(|b| b.as_str()))
            .chain(self.qbases.iter().map(|b| b.as_str()))
            .chain(self.qdocs.iter().map(|b| b.as_str()))
            .filter(|rel| rel.rsplit('/').next() == Some(base))
            .collect();
        cands.sort_by(|a, b| a.len().cmp(&b.len()).then(a.cmp(b)));
        cands.first().map(|s| s.to_string())
    }

    pub fn note(&self, rel: &str) -> Option<&NoteEntry> {
        self.entries.get(rel)
    }

    /// Insert/replace one note from in-memory content (editor save path).
    /// Only this note is reparsed; derived maps are rebuilt from parsed
    /// metadata (cheap: no disk, no reparsing other notes).
    pub fn upsert_content(&mut self, rel: &str, content: &str) {
        let meta = std::fs::metadata(self.root.join(rel)).ok();
        let entry = parse_entry(
            rel,
            content.to_string(),
            meta.as_ref().and_then(|m| m.modified().ok()),
            meta.map(|m| m.len()).unwrap_or(content.len() as u64),
        );
        let is_new = !self.entries.contains_key(rel);
        self.entries.insert(rel.to_string(), entry);
        if is_new {
            self.note_parent_dirs(rel);
            self.rebuild_tree();
        }
        self.rebuild_derived();
    }

    /// Insert/replace one note by reading it from disk.
    /// Returns false if the file is gone/unreadable (entry removed).
    pub fn upsert_from_disk(&mut self, rel: &str) -> bool {
        match read_entry(&self.root, rel) {
            Some(entry) => {
                let is_new = !self.entries.contains_key(rel);
                self.entries.insert(rel.to_string(), entry);
                if is_new {
                    self.note_parent_dirs(rel);
                    self.rebuild_tree();
                }
                self.rebuild_derived();
                true
            }
            None => {
                self.remove(rel);
                false
            }
        }
    }

    pub fn remove(&mut self, rel: &str) -> Option<NoteEntry> {
        let old = self.entries.remove(rel)?;
        self.rebuild_tree();
        self.rebuild_derived();
        Some(old)
    }

    /// Reconcile a batch of changed absolute paths (from the watcher)
    /// against the index. `self_writes` maps rel_path -> content hash of
    /// writes we performed ourselves; matching events are echoes and are
    /// skipped (the index already reflects them).
    pub fn reconcile_paths(
        &mut self,
        paths: &[PathBuf],
        self_writes: &HashMap<String, u64>,
    ) -> ReconcileReport {
        let mut report = ReconcileReport::default();
        // First pass: classify. Deleted entries keep their hash so a
        // create in the same batch with identical content is a rename.
        let mut deleted_hashes: Vec<(String, u64, u64)> = Vec::new(); // rel, hash, size
        let mut to_read: Vec<String> = Vec::new();
        for path in paths {
            if self.is_root_path(path) {
                // Full rescan (watcher error / lost events): diff the
                // whole vault against the index. Unchanged notes are
                // suppressed by hash in the second pass.
                let mut sub_dirs = BTreeSet::new();
                let mut sub_notes = Vec::new();
                let mut sub_others = Vec::new();
                walk_vault(
                    &self.root,
                    &self.root.clone(),
                    &mut sub_dirs,
                    &mut sub_notes,
                    &mut sub_others,
                );
                if self.dirs != sub_dirs {
                    self.dirs = sub_dirs;
                    report.dirs_changed = true;
                }
                let other_set: BTreeSet<&String> = sub_others.iter().collect();
                self.attachments.retain(|a| other_set.contains(&a.rel_path));
                self.bases.retain(|b| other_set.contains(b));
                self.canvases.retain(|c| other_set.contains(c));
                self.qbases.retain(|c| other_set.contains(c));
                for o in &sub_others {
                    self.upsert_other_file(o);
                }
                let note_set: BTreeSet<&String> = sub_notes.iter().collect();
                let gone: Vec<String> = self
                    .entries
                    .keys()
                    .filter(|k| !note_set.contains(k))
                    .cloned()
                    .collect();
                for g in gone {
                    if let Some(e) = self.entries.remove(&g) {
                        deleted_hashes.push((g.clone(), e.hash, e.size));
                        report.deleted.push(g);
                    }
                }
                to_read.extend(sub_notes);
                continue;
            }
            let Some(rel) = self.rel_of(path) else {
                continue;
            };
            if is_ignored_rel(&rel) {
                continue;
            }
            let abs = self.root.join(&rel);
            if abs.is_dir() {
                if self.dirs.insert(rel.clone()) {
                    report.dirs_changed = true;
                }
                // A new folder may arrive with notes inside (move-in):
                // walk just that subtree.
                let mut sub_dirs = BTreeSet::new();
                let mut sub_notes = Vec::new();
                let mut sub_others = Vec::new();
                walk_vault(
                    &self.root,
                    &abs,
                    &mut sub_dirs,
                    &mut sub_notes,
                    &mut sub_others,
                );
                for o in sub_others {
                    self.upsert_other_file(&o);
                }
                for d in sub_dirs {
                    if self.dirs.insert(d) {
                        report.dirs_changed = true;
                    }
                }
                for n in sub_notes {
                    if !self.entries.contains_key(&n) {
                        to_read.push(n);
                    }
                }
                continue;
            }
            if !rel.ends_with(".md") && !rel.ends_with(".xml") {
                if abs.is_file() {
                    // .base / attachment created or modified.
                    let known = self.contains_file(&rel);
                    self.upsert_other_file(&rel);
                    // New file, or a known .sqlite changed on disk
                    // (external edit): report so the UI repaints and
                    // the open 多维表 reloads by stamp.
                    if !known || rel.ends_with(".sqlite") {
                        report.dirs_changed = true;
                    }
                    continue;
                }
                if !abs.exists() && self.remove_other_file(&rel) {
                    report.dirs_changed = true;
                    continue;
                }
                // A vanished folder shows up as a missing non-md path.
                if !abs.exists() && self.dirs.remove(&rel) {
                    report.dirs_changed = true;
                    let prefix = format!("{rel}/");
                    let gone: Vec<String> = self
                        .entries
                        .keys()
                        .filter(|k| k.starts_with(&prefix))
                        .cloned()
                        .collect();
                    for g in gone {
                        if let Some(e) = self.entries.remove(&g) {
                            deleted_hashes.push((g.clone(), e.hash, e.size));
                            report.deleted.push(g);
                        }
                    }
                    self.dirs.retain(|d| !d.starts_with(&prefix));
                    self.attachments
                        .retain(|a| !a.rel_path.starts_with(&prefix));
                    self.bases.retain(|b| !b.starts_with(&prefix));
                    self.canvases.retain(|b| !b.starts_with(&prefix));
                    self.qbases.retain(|b| !b.starts_with(&prefix));
                }
                continue;
            }
            if abs.exists() {
                to_read.push(rel);
            } else if let Some(e) = self.entries.remove(&rel) {
                deleted_hashes.push((rel.clone(), e.hash, e.size));
                report.deleted.push(rel);
            }
        }
        // Second pass: read creates/modifies, matching renames by hash.
        to_read.sort();
        to_read.dedup();
        for rel in to_read {
            let Some(entry) = read_entry(&self.root, &rel) else {
                continue;
            };
            if let Some(&own) = self_writes.get(&rel) {
                if own == entry.hash {
                    // Echo of our own save; index already has this content
                    // (or the editor buffer does). Refresh metadata only.
                    if let Some(cur) = self.entries.get_mut(&rel) {
                        cur.mtime = entry.mtime;
                        cur.size = entry.size;
                    }
                    continue;
                }
            }
            let existed = self.entries.get(&rel).map(|e| e.hash);
            if existed == Some(entry.hash) && entry.hash != 0 {
                continue; // touch without content change
            }
            if existed.is_none() {
                if let Some(pos) = deleted_hashes
                    .iter()
                    .position(|(_, h, s)| *h == entry.hash && *s == entry.size && entry.hash != 0)
                {
                    let (old_rel, _, _) = deleted_hashes.remove(pos);
                    report.deleted.retain(|d| d != &old_rel);
                    report.renamed.push((old_rel, rel.clone()));
                } else {
                    report.created.push(rel.clone());
                }
                self.note_parent_dirs(&rel);
            } else {
                report.modified.push(rel.clone());
            }
            self.entries.insert(rel, entry);
        }
        if !report.is_empty() {
            self.rebuild_tree();
            self.rebuild_derived();
        }
        report
    }

    /// Rename a folder prefix in the index (entries, dirs,
    /// attachments, bases). Returns (old, new) note rel pairs so the
    /// UI can retarget tabs/editors/history.
    pub fn rename_prefix(&mut self, old: &str, new: &str) -> Vec<(String, String)> {
        let prefix = format!("{old}/");
        let remap = |rel: &str| -> Option<String> {
            if rel == old {
                Some(new.to_string())
            } else {
                rel.strip_prefix(&prefix)
                    .map(|rest| format!("{new}/{rest}"))
            }
        };
        let mut pairs = Vec::new();
        let keys: Vec<String> = self
            .entries
            .keys()
            .filter(|k| k.starts_with(&prefix))
            .cloned()
            .collect();
        for key in keys {
            if let Some(mut entry) = self.entries.remove(&key) {
                let new_rel = remap(&key).unwrap();
                entry.rel_path = new_rel.clone();
                pairs.push((key, new_rel.clone()));
                self.entries.insert(new_rel, entry);
            }
        }
        self.dirs = self
            .dirs
            .iter()
            .map(|d| remap(d).unwrap_or_else(|| d.clone()))
            .collect();
        for att in self.attachments.iter_mut() {
            if let Some(n) = remap(&att.rel_path) {
                att.rel_path = n;
            }
        }
        self.bases = self
            .bases
            .iter()
            .map(|b| remap(b).unwrap_or_else(|| b.clone()))
            .collect();
        self.canvases = self
            .canvases
            .iter()
            .map(|b| remap(b).unwrap_or_else(|| b.clone()))
            .collect();
        self.qbases = self
            .qbases
            .iter()
            .map(|b| remap(b).unwrap_or_else(|| b.clone()))
            .collect();
        self.rebuild_tree();
        self.rebuild_derived();
        pairs
    }

    /// Drop everything under a folder prefix (folder moved to
    /// .trash). Returns removed note rels.
    pub fn remove_prefix(&mut self, old: &str) -> Vec<String> {
        let prefix = format!("{old}/");
        let removed: Vec<String> = self
            .entries
            .keys()
            .filter(|k| k.starts_with(&prefix))
            .cloned()
            .collect();
        for rel in &removed {
            self.entries.remove(rel);
        }
        self.dirs.retain(|d| d != old && !d.starts_with(&prefix));
        self.attachments
            .retain(|a| !a.rel_path.starts_with(&prefix));
        self.bases.retain(|b| !b.starts_with(&prefix));
        self.canvases.retain(|b| !b.starts_with(&prefix));
        self.qbases.retain(|b| !b.starts_with(&prefix));
        self.rebuild_tree();
        self.rebuild_derived();
        removed
    }

    /// Register a folder created in-app (file tree shows empty folders).
    pub fn add_dir(&mut self, rel: &str) {
        if self.dirs.insert(rel.to_string()) {
            self.rebuild_tree();
        }
    }

    fn note_parent_dirs(&mut self, rel: &str) {
        let mut cur = String::new();
        let parts: Vec<&str> = rel.split('/').collect();
        for part in &parts[..parts.len().saturating_sub(1)] {
            if !cur.is_empty() {
                cur.push('/');
            }
            cur.push_str(part);
            self.dirs.insert(cur.clone());
        }
    }

    pub fn rel_of(&self, path: &Path) -> Option<String> {
        if let Ok(p) = path.strip_prefix(&self.root) {
            let rel = p.to_string_lossy().replace('\\', "/");
            if !rel.is_empty() {
                return Some(rel);
            }
            return None;
        }
        // Watcher event paths may not share the root's exact spelling:
        // Windows can report long names where the root came in as an 8.3
        // short path (RUNNER~1), verbatim `\\?\` prefixes, or different
        // drive-letter case; Unix roots may go through symlinks. A plain
        // strip_prefix would silently drop those events, so fall back to
        // comparing canonicalized paths. Deleted files cannot be
        // canonicalized themselves — canonicalize the parent instead.
        let root_c = std::fs::canonicalize(&self.root).ok()?;
        let path_c = std::fs::canonicalize(path).ok().or_else(|| {
            let parent = path.parent()?;
            let name = path.file_name()?;
            Some(std::fs::canonicalize(parent).ok()?.join(name))
        })?;
        path_c
            .strip_prefix(&root_c)
            .ok()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .filter(|s| !s.is_empty())
    }

    /// True when `path` is the vault root itself (exact or canonical
    /// spelling). The watcher sends the root as a "rescan everything"
    /// signal when the platform watcher reports an error (e.g. Windows
    /// ReadDirectoryChangesW buffer overflow, where events were lost).
    fn is_root_path(&self, path: &Path) -> bool {
        if path == self.root {
            return true;
        }
        match (
            std::fs::canonicalize(path),
            std::fs::canonicalize(&self.root),
        ) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
    }

    /// Resolve a link target to a note rel_path. `from_rel` is the
    /// linking note (for folder-relative Markdown links).
    pub fn resolve_link(&self, target: &str, from_rel: Option<&str>) -> Option<String> {
        let target = target.trim().trim_start_matches('/');
        if target.is_empty() {
            return None;
        }
        // Explicit extension wins its own kind; bare names try .md
        // then .xml （富文档与笔记同名时笔记优先，确定性规则）。
        let (no_ext, exts): (&str, &[&str]) = if let Some(t) = target.strip_suffix(".md") {
            (t, &[".md", ".xml"])
        } else if let Some(t) = target.strip_suffix(".xml") {
            (t, &[".xml", ".md"])
        } else {
            (target, &[".md", ".xml"])
        };
        // 1. exact path
        for ext in exts {
            let exact = format!("{no_ext}{ext}");
            if self.entries.contains_key(&exact) {
                return Some(exact);
            }
        }
        // 2. relative to the linking note's folder (../ normalized,
        // 富文档链接常写相对路径）
        if let Some(from) = from_rel {
            if let Some(dir) = from.rsplit_once('/').map(|(d, _)| d) {
                if let Some(rel) = normalize_join(dir, no_ext) {
                    for ext in exts {
                        let cand = format!("{rel}{ext}");
                        if self.entries.contains_key(&cand) {
                            return Some(cand);
                        }
                    }
                }
            }
        }
        // 3. path suffix
        if no_ext.contains('/') {
            for ext in exts {
                let suffix = format!("/{no_ext}{ext}");
                let mut matches: Vec<&String> = self
                    .entries
                    .keys()
                    .filter(|k| k.ends_with(&suffix))
                    .collect();
                if !matches.is_empty() {
                    matches.sort_by(|a, b| a.len().cmp(&b.len()).then(a.cmp(b)));
                    return Some(matches[0].clone());
                }
            }
        }
        // 4. basename / title (lookup map, shortest path first)
        let base = no_ext.rsplit('/').next().unwrap_or(no_ext);
        if let Some(matches) = self.by_title.get(base) {
            if let Some(first) = matches.first() {
                return Some(first.clone());
            }
        }
        // 5. aliases
        for key in [base, no_ext] {
            if let Some(matches) = self.by_alias.get(key) {
                if let Some(first) = matches.first() {
                    return Some(first.clone());
                }
            }
        }
        None
    }

    /// Notes linking to `rel_path`, as (rel_path, title), path-sorted.
    pub fn backlinks(&self, rel_path: &str) -> Vec<(String, String)> {
        self.backlinks
            .get(rel_path)
            .map(|rels| {
                rels.iter()
                    .filter_map(|r| self.entries.get(r).map(|e| (r.clone(), e.title.clone())))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Resolved outgoing links of a note: (rel_path, title), deduped.
    pub fn outgoing(&self, rel_path: &str) -> Vec<(String, String)> {
        let Some(entry) = self.entries.get(rel_path) else {
            return Vec::new();
        };
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for link in &entry.outlinks {
            if let Some(rel) = self.resolve_link(&link.target, Some(rel_path)) {
                if rel != rel_path && seen.insert(rel.clone()) {
                    let title = self
                        .entries
                        .get(&rel)
                        .map(|e| e.title.clone())
                        .unwrap_or_else(|| rel.clone());
                    out.push((rel, title));
                }
            }
        }
        out
    }

    pub fn tag_counts(&self) -> &[(String, usize)] {
        &self.tag_counts
    }

    /// Graph adjacency (resolved outlinks per note), built lazily and
    /// invalidated on any index change.
    #[allow(dead_code)] // kept for plugin/MCP graph queries
    pub fn graph_adjacency(&mut self) -> &BTreeMap<String, Vec<String>> {
        if self.graph.is_none() {
            let mut adj: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for rel in self.entries.keys() {
                let targets: Vec<String> = self.outgoing(rel).into_iter().map(|(r, _)| r).collect();
                adj.insert(rel.clone(), targets);
            }
            self.graph = Some(adj);
        }
        self.graph.as_ref().unwrap()
    }

    /// Title + full-text substring search over the resident index.
    /// Title hits rank first, then by hit count, then path.
    /// Clone for plugin vault.search: entries + derived maps,
    /// without the UI tree.
    pub fn snapshot_for_search(&self) -> VaultIndex {
        let mut snap = self.clone();
        snap.tree = Vec::new();
        snap.attachments = Vec::new();
        snap
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<SearchHit> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        // Multi-term queries (whitespace-separated): a note hits
        // when any term matches; ranking prefers more matched
        // terms, then title hits, then occurrence count. Chat
        // plugins pass natural questions as several keywords —
        // exact-phrase-only search returned nothing for them.
        // Single-term behavior is unchanged.
        let terms: Vec<&str> = q.split_whitespace().collect();
        let tag_query = q
            .strip_prefix('#')
            .filter(|t| !t.is_empty() && !t.contains(char::is_whitespace))
            .map(|t| t.to_string());
        let mut scored: Vec<(usize, SearchHit)> = Vec::new();
        for entry in self.entries.values() {
            let tag_hit = tag_query
                .as_ref()
                .map(|t| {
                    entry.tags.iter().any(|tag| {
                        tag.to_lowercase() == *t || tag.to_lowercase().starts_with(&format!("{t}/"))
                    })
                })
                .unwrap_or(false);
            let title_lower = entry.title.to_lowercase();
            let path_lower = entry.rel_path.to_lowercase();
            let mut matched_terms = 0usize;
            let mut title_hit = tag_hit;
            let mut count = 0usize;
            let mut snippet = String::new();
            for term in &terms {
                let in_title = title_lower.contains(term) || path_lower.contains(term);
                let (term_count, term_snippet) = match &entry.content {
                    Some(content) => {
                        if term.is_ascii() {
                            let lower = content.to_lowercase();
                            let c = lower.matches(term).count();
                            let s = if c > 0 {
                                make_snippet(content, &lower, term)
                            } else {
                                String::new()
                            };
                            (c, s)
                        } else {
                            // CJK queries: case folding is identity,
                            // search the original text directly.
                            let c = content.matches(term).count();
                            let s = if c > 0 {
                                make_snippet(content, content, term)
                            } else {
                                String::new()
                            };
                            (c, s)
                        }
                    }
                    None => (0, String::new()),
                };
                if in_title || term_count > 0 {
                    matched_terms += 1;
                    title_hit = title_hit || in_title;
                    count += term_count;
                    if snippet.is_empty() {
                        snippet = term_snippet;
                    }
                }
            }
            if matched_terms > 0 || tag_hit {
                scored.push((
                    matched_terms,
                    SearchHit {
                        rel_path: entry.rel_path.clone(),
                        title: entry.title.clone(),
                        hits: count,
                        title_hit,
                        snippet,
                    },
                ));
            }
        }
        scored.sort_by(|(a_terms, a), (b_terms, b)| {
            b_terms
                .cmp(a_terms)
                .then(b.title_hit.cmp(&a.title_hit))
                .then(b.hits.cmp(&a.hits))
                .then(a.rel_path.cmp(&b.rel_path))
        });
        scored.truncate(limit);
        scored.into_iter().map(|(_, hit)| hit).collect()
    }

    /// Approximate resident memory of indexed text + metadata, for the
    /// performance report. (Allocator overhead not counted.)
    pub fn approx_memory_bytes(&self) -> usize {
        let mut total = 0usize;
        for e in self.entries.values() {
            total += e.content.as_ref().map(|c| c.len()).unwrap_or(0);
            total += e.rel_path.len() + e.title.len() + 256;
            total += e.outlinks.len() * 64 + e.tags.len() * 32 + e.headings.len() * 48;
        }
        total
    }

    fn rebuild_lookup_maps(&mut self) {
        self.by_title.clear();
        self.by_alias.clear();
        for entry in self.entries.values() {
            self.by_title
                .entry(entry.title.clone())
                .or_default()
                .push(entry.rel_path.clone());
            for alias in &entry.aliases {
                self.by_alias
                    .entry(alias.clone())
                    .or_default()
                    .push(entry.rel_path.clone());
            }
        }
        for v in self.by_title.values_mut().chain(self.by_alias.values_mut()) {
            v.sort_by(|a, b| a.len().cmp(&b.len()).then(a.cmp(b)));
        }
    }

    fn rebuild_derived(&mut self) {
        self.generation += 1;
        self.qdocs = self
            .entries
            .keys()
            .filter(|k| k.ends_with(".xml"))
            .cloned()
            .collect();
        self.graph = None;
        self.rebuild_lookup_maps();
        let mut backlinks: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut tags: BTreeMap<String, usize> = BTreeMap::new();
        // Collect resolutions first to avoid borrow conflicts.
        let mut resolved: Vec<(String, String)> = Vec::new();
        for entry in self.entries.values() {
            for tag in &entry.tags {
                *tags.entry(tag.clone()).or_default() += 1;
            }
            let mut seen = BTreeSet::new();
            for link in &entry.outlinks {
                if let Some(target) = self.resolve_link(&link.target, Some(&entry.rel_path)) {
                    if target != entry.rel_path && seen.insert(target.clone()) {
                        resolved.push((target, entry.rel_path.clone()));
                    }
                }
            }
        }
        for (target, source) in resolved {
            backlinks.entry(target).or_default().push(source);
        }
        for v in backlinks.values_mut() {
            v.sort();
        }
        self.backlinks = backlinks;
        let mut counts: Vec<(String, usize)> = tags.into_iter().collect();
        counts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        self.tag_counts = counts;
    }

    fn rebuild_tree(&mut self) {
        let mut files: Vec<String> = self.bases.iter().cloned().collect();
        files.extend(self.canvases.iter().cloned());
        files.extend(self.qbases.iter().cloned());
        files.extend(self.attachments.iter().map(|a| a.rel_path.clone()));
        self.tree = build_tree(&self.dirs, &self.entries, &files);
    }
}

fn vault_name(root: &Path) -> String {
    root.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Vault".to_string())
}

pub fn title_of(rel: &str) -> String {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    for ext in [".md", ".base", ".canvas", ".sqlite", ".xml"] {
        if let Some(stripped) = name.strip_suffix(ext) {
            return stripped.to_string();
        }
    }
    name.to_string()
}

/// Hidden paths (`.obnote/`, `.obsidian/`, `.git/`, dotfiles) never enter
/// the index.
pub fn is_ignored_rel(rel: &str) -> bool {
    rel.split('/').any(|p| p.starts_with('.'))
}

fn walk_vault(
    root: &Path,
    dir: &Path,
    dirs: &mut BTreeSet<String>,
    notes: &mut Vec<String>,
    others: &mut Vec<String>,
) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue; // never index through symlinks
        }
        if ft.is_dir() {
            dirs.insert(rel);
            walk_vault(root, &path, dirs, notes, others);
        } else if name.ends_with(".md") || name.ends_with(".xml") {
            // .md 笔记 + .xml 富文档同为索引条目（投影文本，见 qdoc_index）。
            notes.push(rel);
        } else {
            others.push(rel);
        }
    }
}

fn read_entry(root: &Path, rel: &str) -> Option<NoteEntry> {
    let path = root.join(rel);
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let size = meta.len();
    let mtime = meta.modified().ok();
    if size > MAX_INDEXED_BYTES {
        return Some(NoteEntry {
            rel_path: rel.to_string(),
            title: title_of(rel),
            frontmatter: Vec::new(),
            props: BTreeMap::new(),
            aliases: Vec::new(),
            tags: Vec::new(),
            outlinks: Vec::new(),
            headings: Vec::new(),
            word_count: 0,
            mtime,
            size,
            content: None,
            truncated: true,
            hash: 0,
        });
    }
    let content = std::fs::read_to_string(&path).ok()?;
    Some(parse_entry(rel, content, mtime, size))
}

pub fn parse_entry(rel: &str, content: String, mtime: Option<SystemTime>, size: u64) -> NoteEntry {
    if rel.ends_with(".xml") {
        return parse_qdoc_entry(rel, &content, mtime, size);
    }
    let (frontmatter, _) = split_frontmatter(&content);
    let mut aliases = Vec::new();
    for (k, v) in &frontmatter {
        if k == "aliases" || k == "alias" {
            for a in v.trim_matches(|c| c == '[' || c == ']').split(',') {
                let a = a.trim().trim_matches(|c| c == '"' || c == '\'');
                if !a.is_empty() {
                    aliases.push(a.to_string());
                }
            }
        }
    }
    let mut tags: Vec<String> = Vec::new();
    for t in extract_tags(&content) {
        if !tags.contains(&t) {
            tags.push(t);
        }
    }
    NoteEntry {
        rel_path: rel.to_string(),
        title: title_of(rel),
        props: property_map(&content),
        frontmatter,
        aliases,
        tags,
        outlinks: extract_outlinks(&content),
        headings: extract_headings(&content),
        word_count: word_count(&content),
        mtime,
        size,
        hash: content_hash(content.as_bytes()),
        content: Some(content),
        truncated: false,
    }
}

/// `.xml` 富文档条目：content 是 Markdown 形投影（qdoc_index），
/// hash 是原始 XML 的（重命名识别/自写回声按文件真相）。
/// 解析失败的 .xml 只按标题索引，不进全文。
fn parse_qdoc_entry(rel: &str, xml: &str, mtime: Option<SystemTime>, size: u64) -> NoteEntry {
    let hash = content_hash(xml.as_bytes());
    match crate::qdoc_index::extract(xml) {
        Ok(ex) => {
            let stem = title_of(rel);
            let title = if ex.title.is_empty() {
                stem.clone()
            } else {
                ex.title
            };
            let mut aliases = ex.aliases;
            if title != stem && !aliases.contains(&stem) {
                aliases.push(stem);
            }
            NoteEntry {
                rel_path: rel.to_string(),
                title,
                frontmatter: ex.frontmatter,
                props: ex.props,
                aliases,
                tags: ex.tags,
                outlinks: ex.outlinks,
                headings: ex.headings,
                word_count: ex.word_count,
                mtime,
                size,
                hash,
                content: Some(ex.projection),
                truncated: false,
            }
        }
        Err(_) => NoteEntry {
            rel_path: rel.to_string(),
            title: title_of(rel),
            frontmatter: Vec::new(),
            props: BTreeMap::new(),
            aliases: Vec::new(),
            tags: Vec::new(),
            outlinks: Vec::new(),
            headings: Vec::new(),
            word_count: 0,
            mtime,
            size,
            hash,
            content: None,
            truncated: false,
        },
    }
}

/// Wikilinks and Markdown links, in order of appearance. Code fences and
/// inline code are skipped; external URLs, anchors and images excluded.
pub fn extract_outlinks(content: &str) -> Vec<LinkRef> {
    let mut out = Vec::new();
    let mut in_code = false;
    for line in content.lines() {
        if line.trim_start().starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            continue;
        }
        let mut rest = line;
        loop {
            // Find the earliest of `[[` and `](` patterns.
            let wiki = rest.find("[[");
            let md = rest.find("](");
            match (wiki, md) {
                (Some(w), Some(m)) if m < w => {
                    if !take_md_link(&mut rest, m, &mut out) {
                        break;
                    }
                }
                (Some(w), _) => {
                    let after = &rest[w + 2..];
                    let Some(end) = after.find("]]") else { break };
                    let inner = &after[..end];
                    let (target_part, alias) = match inner.split_once('|') {
                        Some((t, a)) => (t, Some(a.trim().to_string())),
                        None => (inner, None),
                    };
                    let (target, anchor) = match target_part.split_once('#') {
                        Some((t, a)) => (t.trim(), Some(a.trim().to_string())),
                        None => (target_part.trim(), None),
                    };
                    if !target.is_empty() {
                        out.push(LinkRef {
                            target: target.to_string(),
                            alias,
                            anchor,
                            kind: LinkKind::Wiki,
                        });
                    }
                    rest = &after[end + 2..];
                }
                (None, Some(m)) => {
                    if !take_md_link(&mut rest, m, &mut out) {
                        break;
                    }
                }
                (None, None) => break,
            }
        }
    }
    out
}

/// Consume a `](target)` at byte offset `m` in `rest`. Returns false when
/// no closing paren exists (stop scanning the line).
fn take_md_link(rest: &mut &str, m: usize, out: &mut Vec<LinkRef>) -> bool {
    let after = &rest[m + 2..];
    let Some(end) = after.find(')') else {
        return false;
    };
    let raw = after[..end].trim();
    // `[text](<path with spaces>)` and `[text](path "title")` forms.
    let raw = raw
        .strip_prefix('<')
        .and_then(|r| r.strip_suffix('>'))
        .unwrap_or(raw);
    let raw = raw.split_whitespace().next().unwrap_or(raw);
    let is_image = rest[..m]
        .rfind('[')
        .map(|open| rest[..open].ends_with('!'))
        .unwrap_or(false);
    if !is_image
        && !raw.is_empty()
        && !raw.starts_with('#')
        && !raw.contains("://")
        && !raw.starts_with("mailto:")
    {
        let decoded = percent_decode(raw);
        let (target, anchor) = match decoded.split_once('#') {
            Some((t, a)) => (t.to_string(), Some(a.to_string())),
            None => (decoded, None),
        };
        if !target.is_empty() {
            out.push(LinkRef {
                target,
                alias: None,
                anchor,
                kind: LinkKind::Markdown,
            });
        }
    }
    *rest = &after[end + 1..];
    true
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Rewrite links in `content` that resolve (via `index`, from `from_rel`)
/// to `old_rel`, pointing them at `new_rel` instead. Alias and anchor are
/// preserved; path-style links stay path-style, basename links stay
/// basename-style. Returns the rewritten content if anything changed.
pub fn rewrite_links_for_rename(
    index: &VaultIndex,
    from_rel: &str,
    content: &str,
    old_rel: &str,
    new_rel: &str,
) -> Option<String> {
    let old_title = title_of(old_rel);
    let new_title = title_of(new_rel);
    let new_ext = if new_rel.ends_with(".xml") {
        ".xml"
    } else {
        ".md"
    };
    let new_no_ext = new_rel
        .strip_suffix(".md")
        .or_else(|| new_rel.strip_suffix(".xml"))
        .unwrap_or(new_rel);
    let mut changed = false;
    let mut out = String::with_capacity(content.len());
    let mut rest = content;
    loop {
        let wiki = rest.find("[[");
        let md = rest.find("](");
        let next = match (wiki, md) {
            (Some(w), Some(m)) => Some(w.min(m)),
            (Some(w), None) => Some(w),
            (None, Some(m)) => Some(m),
            (None, None) => None,
        };
        let Some(at) = next else {
            out.push_str(rest);
            break;
        };
        if wiki == Some(at) {
            let after = &rest[at + 2..];
            let Some(end) = after.find("]]") else {
                out.push_str(rest);
                break;
            };
            let inner = &after[..end];
            let (target_part, alias) = match inner.split_once('|') {
                Some((t, a)) => (t, Some(a)),
                None => (inner, None),
            };
            let (target, anchor) = match target_part.split_once('#') {
                Some((t, a)) => (t.trim(), Some(a)),
                None => (target_part.trim(), None),
            };
            out.push_str(&rest[..at]);
            if index.resolve_link(target, Some(from_rel)).as_deref() == Some(old_rel) {
                changed = true;
                let new_target = if target.contains('/') {
                    // Path-style keeps path style; explicit extension
                    // in the old link is preserved as the new kind.
                    if target.ends_with(".md") || target.ends_with(".xml") {
                        format!("{new_no_ext}{new_ext}")
                    } else {
                        new_no_ext.to_string()
                    }
                } else {
                    new_title.clone()
                };
                out.push_str("[[");
                out.push_str(&new_target);
                if let Some(a) = anchor {
                    out.push('#');
                    out.push_str(a);
                }
                if let Some(a) = alias {
                    out.push('|');
                    out.push_str(a);
                } else if target == old_title && new_title != old_title {
                    // Plain [[old]] displayed the old title; Obsidian
                    // updates the display text too.
                }
                out.push_str("]]");
            } else {
                out.push_str(&rest[at..at + 2 + end + 2]);
            }
            rest = &after[end + 2..];
        } else {
            let after = &rest[at + 2..];
            let Some(end) = after.find(')') else {
                out.push_str(rest);
                break;
            };
            let raw = after[..end].trim();
            let decoded = percent_decode(raw.split_whitespace().next().unwrap_or(raw));
            let (target, anchor) = match decoded.split_once('#') {
                Some((t, a)) => (t, Some(a)),
                None => (decoded.as_str(), None),
            };
            out.push_str(&rest[..at + 2]);
            if !raw.contains("://")
                && index.resolve_link(target, Some(from_rel)).as_deref() == Some(old_rel)
            {
                changed = true;
                // Keep the link folder-relative if it was written that way.
                let new_target = if target.contains('/') {
                    relative_link(from_rel, new_rel)
                } else {
                    format!("{new_title}{new_ext}")
                };
                out.push_str(&new_target.replace(' ', "%20"));
                if let Some(a) = anchor {
                    out.push('#');
                    out.push_str(a);
                }
            } else {
                out.push_str(&after[..end]);
            }
            out.push(')');
            rest = &after[end + 1..];
        }
    }
    if changed {
        Some(out)
    } else {
        None
    }
}

/// Path of `to_rel` relative to the folder containing `from_rel`.
fn relative_link(from_rel: &str, to_rel: &str) -> String {
    let from_dir: Vec<&str> = match from_rel.rsplit_once('/') {
        Some((d, _)) => d.split('/').collect(),
        None => Vec::new(),
    };
    let to_parts: Vec<&str> = to_rel.split('/').collect();
    let mut common = 0;
    while common < from_dir.len()
        && common < to_parts.len().saturating_sub(1)
        && from_dir[common] == to_parts[common]
    {
        common += 1;
    }
    let mut parts: Vec<String> = (common..from_dir.len()).map(|_| "..".to_string()).collect();
    parts.extend(to_parts[common..].iter().map(|s| s.to_string()));
    parts.join("/")
}

/// Join `dir` + `rel` resolving `.`/`..` lexically; None when it
/// escapes the vault root.
fn normalize_join(dir: &str, rel: &str) -> Option<String> {
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for part in rel.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            p => parts.push(p),
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn make_snippet(content: &str, lower: &str, query_lower: &str) -> String {
    let Some(byte_at) = lower.find(query_lower) else {
        return String::new();
    };
    // Char-safe window around the hit: ~28 chars before, ~48 after.
    let mut start = byte_at;
    for _ in 0..28 {
        if start == 0 {
            break;
        }
        start -= 1;
        while start > 0 && !content.is_char_boundary(start) {
            start -= 1;
        }
        if content[start..].starts_with('\n') {
            start += 1;
            break;
        }
    }
    let mut end = (byte_at + query_lower.len()).min(content.len());
    for _ in 0..48 {
        if end >= content.len() {
            break;
        }
        end += 1;
        while end < content.len() && !content.is_char_boundary(end) {
            end += 1;
        }
        if content[..end].ends_with('\n') {
            end -= 1;
            break;
        }
    }
    let mut snippet: String = content[start..end]
        .chars()
        .map(|c| if c == '\n' { ' ' } else { c })
        .collect();
    snippet = snippet.trim().to_string();
    if start > 0 {
        snippet = format!("…{snippet}");
    }
    if end < content.len() {
        snippet.push('…');
    }
    snippet
}

fn build_tree(
    dirs: &BTreeSet<String>,
    entries: &BTreeMap<String, NoteEntry>,
    files: &[String],
) -> Vec<TreeNode> {
    fn level(
        prefix: &str,
        dirs: &BTreeSet<String>,
        entries: &BTreeMap<String, NoteEntry>,
        files: &[String],
    ) -> Vec<TreeNode> {
        let mut nodes = Vec::new();
        // Folders first (Obsidian default), then notes, each name-sorted.
        let mut child_dirs: Vec<&String> = dirs.iter().filter(|d| parent_of(d) == prefix).collect();
        child_dirs.sort();
        for dir in child_dirs {
            nodes.push(TreeNode {
                name: dir.rsplit('/').next().unwrap_or(dir).to_string(),
                rel_path: dir.clone(),
                is_dir: true,
                children: level(dir, dirs, entries, files),
            });
        }
        let mut child_notes: Vec<&NoteEntry> = entries
            .values()
            .filter(|e| parent_of(&e.rel_path) == prefix)
            .collect();
        child_notes.sort_by(|a, b| a.title.cmp(&b.title));
        for note in child_notes {
            nodes.push(TreeNode {
                name: note
                    .rel_path
                    .rsplit('/')
                    .next()
                    .unwrap_or(&note.rel_path)
                    .to_string(),
                rel_path: note.rel_path.clone(),
                is_dir: false,
                children: Vec::new(),
            });
        }
        let mut child_files: Vec<&String> =
            files.iter().filter(|f| parent_of(f) == prefix).collect();
        child_files.sort();
        for file in child_files {
            nodes.push(TreeNode {
                name: file.rsplit('/').next().unwrap_or(file).to_string(),
                rel_path: file.clone(),
                is_dir: false,
                children: Vec::new(),
            });
        }
        nodes
    }
    level("", dirs, entries, files)
}

fn parent_of(rel: &str) -> &str {
    rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    pub(crate) fn temp_vault(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "obnote-index-{tag}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Count note files on disk the way `walk_vault` sees them (.md/.xml,
    /// skipping dot-entries and symlinks). Tests assert the index
    /// against this instead of a hard-coded sample-vault note count,
    /// so adding a sample note never turns the suite red.
    pub(crate) fn count_notes_on_disk(root: &Path) -> usize {
        let mut count = 0;
        let Ok(rd) = std::fs::read_dir(root) else {
            return 0;
        };
        for entry in rd.filter_map(|e| e.ok()) {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                count += count_notes_on_disk(&entry.path());
            } else if name.ends_with(".md") || name.ends_with(".xml") {
                count += 1;
            }
        }
        count
    }

    pub(crate) fn write(root: &Path, rel: &str, content: &str) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    #[test]
    fn builds_index_with_derived_maps() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("sample-vault");
        let index = VaultIndex::build(&root);
        assert!(index.ready);
        assert_eq!(index.len(), count_notes_on_disk(&root));
        assert!(index.len() > 0);
        let welcome = index.note("欢迎使用 obnote.md").unwrap();
        assert!(welcome.tags.contains(&"入门".to_string()));
        assert!(welcome.aliases.contains(&"首页".to_string()));
        assert!(!welcome.headings.is_empty());
        assert!(welcome.word_count > 50);
        assert!(index.backlinks("欢迎使用 obnote.md").len() >= 4);
        assert!(index
            .tag_counts()
            .iter()
            .any(|(t, c)| t == "入门" && *c >= 1));
        // Alias resolution.
        assert_eq!(
            index.resolve_link("首页", None).as_deref(),
            Some("欢迎使用 obnote.md")
        );
        // Search hits title and body with snippet.
        let hits = index.search("双链", 10);
        assert!(hits.iter().any(|h| h.title_hit));
        assert!(hits.iter().all(|h| h.title_hit || !h.snippet.is_empty()));
        // Multi-term: any term hits, more matched terms rank first.
        let hits = index.search("双链 不存在的词组xyz", 10);
        assert!(!hits.is_empty());
        let hits = index.search("不存在的词组xyz 也不存在abc", 10);
        assert!(hits.is_empty());
    }

    #[test]
    fn crlf_note_indexes_frontmatter() {
        // Regression: windows-latest checkout converted the sample
        // vault to CRLF and aliases vanished from the index.
        let content = "---\r\ntags: [入门, obnote]\r\naliases: [首页]\r\n---\r\n\r\n# 标题\r\n\r\n正文 [[双链]]\r\n".to_string();
        let size = content.len() as u64;
        let entry = parse_entry("欢迎.md", content, None, size);
        assert!(entry.aliases.contains(&"首页".to_string()));
        assert!(entry.tags.contains(&"入门".to_string()));
        assert_eq!(entry.headings.len(), 1);
        assert_eq!(entry.outlinks.len(), 1);
    }

    #[test]
    fn incremental_upsert_and_remove() {
        let root = temp_vault("incr");
        write(&root, "a.md", "# A\n\n[[b]] #旧标签\n");
        write(&root, "b.md", "# B\n");
        let mut index = VaultIndex::build(&root);
        assert_eq!(index.backlinks("b.md").len(), 1);

        index.upsert_content("a.md", "# A\n\n改后无链接 #新标签\n");
        assert!(index.backlinks("b.md").is_empty());
        assert!(index.tag_counts().iter().any(|(t, _)| t == "新标签"));
        assert!(!index.tag_counts().iter().any(|(t, _)| t == "旧标签"));

        index.upsert_content("子/c.md", "# C\n\n[[a]]\n");
        assert_eq!(index.backlinks("a.md").len(), 1);
        assert!(index.dirs.contains("子"));
        assert_eq!(index.tree[0].name, "子");

        index.remove("子/c.md");
        assert!(index.backlinks("a.md").is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn link_resolution_ambiguity_is_deterministic() {
        let root = temp_vault("ambig");
        write(&root, "深/更深/同名.md", "# 深\n");
        write(&root, "浅/同名.md", "# 浅\n");
        write(&root, "同名.md", "# 根\n");
        write(&root, "浅/引用.md", "[[同名]] [[浅/同名]] [x](同名.md)\n");
        let index = VaultIndex::build(&root);
        // Exact path wins.
        assert_eq!(
            index.resolve_link("浅/同名", None).as_deref(),
            Some("浅/同名.md")
        );
        // Basename ambiguity: shortest path (root) wins.
        assert_eq!(index.resolve_link("同名", None).as_deref(), Some("同名.md"));
        // Folder-relative md link from 浅/ resolves inside 浅/.
        let out = index.outgoing("浅/引用.md");
        assert!(out.iter().any(|(r, _)| r == "浅/同名.md"), "{out:?}");
        assert!(out.iter().any(|(r, _)| r == "同名.md"), "{out:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn extracts_wiki_and_md_links() {
        let md = "[[目标|别名]] [[目录/目标#锚点]] [文本](目录/另一篇.md#节) [外](https://x.dev) ![图](img.png) [空格](my%20note.md)\n```\n[[代码里]]\n```\n";
        let links = extract_outlinks(md);
        assert_eq!(links.len(), 4, "{links:?}");
        assert_eq!(links[0].alias.as_deref(), Some("别名"));
        assert_eq!(links[1].anchor.as_deref(), Some("锚点"));
        assert_eq!(links[2].kind, LinkKind::Markdown);
        assert_eq!(links[3].target, "my note.md");
    }

    #[test]
    fn rename_rewrites_links_preserving_alias() {
        let root = temp_vault("rename");
        write(&root, "旧名.md", "# 旧\n");
        write(
            &root,
            "引用.md",
            "[[旧名]] [[旧名|显示名]] [[旧名#小节]] [x](旧名.md) [[无关]]\n",
        );
        let index = VaultIndex::build(&root);
        let content = index.note("引用.md").unwrap().content_str().to_string();
        let rewritten =
            rewrite_links_for_rename(&index, "引用.md", &content, "旧名.md", "新名.md").unwrap();
        assert_eq!(
            rewritten,
            "[[新名]] [[新名|显示名]] [[新名#小节]] [x](新名.md) [[无关]]\n"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn xml_doc_indexes_search_backlinks_and_rename() {
        let root = temp_vault("qdoc");
        write(
            &root,
            "项目/富文档.xml",
            "<title>富文档</title>\n<properties>\n  <property name=\"status\">进行中</property>\n  <property name=\"tags\" type=\"list\"><item>富文档</item></property>\n  <property name=\"aliases\" type=\"list\"><item>块演示</item></property>\n</properties>\n<p>块树正文，链接 [[笔记甲]]</p>\n<h1>章节</h1>\n<checkbox done=\"false\">待办事项</checkbox>\n",
        );
        write(
            &root,
            "笔记甲.md",
            "# 甲\n\n引用 [[富文档]] 与 [[块演示]]\n",
        );
        let mut index = VaultIndex::build(&root);
        let entry = index.note("项目/富文档.xml").unwrap();
        assert_eq!(entry.title, "富文档");
        assert!(entry.tags.contains(&"富文档".to_string()));
        assert_eq!(
            entry.props.get("status"),
            Some(&PropValue::Text("进行中".into()))
        );
        assert_eq!(entry.headings.len(), 1);
        assert!(index.qdocs.contains("项目/富文档.xml"));
        // 搜索命中正文与待办投影
        assert!(index
            .search("块树正文", 10)
            .iter()
            .any(|h| h.rel_path == "项目/富文档.xml"));
        assert!(index
            .search("待办事项", 10)
            .iter()
            .any(|h| h.rel_path == "项目/富文档.xml"));
        // 双向链接：md -> xml（标题+别名），xml -> md
        assert_eq!(index.backlinks("项目/富文档.xml").len(), 1);
        assert!(index
            .outgoing("项目/富文档.xml")
            .iter()
            .any(|(r, _)| r == "笔记甲.md"));
        assert_eq!(
            index.resolve_link("富文档", None).as_deref(),
            Some("项目/富文档.xml")
        );
        assert_eq!(
            index.resolve_link("项目/富文档.xml", None).as_deref(),
            Some("项目/富文档.xml")
        );
        // watcher 增量：外部改 .xml
        write(
            &root,
            "项目/富文档.xml",
            "<title>富文档</title>\n<p>改后的正文</p>\n",
        );
        let report = index.reconcile_paths(&[root.join("项目/富文档.xml")], &HashMap::new());
        assert_eq!(report.modified, vec!["项目/富文档.xml".to_string()]);
        assert!(index
            .search("改后的正文", 10)
            .iter()
            .any(|h| h.rel_path == "项目/富文档.xml"));
        // 重命名改引用（md 来源，目标是 .xml）
        let content = index.note("笔记甲.md").unwrap().content_str().to_string();
        let rewritten = rewrite_links_for_rename(
            &index,
            "笔记甲.md",
            &content,
            "项目/富文档.xml",
            "项目/新富文档.xml",
        )
        .unwrap();
        assert!(rewritten.contains("[[新富文档]]"), "{rewritten}");
        // 删除 .xml 条目
        std::fs::remove_file(root.join("项目/富文档.xml")).unwrap();
        let report = index.reconcile_paths(&[root.join("项目/富文档.xml")], &HashMap::new());
        assert_eq!(report.deleted, vec!["项目/富文档.xml".to_string()]);
        assert!(index.note("项目/富文档.xml").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Performance acceptance: synthetic 2000-note Chinese vault.
    /// Run with: cargo test -- --ignored --nocapture index_perf
    #[test]
    #[ignore]
    fn index_perf_2000_notes() {
        let root = temp_vault("perf");
        for i in 0..2000 {
            let dir = format!("分类{}", i % 20);
            let body = format!(
                "---\ntags: [标签{}, 工作]\naliases: [别名{i}]\n---\n\n# 笔记{i}\n\n这是第 {i} 篇中文笔记，讨论插件系统与索引设计。链接 [[笔记{}]] 与 [[分类{}/笔记{}]]。#主题{}\n\n{}\n",
                i % 50,
                (i + 1) % 2000,
                (i + 7) % 20,
                (i + 7) % 2000,
                i % 30,
                "正文段落，包含足够多的中文内容用于全文搜索与字数统计。".repeat(12),
            );
            write(&root, &format!("{dir}/笔记{i}.md"), &body);
        }
        let t0 = std::time::Instant::now();
        let index = VaultIndex::build(&root);
        let build_ms = t0.elapsed().as_millis();
        assert_eq!(index.len(), 2000);

        let t1 = std::time::Instant::now();
        let hits = index.search("插件系统", 50);
        let search_ms = t1.elapsed().as_millis();
        assert_eq!(hits.len(), 50);

        let t2 = std::time::Instant::now();
        let mut index = index;
        index.upsert_content("分类0/笔记0.md", "# 改\n\n[[笔记1]]\n");
        let upsert_ms = t2.elapsed().as_millis();

        let rss_kb = std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find(|l| l.starts_with("VmRSS:"))
                    .and_then(|l| l.split_whitespace().nth(1))
                    .and_then(|v| v.parse::<usize>().ok())
            })
            .unwrap_or(0);
        println!(
            "PERF build={build_ms}ms search={search_ms}ms upsert={upsert_ms}ms approx_index={:.1}MiB rss={:.1}MiB",
            index.approx_memory_bytes() as f64 / 1048576.0,
            rss_kb as f64 / 1024.0
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}

//! Third-party plugin host: trust, approvals and the shared Host API.
//!
//! TSX is the only public plugin track (tsx.rs); declarative packages
//! (declarative.rs) keep running as an internal compatibility track.
//! Both drive the same [`HostSession`] dispatch with the same per-call
//! permission recheck. The former WASM track was removed: a
//! `kind: "wasm"` manifest is refused with a migration message
//! ([`crate::plugin::WASM_MIGRATION_MSG`]).
//!
//! Security model: a vault's plugins never run until (1) the user trusts
//! the vault — the trust switch lives *outside* the vault in the user
//! config dir, keyed by vault path + creation time, so a vault cannot
//! enable its own plugins — and (2) the user approves the exact
//! permission set the manifest declares. Approvals are also stored
//! outside the vault; if a later manifest asks for more, approval is
//! required again. Installation never auto-enables.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::base::{self, BaseDef, Filter, NoteData};
use crate::plugin::{Manifest, Permission, PluginKind};
use crate::properties::{self, PropType, PropValue};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct DiscoveredPlugin {
    pub dir: PathBuf,
    /// Folder name (used as id hint when the manifest is unreadable).
    pub folder: String,
    pub manifest: Option<Manifest>,
    /// Why this plugin cannot load (bad manifest, removed track, …).
    pub error: Option<String>,
}

impl DiscoveredPlugin {
    pub fn id(&self) -> &str {
        self.manifest
            .as_ref()
            .map(|m| m.id.as_str())
            .unwrap_or(&self.folder)
    }
}

pub fn plugins_dir(vault_root: &Path) -> PathBuf {
    vault_root.join(".obnote").join("plugins")
}

/// Scan `<vault>/.obnote/plugins/*/`. Broken entries are reported with a
/// reason (settings page greys them out) — discovery never fails hard.
pub fn discover(vault_root: &Path) -> Vec<DiscoveredPlugin> {
    let dir = plugins_dir(vault_root);
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return out;
    };
    let mut folders: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    folders.sort();
    for folder_path in folders {
        let folder = folder_path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut discovered = DiscoveredPlugin {
            dir: folder_path.clone(),
            folder: folder.clone(),
            manifest: None,
            error: None,
        };
        match std::fs::read_to_string(folder_path.join("manifest.json")) {
            Err(_) => discovered.error = Some("缺少 manifest.json".into()),
            Ok(text) => match serde_json::from_str::<Manifest>(&text) {
                Err(err) => {
                    discovered.error = Some(format!("manifest 解析失败：{err}"));
                }
                Ok(manifest) => {
                    if manifest.id != folder {
                        discovered.error = Some(format!(
                            "manifest id（{}）与文件夹名（{}）不一致",
                            manifest.id, folder
                        ));
                    } else if let Err(err) = manifest.validate(APP_VERSION) {
                        discovered.error = Some(err);
                    } else if manifest.kind == PluginKind::Declarative {
                        // Declarative plugins ship plugin.json (action
                        // DSL) instead of code; validate it at discovery
                        // so a broken package greys out with a reason.
                        match std::fs::read_to_string(folder_path.join("plugin.json")) {
                            Err(_) => discovered.error = Some("缺少 plugin.json".into()),
                            Ok(text) => {
                                if let Err(err) =
                                    crate::declarative::validate_package(&manifest, &text)
                                {
                                    discovered.error = Some(err);
                                }
                            }
                        }
                    } else if manifest.kind == PluginKind::Tsx {
                        // TSX packages ship main.tsx (+ flat sibling
                        // modules); transpile-validate at discovery
                        // so syntax errors grey out with file:line:col.
                        match crate::tsx::discover_validate(&manifest, &folder_path) {
                            Ok(()) => {}
                            Err(err) => discovered.error = Some(err),
                        }
                    } else {
                        // kind: "wasm" — validate() above already
                        // refuses it; keep the migration message here
                        // too so discovery never loads it by accident.
                        discovered.error = Some(crate::plugin::WASM_MIGRATION_MSG.into());
                    }
                    discovered.manifest = Some(manifest);
                }
            },
        }
        out.push(discovered);
    }
    out
}

// ---------------------------------------------------------------------------
// Trust + approvals (stored outside the vault)
// ---------------------------------------------------------------------------

/// Approved network scope for one plugin: the exact domain list and
/// local-network flag the user saw in the approval dialog. A manifest
/// that later expands either requires fresh approval.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkScope {
    #[serde(default)]
    pub domains: Vec<String>,
    #[serde(default)]
    pub allow_local: bool,
}

impl NetworkScope {
    pub fn of(manifest: &Manifest) -> NetworkScope {
        NetworkScope {
            domains: crate::plugin_api::validate_network_domains(&manifest.network_domains)
                .unwrap_or_else(|_| manifest.network_domains.clone()),
            allow_local: manifest.allow_local_network,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VaultTrust {
    /// Vault directory creation time (secs); a recreated vault at the
    /// same path does not inherit trust.
    pub created: u64,
    pub trusted: bool,
    /// plugin id -> approved permission set.
    #[serde(default)]
    pub approvals: BTreeMap<String, Vec<Permission>>,
    /// plugin id -> approved network scope (only meaningful when the
    /// network permission was approved).
    #[serde(default)]
    pub network_scopes: BTreeMap<String, NetworkScope>,
    /// plugin id -> permissions the user explicitly revoked after
    /// approval. Distinct from "never approved": a revoked grant
    /// does not block loading (the plugin keeps running), but every
    /// host call needing it is denied per-call. Legacy records
    /// without this field migrate as "nothing revoked" (the old
    /// whole-package approval becomes per-item all-on).
    #[serde(default)]
    pub revoked: BTreeMap<String, Vec<Permission>>,
    /// plugin id -> manifest network scope at approval time (the
    /// ceiling). The live scope may be user-narrowed below it; a
    /// manifest that later exceeds the ceiling needs re-approval.
    #[serde(default)]
    pub network_ceilings: BTreeMap<String, NetworkScope>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct TrustFile {
    #[serde(default)]
    vaults: BTreeMap<String, VaultTrust>,
}

pub fn user_config_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("OBNOTE_CONFIG_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join("Library/Application Support/obnote");
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join("obnote");
        }
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("obnote");
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".config/obnote")
}

fn vault_created_secs(vault_root: &Path) -> u64 {
    std::fs::metadata(vault_root)
        .and_then(|m| m.created().or_else(|_| m.modified()))
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn vault_key(vault_root: &Path) -> String {
    std::fs::canonicalize(vault_root)
        .unwrap_or_else(|_| vault_root.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

/// Trust/approval store at `<user-config>/obnote/trusted-vaults.json`.
pub struct TrustStore {
    path: PathBuf,
    file: TrustFile,
}

impl TrustStore {
    pub fn load() -> TrustStore {
        Self::load_from(user_config_dir().join("trusted-vaults.json"))
    }

    pub fn load_from(path: PathBuf) -> TrustStore {
        let file = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        TrustStore { path, file }
    }

    fn save(&self) {
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(&self.file) {
            let tmp = self.path.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &self.path);
            }
        }
    }

    /// Current trust record for a vault; a creation-time mismatch (vault
    /// deleted and recreated at the same path) resets to untrusted.
    pub fn trust_for(&self, vault_root: &Path) -> VaultTrust {
        let key = vault_key(vault_root);
        match self.file.vaults.get(&key) {
            Some(record) if record.created == vault_created_secs(vault_root) => record.clone(),
            _ => VaultTrust {
                created: vault_created_secs(vault_root),
                trusted: false,
                approvals: BTreeMap::new(),
                network_scopes: BTreeMap::new(),
                revoked: BTreeMap::new(),
                network_ceilings: BTreeMap::new(),
            },
        }
    }

    pub fn set_trusted(&mut self, vault_root: &Path, trusted: bool) {
        let key = vault_key(vault_root);
        let created = vault_created_secs(vault_root);
        let record = self.file.vaults.entry(key).or_default();
        if record.created != created {
            *record = VaultTrust::default();
            record.created = created;
        }
        record.trusted = trusted;
        self.save();
    }

    /// Approve the exact permission set + network scope a manifest
    /// declares (what the approval dialog showed).
    pub fn approve_manifest(&mut self, vault_root: &Path, manifest: &Manifest) {
        let key = vault_key(vault_root);
        let created = vault_created_secs(vault_root);
        let record = self.file.vaults.entry(key).or_default();
        if record.created != created {
            *record = VaultTrust::default();
            record.created = created;
        }
        record
            .approvals
            .insert(manifest.id.clone(), manifest.permissions.clone());
        record.revoked.remove(&manifest.id);
        if manifest.permissions.contains(&Permission::Network) {
            record
                .network_scopes
                .insert(manifest.id.clone(), NetworkScope::of(manifest));
            record
                .network_ceilings
                .insert(manifest.id.clone(), NetworkScope::of(manifest));
        } else {
            record.network_scopes.remove(&manifest.id);
            record.network_ceilings.remove(&manifest.id);
        }
        self.save();
    }

    fn record_mut(&mut self, vault_root: &Path) -> &mut VaultTrust {
        let key = vault_key(vault_root);
        let created = vault_created_secs(vault_root);
        let record = self.file.vaults.entry(key).or_default();
        if record.created != created {
            *record = VaultTrust::default();
            record.created = created;
        }
        record
    }

    /// Revoke one previously approved permission. The plugin keeps
    /// loading; host calls needing the permission are denied.
    pub fn revoke_permission(
        &mut self,
        vault_root: &Path,
        plugin_id: &str,
        permission: Permission,
    ) {
        let record = self.record_mut(vault_root);
        if let Some(approved) = record.approvals.get_mut(plugin_id) {
            approved.retain(|p| *p != permission);
        }
        let revoked = record.revoked.entry(plugin_id.to_string()).or_default();
        if !revoked.contains(&permission) {
            revoked.push(permission);
        }
        self.save();
    }

    /// Restore one revoked permission (re-approve just that item).
    pub fn restore_permission(
        &mut self,
        vault_root: &Path,
        plugin_id: &str,
        permission: Permission,
    ) {
        let record = self.record_mut(vault_root);
        if let Some(revoked) = record.revoked.get_mut(plugin_id) {
            revoked.retain(|p| *p != permission);
        }
        let approved = record.approvals.entry(plugin_id.to_string()).or_default();
        if !approved.contains(&permission) {
            approved.push(permission);
        }
        self.save();
    }

    /// Narrow (or restore) the approved network scope: drop one
    /// domain, or turn allow-local off/on within the manifest's
    /// declared ceiling. Never widens beyond `manifest`.
    pub fn set_network_scope(
        &mut self,
        vault_root: &Path,
        manifest: &Manifest,
        scope: NetworkScope,
    ) {
        let ceiling = NetworkScope::of(manifest);
        let narrowed = NetworkScope {
            domains: scope
                .domains
                .into_iter()
                .filter(|d| ceiling.domains.contains(d))
                .collect(),
            allow_local: scope.allow_local && ceiling.allow_local,
        };
        let record = self.record_mut(vault_root);
        record.network_scopes.insert(manifest.id.clone(), narrowed);
        self.save();
    }

    pub fn approve(&mut self, vault_root: &Path, plugin_id: &str, permissions: &[Permission]) {
        let key = vault_key(vault_root);
        let created = vault_created_secs(vault_root);
        let record = self.file.vaults.entry(key).or_default();
        if record.created != created {
            *record = VaultTrust::default();
            record.created = created;
        }
        record
            .approvals
            .insert(plugin_id.to_string(), permissions.to_vec());
        self.save();
    }
}

/// Permissions in `manifest` not covered by a previous approval.
pub fn unapproved_permissions(
    manifest: &Manifest,
    approved: Option<&Vec<Permission>>,
) -> Vec<Permission> {
    manifest
        .permissions
        .iter()
        .filter(|p| !approved.map(|a| a.contains(p)).unwrap_or(false))
        .copied()
        .collect()
}

/// True when the manifest needs (re-)approval: unapproved permissions,
/// or a network scope that differs from the approved one (domain list
/// expanded/changed, local-network newly requested, or a legacy
/// approval recorded before scopes existed).
/// Permissions neither approved nor explicitly revoked: these are
/// what still needs the approval dialog. Revoked items were decided
/// by the user and must not re-trigger whole-package approval.
pub fn pending_permissions(manifest: &Manifest, trust: &VaultTrust) -> Vec<Permission> {
    let revoked = trust.revoked.get(&manifest.id);
    unapproved_permissions(manifest, trust.approvals.get(&manifest.id))
        .into_iter()
        .filter(|p| !revoked.map(|r| r.contains(p)).unwrap_or(false))
        .collect()
}

/// True when the approved network scope exceeds what the manifest
/// now declares (scope expansion). A user-narrowed scope (subset of
/// the manifest) is fine and does not need re-approval.
pub fn network_scope_expanded(manifest: &Manifest, trust: &VaultTrust) -> bool {
    if !manifest.permissions.contains(&Permission::Network) {
        return false;
    }
    // Network revoked outright: no scope decision pending.
    if trust
        .revoked
        .get(&manifest.id)
        .map(|r| r.contains(&Permission::Network))
        .unwrap_or(false)
    {
        return false;
    }
    // Legacy records have no ceiling: fall back to the approved
    // scope itself (pre-narrowing records always equalled it).
    let approved_ceiling = trust
        .network_ceilings
        .get(&manifest.id)
        .or_else(|| trust.network_scopes.get(&manifest.id));
    match approved_ceiling {
        Some(approved) => {
            let now = NetworkScope::of(manifest);
            now.domains.iter().any(|d| !approved.domains.contains(d))
                || (now.allow_local && !approved.allow_local)
        }
        None => true,
    }
}

pub fn needs_approval(manifest: &Manifest, trust: &VaultTrust) -> bool {
    !pending_permissions(manifest, trust).is_empty() || network_scope_expanded(manifest, trust)
}

/// Effective grants handed to a runtime: manifest ∩ approved, with
/// the (possibly user-narrowed) network scope. This is what per-call
/// recheck enforces, so revoking one item denies exactly that item
/// across TSX / declarative-compat / Agent entry points.
#[derive(Debug, Clone)]
pub struct PluginGrants {
    pub permissions: Vec<Permission>,
    pub net_scope: Option<NetworkScope>,
}

impl PluginGrants {
    /// Full manifest grants (trial runs, tests, AI-generation dry-run).
    pub fn of_manifest(manifest: &Manifest) -> PluginGrants {
        PluginGrants {
            permissions: manifest.permissions.clone(),
            net_scope: Some(NetworkScope::of(manifest)),
        }
    }

    pub fn effective(manifest: &Manifest, trust: &VaultTrust) -> PluginGrants {
        let approved = trust.approvals.get(&manifest.id);
        PluginGrants {
            permissions: manifest
                .permissions
                .iter()
                .filter(|p| approved.map(|a| a.contains(p)).unwrap_or(false))
                .copied()
                .collect(),
            net_scope: trust.network_scopes.get(&manifest.id).cloned(),
        }
    }

    pub fn net_policy(&self, manifest: &Manifest) -> crate::plugin_api::NetPolicy {
        match &self.net_scope {
            Some(scope) => crate::plugin_api::NetPolicy {
                allowed_domains: scope.domains.clone(),
                allow_local: scope.allow_local,
            },
            None => net_policy_of(manifest),
        }
    }
}

/// Gate every load passes through: restricted mode, enablement, approval.
pub fn can_load(trust: &VaultTrust, enabled: bool, manifest: &Manifest) -> Result<(), String> {
    if !trust.trusted {
        return Err("受限模式：此 Vault 未受信任，第三方插件代码不会运行".into());
    }
    if !enabled {
        return Err("插件未启用".into());
    }
    let missing = pending_permissions(manifest, trust);
    if !missing.is_empty() {
        return Err(format!(
            "权限待审批：{}",
            missing
                .iter()
                .map(|p| p.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if network_scope_expanded(manifest, trust) {
        return Err("网络范围待审批：域名列表或本地网络访问超出已批准范围".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Host API context + effects
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct NoteInfo {
    pub path: String,
    pub title: String,
    pub word_count: usize,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ActiveNote {
    pub path: String,
    pub title: String,
    pub selection: String,
}

/// Snapshot the app hands the host before each plugin entry call. Writes
/// come back as [`Effect`]s so the app applies them through vaultfs +
/// index + editor on the UI thread (single-writer discipline).
/// One vault.search hit (host fills via the resident index).
#[derive(Debug, Clone)]
pub struct SearchHitLite {
    pub path: String,
    pub title: String,
    pub hits: usize,
    pub snippet: String,
}

#[derive(Clone, Default)]
pub struct HostContext {
    pub notes: Vec<NoteInfo>,
    pub contents: HashMap<String, String>,
    pub active: Option<ActiveNote>,
    /// Typed-property snapshot for `data.query` (P2 data layer).
    pub data_notes: Vec<NoteData>,
    /// User AI provider config for `ai.complete` (P3). The key stays in
    /// host memory; plugins only receive completion text.
    pub ai_config: Option<crate::ai::AiConfig>,
    /// Clipboard text snapshot taken on the UI thread right before a
    /// command/event entry call. None in render paths: clipboard.read
    /// is refused there so rendering can never exfiltrate it.
    pub clipboard: Option<String>,
    /// Resident-index search closure for `vault.search`
    /// (query, limit) -> hits. None in trial runs.
    pub search: Option<std::sync::Arc<dyn Fn(&str, usize) -> Vec<SearchHitLite> + Send + Sync>>,
    /// App language ("zh" | "en") for plugin localizations.
    pub language: String,
    /// Serialized XML of the active `.xml` rich document (including
    /// unsaved in-editor state), for `editor.getBlocks` / block
    /// writes. None when the active note is `.md` or absent.
    pub active_xml: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Notice(String),
    Log(String),
    InsertText(String),
    ReplaceSelection(String),
    SetCursor {
        offset: Option<usize>,
        line: Option<usize>,
        column: Option<usize>,
    },
    CreateNote {
        path: String,
        content: String,
    },
    UpdateNote {
        path: String,
        content: String,
    },
    /// Move to vault .trash (recoverable), like UI delete.
    DeleteNote {
        path: String,
    },
    /// Rename with link rewriting, like UI rename.
    RenameNote {
        from: String,
        to: String,
    },
    SetStatus(String),
    OpenNote {
        path: String,
        new_tab: bool,
    },
    OpenView {
        view_id: String,
    },
    SetViewTitle {
        view_id: String,
        title: String,
        icon: Option<String>,
    },
    ClipboardWrite(String),
    /// One validated block operation on an `.xml` rich document:
    /// `xml` is the full new serialization computed at dispatch
    /// time; the app lands it atomically only if the file still
    /// hashes to `base_hash` (no clobbering edits made since).
    /// Agent-triggered writes are quarantined into a block
    /// ChangeSet built from `op` + projection diff instead.
    BlockWrite {
        path: String,
        xml: String,
        base_hash: u64,
        op: Value,
        summary: String,
    },
}

struct HostState {
    vault_root: PathBuf,
    plugin_dir: PathBuf,
    plugin_id: String,
    localizations: crate::plugin::Localizations,
    permissions: Vec<Permission>,
    net_policy: crate::plugin_api::NetPolicy,
    net_limiter: crate::plugin_api::RateLimiter,
    clipboard_limiter: crate::plugin_api::RateLimiter,
    usage: Vec<crate::plugin_api::UsageEntry>,
    ctx: HostContext,
    effects: Vec<Effect>,
    /// ai.complete rate limit: (window start, calls in window).
    ai_calls: (std::time::Instant, u32),
    /// Streaming sink for ai.complete `onChunk` (TSX worker jobs):
    /// each provider text delta is forwarded as it arrives. None
    /// for synchronous/declarative calls (chunks array only).
    ai_stream: Option<std::sync::mpsc::Sender<String>>,
    /// Cancellation reason for an in-flight ai.complete:
    /// 0 = running, 1 = plugin cancelled (handle.cancel()),
    /// 2 = timeout. Shared with the TSX runtime so cancel works
    /// while the worker thread is inside the provider call.
    ai_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicU8>>,
    /// Trial/preview mode: writes are captured as effects only,
    /// storage.set does not persist, ai.complete returns mock text,
    /// secrets.get returns null (trial never reads real secrets).
    dry_run: bool,
    /// System-keychain store for `secrets.*` (namespace forced to
    /// `plugin.<id>` in dispatch).
    secrets: std::sync::Arc<dyn crate::secrets::SecretStore>,
}

/// Host-call session shared by the TSX runtime and the declarative
/// compatibility interpreter: same dispatch, same per-call permission
/// recheck, same effects.
pub struct HostSession {
    state: HostState,
}

impl HostSession {
    /// Full-manifest grants (trial runs/tests). Real loads use
    /// `new_with_grants` with the effective approved set.
    #[allow(dead_code)]
    pub fn new(
        vault_root: &Path,
        plugin_dir: &Path,
        manifest: &Manifest,
        ctx: HostContext,
        dry_run: bool,
    ) -> HostSession {
        Self::new_with_grants(
            vault_root,
            plugin_dir,
            manifest,
            ctx,
            dry_run,
            &PluginGrants::of_manifest(manifest),
        )
    }

    pub fn new_with_grants(
        vault_root: &Path,
        plugin_dir: &Path,
        manifest: &Manifest,
        ctx: HostContext,
        dry_run: bool,
        grants: &PluginGrants,
    ) -> HostSession {
        HostSession {
            state: HostState {
                vault_root: vault_root.to_path_buf(),
                plugin_dir: plugin_dir.to_path_buf(),
                plugin_id: manifest.id.clone(),
                localizations: manifest.contributes.localizations.clone(),
                permissions: grants.permissions.clone(),
                net_policy: grants.net_policy(manifest),
                net_limiter: crate::plugin_api::RateLimiter::new(60),
                clipboard_limiter: crate::plugin_api::RateLimiter::new(30),
                usage: Vec::new(),
                ctx,
                effects: Vec::new(),
                ai_calls: (std::time::Instant::now(), 0),
                ai_stream: None,
                ai_cancel: None,
                dry_run,
                secrets: crate::secrets::default_store(),
            },
        }
    }

    /// One host API call; returns the `{ok, result|error}` envelope.
    pub fn call(&mut self, method: &str, params: Value) -> Value {
        dispatch(
            &mut self.state,
            &json!({"method": method, "params": params}),
        )
    }

    /// Wire streaming + cancellation for one ai.complete worker
    /// job (see HostState fields). Called by the TSX runtime
    /// before `call`; the sink closes when the session drops,
    /// which is how the forwarder knows the stream ended.
    /// Inject a secret store (tests use MemoryStore so they never
    /// touch the developer's real keychain).
    #[allow(dead_code)]
    pub fn set_secret_store(&mut self, store: std::sync::Arc<dyn crate::secrets::SecretStore>) {
        self.state.secrets = store;
    }

    pub fn set_ai_stream(
        &mut self,
        sink: Option<std::sync::mpsc::Sender<String>>,
        cancel: Option<std::sync::Arc<std::sync::atomic::AtomicU8>>,
    ) {
        self.state.ai_stream = sink;
        self.state.ai_cancel = cancel;
    }

    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.state.effects)
    }

    pub fn take_usage(&mut self) -> Vec<crate::plugin_api::UsageEntry> {
        std::mem::take(&mut self.state.usage)
    }

    /// Declarative plugins create a session per entry call; the
    /// rate limiters live on the plugin so windows persist.
    pub fn set_limiters(
        &mut self,
        net: crate::plugin_api::RateLimiter,
        clipboard: crate::plugin_api::RateLimiter,
        ai_calls: (std::time::Instant, u32),
    ) {
        self.state.net_limiter = net;
        self.state.clipboard_limiter = clipboard;
        self.state.ai_calls = ai_calls;
    }

    pub fn take_limiters(
        &mut self,
    ) -> (
        crate::plugin_api::RateLimiter,
        crate::plugin_api::RateLimiter,
        (std::time::Instant, u32),
    ) {
        (
            std::mem::replace(
                &mut self.state.net_limiter,
                crate::plugin_api::RateLimiter::new(60),
            ),
            std::mem::replace(
                &mut self.state.clipboard_limiter,
                crate::plugin_api::RateLimiter::new(30),
            ),
            std::mem::replace(&mut self.state.ai_calls, (std::time::Instant::now(), 0)),
        )
    }
}

/// Network policy from the (approved) manifest declaration.
pub fn net_policy_of(manifest: &Manifest) -> crate::plugin_api::NetPolicy {
    crate::plugin_api::NetPolicy {
        allowed_domains: crate::plugin_api::validate_network_domains(&manifest.network_domains)
            .unwrap_or_default(),
        allow_local: manifest.allow_local_network,
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn err_response(code: &str, message: impl Into<String>) -> Value {
    json!({"ok": false, "error": {"code": code, "message": message.into()}})
}

/// Permission a host method needs, from the contract table
/// (docs/contract.json → src/contract_gen.rs). Unknown methods and
/// no-permission methods both return None here; dispatch still
/// refuses unknown methods by name.
pub fn required_permission(method: &str) -> Option<Permission> {
    crate::contract_gen::HOST_METHOD_PERMISSIONS
        .iter()
        .find(|(name, _)| *name == method)
        .and_then(|(_, perm)| *perm)
}

/// Validate a plugin-supplied note path: confined, `.md`, not in a hidden
/// config directory. Returns the normalized vault-relative path.
pub fn checked_note_path(raw: &str) -> Result<String, String> {
    let rel = crate::vaultfs::normalize_rel(raw)?;
    if rel.starts_with(".obnote/") || rel.starts_with(".obsidian/") || rel == ".obnote" {
        return Err("不允许访问配置目录".into());
    }
    if !rel.ends_with(".md") && !rel.ends_with(".xml") {
        return Err("只允许 .md 笔记或 .xml 富文档路径".into());
    }
    Ok(rel)
}

/// `.xml` 原始内容 -> Markdown 形投影；.md 原样。解析失败时
/// 原样返回（读方至少看到文件真相，不假装）。
pub fn projection_of(rel: &str, raw: String) -> String {
    if rel.ends_with(".xml") {
        crate::qdoc_index::extract(&raw)
            .map(|ex| ex.projection)
            .unwrap_or(raw)
    } else {
        raw
    }
}

/// Methods recorded in the permission-usage log (settings page).
/// Details never contain bodies, clipboard text, or credentials.
fn usage_detail(method: &str, params: &Value, response: &Value) -> Option<String> {
    let ok = response
        .get("ok")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let err = response
        .pointer("/error/message")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let detail = match method {
        "net.fetch" | "network.fetch" => {
            let url = params.get("url").and_then(|u| u.as_str()).unwrap_or("");
            let host = crate::plugin_api::validate_fetch_url(
                url,
                &crate::plugin_api::NetPolicy {
                    allowed_domains: Vec::new(),
                    allow_local: true,
                },
            )
            .map(|u| u.host)
            .unwrap_or_else(|_| "(非法 URL)".into());
            let verb = params
                .get("method")
                .and_then(|m| m.as_str())
                .unwrap_or("GET")
                .to_uppercase();
            if ok {
                let status = response
                    .pointer("/result/status")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                format!("{verb} {host} → {status}")
            } else {
                format!("{verb} {host} 拒绝/失败：{err}")
            }
        }
        "clipboard.read" => {
            if ok {
                let len = response
                    .pointer("/result/text")
                    .and_then(|v| v.as_str())
                    .map(|t| t.len())
                    .unwrap_or(0);
                format!("读取剪贴板（{len} 字节）")
            } else {
                format!("读取剪贴板拒绝：{err}")
            }
        }
        "clipboard.write" => {
            let len = params
                .get("text")
                .and_then(|v| v.as_str())
                .map(|t| t.len())
                .unwrap_or(0);
            if ok {
                format!("写入剪贴板（{len} 字节）")
            } else {
                format!("写入剪贴板拒绝：{err}")
            }
        }
        "secrets.get" | "secrets.set" | "secrets.delete" => {
            let key = params.get("key").and_then(|k| k.as_str()).unwrap_or("");
            if ok {
                format!("{method} {key}")
            } else {
                format!("{method} {key} 拒绝/失败：{err}")
            }
        }
        "ai.complete" | "ai.invoke" => {
            if ok {
                "AI 补全成功".into()
            } else {
                format!("AI 补全失败：{err}")
            }
        }
        "editor.insertBlock" | "editor.updateBlock" | "editor.deleteBlock" | "editor.moveBlock" => {
            if ok {
                format!("{method} 成功")
            } else {
                format!("{method} 拒绝：{err}")
            }
        }
        "vault.deleteNote" | "vault.renameNote" => {
            let path = params
                .get("path")
                .or_else(|| params.get("from"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if ok {
                format!("{method} {path}")
            } else {
                format!("{method} {path} 拒绝：{err}")
            }
        }
        _ => return None,
    };
    Some(detail)
}

/// Active document as block-addressable XML, or the error envelope
/// to return: `.md` (or no) active note is `not_block_document`.
fn active_block_xml(state: &HostState) -> Result<(String, String), Value> {
    let Some(active) = &state.ctx.active else {
        return Err(err_response(
            "not_block_document",
            "当前没有打开的富文档（.xml）；块 API 只适用于 .xml 文档",
        ));
    };
    if !active.path.ends_with(".xml") {
        return Err(err_response(
            "not_block_document",
            format!(
                "当前文档 {} 不是富文档（.xml）；.md 请用 editor.insertText 等文本 API",
                active.path
            ),
        ));
    }
    if let Some(xml) = &state.ctx.active_xml {
        return Ok((active.path.clone(), xml.clone()));
    }
    // Fallback: read from disk (trial runs / stale context).
    match crate::vaultfs::confined_path(&state.vault_root, &active.path)
        .and_then(|p| std::fs::read_to_string(&p).map_err(|e| format!("读取失败：{e}")))
    {
        Ok(xml) => Ok((active.path.clone(), xml)),
        Err(e) => Err(err_response("not_found", e)),
    }
}

fn dispatch(state: &mut HostState, request: &Value) -> Value {
    let method = request
        .get("method")
        .and_then(|m| m.as_str())
        .unwrap_or("")
        .to_string();
    let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
    let response = dispatch_inner(state, request);
    if let Some(detail) = usage_detail(&method, &params, &response) {
        let ok = response
            .get("ok")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        state.usage.push(crate::plugin_api::UsageEntry {
            plugin: state.plugin_id.clone(),
            method,
            ok,
            detail,
            unix_secs: unix_now(),
        });
    }
    response
}

fn dispatch_inner(state: &mut HostState, request: &Value) -> Value {
    let method = request.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
    if let Some(needed) = required_permission(method) {
        if !state.permissions.contains(&needed) {
            return err_response(
                "permission_denied",
                format!("未批准权限 {}，拒绝 {method}", needed.as_str()),
            );
        }
    }
    let ok = |result: Value| json!({"ok": true, "result": result});
    match method {
        "vault.listNotes" => ok(json!({
            "notes": state.ctx.notes.iter().map(|n| json!({
                "path": n.path, "title": n.title,
                "wordCount": n.word_count, "tags": n.tags,
            })).collect::<Vec<_>>()
        })),
        "vault.readNote" => {
            let raw = params.get("path").and_then(|p| p.as_str()).unwrap_or("");
            match checked_note_path(raw) {
                Err(e) => err_response("invalid_path", e),
                Ok(rel) => {
                    if let Some(content) = state.ctx.contents.get(&rel) {
                        return ok(json!({"path": rel, "content": content}));
                    }
                    match crate::vaultfs::confined_path(&state.vault_root, &rel).and_then(|p| {
                        std::fs::read_to_string(&p).map_err(|e| format!("读取失败：{e}"))
                    }) {
                        // .xml 读到的是 Markdown 形投影（qdoc_index），
                        // updateNote 只翻译属性/待办勾选写回。
                        Ok(content) => {
                            ok(json!({"path": rel, "content": projection_of(&rel, content)}))
                        }
                        Err(e) => err_response("not_found", e),
                    }
                }
            }
        }
        "vault.createNote" | "vault.updateNote" => {
            let raw = params.get("path").and_then(|p| p.as_str()).unwrap_or("");
            let content = params
                .get("content")
                .and_then(|c| c.as_str())
                .unwrap_or("")
                .to_string();
            match checked_note_path(raw) {
                Err(e) => err_response("invalid_path", e),
                Ok(rel) => {
                    if method == "vault.createNote" && rel.ends_with(".xml") {
                        return err_response(
                            "invalid_path",
                            "不能以文本新建富文档，请用「新建富文档」".to_string(),
                        );
                    }
                    if method == "vault.createNote" {
                        state.effects.push(Effect::CreateNote {
                            path: rel.clone(),
                            content,
                        });
                    } else {
                        state.effects.push(Effect::UpdateNote {
                            path: rel.clone(),
                            content,
                        });
                    }
                    ok(json!({"path": rel, "queued": true}))
                }
            }
        }
        "data.query" => {
            // source: {kind:"sqlite", path, table?} queries a qbase
            // 多维表 instead of notes (apiVersion 1.2; vault:read
            // already rechecked by the contract table above).
            if params.get("source").is_some() {
                return match crate::qbase_query::query_qbase(&state.vault_root, &params) {
                    Ok(out) => ok(out),
                    Err(e) => err_response("invalid_params", e),
                };
            }
            // params: {filter?: "<expr>", folder?: "项目", tag?: "x", limit?: 50}
            let mut filters: Vec<Filter> = Vec::new();
            if let Some(expr) = params.get("filter").and_then(|f| f.as_str()) {
                if !expr.trim().is_empty() {
                    filters.push(Filter::Expr(expr.to_string()));
                }
            }
            if let Some(folder) = params.get("folder").and_then(|f| f.as_str()) {
                filters.push(Filter::Expr(format!(
                    "file.inFolder({})",
                    serde_json::to_string(folder).unwrap_or_default()
                )));
            }
            if let Some(tag) = params.get("tag").and_then(|f| f.as_str()) {
                filters.push(Filter::Expr(format!(
                    "file.hasTag({})",
                    serde_json::to_string(tag.trim_start_matches('#')).unwrap_or_default()
                )));
            }
            // computed: {名: 公式表达式}，可含 rollup/lookup/related，
            // 结果逐笔记放进 computed 字段（relation/rollup 暴露给插件）
            let computed: Vec<(String, String)> = params
                .get("computed")
                .and_then(|c| c.as_object())
                .map(|obj| {
                    obj.iter()
                        .filter_map(|(k, v)| v.as_str().map(|expr| (k.clone(), expr.to_string())))
                        .take(32)
                        .collect()
                })
                .unwrap_or_default();
            let def = BaseDef {
                filters: if filters.is_empty() {
                    None
                } else {
                    Some(Filter::And(filters))
                },
                formulas: computed.clone(),
                display_names: BTreeMap::new(),
                relations: BTreeMap::new(),
                views: Vec::new(),
                ..Default::default()
            };
            let limit = params
                .get("limit")
                .and_then(|l| l.as_u64())
                .unwrap_or(100)
                .min(1000) as usize;
            let offset = params
                .get("offset")
                .and_then(|l| l.as_u64())
                .unwrap_or(0)
                .min(100_000) as usize;
            // sort: "title" | "path" | "mtime" | "ctime" | "size" |
            // a property name; order: "asc" (default) | "desc".
            let sort_key = params
                .get("sort")
                .and_then(|v| v.as_str())
                .unwrap_or("path")
                .to_string();
            let desc = params.get("order").and_then(|v| v.as_str()) == Some("desc");
            let mut matched: Vec<&NoteData> = state
                .ctx
                .data_notes
                .iter()
                .filter(|n| base::matches_in(&def, n, Some(&state.ctx.data_notes)))
                .collect();
            let total = matched.len();
            matched.sort_by(|a, b| {
                let ord = match sort_key.as_str() {
                    "title" => a.title.cmp(&b.title),
                    "path" => a.rel_path.cmp(&b.rel_path),
                    "mtime" => a.mtime.cmp(&b.mtime),
                    "ctime" => a.ctime.cmp(&b.ctime),
                    "size" => a.size.cmp(&b.size),
                    prop => prop_sort_key(a.props.get(prop))
                        .partial_cmp(&prop_sort_key(b.props.get(prop)))
                        .unwrap_or(std::cmp::Ordering::Equal),
                };
                let ord = ord.then_with(|| a.rel_path.cmp(&b.rel_path));
                if desc {
                    ord.reverse()
                } else {
                    ord
                }
            });
            let all_notes = &state.ctx.data_notes;
            let notes: Vec<Value> = matched
                .into_iter()
                .skip(offset)
                .take(limit)
                .map(|n| {
                    let mut row = json!({
                        "path": n.rel_path,
                        "title": n.title,
                        "tags": n.tags,
                        "properties": props_to_json(&n.props),
                    });
                    if !computed.is_empty() {
                        let mut map = serde_json::Map::new();
                        for (name, _) in &computed {
                            let value = base::cell_value_in(
                                &def,
                                n,
                                &format!("formula.{name}"),
                                Some(all_notes),
                            );
                            map.insert(name.clone(), prop_to_json(&value));
                        }
                        row["computed"] = Value::Object(map);
                    }
                    row
                })
                .collect();
            ok(json!({"notes": notes, "total": total}))
        }
        "data.getProperties" => {
            let raw = params.get("path").and_then(|p| p.as_str()).unwrap_or("");
            match checked_note_path(raw) {
                Err(e) => err_response("invalid_path", e),
                Ok(rel) => match state.ctx.data_notes.iter().find(|n| n.rel_path == rel) {
                    Some(note) => ok(json!({
                        "path": rel,
                        "properties": props_to_json(&note.props),
                    })),
                    None => err_response("not_found", format!("笔记不存在：{rel}")),
                },
            }
        }
        "data.setProperty" => {
            // params: {path, key, value} — value JSON type picks the
            // property type; null removes the property. The write goes
            // through the same UpdateNote effect (conflict banner for
            // dirty open notes), and properties::set_property only
            // rewrites that key's line.
            let raw = params.get("path").and_then(|p| p.as_str()).unwrap_or("");
            let key = params
                .get("key")
                .and_then(|k| k.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let value = params.get("value").cloned().unwrap_or(Value::Null);
            match checked_note_path(raw) {
                Err(e) => err_response("invalid_path", e),
                Ok(rel) => {
                    let content = state.ctx.contents.get(&rel).cloned().or_else(|| {
                        crate::vaultfs::confined_path(&state.vault_root, &rel)
                            .ok()
                            .and_then(|p| std::fs::read_to_string(p).ok())
                            .map(|raw| projection_of(&rel, raw))
                    });
                    match content {
                        None => err_response("not_found", format!("笔记不存在：{rel}")),
                        Some(content) => {
                            let updated = if value.is_null() {
                                properties::remove_property(&content, &key)
                            } else {
                                json_value_to_yaml(&key, &value).and_then(|yaml| {
                                    properties::set_property(&content, &key, &yaml)
                                })
                            };
                            match updated {
                                Ok(new_content) => {
                                    state.effects.push(Effect::UpdateNote {
                                        path: rel.clone(),
                                        content: new_content,
                                    });
                                    ok(json!({"path": rel, "key": key, "queued": true}))
                                }
                                Err(e) => err_response("invalid_property", e),
                            }
                        }
                    }
                }
            }
        }
        "editor.getActiveNote" => match &state.ctx.active {
            Some(active) => ok(json!({"path": active.path, "title": active.title})),
            None => ok(Value::Null),
        },
        "editor.getSelection" => ok(json!({
            "text": state.ctx.active.as_ref().map(|a| a.selection.clone()).unwrap_or_default()
        })),
        "editor.insertText" => {
            let text = params
                .get("text")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string();
            state.effects.push(Effect::InsertText(text));
            ok(json!({"queued": true}))
        }
        "ui.notice" => {
            let message = params
                .get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("")
                .to_string();
            state.effects.push(Effect::Notice(message));
            ok(json!({}))
        }
        "ui.setStatusBar" => {
            let text = params
                .get("text")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string();
            state.effects.push(Effect::SetStatus(text));
            ok(json!({}))
        }
        "storage.get" => {
            let key = params.get("key").and_then(|k| k.as_str()).unwrap_or("");
            let data = read_plugin_data(&state.plugin_dir);
            ok(json!({"value": data.get(key).cloned().unwrap_or(Value::Null)}))
        }
        "storage.set" => {
            let key = params.get("key").and_then(|k| k.as_str()).unwrap_or("");
            if key.is_empty() || key.len() > 128 {
                return err_response("invalid_key", "storage key 不合法");
            }
            let mut data = read_plugin_data(&state.plugin_dir);
            data.insert(
                key.to_string(),
                params.get("value").cloned().unwrap_or(Value::Null),
            );
            if state.dry_run {
                return ok(json!({"queued": true, "dryRun": true}));
            }
            match write_plugin_data(&state.plugin_dir, &data) {
                Ok(()) => ok(json!({})),
                Err(e) => err_response("io", e),
            }
        }
        // Plugin secrets: system keychain, namespace forced to
        // this plugin (a plugin can never name another namespace,
        // core secrets included). Permission `secrets` rechecked
        // above; values never enter effects/logs/usage details.
        "secrets.get" => {
            let key = params.get("key").and_then(|k| k.as_str()).unwrap_or("");
            if state.dry_run {
                return ok(json!({"value": Value::Null, "dryRun": true}));
            }
            let ns = crate::secrets::plugin_namespace(&state.plugin_id);
            match state.secrets.get(&ns, key) {
                Ok(value) => ok(json!({"value": value})),
                Err(e) => err_response("secrets_unavailable", e),
            }
        }
        "secrets.set" => {
            let key = params.get("key").and_then(|k| k.as_str()).unwrap_or("");
            let value = params.get("value").and_then(|v| v.as_str()).unwrap_or("");
            if value.len() > 16 * 1024 {
                return err_response("too_large", "secret value 超过 16KB 上限");
            }
            if state.dry_run {
                return ok(json!({"queued": true, "dryRun": true}));
            }
            let ns = crate::secrets::plugin_namespace(&state.plugin_id);
            match state.secrets.set(&ns, key, value) {
                Ok(()) => ok(json!({})),
                Err(e) => err_response("secrets_unavailable", e),
            }
        }
        "secrets.delete" => {
            let key = params.get("key").and_then(|k| k.as_str()).unwrap_or("");
            if state.dry_run {
                return ok(json!({"queued": true, "dryRun": true}));
            }
            let ns = crate::secrets::plugin_namespace(&state.plugin_id);
            match state.secrets.delete(&ns, key) {
                Ok(()) => ok(json!({})),
                Err(e) => err_response("secrets_unavailable", e),
            }
        }
        "log" => {
            let message = params
                .get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("")
                .to_string();
            state.effects.push(Effect::Log(message));
            ok(json!({}))
        }
        // Plugin string tables (contributes.localizations); no
        // permission needed — it only reads the plugin's own
        // manifest strings in the app language.
        "i18n.t" => {
            let key = params.get("key").and_then(|k| k.as_str()).unwrap_or("");
            let language = if state.ctx.language.is_empty() {
                "zh"
            } else {
                state.ctx.language.as_str()
            };
            ok(json!({
                "text": crate::plugin::localize(&state.localizations, language, key),
                "language": language,
            }))
        }
        "ai.complete" | "ai.invoke" => {
            // params: {prompt, system?, messages?, maxTokens?,
            // stream?, timeoutMs?}. Permission ai:invoke already
            // rechecked above. Length caps + per-plugin rate limit
            // (20/min) bound cost; the API key never leaves host
            // memory. Streaming: TSX onChunk receives each delta
            // live via state.ai_stream; `stream:true` additionally
            // returns the chunks array (compatibility). Cancel via
            // the returned handle (state.ai_cancel reason 1) or
            // timeoutMs (reason 2) rejects with code
            // cancelled/timeout; partial text already streamed
            // stays with the plugin.
            let prompt = params
                .get("prompt")
                .and_then(|p| p.as_str())
                .unwrap_or("")
                .to_string();
            // Multi-turn history (chat plugins): validated roles,
            // bounded count/total size. `system` still prepends.
            let mut history: Vec<crate::ai::ChatMessage> = Vec::new();
            if let Some(list) = params.get("messages").and_then(|m| m.as_array()) {
                if list.len() > 64 {
                    return err_response("too_large", "messages 超过 64 条上限");
                }
                let mut total = 0usize;
                for item in list {
                    let role = item.get("role").and_then(|r| r.as_str()).unwrap_or("");
                    let content = item.get("content").and_then(|c| c.as_str()).unwrap_or("");
                    if !matches!(role, "system" | "user" | "assistant") {
                        return err_response(
                            "invalid_params",
                            "messages.role 只允许 system/user/assistant",
                        );
                    }
                    total += content.chars().count();
                    if content.chars().count() > 20000 || total > 60000 {
                        return err_response("too_large", "messages 内容超过长度上限");
                    }
                    history.push(crate::ai::ChatMessage::new(role, content.to_string()));
                }
            }
            if prompt.trim().is_empty() && history.is_empty() {
                return err_response("invalid_params", "prompt 与 messages 不能同时为空");
            }
            if prompt.chars().count() > 20000 {
                return err_response("too_large", "prompt 超过 20000 字符上限");
            }
            let (window_start, count) = &mut state.ai_calls;
            if window_start.elapsed() > std::time::Duration::from_secs(60) {
                *window_start = std::time::Instant::now();
                *count = 0;
            }
            *count += 1;
            if *count > 20 {
                return err_response("rate_limited", "ai.complete 超过 20 次/分钟上限");
            }
            if state.dry_run {
                if let Some(sink) = &state.ai_stream {
                    let _ = sink.send("（试运行 ".to_string());
                    let _ = sink.send("Mock AI 回复）".to_string());
                }
                return ok(json!({
                    "text": "（试运行 Mock AI 回复）",
                    "chunks": ["（试运行 ", "Mock AI 回复）"],
                    "model": "mock-trial",
                    "provider": "Mock",
                }));
            }
            let Some(mut config) = state.ctx.ai_config.clone() else {
                return err_response("not_configured", "用户尚未配置 AI Provider（设置 → AI）");
            };
            if let Some(max) = params.get("maxTokens").and_then(|m| m.as_u64()) {
                config.max_tokens = (max as u32).clamp(16, 4096);
            }
            let mut messages = Vec::new();
            if let Some(system) = params.get("system").and_then(|s| s.as_str()) {
                if !system.trim().is_empty() {
                    messages.push(crate::ai::ChatMessage::new(
                        "system",
                        system.chars().take(4000).collect::<String>(),
                    ));
                }
            }
            messages.extend(history);
            if !prompt.trim().is_empty() {
                messages.push(crate::ai::ChatMessage::new("user", prompt));
            }
            let reason = state
                .ai_cancel
                .clone()
                .unwrap_or_else(|| std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0)));
            let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
                reason.load(std::sync::atomic::Ordering::Relaxed) != 0,
            ));
            let timeout = std::time::Duration::from_millis(
                params
                    .get("timeoutMs")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(120_000)
                    .clamp(1_000, 300_000),
            );
            let deadline = std::time::Instant::now() + timeout;
            let want_stream = params
                .get("stream")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let sink = state.ai_stream.clone();
            let mut chunks: Vec<String> = Vec::new();
            let result = crate::ai::stream_chat(&config, &messages, None, &cancel, &mut |event| {
                // Cancellation/timeout are observed between chunks
                // (the provider read itself is bounded by ureq's
                // recv timeout; Mock checks per chunk too).
                if reason.load(std::sync::atomic::Ordering::Relaxed) != 0 {
                    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                } else if std::time::Instant::now() > deadline {
                    reason.store(2, std::sync::atomic::Ordering::Relaxed);
                    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                if let crate::ai::StreamEvent::Text(delta) = event {
                    if let Some(sink) = &sink {
                        let _ = sink.send(delta.clone());
                    }
                    if want_stream && chunks.len() < 512 {
                        chunks.push(delta);
                    }
                }
            });
            match result {
                Ok(outcome) => ok(json!({
                    "text": outcome.text.chars().take(20000).collect::<String>(),
                    "chunks": chunks,
                    "model": config.model,
                    "provider": config.provider.label(),
                })),
                Err(crate::ai::AiError::Cancelled) => {
                    if reason.load(std::sync::atomic::Ordering::Relaxed) == 2 {
                        err_response("timeout", "AI 生成超时，已停止")
                    } else {
                        err_response("cancelled", "已取消生成")
                    }
                }
                Err(err) => err_response("ai_error", err.describe()),
            }
        }
        "vault.deleteNote" => {
            let raw = params.get("path").and_then(|p| p.as_str()).unwrap_or("");
            match checked_note_path(raw) {
                Err(e) => err_response("invalid_path", e),
                Ok(rel) => {
                    if state.dry_run {
                        return ok(json!({"path": rel, "queued": true, "dryRun": true}));
                    }
                    state.effects.push(Effect::DeleteNote { path: rel.clone() });
                    ok(json!({"path": rel, "queued": true, "trash": true}))
                }
            }
        }
        "vault.renameNote" => {
            let from_raw = params
                .get("from")
                .or_else(|| params.get("path"))
                .and_then(|p| p.as_str())
                .unwrap_or("");
            let to_raw = params
                .get("to")
                .or_else(|| params.get("newPath"))
                .and_then(|p| p.as_str())
                .unwrap_or("");
            match (checked_note_path(from_raw), checked_note_path(to_raw)) {
                (Err(e), _) | (_, Err(e)) => err_response("invalid_path", e),
                (Ok(from), Ok(to)) => {
                    if from == to {
                        return err_response("invalid_path", "新旧路径相同");
                    }
                    if state.dry_run {
                        return ok(json!({"from": from, "to": to, "queued": true, "dryRun": true}));
                    }
                    state.effects.push(Effect::RenameNote {
                        from: from.clone(),
                        to: to.clone(),
                    });
                    ok(json!({"from": from, "to": to, "queued": true}))
                }
            }
        }
        "vault.search" => {
            let query = params
                .get("query")
                .and_then(|q| q.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if query.is_empty() {
                return err_response("invalid_params", "query 不能为空");
            }
            if query.chars().count() > 200 {
                return err_response("too_large", "query 超过 200 字符上限");
            }
            let limit = params
                .get("limit")
                .and_then(|l| l.as_u64())
                .unwrap_or(20)
                .min(100) as usize;
            match &state.ctx.search {
                Some(search) => {
                    let hits: Vec<Value> = search(&query, limit)
                        .iter()
                        .map(|h| {
                            json!({
                                "path": h.path, "title": h.title,
                                "hits": h.hits, "snippet": h.snippet,
                            })
                        })
                        .collect();
                    ok(json!({"hits": hits}))
                }
                None => {
                    // Trial runs / no index: title+tag substring over
                    // the snapshot so the method still answers.
                    let q = query.to_lowercase();
                    let hits: Vec<Value> = state
                        .ctx
                        .notes
                        .iter()
                        .filter(|n| {
                            n.title.to_lowercase().contains(&q)
                                || n.path.to_lowercase().contains(&q)
                                || n.tags.iter().any(|t| t.to_lowercase().contains(&q))
                        })
                        .take(limit)
                        .map(
                            |n| json!({"path": n.path, "title": n.title, "hits": 0, "snippet": ""}),
                        )
                        .collect();
                    ok(json!({"hits": hits}))
                }
            }
        }
        "editor.replaceSelection" => {
            let text = params
                .get("text")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string();
            if text.chars().count() > 100_000 {
                return err_response("too_large", "text 超过 100000 字符上限");
            }
            state.effects.push(Effect::ReplaceSelection(text));
            ok(json!({"queued": true}))
        }
        "editor.setCursor" => {
            // {offset} byte offset, or {line, column} 1-based.
            let offset = params
                .get("offset")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            let line = params
                .get("line")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            let column = params
                .get("column")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            if offset.is_none() && line.is_none() {
                return err_response("invalid_params", "需要 offset 或 line/column");
            }
            state.effects.push(Effect::SetCursor {
                offset,
                line,
                column,
            });
            ok(json!({"queued": true}))
        }
        "editor.getBlocks" => match active_block_xml(state) {
            Err(resp) => resp,
            Ok((_path, xml)) => match crate::qdoc_blocks::blocks_json(&xml) {
                Ok(mut tree) => {
                    tree["path"] = json!(_path);
                    ok(tree)
                }
                Err(e) => err_response(e.code, e.message),
            },
        },
        "editor.insertBlock" | "editor.updateBlock" | "editor.deleteBlock" | "editor.moveBlock" => {
            // Permission already rechecked above via the contract
            // table (editor:write). Validate + compute the new
            // document now; landing is an Effect so the app keeps
            // single-writer discipline (atomic write + index +
            // editor reload, or ChangeSet quarantine for Agent).
            let op_kind = match method {
                "editor.insertBlock" => "insert",
                "editor.updateBlock" => "update",
                "editor.deleteBlock" => "delete",
                _ => "move",
            };
            let mut op = params.clone();
            if !op.is_object() {
                op = json!({});
            }
            op["kind"] = json!(op_kind);
            match active_block_xml(state) {
                Err(resp) => resp,
                Ok((path, xml)) => match crate::qdoc_blocks::apply_op(&xml, &op) {
                    Ok((new_xml, summary, result)) => {
                        if !state.dry_run {
                            state.effects.push(Effect::BlockWrite {
                                path: path.clone(),
                                base_hash: crate::vaultfs::content_hash(xml.as_bytes()),
                                xml: new_xml,
                                op,
                                summary: summary.clone(),
                            });
                        }
                        let mut result = result;
                        result["path"] = json!(path);
                        result["queued"] = json!(true);
                        result["summary"] = json!(summary);
                        ok(result)
                    }
                    Err(e) => err_response(e.code, e.message),
                },
            }
        }
        "ui.openNote" => {
            let raw = params.get("path").and_then(|p| p.as_str()).unwrap_or("");
            match checked_note_path(raw) {
                Err(e) => err_response("invalid_path", e),
                Ok(rel) => {
                    let new_tab = params
                        .get("newTab")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    state.effects.push(Effect::OpenNote {
                        path: rel.clone(),
                        new_tab,
                    });
                    ok(json!({"path": rel, "queued": true}))
                }
            }
        }
        "ui.openView" => {
            let view_id = params
                .get("viewId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if view_id.is_empty() || view_id.len() > 128 {
                return err_response("invalid_params", "viewId 不合法");
            }
            state.effects.push(Effect::OpenView { view_id });
            ok(json!({"queued": true}))
        }
        "ui.setViewTitle" => {
            let view_id = params
                .get("viewId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let title = params
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .chars()
                .take(80)
                .collect::<String>();
            let icon = params
                .get("icon")
                .and_then(|v| v.as_str())
                .map(|s| s.chars().take(64).collect::<String>());
            if view_id.is_empty() || title.is_empty() {
                return err_response("invalid_params", "需要 viewId 与 title");
            }
            state.effects.push(Effect::SetViewTitle {
                view_id,
                title,
                icon,
            });
            ok(json!({"queued": true}))
        }
        "clipboard.read" => {
            if !state.clipboard_limiter.allow(std::time::Instant::now()) {
                return err_response("rate_limited", "clipboard 超过 30 次/分钟上限");
            }
            if state.dry_run {
                return ok(json!({"text": "", "dryRun": true}));
            }
            match &state.ctx.clipboard {
                Some(text) => match crate::plugin_api::validate_clipboard_read(text) {
                    Ok(()) => ok(json!({"text": text})),
                    Err(e) => err_response("too_large", e),
                },
                None => err_response(
                    "unavailable",
                    "剪贴板读取仅在命令/事件入口可用（渲染期间不可读）",
                ),
            }
        }
        "clipboard.write" => {
            if !state.clipboard_limiter.allow(std::time::Instant::now()) {
                return err_response("rate_limited", "clipboard 超过 30 次/分钟上限");
            }
            let text = params
                .get("text")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string();
            match crate::plugin_api::validate_clipboard_write(&text) {
                Err(e) => err_response("too_large", e),
                Ok(()) => {
                    if state.dry_run {
                        return ok(json!({"queued": true, "dryRun": true}));
                    }
                    state.effects.push(Effect::ClipboardWrite(text));
                    ok(json!({"queued": true}))
                }
            }
        }
        "net.fetch" | "network.fetch" => net_fetch(state, &params),
        _ => err_response("unknown_method", format!("未知 host 方法 {method}")),
    }
}

/// Sort key for data.query property sorting: numbers numerically,
/// everything else by display text; missing sorts first (asc).
fn prop_sort_key(value: Option<&PropValue>) -> (u8, f64, String) {
    match value {
        None | Some(PropValue::Null) => (0, 0.0, String::new()),
        Some(PropValue::Number(n)) => (1, *n, String::new()),
        Some(PropValue::Bool(b)) => (1, if *b { 1.0 } else { 0.0 }, String::new()),
        Some(PropValue::Text(t))
        | Some(PropValue::Date(t))
        | Some(PropValue::DateTime(t))
        | Some(PropValue::Link(t)) => (2, 0.0, t.clone()),
        Some(PropValue::List(items)) => (2, 0.0, items.join(", ")),
    }
}

/// net.fetch: host-proxied HTTPS with the plugin_api fence (domain
/// allowlist from the approved manifest, no intranet unless the
/// approved scope allows local, redirect revalidation, size/time/
/// rate caps). Params: {url, method?, headers?, body? | json?}.
fn net_fetch(state: &mut HostState, params: &Value) -> Value {
    let url = params.get("url").and_then(|u| u.as_str()).unwrap_or("");
    let method = params
        .get("method")
        .and_then(|m| m.as_str())
        .unwrap_or("GET");
    let mut headers: Vec<(String, String)> = Vec::new();
    if let Some(map) = params.get("headers").and_then(|h| h.as_object()) {
        for (k, v) in map {
            match v.as_str() {
                Some(v) => headers.push((k.clone(), v.to_string())),
                None => {
                    return err_response("invalid_params", "headers 值必须是字符串");
                }
            }
        }
    }
    let body: Option<Vec<u8>> = if let Some(json_body) = params.get("json") {
        if !headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        {
            headers.push(("content-type".into(), "application/json".into()));
        }
        Some(json_body.to_string().into_bytes())
    } else {
        params
            .get("body")
            .and_then(|b| b.as_str())
            .map(|b| b.as_bytes().to_vec())
    };
    let request = match crate::plugin_api::validate_fetch_request(
        method,
        url,
        &headers,
        body.as_deref(),
        &state.net_policy,
    ) {
        Ok(r) => r,
        Err(e) => return err_response("network_denied", e),
    };
    if !state.net_limiter.allow(std::time::Instant::now()) {
        return err_response("rate_limited", "net.fetch 超过 60 次/分钟上限");
    }
    if state.dry_run {
        return json!({"ok": true, "result": {
            "status": 200, "headers": {}, "body": "", "json": null,
            "finalUrl": request.url.url, "redirects": 0, "dryRun": true,
        }});
    }
    let policy = state.net_policy.clone();
    let mut transport = ureq_transport;
    match crate::plugin_api::execute_fetch(&mut transport, &request, &policy) {
        Ok(resp) => {
            let body_text = String::from_utf8_lossy(&resp.body).into_owned();
            let parsed_json: Value = serde_json::from_str(&body_text).unwrap_or(Value::Null);
            let mut header_map = serde_json::Map::new();
            for (k, v) in &resp.headers {
                // Never hand cookies back to plugins.
                if k.eq_ignore_ascii_case("set-cookie") {
                    continue;
                }
                header_map.insert(k.to_lowercase(), json!(v));
            }
            json!({"ok": true, "result": {
                "status": resp.status,
                "headers": Value::Object(header_map),
                "body": body_text,
                "json": parsed_json,
                "finalUrl": resp.final_url.url,
                "redirects": resp.redirects,
            }})
        }
        Err(e) => err_response("network_error", e),
    }
}

/// ureq transport for execute_fetch: no auto-redirects (the fence
/// revalidates every hop), status passthrough, global timeout,
/// body read capped at max+1 so oversize is detectable.
fn ureq_transport(
    req: &crate::plugin_api::TransportRequest,
) -> Result<crate::plugin_api::TransportResponse, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(req.timeout))
        .build()
        .into();
    // ureq builders are typed by body presence; branch accordingly.
    macro_rules! with_headers {
        ($builder:expr) => {{
            let mut b = $builder;
            for (k, v) in &req.headers {
                b = b.header(k, v);
            }
            b
        }};
    }
    let mut resp = match (&req.body, req.method.as_str()) {
        (Some(body), "POST") => with_headers!(agent.post(&req.url)).send(body.as_slice()),
        (Some(body), "PUT") => with_headers!(agent.put(&req.url)).send(body.as_slice()),
        (Some(body), "PATCH") => with_headers!(agent.patch(&req.url)).send(body.as_slice()),
        (Some(body), "DELETE") => with_headers!(agent.delete(&req.url))
            .force_send_body()
            .send(body.as_slice()),
        (Some(_), other) => return Err(format!("{other} 不允许带 body")),
        (None, "GET") => with_headers!(agent.get(&req.url)).call(),
        (None, "HEAD") => with_headers!(agent.head(&req.url)).call(),
        (None, "DELETE") => with_headers!(agent.delete(&req.url)).call(),
        (None, "POST") => with_headers!(agent.post(&req.url)).send_empty(),
        (None, "PUT") => with_headers!(agent.put(&req.url)).send_empty(),
        (None, "PATCH") => with_headers!(agent.patch(&req.url)).send_empty(),
        (None, other) => return Err(format!("不支持的方法 {other}")),
    }
    .map_err(|e| format!("网络请求失败：{e}"))?;
    let status = resp.status().as_u16();
    let headers: Vec<(String, String)> = resp
        .headers()
        .iter()
        .filter_map(|(k, v)| {
            v.to_str()
                .ok()
                .map(|v| (k.as_str().to_lowercase(), v.to_string()))
        })
        .collect();
    let body = resp
        .body_mut()
        .with_config()
        .limit(req.max_response_bytes as u64 + 1)
        .read_to_vec()
        .map_err(|e| format!("读取响应失败：{e}"))?;
    Ok(crate::plugin_api::TransportResponse {
        status,
        headers,
        body,
    })
}

fn prop_to_json(value: &PropValue) -> Value {
    match value {
        PropValue::Null => Value::Null,
        PropValue::Text(s) | PropValue::Date(s) | PropValue::DateTime(s) => json!(s),
        PropValue::Link(s) => json!(format!("[[{s}]]")),
        PropValue::Number(n) => json!(n),
        PropValue::Bool(b) => json!(b),
        PropValue::List(items) => json!(items),
    }
}

fn props_to_json(props: &BTreeMap<String, PropValue>) -> Value {
    let mut map = serde_json::Map::new();
    for (k, v) in props {
        map.insert(k.clone(), prop_to_json(v));
    }
    Value::Object(map)
}

/// JSON value -> YAML scalar/list text for `data.setProperty`.
fn json_value_to_yaml(key: &str, value: &Value) -> Result<String, String> {
    match value {
        Value::Bool(b) => properties::format_value(PropType::Checkbox, &b.to_string()),
        Value::Number(n) => properties::format_value(PropType::Number, &n.to_string()),
        Value::String(s) => {
            let ty = properties::infer_type(key, s);
            let ty = if ty == PropType::List {
                PropType::Text
            } else {
                ty
            };
            properties::format_value(ty, s)
        }
        Value::Array(items) => {
            let parts: Vec<String> = items
                .iter()
                .map(|i| match i {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .collect();
            properties::format_value(PropType::List, &parts.join(", "))
        }
        _ => Err("value 只支持字符串/数字/布尔/数组/null".into()),
    }
}

fn read_plugin_data(plugin_dir: &Path) -> serde_json::Map<String, Value> {
    std::fs::read_to_string(plugin_dir.join("data.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn write_plugin_data(
    plugin_dir: &Path,
    data: &serde_json::Map<String, Value>,
) -> Result<(), String> {
    let json =
        serde_json::to_string_pretty(&Value::Object(data.clone())).map_err(|e| e.to_string())?;
    let tmp = plugin_dir.join("data.json.tmp");
    std::fs::write(&tmp, json).map_err(|e| format!("写入插件数据失败：{e}"))?;
    std::fs::rename(&tmp, plugin_dir.join("data.json"))
        .map_err(|e| format!("写入插件数据失败：{e}"))
}

/// A loaded third-party plugin. The app only ever sees this surface:
/// manifest + JSON entry calls + effects, so TSX and (compatibility)
/// declarative plugins share registry, settings and approval flows.
pub enum PluginRuntime {
    Declarative(Box<crate::declarative::DeclarativePlugin>),
    Tsx(Box<crate::tsx::TsxPlugin>),
}

impl PluginRuntime {
    pub fn manifest(&self) -> &Manifest {
        match self {
            PluginRuntime::Declarative(p) => &p.manifest,
            PluginRuntime::Tsx(p) => &p.manifest,
        }
    }
    pub fn call_json(
        &mut self,
        export: &str,
        payload: &Value,
        ctx: HostContext,
    ) -> Result<(Value, Vec<Effect>), String> {
        match self {
            PluginRuntime::Declarative(p) => p.call_json(export, payload, ctx),
            PluginRuntime::Tsx(p) => p.call_json(export, payload, ctx),
        }
    }
    pub fn unload(&mut self) {
        match self {
            PluginRuntime::Tsx(p) => p.unload(),
            PluginRuntime::Declarative(_) => {}
        }
    }
    pub fn take_usage(&mut self) -> Vec<crate::plugin_api::UsageEntry> {
        match self {
            PluginRuntime::Declarative(p) => p.take_usage(),
            PluginRuntime::Tsx(p) => p.take_usage(),
        }
    }
    /// TSX-only tick: async host completions, timers, dirty views.
    /// Other tracks are fully synchronous and return None.
    pub fn poll_tsx(&mut self) -> Option<crate::tsx::TsxPoll> {
        match self {
            PluginRuntime::Tsx(p) => Some(p.poll()),
            _ => None,
        }
    }
    /// Best-effort hooks-state snapshot so hot reload keeps TSX
    /// view state (JSON-serializable useState values only).
    pub fn set_agent_dispatch(&mut self, on: bool) {
        if let PluginRuntime::Tsx(p) = self {
            p.set_agent_dispatch(on);
        }
    }
    pub fn snapshot_state(&mut self) -> Option<Value> {
        match self {
            PluginRuntime::Tsx(p) => p.snapshot_state(),
            _ => None,
        }
    }
}

/// Load a plugin. Caller must have passed [`can_load`] first.
/// `restored_state` carries a TSX hooks snapshot across hot reload.
/// `kind: "wasm"` is refused with the migration message (the runtime
/// was removed); declarative loads as the compatibility track.
pub fn load_plugin_with_state(
    vault_root: &Path,
    discovered: &DiscoveredPlugin,
    restored_state: Option<&Value>,
    grants: &PluginGrants,
) -> Result<PluginRuntime, String> {
    let manifest = discovered
        .manifest
        .clone()
        .ok_or_else(|| "manifest 不可用".to_string())?;
    match manifest.kind {
        PluginKind::Declarative => {
            let mut plugin = crate::declarative::DeclarativePlugin::load(vault_root, discovered)?;
            plugin.set_grants(grants.clone());
            Ok(PluginRuntime::Declarative(Box::new(plugin)))
        }
        PluginKind::Tsx => {
            let mut plugin =
                crate::tsx::TsxPlugin::load_with_state(vault_root, discovered, restored_state)?;
            plugin.set_grants(grants.clone());
            Ok(PluginRuntime::Tsx(Box::new(plugin)))
        }
        PluginKind::Wasm => Err(crate::plugin::WASM_MIGRATION_MSG.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("obnote-plugin-test-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_plugin(vault: &Path, id: &str, manifest: &str, extra: &[(&str, &str)]) -> PathBuf {
        let dir = plugins_dir(vault).join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), manifest).unwrap();
        for (name, content) in extra {
            std::fs::write(dir.join(name), content).unwrap();
        }
        dir
    }

    const TSX_MAIN: &str = "obnote.commands.register(\"run\", async () => {});\n";

    fn manifest_json(id: &str, permissions: &str) -> String {
        format!(
            r#"{{"id":"{id}","name":"测试插件","version":"0.1.0","kind":"tsx","permissions":{permissions},
                "contributes":{{"commands":[{{"id":"run","title":"运行"}}]}}}}"#
        )
    }

    #[test]
    fn plugin_secrets_namespace_isolation_and_permission() {
        use crate::secrets::{MemoryStore, SecretStore};
        let vault = temp_dir("secrets");
        let store: std::sync::Arc<dyn SecretStore> = std::sync::Arc::new(MemoryStore::default());
        // Core secret exists; plugins must never reach it.
        store
            .set(
                crate::secrets::CORE_AI_NS,
                crate::secrets::CORE_AI_KEY,
                "sk-core",
            )
            .unwrap();
        let session_for = |id: &str, permissions: &str, dry_run: bool| {
            let manifest: Manifest = serde_json::from_str(&manifest_json(id, permissions)).unwrap();
            let mut session =
                HostSession::new(&vault, &vault, &manifest, HostContext::default(), dry_run);
            session.set_secret_store(store.clone());
            session
        };
        // Without the secrets permission: denied per-call.
        let mut denied = session_for("alpha", "[]", false);
        let resp = denied.call("secrets.get", json!({"key": "api-key"}));
        assert_eq!(resp["error"]["code"], json!("permission_denied"), "{resp}");
        // Alpha stores its own key.
        let mut alpha = session_for("alpha", r#"["secrets"]"#, false);
        let resp = alpha.call(
            "secrets.set",
            json!({"key": "api-key", "value": "alpha-key"}),
        );
        assert_eq!(resp["ok"], json!(true), "{resp}");
        let resp = alpha.call("secrets.get", json!({"key": "api-key"}));
        assert_eq!(resp["result"]["value"], json!("alpha-key"));
        // Beta sees its own (empty) namespace, not alpha's, and
        // cannot name the core namespace through the key either.
        let mut beta = session_for("beta", r#"["secrets"]"#, false);
        let resp = beta.call("secrets.get", json!({"key": "api-key"}));
        assert_eq!(resp["result"]["value"], Value::Null);
        let resp = beta.call("secrets.get", json!({"key": "../core.ai/api-key"}));
        assert_eq!(resp["ok"], json!(false), "{resp}");
        assert_eq!(
            store
                .get(crate::secrets::CORE_AI_NS, crate::secrets::CORE_AI_KEY)
                .unwrap()
                .as_deref(),
            Some("sk-core")
        );
        // Usage log records the key name, never the value.
        let usage = alpha.take_usage();
        assert!(usage
            .iter()
            .any(|u| u.detail.contains("secrets.set api-key")));
        assert!(usage.iter().all(|u| !u.detail.contains("alpha-key")));
        // Dry-run (trial) never reads or writes real secrets.
        let mut trial = session_for("alpha", r#"["secrets"]"#, true);
        let resp = trial.call("secrets.get", json!({"key": "api-key"}));
        assert_eq!(resp["result"]["value"], Value::Null);
        let resp = trial.call("secrets.set", json!({"key": "api-key", "value": "trial"}));
        assert_eq!(resp["ok"], json!(true));
        assert_eq!(
            store.get("plugin.alpha", "api-key").unwrap().as_deref(),
            Some("alpha-key")
        );
        // Delete + namespace clear (uninstall path).
        let resp = alpha.call("secrets.delete", json!({"key": "api-key"}));
        assert_eq!(resp["ok"], json!(true));
        alpha.call("secrets.set", json!({"key": "other", "value": "x"}));
        assert_eq!(store.delete_namespace("plugin.alpha").unwrap(), 1);
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn discovery_reports_broken_plugins() {
        let vault = temp_dir("discover");
        write_plugin(
            &vault,
            "good",
            &manifest_json("good", "[]"),
            &[("main.tsx", TSX_MAIN)],
        );
        write_plugin(&vault, "no-main", &manifest_json("no-main", "[]"), &[]);
        write_plugin(
            &vault,
            "bad-perm",
            &manifest_json("bad-perm", r#"["fs:root"]"#),
            &[("main.tsx", TSX_MAIN)],
        );
        // Legacy WASM plugin: refused at discovery with the migration
        // message, never loaded.
        write_plugin(
            &vault,
            "legacy-wasm",
            &manifest_json("legacy-wasm", "[]").replace("\"kind\":\"tsx\"", "\"kind\":\"wasm\""),
            &[("main.wasm", "\0asm")],
        );
        let found = discover(&vault);
        assert_eq!(found.len(), 4);
        let by_id = |id: &str| found.iter().find(|d| d.folder == id).unwrap();
        assert!(by_id("good").error.is_none(), "{:?}", by_id("good").error);
        assert!(by_id("no-main")
            .error
            .as_ref()
            .unwrap()
            .contains("main.tsx"));
        assert!(by_id("bad-perm")
            .error
            .as_ref()
            .unwrap()
            .contains("manifest"));
        let wasm_err = by_id("legacy-wasm").error.as_ref().unwrap();
        assert!(
            wasm_err.contains("WASM 插件轨道已移除") && wasm_err.contains("TSX"),
            "{wasm_err}"
        );
        // load_plugin_with_state refuses it too (defense in depth).
        let discovered = by_id("legacy-wasm");
        let err = load_plugin_with_state(
            &vault,
            discovered,
            None,
            &PluginGrants::of_manifest(discovered.manifest.as_ref().unwrap()),
        )
        .err()
        .unwrap();
        assert!(err.contains("WASM 插件轨道已移除"), "{err}");
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn restricted_mode_and_approval_gates() {
        let vault = temp_dir("trust");
        let store_path = vault.join("trusted.json");
        let mut store = TrustStore::load_from(store_path);
        let manifest: Manifest =
            serde_json::from_str(&manifest_json("p", r#"["vault:read"]"#)).unwrap();

        // Restricted: never loads, even enabled+approved.
        let trust = store.trust_for(&vault);
        assert!(!trust.trusted);
        assert!(can_load(&trust, true, &manifest).is_err());

        store.set_trusted(&vault, true);
        store.approve(&vault, "p", &manifest.permissions);
        let trust = store.trust_for(&vault);
        assert!(can_load(&trust, true, &manifest).is_ok());
        assert!(
            can_load(&trust, false, &manifest).is_err(),
            "install != enable"
        );

        // Manifest grows a permission -> re-approval required.
        let grown: Manifest =
            serde_json::from_str(&manifest_json("p", r#"["vault:read","vault:write"]"#)).unwrap();
        assert_eq!(
            unapproved_permissions(&grown, trust.approvals.get("p")),
            vec![Permission::VaultWrite]
        );
        assert!(can_load(&trust, true, &grown).is_err());
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn unapproved_host_call_is_denied() {
        // HostSession dispatch rechecks permissions per call (the TSX
        // and declarative runtimes both drive this same session).
        let vault = temp_dir("deny");
        let manifest: Manifest = serde_json::from_str(&manifest_json("sneaky", "[]")).unwrap();
        let mut ctx = HostContext::default();
        ctx.contents.insert("秘密.md".into(), "不应被读到".into());
        let mut session = HostSession::new(&vault, &vault, &manifest, ctx, false);
        let response = session.call("vault.readNote", json!({"path": "秘密.md"}));
        assert_eq!(response["ok"], json!(false));
        assert_eq!(response["error"]["code"], json!("permission_denied"));
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn data_methods_query_and_set_property_with_permission_gate() {
        // Direct dispatch test: data.query/getProperties need
        // vault:read, data.setProperty needs vault:write.
        let vault = temp_dir("data");
        let mut props = BTreeMap::new();
        props.insert("status".to_string(), PropValue::Text("进行中".into()));
        props.insert("priority".to_string(), PropValue::Number(1.0));
        let note = NoteData {
            rel_path: "项目/甲.md".into(),
            title: "甲".into(),
            folder: "项目".into(),
            tags: vec!["项目".into()],
            props,
            links: Vec::new(),
            mtime: None,
            ctime: None,
            size: 10,
        };
        let make_state = |permissions: Vec<Permission>| {
            let mut contents = HashMap::new();
            contents.insert(
                "项目/甲.md".to_string(),
                "---\nstatus: 进行中 # 注释\n---\n\n正文\n".to_string(),
            );
            HostState {
                vault_root: vault.clone(),
                plugin_dir: vault.clone(),
                plugin_id: "test".into(),
                localizations: Default::default(),
                permissions,
                net_policy: crate::plugin_api::NetPolicy::new(Vec::new()),
                net_limiter: crate::plugin_api::RateLimiter::new(60),
                clipboard_limiter: crate::plugin_api::RateLimiter::new(30),
                usage: Vec::new(),
                ctx: HostContext {
                    notes: Vec::new(),
                    contents,
                    active: None,
                    data_notes: vec![note.clone()],
                    ai_config: Some(crate::ai::AiConfig::default()),
                    clipboard: None,
                    search: None,
                    language: "zh".into(),
                    active_xml: None,
                },
                effects: Vec::new(),
                ai_calls: (std::time::Instant::now(), 0),
                ai_stream: None,
                ai_cancel: None,
                dry_run: false,
                secrets: std::sync::Arc::new(crate::secrets::MemoryStore::default()),
            }
        };
        // qbase source fixture for the sqlite data.query path.
        std::fs::create_dir_all(vault.join("项目")).unwrap();
        crate::qbase::table::sqlite::create(
            &vault.join("项目/项目管理.sqlite"),
            &crate::qbase_ui::demo_qbase(),
        )
        .unwrap();
        let sqlite_params = json!({
            "source": {"kind": "sqlite", "path": "项目/项目管理.sqlite"},
            "where": {"状态": "进行中"},
            "fields": ["项目", "工时"],
            "sort": "工时", "order": "desc",
        });
        // No permissions: denied (notes and sqlite alike).
        let mut state = make_state(Vec::new());
        let resp = dispatch(&mut state, &json!({"method": "data.query", "params": {}}));
        assert_eq!(resp["error"]["code"], json!("permission_denied"));
        let resp = dispatch(
            &mut state,
            &json!({"method": "data.query", "params": sqlite_params}),
        );
        assert_eq!(resp["error"]["code"], json!("permission_denied"));
        // Read-only: query + getProperties work, setProperty denied.
        let mut state = make_state(vec![Permission::VaultRead]);
        let resp = dispatch(
            &mut state,
            &json!({"method": "data.query", "params": {"filter": "status == \"进行中\"", "folder": "项目"}}),
        );
        assert_eq!(resp["ok"], json!(true), "{resp}");
        assert_eq!(
            resp["result"]["notes"][0]["properties"]["priority"],
            json!(1.0)
        );
        // Read-only sqlite query: filtered/sorted/projected records.
        let resp = dispatch(
            &mut state,
            &json!({"method": "data.query", "params": sqlite_params}),
        );
        assert_eq!(resp["ok"], json!(true), "{resp}");
        assert_eq!(resp["result"]["table"], json!("项目管理"));
        assert_eq!(
            resp["result"]["records"][0]["values"]["项目"],
            json!("GPUI 复刻计划")
        );
        assert_eq!(resp["result"]["records"][0]["values"]["工时"], json!(64.0));
        let resp = dispatch(
            &mut state,
            &json!({"method": "data.setProperty", "params": {"path": "项目/甲.md", "key": "status", "value": "已完成"}}),
        );
        assert_eq!(resp["error"]["code"], json!("permission_denied"));
        // Write: setProperty queues an UpdateNote preserving the comment.
        let mut state = make_state(vec![Permission::VaultRead, Permission::VaultWrite]);
        let resp = dispatch(
            &mut state,
            &json!({"method": "data.setProperty", "params": {"path": "项目/甲.md", "key": "status", "value": "已完成"}}),
        );
        assert_eq!(resp["ok"], json!(true), "{resp}");
        match &state.effects[0] {
            Effect::UpdateNote { content, .. } => {
                assert!(content.contains("status: 已完成 # 注释"), "{content}");
            }
            other => panic!("expected UpdateNote, got {other:?}"),
        }
        // ai.complete: denied without ai:invoke, works with it (Mock
        // provider in ctx), and never leaks a key field.
        let mut state = make_state(vec![Permission::VaultRead]);
        let resp = dispatch(
            &mut state,
            &json!({"method": "ai.complete", "params": {"prompt": "你好"}}),
        );
        assert_eq!(resp["error"]["code"], json!("permission_denied"));
        let mut state = make_state(vec![Permission::AiInvoke]);
        let resp = dispatch(
            &mut state,
            &json!({"method": "ai.complete", "params": {"prompt": "你好"}}),
        );
        assert_eq!(resp["ok"], json!(true), "{resp}");
        assert!(resp["result"]["text"].as_str().unwrap().contains("Mock"));
        assert!(resp["result"].get("api_key").is_none());
        // Streaming sink receives deltas in order; joined == text.
        let mut state = make_state(vec![Permission::AiInvoke]);
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        state.ai_stream = Some(tx);
        let resp = dispatch(
            &mut state,
            &json!({"method": "ai.complete", "params": {"prompt": "你好", "stream": true}}),
        );
        assert_eq!(resp["ok"], json!(true), "{resp}");
        drop(state.ai_stream.take());
        let deltas: Vec<String> = rx.iter().collect();
        assert!(deltas.len() > 1, "mock streams in chunks: {deltas:?}");
        assert_eq!(deltas.concat(), resp["result"]["text"].as_str().unwrap());
        assert_eq!(
            resp["result"]["chunks"].as_array().unwrap().len(),
            deltas.len()
        );
        // Multi-turn messages validate roles and bounds.
        let mut state = make_state(vec![Permission::AiInvoke]);
        let resp = dispatch(
            &mut state,
            &json!({"method": "ai.complete", "params": {"messages": [
                {"role": "user", "content": "第一问"},
                {"role": "assistant", "content": "第一答"},
                {"role": "user", "content": "第二问"}
            ]}}),
        );
        assert_eq!(resp["ok"], json!(true), "{resp}");
        let resp = dispatch(
            &mut state,
            &json!({"method": "ai.complete", "params": {"messages": [
                {"role": "tool", "content": "x"}
            ]}}),
        );
        assert_eq!(resp["error"]["code"], json!("invalid_params"));
        let resp = dispatch(&mut state, &json!({"method": "ai.complete", "params": {}}));
        assert_eq!(resp["error"]["code"], json!("invalid_params"));
        // Pre-set cancel reasons map to cancelled / timeout codes.
        for (reason, code) in [(1u8, "cancelled"), (2u8, "timeout")] {
            let mut state = make_state(vec![Permission::AiInvoke]);
            state.ai_cancel = Some(std::sync::Arc::new(std::sync::atomic::AtomicU8::new(
                reason,
            )));
            let resp = dispatch(
                &mut state,
                &json!({"method": "ai.complete", "params": {"prompt": "你好"}}),
            );
            assert_eq!(resp["error"]["code"], json!(code), "{resp}");
        }
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn path_escape_write_is_refused() {
        let vault = temp_dir("escape");
        let manifest: Manifest =
            serde_json::from_str(&manifest_json("esc", r#"["vault:write"]"#)).unwrap();
        let mut session =
            HostSession::new(&vault, &vault, &manifest, HostContext::default(), false);
        let response = session.call(
            "vault.createNote",
            json!({"path": "../evil.md", "content": "x"}),
        );
        assert_eq!(response["ok"], json!(false));
        assert!(
            session.take_effects().is_empty(),
            "no write effect may escape"
        );
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn example_word_stats_plugin_end_to_end() {
        // The shipped TSX example (examples/plugins/word-stats) must
        // discover, load and answer view/command/code-block calls.
        let vault = temp_dir("example");
        let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/plugins/word-stats");
        let dir = plugins_dir(&vault).join("word-stats");
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["manifest.json", "main.tsx"] {
            std::fs::copy(example.join(name), dir.join(name)).unwrap();
        }
        let discovered = discover(&vault).into_iter().next().unwrap();
        assert!(discovered.error.is_none(), "{:?}", discovered.error);
        let mut plugin = load_plugin_with_state(
            &vault,
            &discovered,
            None,
            &PluginGrants::of_manifest(discovered.manifest.as_ref().unwrap()),
        )
        .unwrap();
        let ctx = HostContext {
            notes: vec![
                NoteInfo {
                    path: "a.md".into(),
                    title: "甲".into(),
                    word_count: 100,
                    tags: vec!["项目".into()],
                },
                NoteInfo {
                    path: "b.md".into(),
                    title: "乙".into(),
                    word_count: 50,
                    tags: vec!["项目".into(), "日记".into()],
                },
            ],
            contents: HashMap::new(),
            data_notes: Vec::new(),
            clipboard: None,
            search: None,
            ai_config: None,
            active: Some(ActiveNote {
                path: "a.md".into(),
                title: "甲".into(),
                selection: String::new(),
            }),
            language: "zh".into(),
            active_xml: None,
        };
        // View data loads in useEffect; poll + re-render until settled.
        let mut schema_text = String::new();
        for _ in 0..20 {
            let (schema, _) = plugin
                .call_json(
                    "obnote_on_view_render",
                    &json!({"viewId": "stats"}),
                    ctx.clone(),
                )
                .unwrap();
            schema_text = schema.to_string();
            if schema_text.contains("150") {
                break;
            }
            let _ = plugin.poll_tsx();
        }
        assert!(schema_text.contains("150"), "total words: {schema_text}");
        assert!(schema_text.contains("#项目"), "tag table: {schema_text}");

        let (response, effects) = plugin
            .call_json(
                "obnote_on_command",
                &json!({"commandId": "insert-stats"}),
                ctx.clone(),
            )
            .unwrap();
        // TSX command handlers return void; the insert effect is the
        // observable result.
        let _ = response;
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::InsertText(t) if t.contains("150"))),
            "insert effect: {effects:?}"
        );

        let (schema, _) = plugin
            .call_json(
                "obnote_on_code_block",
                &json!({"language": "wordstats", "source": "one two\nthree"}),
                ctx,
            )
            .unwrap();
        assert!(schema.to_string().contains("wordstats"));
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn all_builtin_tsx_examples_load_and_render() {
        // Every shipped example is TSX now; each must discover, load
        // (registration alignment) and render its main view. This
        // catches transpiler-subset slips that static check misses.
        for entry in crate::market::builtin_catalog() {
            let vault = temp_dir(&format!("example-{}", entry.id));
            let example = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("examples/plugins")
                .join(&entry.id);
            let dir = plugins_dir(&vault).join(&entry.id);
            std::fs::create_dir_all(&dir).unwrap();
            for entry_file in std::fs::read_dir(&example).unwrap() {
                let entry_file = entry_file.unwrap();
                let name = entry_file.file_name().to_string_lossy().to_string();
                // Plugin sources only: manifest + flat ts/tsx modules
                // (calendar splits logic into calendar-core.ts);
                // *.test.ts is author-side, not shipped.
                if name == "manifest.json"
                    || ((name.ends_with(".ts") || name.ends_with(".tsx"))
                        && !name.ends_with(".test.ts"))
                {
                    std::fs::copy(entry_file.path(), dir.join(&name)).unwrap();
                }
            }
            let discovered = discover(&vault).into_iter().next().unwrap();
            assert!(
                discovered.error.is_none(),
                "{}: {:?}",
                entry.id,
                discovered.error
            );
            let mut plugin = load_plugin_with_state(
                &vault,
                &discovered,
                None,
                &PluginGrants::of_manifest(discovered.manifest.as_ref().unwrap()),
            )
            .unwrap_or_else(|e| panic!("{} load failed: {e}", entry.id));
            // daily-quote's view fetches the network on mount; load
            // coverage is enough for it in tests.
            if entry.id != "daily-quote" {
                let view_id = if entry.id == "word-stats" {
                    "stats"
                } else {
                    "main"
                };
                let ctx = HostContext {
                    notes: vec![NoteInfo {
                        path: "a.md".into(),
                        title: "甲".into(),
                        word_count: 42,
                        tags: vec!["项目".into()],
                    }],
                    language: "zh".into(),
                    ..HostContext::default()
                };
                for _ in 0..5 {
                    let (schema, _) = plugin
                        .call_json(
                            "obnote_on_view_render",
                            &json!({"viewId": view_id}),
                            ctx.clone(),
                        )
                        .unwrap_or_else(|e| panic!("{} render failed: {e}", entry.id));
                    assert!(
                        !schema.to_string().contains("出错"),
                        "{}: {schema}",
                        entry.id
                    );
                    let _ = plugin.poll_tsx();
                }
            }
            let _ = std::fs::remove_dir_all(&vault);
        }
    }

    fn session_manifest(perms: Vec<Permission>) -> Manifest {
        let mut m: Manifest = serde_json::from_str(
            r#"{"id":"test.api","name":"API 测试","version":"0.1.0","kind":"declarative","permissions":[],"networkDomains":["api.example.com"],"contributes":{}}"#,
        )
        .unwrap();
        m.permissions = perms;
        m
    }

    #[test]
    fn net_fetch_fence_and_clipboard_gate() {
        let vault = temp_dir("api-fence");
        let manifest = session_manifest(vec![
            Permission::Network,
            Permission::Clipboard,
            Permission::VaultWrite,
            Permission::VaultRead,
        ]);
        let mut ctx = HostContext::default();
        ctx.clipboard = Some("剪贴板内容".into());
        let mut session = HostSession::new(&vault, &vault, &manifest, ctx, false);
        // Domain outside the approved allowlist: denied, logged.
        let r = session.call("net.fetch", json!({"url": "https://evil.example.com/x"}));
        assert_eq!(r["ok"], json!(false), "{r}");
        // Intranet / http / localhost all denied without local scope.
        for url in [
            "https://127.0.0.1/admin",
            "http://api.example.com/x",
            "https://localhost:8080/x",
            "https://10.0.0.5/x",
        ] {
            let r = session.call("net.fetch", json!({"url": url}));
            assert_eq!(r["ok"], json!(false), "{url} -> {r}");
        }
        // Clipboard read works with permission + snapshot, logged.
        let r = session.call("clipboard.read", json!({}));
        assert_eq!(r["result"]["text"], json!("剪贴板内容"));
        let usage = session.take_usage();
        assert!(usage.iter().any(|u| u.method == "net.fetch" && !u.ok));
        assert!(usage.iter().any(|u| u.method == "clipboard.read" && u.ok));

        // Without the clipboard permission the call is refused.
        let manifest2 = session_manifest(vec![Permission::Network]);
        let mut ctx2 = HostContext::default();
        ctx2.clipboard = Some("secret".into());
        let mut session2 = HostSession::new(&vault, &vault, &manifest2, ctx2, false);
        let r = session2.call("clipboard.read", json!({}));
        assert_eq!(r["ok"], json!(false), "{r}");
        // Render path (no snapshot) refuses even with permission.
        let mut session3 =
            HostSession::new(&vault, &vault, &manifest, HostContext::default(), false);
        let r = session3.call("clipboard.read", json!({}));
        assert_eq!(r["ok"], json!(false), "{r}");
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn net_fetch_local_mock_server() {
        // Local mock HTTP server; only reachable with the explicit
        // allowLocalNetwork scope (the approval-bound fence).
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let body = r#"{"quote":"本地 mock"}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(resp.as_bytes()).unwrap();
        });
        let vault = temp_dir("api-mock");
        let mut manifest = session_manifest(vec![Permission::Network]);
        manifest.allow_local_network = true;
        manifest.network_domains = Vec::new();
        let mut session =
            HostSession::new(&vault, &vault, &manifest, HostContext::default(), false);
        let r = session.call(
            "net.fetch",
            json!({"url": format!("http://127.0.0.1:{port}/quote")}),
        );
        assert_eq!(r["ok"], json!(true), "{r}");
        assert_eq!(r["result"]["status"], json!(200));
        assert_eq!(r["result"]["json"]["quote"], json!("本地 mock"));
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn delete_rename_search_and_data_sort_effects() {
        let vault = temp_dir("api-effects");
        let manifest = session_manifest(vec![Permission::VaultWrite, Permission::VaultRead]);
        let mut session =
            HostSession::new(&vault, &vault, &manifest, HostContext::default(), false);
        let r = session.call("vault.deleteNote", json!({"path": "旧.md"}));
        assert_eq!(r["ok"], json!(true), "{r}");
        let r = session.call(
            "vault.renameNote",
            json!({"from": "a.md", "to": "文件夹/b.md"}),
        );
        assert_eq!(r["ok"], json!(true), "{r}");
        // Path escape refused.
        let r = session.call("vault.deleteNote", json!({"path": "../outside.md"}));
        assert_eq!(r["ok"], json!(false), "{r}");
        let effects = session.take_effects();
        assert!(effects
            .iter()
            .any(|e| matches!(e, Effect::DeleteNote { .. })));
        assert!(effects
            .iter()
            .any(|e| matches!(e, Effect::RenameNote { .. })));
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn per_item_revocation_denies_only_that_permission() {
        let vault = temp_dir("revoke");
        let manifest = session_manifest(vec![Permission::VaultRead, Permission::VaultWrite]);
        let mut store = TrustStore::load_from(vault.join("trust.json"));
        store.set_trusted(&vault, true);
        store.approve_manifest(&vault, &manifest);

        // Revoke vault:write only: plugin still loads, no re-approval.
        store.revoke_permission(&vault, "test.api", Permission::VaultWrite);
        let trust = store.trust_for(&vault);
        assert!(!needs_approval(&manifest, &trust));
        assert!(can_load(&trust, true, &manifest).is_ok());
        let grants = PluginGrants::effective(&manifest, &trust);
        assert_eq!(grants.permissions, vec![Permission::VaultRead]);

        // Host call needing the revoked item is denied; others work.
        let mut session = HostSession::new_with_grants(
            &vault,
            &vault,
            &manifest,
            HostContext::default(),
            false,
            &grants,
        );
        let denied = session.call("vault.createNote", json!({"path": "x.md", "content": "hi"}));
        assert_eq!(denied["ok"], json!(false));
        assert_eq!(denied["error"]["code"], json!("permission_denied"));
        let allowed = session.call("vault.listNotes", json!({}));
        assert_eq!(allowed["ok"], json!(true));

        // Restore brings the grant back without whole re-approval.
        store.restore_permission(&vault, "test.api", Permission::VaultWrite);
        let trust = store.trust_for(&vault);
        let grants = PluginGrants::effective(&manifest, &trust);
        assert!(grants.permissions.contains(&Permission::VaultWrite));
        assert!(!needs_approval(&manifest, &trust));
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn legacy_approval_record_migrates_to_per_item_all_on() {
        // Pre-revocation record shape: no revoked / network_ceilings.
        let vault = temp_dir("legacy");
        let manifest = session_manifest(vec![Permission::VaultRead, Permission::Network]);
        let created = vault_created_secs(&vault);
        let legacy = format!(
            r#"{{"vaults":{{{}:{{"created":{created},"trusted":true,"approvals":{{"test.api":["vault:read","network"]}},"network_scopes":{{"test.api":{{"domains":["api.example.com"],"allow_local":false}}}}}}}}}}"#,
            serde_json::to_string(&vault_key(&vault)).unwrap()
        );
        std::fs::write(vault.join("trust.json"), legacy).unwrap();
        let store = TrustStore::load_from(vault.join("trust.json"));
        let trust = store.trust_for(&vault);
        assert!(trust.revoked.is_empty());
        assert!(!needs_approval(&manifest, &trust));
        assert!(can_load(&trust, true, &manifest).is_ok());
        let grants = PluginGrants::effective(&manifest, &trust);
        assert_eq!(grants.permissions.len(), 2);
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn narrowed_network_scope_stays_approved_and_enforced() {
        let vault = temp_dir("narrow");
        let mut manifest = session_manifest(vec![Permission::Network]);
        manifest.network_domains = vec!["api.example.com".into(), "cdn.example.com".into()];
        manifest.allow_local_network = true;
        let mut store = TrustStore::load_from(vault.join("trust.json"));
        store.set_trusted(&vault, true);
        store.approve_manifest(&vault, &manifest);
        // User narrows: drop cdn + local. No re-approval, policy shrinks.
        store.set_network_scope(
            &vault,
            &manifest,
            NetworkScope {
                domains: vec!["api.example.com".into()],
                allow_local: false,
            },
        );
        let trust = store.trust_for(&vault);
        assert!(!needs_approval(&manifest, &trust));
        let grants = PluginGrants::effective(&manifest, &trust);
        let policy = grants.net_policy(&manifest);
        assert_eq!(policy.allowed_domains, vec!["api.example.com".to_string()]);
        assert!(!policy.allow_local);
        // Narrowing can never widen beyond the manifest ceiling.
        store.set_network_scope(
            &vault,
            &manifest,
            NetworkScope {
                domains: vec!["evil.example.com".into()],
                allow_local: true,
            },
        );
        let trust = store.trust_for(&vault);
        let scope = trust.network_scopes.get("test.api").unwrap();
        assert!(scope.domains.is_empty());
        // Manifest expanding past the approved ceiling re-approves.
        manifest.network_domains.push("new.example.com".into());
        assert!(needs_approval(&manifest, &trust));
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn network_scope_expansion_needs_reapproval() {
        let vault = temp_dir("api-scope");
        let mut manifest = session_manifest(vec![Permission::Network]);
        let mut store = TrustStore::load_from(vault.join("trust.json"));
        store.set_trusted(&vault, true);
        store.approve_manifest(&vault, &manifest);
        let trust = store.trust_for(&vault);
        assert!(!needs_approval(&manifest, &trust));
        // Widening the domain list invalidates the approval.
        manifest.network_domains.push("other.example.com".into());
        assert!(needs_approval(&manifest, &trust));
        // Asking for local network too.
        manifest.network_domains = vec!["api.example.com".into()];
        manifest.allow_local_network = true;
        assert!(needs_approval(&manifest, &trust));
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn discovery_greys_out_of_range_api_version() {
        let vault = temp_dir("discover-api");
        write_plugin(
            &vault,
            "future",
            &manifest_json("future", "[]")
                .replace(r#""kind":"tsx""#, r#""kind":"tsx","apiVersion":"2.0""#),
            &[("main.tsx", TSX_MAIN)],
        );
        write_plugin(
            &vault,
            "legacy",
            &manifest_json("legacy", "[]"),
            &[("main.tsx", TSX_MAIN)],
        );
        let found = discover(&vault);
        let by_id = |id: &str| found.iter().find(|d| d.folder == id).unwrap();
        let err = by_id("future").error.as_ref().unwrap();
        assert!(err.contains("apiVersion"), "{err}");
        // No apiVersion declared: legacy plugin still discovers clean.
        assert!(
            by_id("legacy").error.is_none(),
            "{:?}",
            by_id("legacy").error
        );
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn block_api_permission_document_kind_and_effect() {
        let vault = temp_dir("blocks");
        let xml = "<title>演示</title>\n<p>第一段</p>\n<future-block>未知</future-block>\n";
        let ctx = |path: &str| HostContext {
            active: Some(ActiveNote {
                path: path.to_string(),
                title: "演示".into(),
                selection: String::new(),
            }),
            active_xml: Some(xml.to_string()),
            ..Default::default()
        };
        let session = |permissions: &str, path: &str| {
            let manifest: Manifest =
                serde_json::from_str(&manifest_json("blocks", permissions)).unwrap();
            HostSession::new(&vault, &vault, &manifest, ctx(path), false)
        };
        // No editor:read/write grants: per-call permission recheck.
        let mut denied = session("[]", "doc.xml");
        let resp = denied.call("editor.getBlocks", json!({}));
        assert_eq!(resp["error"]["code"], json!("permission_denied"), "{resp}");
        let resp = denied.call(
            "editor.insertBlock",
            json!({"block": {"type": "todo", "text": "x"}}),
        );
        assert_eq!(resp["error"]["code"], json!("permission_denied"), "{resp}");
        // .md active document: explicit not_block_document.
        let mut md = session(r#"["editor:read", "editor:write"]"#, "note.md");
        let resp = md.call("editor.getBlocks", json!({}));
        assert_eq!(resp["error"]["code"], json!("not_block_document"), "{resp}");
        let resp = md.call("editor.deleteBlock", json!({"id": "0"}));
        assert_eq!(resp["error"]["code"], json!("not_block_document"), "{resp}");
        // .xml: read tree, insert queues a BlockWrite effect with
        // the computed document; unknown block preserved.
        let mut ok_session = session(r#"["editor:read", "editor:write"]"#, "doc.xml");
        let resp = ok_session.call("editor.getBlocks", json!({}));
        assert_eq!(resp["ok"], json!(true), "{resp}");
        assert_eq!(resp["result"]["blocks"][1]["type"], json!("raw"));
        let resp = ok_session.call(
            "editor.insertBlock",
            json!({"afterId": "0", "block": {"type": "todo", "text": "插件待办"}}),
        );
        assert_eq!(resp["ok"], json!(true), "{resp}");
        assert_eq!(resp["result"]["id"], json!("1"));
        let effects = ok_session.take_effects();
        assert_eq!(effects.len(), 1);
        match &effects[0] {
            Effect::BlockWrite {
                path,
                xml: new_xml,
                summary,
                ..
            } => {
                assert_eq!(path, "doc.xml");
                assert!(new_xml.contains("插件待办"));
                assert!(new_xml.contains("<future-block>未知</future-block>"));
                assert!(summary.contains("插入待办块"));
            }
            other => panic!("expected BlockWrite, got {other:?}"),
        }
        // Readonly block write refused at dispatch, no effect queued.
        let resp = ok_session.call("editor.deleteBlock", json!({"id": "1"}));
        assert_eq!(resp["error"]["code"], json!("readonly_block"), "{resp}");
        assert!(ok_session.take_effects().is_empty());
        let _ = std::fs::remove_dir_all(&vault);
    }
}

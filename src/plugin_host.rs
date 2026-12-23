//! Third-party WASM plugin host (P1).
//!
//! Security model: a vault's plugins never run until (1) the user trusts
//! the vault — the trust switch lives *outside* the vault in the user
//! config dir, keyed by vault path + creation time, so a vault cannot
//! enable its own plugins — and (2) the user approves the exact
//! permission set the manifest declares. Approvals are also stored
//! outside the vault; if a later manifest asks for more, approval is
//! required again. Installation never auto-enables.
//!
//! Sandbox: wasmtime with fuel + memory limits, no WASI. The single
//! `env.host_call` import is the entire capability surface; every call is
//! re-checked against the approved permissions. Requests/responses are
//! JSON. Guest ABI (docs/plugin-sdk.md): exports `memory`,
//! `obnote_alloc(len)->ptr`, `obnote_free(ptr,len)`, and
//! `obnote_on_command/on_view_render/on_event/on_code_block(ptr,len)->i64`
//! where the i64 packs `(ptr<<32)|len` of a JSON response; optional
//! `obnote_on_load/on_unload()->i32`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use wasmtime::{
    Caller, Config, Engine, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder,
    TypedFunc,
};

use crate::base::{self, BaseDef, Filter, NoteData};
use crate::plugin::{Manifest, Permission, PluginKind};
use crate::properties::{self, PropType, PropValue};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Decode standard base64 (RFC 4648, with padding), ignoring ASCII
/// whitespace so 76-column wrapped text works. The bundled example
/// plugin ships as `main.wasm.b64` text in the repo (binary files do
/// not survive every distribution channel); it is decoded at install
/// time and written out as real `main.wasm` bytes. Hand-rolled to
/// avoid a dependency for one call site.
pub fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    fn value(byte: u8) -> Option<u32> {
        match byte {
            b'A'..=b'Z' => Some((byte - b'A') as u32),
            b'a'..=b'z' => Some((byte - b'a' + 26) as u32),
            b'0'..=b'9' => Some((byte - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::with_capacity(input.len() / 4 * 3);
    let mut acc: u32 = 0;
    let mut acc_bits: u32 = 0;
    let mut padding = 0usize;
    for byte in input.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if byte == b'=' {
            padding += 1;
            continue;
        }
        if padding > 0 {
            return Err("base64 数据在填充符之后仍有内容".into());
        }
        let v = value(byte).ok_or_else(|| format!("非法 base64 字符：{}", byte as char))?;
        acc = (acc << 6) | v;
        acc_bits += 6;
        if acc_bits >= 8 {
            acc_bits -= 8;
            out.push((acc >> acc_bits) as u8);
        }
    }
    if padding > 2 {
        return Err("base64 填充符过多".into());
    }
    // Leftover bits must be zero and fewer than a full byte, and the
    // total length (data + padding) must complete a 4-char quantum.
    if acc_bits >= 6 || (acc & ((1u32 << acc_bits) - 1)) != 0 {
        return Err("base64 长度不合法".into());
    }
    Ok(out)
}
/// Fuel per host entry call; a runaway plugin traps instead of hanging UI.
const FUEL_PER_CALL: u64 = 50_000_000;
const MEMORY_LIMIT: usize = 16 * 1024 * 1024;

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct DiscoveredPlugin {
    pub dir: PathBuf,
    /// Folder name (used as id hint when the manifest is unreadable).
    pub folder: String,
    pub manifest: Option<Manifest>,
    /// Why this plugin cannot load (bad manifest, missing wasm, …).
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
                            Err(_) => {
                                discovered.error = Some("缺少 plugin.json".into())
                            }
                            Ok(text) => {
                                if let Err(err) = crate::declarative::validate_package(
                                    &manifest,
                                    &text,
                                ) {
                                    discovered.error = Some(err);
                                }
                            }
                        }
                    } else if !folder_path.join("main.wasm").is_file() {
                        discovered.error = Some("缺少 main.wasm".into());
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VaultTrust {
    /// Vault directory creation time (secs); a recreated vault at the
    /// same path does not inherit trust.
    pub created: u64,
    pub trusted: bool,
    /// plugin id -> approved permission set.
    #[serde(default)]
    pub approvals: BTreeMap<String, Vec<Permission>>,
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

/// Gate every load passes through: restricted mode, enablement, approval.
pub fn can_load(
    trust: &VaultTrust,
    enabled: bool,
    manifest: &Manifest,
) -> Result<(), String> {
    if !trust.trusted {
        return Err("受限模式：此 Vault 未受信任，第三方插件代码不会运行".into());
    }
    if !enabled {
        return Err("插件未启用".into());
    }
    let missing = unapproved_permissions(manifest, trust.approvals.get(&manifest.id));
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
#[derive(Debug, Clone, Default)]
pub struct HostContext {
    pub notes: Vec<NoteInfo>,
    pub contents: HashMap<String, String>,
    pub active: Option<ActiveNote>,
    /// Typed-property snapshot for `data.query` (P2 data layer).
    pub data_notes: Vec<NoteData>,
    /// User AI provider config for `ai.complete` (P3). The key stays in
    /// host memory; plugins only receive completion text.
    pub ai_config: Option<crate::ai::AiConfig>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Notice(String),
    Log(String),
    InsertText(String),
    CreateNote { path: String, content: String },
    UpdateNote { path: String, content: String },
    SetStatus(String),
}

struct HostState {
    vault_root: PathBuf,
    plugin_dir: PathBuf,
    permissions: Vec<Permission>,
    ctx: HostContext,
    effects: Vec<Effect>,
    limits: StoreLimits,
    /// ai.complete rate limit: (window start, calls in window).
    ai_calls: (std::time::Instant, u32),
    /// Trial/preview mode: writes are captured as effects only,
    /// storage.set does not persist, ai.complete returns mock text.
    dry_run: bool,
}

/// Host-call session shared by the WASM sandbox and the declarative
/// interpreter (P4): same dispatch, same per-call permission recheck,
/// same effects. The declarative runtime and AI-generation trial runs
/// drive this directly; WASM reaches it via `env.host_call`.
pub struct HostSession {
    state: HostState,
}

impl HostSession {
    pub fn new(
        vault_root: &Path,
        plugin_dir: &Path,
        permissions: Vec<Permission>,
        ctx: HostContext,
        dry_run: bool,
    ) -> HostSession {
        HostSession {
            state: HostState {
                vault_root: vault_root.to_path_buf(),
                plugin_dir: plugin_dir.to_path_buf(),
                permissions,
                ctx,
                effects: Vec::new(),
                limits: StoreLimitsBuilder::new().build(),
                ai_calls: (std::time::Instant::now(), 0),
                dry_run,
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

    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.state.effects)
    }
}

fn err_response(code: &str, message: impl Into<String>) -> Value {
    json!({"ok": false, "error": {"code": code, "message": message.into()}})
}

pub fn required_permission(method: &str) -> Option<Permission> {
    match method {
        "vault.listNotes" | "vault.readNote" | "data.query" | "data.getProperties" => {
            Some(Permission::VaultRead)
        }
        "vault.createNote" | "vault.updateNote" | "data.setProperty" => {
            Some(Permission::VaultWrite)
        }
        "editor.getActiveNote" | "editor.getSelection" => Some(Permission::EditorRead),
        "editor.insertText" => Some(Permission::EditorWrite),
        "network.fetch" => Some(Permission::Network),
        "clipboard.read" | "clipboard.write" => Some(Permission::Clipboard),
        "ai.invoke" | "ai.complete" => Some(Permission::AiInvoke),
        _ => None,
    }
}

/// Validate a plugin-supplied note path: confined, `.md`, not in a hidden
/// config directory. Returns the normalized vault-relative path.
pub fn checked_note_path(raw: &str) -> Result<String, String> {
    let rel = crate::vaultfs::normalize_rel(raw)?;
    if rel.starts_with(".obnote/") || rel.starts_with(".obsidian/") || rel == ".obnote" {
        return Err("不允许访问配置目录".into());
    }
    if !rel.ends_with(".md") {
        return Err("只允许 .md 笔记路径".into());
    }
    Ok(rel)
}

fn dispatch(state: &mut HostState, request: &Value) -> Value {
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
                    match crate::vaultfs::confined_path(&state.vault_root, &rel)
                        .and_then(|p| {
                            std::fs::read_to_string(&p)
                                .map_err(|e| format!("读取失败：{e}"))
                        }) {
                        Ok(content) => ok(json!({"path": rel, "content": content})),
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
            let def = BaseDef {
                filters: if filters.is_empty() {
                    None
                } else {
                    Some(Filter::And(filters))
                },
                formulas: Vec::new(),
                display_names: BTreeMap::new(),
                views: Vec::new(),
            };
            let limit = params
                .get("limit")
                .and_then(|l| l.as_u64())
                .unwrap_or(100)
                .min(1000) as usize;
            let notes: Vec<Value> = state
                .ctx
                .data_notes
                .iter()
                .filter(|n| base::matches(&def, n))
                .take(limit)
                .map(|n| {
                    json!({
                        "path": n.rel_path,
                        "title": n.title,
                        "tags": n.tags,
                        "properties": props_to_json(&n.props),
                    })
                })
                .collect();
            ok(json!({"notes": notes}))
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
                    let content = state
                        .ctx
                        .contents
                        .get(&rel)
                        .cloned()
                        .or_else(|| {
                            crate::vaultfs::confined_path(&state.vault_root, &rel)
                                .ok()
                                .and_then(|p| std::fs::read_to_string(p).ok())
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
        "log" => {
            let message = params
                .get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("")
                .to_string();
            state.effects.push(Effect::Log(message));
            ok(json!({}))
        }
        "ai.complete" | "ai.invoke" => {
            // params: {prompt: string, system?: string, maxTokens?: n}
            // Permission ai:invoke already rechecked above. Length caps +
            // per-plugin rate limit (20/min) bound cost; the API key
            // never leaves host memory.
            let prompt = params
                .get("prompt")
                .and_then(|p| p.as_str())
                .unwrap_or("")
                .to_string();
            if prompt.trim().is_empty() {
                return err_response("invalid_params", "prompt 不能为空");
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
                return ok(json!({
                    "text": "（试运行 Mock AI 回复）",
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
            messages.push(crate::ai::ChatMessage::new("user", prompt));
            let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            match crate::ai::complete(&config, &messages, &cancel) {
                Ok(outcome) => ok(json!({
                    "text": outcome.text.chars().take(20000).collect::<String>(),
                    "model": config.model,
                    "provider": config.provider.label(),
                })),
                Err(err) => err_response("ai_error", err.describe()),
            }
        }
        "network.fetch" | "clipboard.read" | "clipboard.write" => {
            err_response("not_implemented", format!("{method} 在 v1 尚未开放"))
        }
        _ => err_response("unknown_method", format!("未知 host 方法 {method}")),
    }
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
            let ty = if ty == PropType::List { PropType::Text } else { ty };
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
    let json = serde_json::to_string_pretty(&Value::Object(data.clone()))
        .map_err(|e| e.to_string())?;
    let tmp = plugin_dir.join("data.json.tmp");
    std::fs::write(&tmp, json).map_err(|e| format!("写入插件数据失败：{e}"))?;
    std::fs::rename(&tmp, plugin_dir.join("data.json"))
        .map_err(|e| format!("写入插件数据失败：{e}"))
}

// ---------------------------------------------------------------------------
// WASM runtime
// ---------------------------------------------------------------------------

pub struct PluginHost {
    engine: Engine,
}

impl PluginHost {
    pub fn new() -> Result<PluginHost, String> {
        let mut config = Config::new();
        config.consume_fuel(true);
        // No WASI, no component model: core modules + one host import.
        let engine = Engine::new(&config).map_err(|e| format!("wasmtime 初始化失败：{e}"))?;
        Ok(PluginHost { engine })
    }

    /// Compile + instantiate a discovered plugin. Caller must have passed
    /// [`can_load`] first; this only checks the module itself.
    pub fn load(
        &self,
        vault_root: &Path,
        discovered: &DiscoveredPlugin,
    ) -> Result<LoadedPlugin, String> {
        let manifest = discovered
            .manifest
            .clone()
            .ok_or_else(|| "manifest 不可用".to_string())?;
        if let Some(err) = &discovered.error {
            return Err(err.clone());
        }
        let bytes = std::fs::read(discovered.dir.join("main.wasm"))
            .map_err(|e| format!("读取 main.wasm 失败：{e}"))?;
        let module = Module::new(&self.engine, &bytes)
            .map_err(|e| format!("main.wasm 编译失败：{e}"))?;

        let limits = StoreLimitsBuilder::new()
            .memory_size(MEMORY_LIMIT)
            .table_elements(10_000)
            .instances(1)
            .memories(1)
            .build();
        let state = HostState {
            vault_root: vault_root.to_path_buf(),
            plugin_dir: discovered.dir.clone(),
            permissions: manifest.permissions.clone(),
            ctx: HostContext::default(),
            effects: Vec::new(),
            limits,
            ai_calls: (std::time::Instant::now(), 0),
            dry_run: false,
        };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|s: &mut HostState| &mut s.limits);
        store
            .set_fuel(FUEL_PER_CALL)
            .map_err(|e| format!("fuel 设置失败：{e}"))?;

        let mut linker = Linker::new(&self.engine);
        linker
            .func_wrap(
                "env",
                "host_call",
                |mut caller: Caller<'_, HostState>, ptr: i32, len: i32| -> i64 {
                    host_call(&mut caller, ptr, len)
                },
            )
            .map_err(|e| format!("host import 注册失败：{e}"))?;
        let instance = linker
            .instantiate(&mut store, &module)
            .map_err(|e| format!("插件实例化失败：{e}"))?;
        // ABI surface check up front so a malformed plugin fails at load,
        // not on first command.
        for export in ["memory", "obnote_alloc", "obnote_free"] {
            if instance.get_export(&mut store, export).is_none() {
                return Err(format!("插件缺少必需导出 {export}（见 plugin-sdk ABI）"));
            }
        }
        let mut plugin = LoadedPlugin {
            manifest,
            store,
            instance,
        };
        // on_load is optional; a trap here fails the load visibly.
        if plugin
            .instance
            .get_typed_func::<(), i32>(&mut plugin.store, "obnote_on_load")
            .is_ok()
        {
            plugin.call_void("obnote_on_load")?;
        }
        Ok(plugin)
    }
}

/// `env.host_call(ptr, len) -> packed(ptr, len)`: read JSON request from
/// guest memory, dispatch, write JSON response into guest-allocated
/// memory. Any failure becomes an error envelope, never a host panic.
fn host_call(caller: &mut Caller<'_, HostState>, ptr: i32, len: i32) -> i64 {
    let response = match read_guest(caller, ptr, len) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(request) => dispatch(caller.data_mut(), &request),
            Err(e) => err_response("bad_request", format!("请求 JSON 无效：{e}")),
        },
        Err(e) => err_response("bad_request", e),
    };
    let bytes = response.to_string().into_bytes();
    match write_guest(caller, &bytes) {
        Ok((out_ptr, out_len)) => ((out_ptr as i64) << 32) | (out_len as i64),
        Err(_) => 0,
    }
}

fn guest_memory(caller: &mut Caller<'_, HostState>) -> Result<Memory, String> {
    caller
        .get_export("memory")
        .and_then(|e| e.into_memory())
        .ok_or_else(|| "插件未导出 memory".to_string())
}

fn read_guest(caller: &mut Caller<'_, HostState>, ptr: i32, len: i32) -> Result<String, String> {
    if ptr < 0 || len < 0 || len > 4 * 1024 * 1024 {
        return Err("guest 指针/长度不合法".into());
    }
    let memory = guest_memory(caller)?;
    let mut buf = vec![0u8; len as usize];
    memory
        .read(&*caller, ptr as usize, &mut buf)
        .map_err(|e| format!("读取 guest 内存失败：{e}"))?;
    String::from_utf8(buf).map_err(|_| "guest 数据不是 UTF-8".to_string())
}

fn write_guest(caller: &mut Caller<'_, HostState>, bytes: &[u8]) -> Result<(i32, i32), String> {
    let alloc: TypedFunc<i32, i32> = caller
        .get_export("obnote_alloc")
        .and_then(|e| e.into_func())
        .ok_or_else(|| "插件未导出 obnote_alloc".to_string())?
        .typed(&*caller)
        .map_err(|e| format!("obnote_alloc 签名错误：{e}"))?;
    let ptr = alloc
        .call(&mut *caller, bytes.len() as i32)
        .map_err(|e| format!("obnote_alloc 调用失败：{e}"))?;
    if ptr <= 0 {
        return Err("obnote_alloc 返回空指针".into());
    }
    let memory = guest_memory(caller)?;
    memory
        .write(&mut *caller, ptr as usize, bytes)
        .map_err(|e| format!("写入 guest 内存失败：{e}"))?;
    Ok((ptr, bytes.len() as i32))
}

pub struct LoadedPlugin {
    pub manifest: Manifest,
    store: Store<HostState>,
    instance: wasmtime::Instance,
}

impl LoadedPlugin {
    fn call_void(&mut self, export: &str) -> Result<(), String> {
        self.store
            .set_fuel(FUEL_PER_CALL)
            .map_err(|e| e.to_string())?;
        let func: TypedFunc<(), i32> = self
            .instance
            .get_typed_func(&mut self.store, export)
            .map_err(|e| format!("{export} 不可用：{e}"))?;
        func.call(&mut self.store, ())
            .map_err(|e| trap_message(export, &e))?;
        Ok(())
    }

    pub fn unload(&mut self) {
        if self
            .instance
            .get_typed_func::<(), i32>(&mut self.store, "obnote_on_unload")
            .is_ok()
        {
            let _ = self.call_void("obnote_on_unload");
        }
    }

    /// Call a JSON-in/JSON-out export (`obnote_on_command` etc.) with a
    /// fresh host context; returns the plugin's JSON response plus the
    /// effects it queued through host calls.
    pub fn call_json(
        &mut self,
        export: &str,
        payload: &Value,
        ctx: HostContext,
    ) -> Result<(Value, Vec<Effect>), String> {
        self.store.data_mut().ctx = ctx;
        self.store.data_mut().effects.clear();
        self.store
            .set_fuel(FUEL_PER_CALL)
            .map_err(|e| e.to_string())?;
        let func: TypedFunc<(i32, i32), i64> = self
            .instance
            .get_typed_func(&mut self.store, export)
            .map_err(|_| format!("插件未导出 {export}"))?;
        let alloc: TypedFunc<i32, i32> = self
            .instance
            .get_typed_func(&mut self.store, "obnote_alloc")
            .map_err(|e| format!("obnote_alloc 不可用：{e}"))?;
        let free: TypedFunc<(i32, i32), ()> = self
            .instance
            .get_typed_func(&mut self.store, "obnote_free")
            .map_err(|e| format!("obnote_free 不可用：{e}"))?;
        let memory = self
            .instance
            .get_memory(&mut self.store, "memory")
            .ok_or_else(|| "插件未导出 memory".to_string())?;

        let input = payload.to_string().into_bytes();
        let in_ptr = alloc
            .call(&mut self.store, input.len() as i32)
            .map_err(|e| trap_message("obnote_alloc", &e))?;
        if in_ptr <= 0 {
            return Err("obnote_alloc 返回空指针".into());
        }
        memory
            .write(&mut self.store, in_ptr as usize, &input)
            .map_err(|e| format!("写入插件内存失败：{e}"))?;
        let packed = func
            .call(&mut self.store, (in_ptr, input.len() as i32))
            .map_err(|e| trap_message(export, &e))?;
        let _ = free.call(&mut self.store, (in_ptr, input.len() as i32));
        let out_ptr = (packed >> 32) as i32;
        let out_len = (packed & 0xffff_ffff) as i32;
        if out_ptr <= 0 || out_len < 0 || out_len > 4 * 1024 * 1024 {
            return Err(format!("{export} 返回了不合法的响应指针/长度"));
        }
        let mut buf = vec![0u8; out_len as usize];
        memory
            .read(&self.store, out_ptr as usize, &mut buf)
            .map_err(|e| format!("读取插件响应失败：{e}"))?;
        let _ = free.call(&mut self.store, (out_ptr, out_len));
        let text = String::from_utf8(buf).map_err(|_| "插件响应不是 UTF-8".to_string())?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|e| format!("插件响应不是合法 JSON：{e}"))?;
        let effects = std::mem::take(&mut self.store.data_mut().effects);
        Ok((value, effects))
    }
}

/// A loaded third-party plugin, either kind. The app only ever sees
/// this surface: manifest + JSON entry calls + effects, so WASM and
/// declarative plugins share registry, settings and approval flows.
pub enum PluginRuntime {
    Wasm(LoadedPlugin),
    Declarative(Box<crate::declarative::DeclarativePlugin>),
}

impl PluginRuntime {
    pub fn manifest(&self) -> &Manifest {
        match self {
            PluginRuntime::Wasm(p) => &p.manifest,
            PluginRuntime::Declarative(p) => &p.manifest,
        }
    }
    pub fn call_json(
        &mut self,
        export: &str,
        payload: &Value,
        ctx: HostContext,
    ) -> Result<(Value, Vec<Effect>), String> {
        match self {
            PluginRuntime::Wasm(p) => p.call_json(export, payload, ctx),
            PluginRuntime::Declarative(p) => p.call_json(export, payload, ctx),
        }
    }
    pub fn unload(&mut self) {
        if let PluginRuntime::Wasm(p) = self {
            p.unload();
        }
    }
}

/// Load either kind. Caller must have passed [`can_load`] first.
/// Declarative plugins need no WASM engine, so they still load when
/// wasmtime initialization failed.
pub fn load_plugin(
    host: Option<&PluginHost>,
    vault_root: &Path,
    discovered: &DiscoveredPlugin,
) -> Result<PluginRuntime, String> {
    let manifest = discovered
        .manifest
        .clone()
        .ok_or_else(|| "manifest 不可用".to_string())?;
    match manifest.kind {
        PluginKind::Declarative => Ok(PluginRuntime::Declarative(Box::new(
            crate::declarative::DeclarativePlugin::load(vault_root, discovered)?,
        ))),
        PluginKind::Wasm => {
            let host = host.ok_or_else(|| "WASM 运行时初始化失败".to_string())?;
            Ok(PluginRuntime::Wasm(host.load(vault_root, discovered)?))
        }
    }
}

fn trap_message(export: &str, err: &wasmtime::Error) -> String {
    let text = format!("{err}");
    if err.downcast_ref::<wasmtime::Trap>() == Some(&wasmtime::Trap::OutOfFuel)
        || text.contains("fuel")
    {
        format!("插件 {export} 超时被终止（fuel 耗尽）")
    } else {
        format!("插件 {export} 执行失败：{text}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_base64_round_trip_and_rejects_garbage() {
        assert_eq!(decode_base64("").unwrap(), b"");
        assert_eq!(decode_base64("Zg==").unwrap(), b"f");
        assert_eq!(decode_base64("Zm8=").unwrap(), b"fo");
        assert_eq!(decode_base64("Zm9v").unwrap(), b"foo");
        // 76-column wrapping and other whitespace are ignored.
        assert_eq!(decode_base64("Zm9v\nYmFy\r\n").unwrap(), b"foobar");
        assert_eq!(
            decode_base64("AAEC/f7/").unwrap(),
            vec![0u8, 1, 2, 0xfd, 0xfe, 0xff]
        );
        assert!(decode_base64("Zm9v!").is_err(), "illegal character");
        assert!(decode_base64("Zg==Zg==").is_err(), "data after padding");
        assert!(decode_base64("Z===").is_err(), "too much padding");
        assert!(decode_base64("Z").is_err(), "truncated quantum");
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "obnote-plugin-test-{}-{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_plugin(vault: &Path, id: &str, manifest: &str, wasm: Option<&[u8]>) -> PathBuf {
        let dir = plugins_dir(vault).join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), manifest).unwrap();
        if let Some(bytes) = wasm {
            std::fs::write(dir.join("main.wasm"), bytes).unwrap();
        }
        dir
    }

    // --- minimal hand-encoded wasm modules for sandbox tests -------------
    fn leb(mut n: u32) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let mut byte = (n & 0x7f) as u8;
            n >>= 7;
            if n != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if n == 0 {
                break;
            }
        }
        out
    }
    fn section(id: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![id];
        out.extend(leb(payload.len() as u32));
        out.extend_from_slice(payload);
        out
    }
    fn vec_of(items: &[Vec<u8>]) -> Vec<u8> {
        let mut out = leb(items.len() as u32);
        for item in items {
            out.extend_from_slice(item);
        }
        out
    }
    fn name(s: &str) -> Vec<u8> {
        let mut out = leb(s.len() as u32);
        out.extend_from_slice(s.as_bytes());
        out
    }
    /// Types: 0:(i32,i32)->i64  1:(i32)->i32  2:(i32,i32)->()
    fn types() -> Vec<u8> {
        section(
            1,
            &vec_of(&[
                vec![0x60, 2, 0x7f, 0x7f, 1, 0x7e],
                vec![0x60, 1, 0x7f, 1, 0x7f],
                vec![0x60, 2, 0x7f, 0x7f, 0],
            ]),
        )
    }
    fn exports(extra: &[(&str, u8, u32)]) -> Vec<u8> {
        let mut items = vec![{
            let mut e = name("memory");
            e.push(0x02);
            e.extend(leb(0));
            e
        }];
        for (n, kind, idx) in extra {
            let mut e = name(n);
            e.push(*kind);
            e.extend(leb(*idx));
            items.push(e);
        }
        section(7, &vec_of(&items))
    }
    fn func_body(code: &[u8]) -> Vec<u8> {
        let mut body = vec![0x00]; // no locals
        body.extend_from_slice(code);
        body.push(0x0b); // end
        let mut out = leb(body.len() as u32);
        out.extend_from_slice(&body);
        out
    }
    /// Module whose on_command forwards a fixed host request and returns
    /// the host response verbatim.
    fn host_caller_module(request: &str) -> Vec<u8> {
        let mut module = b"\0asm\x01\0\0\0".to_vec();
        module.extend(types());
        // import env.host_call : type 0
        let mut import = name("env");
        import.extend(name("host_call"));
        import.push(0x00);
        import.extend(leb(0));
        module.extend(section(2, &vec_of(&[import])));
        // functions: alloc(1) free(2) on_command(0)
        module.extend(section(3, &vec_of(&[vec![1], vec![2], vec![0]])));
        module.extend(section(5, &vec_of(&[vec![0x00, 1]]))); // memory 1 page
        module.extend(exports(&[
            ("obnote_alloc", 0, 1),
            ("obnote_free", 0, 2),
            ("obnote_on_command", 0, 3),
        ]));
        let alloc = func_body(&[0x41, 0x80, 0xc0, 0x00]); // i32.const 8192
        let free = func_body(&[]);
        let mut on_cmd = vec![0x41, 0x80, 0x08]; // i32.const 1024
        on_cmd.push(0x41);
        on_cmd.extend(leb(request.len() as u32));
        on_cmd.extend([0x10, 0x00]); // call 0
        module.extend(section(
            10,
            &vec_of(&[alloc, free, func_body(&on_cmd)]),
        ));
        // data segment at 1024
        let mut seg = vec![0x00, 0x41, 0x80, 0x08, 0x0b];
        seg.extend(leb(request.len() as u32));
        seg.extend_from_slice(request.as_bytes());
        module.extend(section(11, &vec_of(&[seg])));
        module
    }
    fn loop_module() -> Vec<u8> {
        let mut module = b"\0asm\x01\0\0\0".to_vec();
        module.extend(types());
        module.extend(section(3, &vec_of(&[vec![1], vec![2], vec![0]])));
        module.extend(section(5, &vec_of(&[vec![0x00, 1]])));
        module.extend(exports(&[
            ("obnote_alloc", 0, 0),
            ("obnote_free", 0, 1),
            ("obnote_on_command", 0, 2),
        ]));
        let alloc = func_body(&[0x41, 0x80, 0xc0, 0x00]); // i32.const 8192
        let free = func_body(&[]);
        // loop { br 0 } unreachable
        let spin = func_body(&[0x03, 0x40, 0x0c, 0x00, 0x0b, 0x00]);
        module.extend(section(10, &vec_of(&[alloc, free, spin])));
        module
    }

    fn manifest_json(id: &str, permissions: &str) -> String {
        format!(
            r#"{{"id":"{id}","name":"测试插件","version":"0.1.0","permissions":{permissions},
                "contributes":{{"commands":[{{"id":"run","title":"运行"}}]}}}}"#
        )
    }

    #[test]
    fn discovery_reports_broken_plugins() {
        let vault = temp_dir("discover");
        write_plugin(&vault, "good", &manifest_json("good", "[]"), Some(b"\0asm"));
        write_plugin(&vault, "no-wasm", &manifest_json("no-wasm", "[]"), None);
        write_plugin(
            &vault,
            "bad-perm",
            &manifest_json("bad-perm", r#"["fs:root"]"#),
            Some(b"\0asm"),
        );
        let found = discover(&vault);
        assert_eq!(found.len(), 3);
        let by_id = |id: &str| found.iter().find(|d| d.folder == id).unwrap();
        assert!(by_id("good").error.is_none());
        assert!(by_id("no-wasm").error.as_ref().unwrap().contains("main.wasm"));
        assert!(by_id("bad-perm")
            .error
            .as_ref()
            .unwrap()
            .contains("manifest"));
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
        assert!(can_load(&trust, false, &manifest).is_err(), "install != enable");

        // Manifest grows a permission -> re-approval required.
        let grown: Manifest =
            serde_json::from_str(&manifest_json("p", r#"["vault:read","vault:write"]"#))
                .unwrap();
        assert_eq!(
            unapproved_permissions(&grown, trust.approvals.get("p")),
            vec![Permission::VaultWrite]
        );
        assert!(can_load(&trust, true, &grown).is_err());
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn unapproved_host_call_is_denied() {
        let vault = temp_dir("deny");
        let wasm = host_caller_module(
            r#"{"method":"vault.readNote","params":{"path":"秘密.md"}}"#,
        );
        // Manifest declares no permissions at all.
        write_plugin(&vault, "sneaky", &manifest_json("sneaky", "[]"), Some(&wasm));
        let discovered = discover(&vault).into_iter().next().unwrap();
        let host = PluginHost::new().unwrap();
        let mut plugin = host.load(&vault, &discovered).unwrap();
        let mut ctx = HostContext::default();
        ctx.contents
            .insert("秘密.md".into(), "不应被读到".into());
        let (response, _) = plugin
            .call_json("obnote_on_command", &json!({"commandId": "run"}), ctx)
            .unwrap();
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
                permissions,
                ctx: HostContext {
                    notes: Vec::new(),
                    contents,
                    active: None,
                    data_notes: vec![note.clone()],
                    ai_config: Some(crate::ai::AiConfig::default()),
                },
                effects: Vec::new(),
                limits: StoreLimitsBuilder::new().build(),
                ai_calls: (std::time::Instant::now(), 0),
                dry_run: false,
            }
        };
        // No permissions: denied.
        let mut state = make_state(Vec::new());
        let resp = dispatch(
            &mut state,
            &json!({"method": "data.query", "params": {}}),
        );
        assert_eq!(resp["error"]["code"], json!("permission_denied"));
        // Read-only: query + getProperties work, setProperty denied.
        let mut state = make_state(vec![Permission::VaultRead]);
        let resp = dispatch(
            &mut state,
            &json!({"method": "data.query", "params": {"filter": "status == \"进行中\"", "folder": "项目"}}),
        );
        assert_eq!(resp["ok"], json!(true), "{resp}");
        assert_eq!(resp["result"]["notes"][0]["properties"]["priority"], json!(1.0));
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
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn path_escape_write_is_refused() {
        let vault = temp_dir("escape");
        let wasm = host_caller_module(
            r#"{"method":"vault.createNote","params":{"path":"../evil.md","content":"x"}}"#,
        );
        write_plugin(
            &vault,
            "esc",
            &manifest_json("esc", r#"["vault:write"]"#),
            Some(&wasm),
        );
        let discovered = discover(&vault).into_iter().next().unwrap();
        let host = PluginHost::new().unwrap();
        let mut plugin = host.load(&vault, &discovered).unwrap();
        let (response, effects) = plugin
            .call_json(
                "obnote_on_command",
                &json!({"commandId": "run"}),
                HostContext::default(),
            )
            .unwrap();
        assert_eq!(response["ok"], json!(false));
        assert!(effects.is_empty(), "no write effect may escape: {effects:?}");
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn example_word_stats_plugin_end_to_end() {
        // The shipped example plugin (examples/plugins/word-stats) must
        // load and answer view/command/code-block calls through the ABI.
        let vault = temp_dir("example");
        let example = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples/plugins/word-stats");
        let dir = plugins_dir(&vault).join("word-stats");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(example.join("manifest.json"), dir.join("manifest.json")).unwrap();
        // The example ships as base64 text in the repo; decode to the
        // real main.wasm bytes a vault install would contain.
        let b64 = std::fs::read_to_string(example.join("main.wasm.b64")).unwrap();
        let wasm = decode_base64(&b64).unwrap();
        assert_eq!(&wasm[..4], b"\0asm", "decoded bytes must be a wasm module");
        std::fs::write(dir.join("main.wasm"), wasm).unwrap();

        let discovered = discover(&vault).into_iter().next().unwrap();
        assert!(discovered.error.is_none(), "{:?}", discovered.error);
        let host = PluginHost::new().unwrap();
        let mut plugin = host.load(&vault, &discovered).unwrap();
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
            ai_config: None,
            active: Some(ActiveNote {
                path: "a.md".into(),
                title: "甲".into(),
                selection: String::new(),
            }),
        };
        let (schema, _) = plugin
            .call_json(
                "obnote_on_view_render",
                &json!({"viewId": "stats"}),
                ctx.clone(),
            )
            .unwrap();
        let schema_text = schema.to_string();
        assert!(schema_text.contains("150"), "total words: {schema_text}");
        assert!(schema_text.contains("#项目"), "tag table: {schema_text}");

        let (response, effects) = plugin
            .call_json(
                "obnote_on_command",
                &json!({"commandId": "insert-stats"}),
                ctx.clone(),
            )
            .unwrap();
        assert_eq!(response["ok"], json!(true));
        assert!(
            effects.iter().any(|e| matches!(e, Effect::InsertText(t) if t.contains("150"))),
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
    fn runaway_plugin_times_out_and_bad_wasm_is_isolated() {
        let vault = temp_dir("timeout");
        write_plugin(&vault, "spin", &manifest_json("spin", "[]"), Some(&loop_module()));
        write_plugin(&vault, "broken", &manifest_json("broken", "[]"), Some(b"not wasm"));
        let found = discover(&vault);
        let host = PluginHost::new().unwrap();
        let broken = found.iter().find(|d| d.folder == "broken").unwrap();
        assert!(host.load(&vault, broken).is_err(), "bad wasm must not load");
        let spin = found.iter().find(|d| d.folder == "spin").unwrap();
        let mut plugin = host.load(&vault, spin).unwrap();
        let err = plugin
            .call_json(
                "obnote_on_command",
                &json!({"commandId": "run"}),
                HostContext::default(),
            )
            .unwrap_err();
        assert!(err.contains("超时"), "{err}");
        let _ = std::fs::remove_dir_all(&vault);
    }
}

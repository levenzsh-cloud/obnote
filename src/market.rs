//! Plugin market, package format and signing (P5).
//!
//! Package format: `.obnote-plugin` is an uncompressed ustar **tar**
//! (chosen over zip: trivially auditable, no compression-bomb surface,
//! hand-rolled reader/writer with strict path confinement). Contents
//! are whitelisted: `manifest.json`, `main.wasm` (WASM kind) or
//! `plugin.json` (declarative kind), optional `README.md`, optional
//! `signature.json`.
//!
//! Signing: Ed25519 over a canonical file-hash manifest
//! (`path␣sha256hex` lines). `signature.json` carries the public key,
//! per-file SHA-256 and the signature; any tampered/added/removed
//! file fails verification and the package is refused.
//!
//! Trust levels at install time:
//! - **Official**: bundled with the app, or signed by a built-in
//!   official public key → "已验证".
//! - **TrustedAuthor**: signed by an author key the user previously
//!   confirmed (stored outside the vault) → "已信任作者".
//! - **UnknownSigner**: valid signature, unknown key → install pauses
//!   to show the fingerprint for confirmation.
//! - **Unsigned**: no signature → explicit warning; installation is
//!   still possible but restricted mode + per-permission approval
//!   apply exactly as for any third-party plugin. Signing never
//!   bypasses permission approval.
//!
//! Installs are staged and swapped atomically-ish (rename), the
//! previous version is backed up under `.obnote/plugin-backups/` for
//! rollback, and updates that expand permissions surface the new
//! permissions for re-approval (the existing approval gate enforces
//! it at load time).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::plugin::{Manifest, Permission, PluginKind};
use crate::plugin_host;

pub const PACKAGE_EXT: &str = "obnote-plugin";
const MAX_PACKAGE_BYTES: usize = 32 * 1024 * 1024;
const MAX_FILE_BYTES: usize = 16 * 1024 * 1024;
const ALLOWED_FILES: &[&str] = &[
    "manifest.json",
    "main.wasm",
    "plugin.json",
    "README.md",
    "signature.json",
];

/// TSX packages add flat source modules (`main.tsx`, `util.ts`):
/// same flat-name fence, conservative charset, no dotfiles.
fn allowed_package_file(name: &str) -> bool {
    if ALLOWED_FILES.contains(&name) {
        return true;
    }
    (name.ends_with(".tsx") || name.ends_with(".ts"))
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !name.starts_with('.')
}

/// Built-in official signing keys (hex). Packages signed by these are
/// "已验证". The corresponding private key lives outside the repo
/// (maintainer keyring); rotate by shipping a new app build.
pub const OFFICIAL_PUBLIC_KEYS: &[&str] =
    &["c73afd21e84e57779b5e4a3fec7975ee202e39b74b90e5673409ad076916ad89"];

/// Default registry catalog URL (placeholder until the market repo is
/// published; configurable in settings, offline falls back to the
/// built-in catalog).
pub const DEFAULT_REGISTRY_URL: &str =
    "https://raw.githubusercontent.com/levenzsh-cloud/obnote/main/market/registry.json";

// ---------------------------------------------------------------------------
// Hashing / hex / fingerprints
// ---------------------------------------------------------------------------

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn from_hex(s: &str) -> Result<Vec<u8>, String> {
    let s = s.trim();
    if s.len() % 2 != 0 {
        return Err("hex 长度为奇数".into());
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|_| "非法 hex".to_string()))
        .collect()
}

/// Human-checkable key fingerprint: SHA-256 of the public key,
/// first 8 bytes grouped `XXXX-XXXX-XXXX-XXXX`.
pub fn fingerprint(public_key_hex: &str) -> String {
    let Ok(bytes) = from_hex(public_key_hex) else {
        return "????".into();
    };
    let digest = Sha256::digest(&bytes);
    let hex = to_hex(&digest[..8]).to_uppercase();
    format!(
        "{}-{}-{}-{}",
        &hex[0..4],
        &hex[4..8],
        &hex[8..12],
        &hex[12..16]
    )
}

// ---------------------------------------------------------------------------
// ustar tar (writer + confined reader)
// ---------------------------------------------------------------------------

fn tar_header(name: &str, size: usize) -> [u8; 512] {
    let mut h = [0u8; 512];
    let name_bytes = name.as_bytes();
    h[..name_bytes.len().min(100)].copy_from_slice(&name_bytes[..name_bytes.len().min(100)]);
    h[100..108].copy_from_slice(b"0000644\0");
    h[108..116].copy_from_slice(b"0000000\0");
    h[116..124].copy_from_slice(b"0000000\0");
    let size_field = format!("{:011o}\0", size);
    h[124..136].copy_from_slice(size_field.as_bytes());
    h[136..148].copy_from_slice(b"00000000000\0");
    h[148..156].copy_from_slice(b"        ");
    h[156] = b'0';
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    let checksum: u32 = h.iter().map(|b| *b as u32).sum();
    let field = format!("{:06o}\0 ", checksum);
    h[148..156].copy_from_slice(field.as_bytes());
    h
}

pub fn tar_write(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, bytes) in files {
        out.extend_from_slice(&tar_header(name, bytes.len()));
        out.extend_from_slice(bytes);
        let pad = (512 - bytes.len() % 512) % 512;
        out.extend(std::iter::repeat(0u8).take(pad));
    }
    out.extend(std::iter::repeat(0u8).take(1024));
    out
}

/// Read a tar package with strict confinement: regular files only,
/// whitelisted names, no absolute/`..`/nested paths, size caps,
/// no duplicates. Anything else refuses the whole package.
pub fn tar_read(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    if bytes.len() > MAX_PACKAGE_BYTES {
        return Err("插件包超过 32MB 上限".into());
    }
    let mut files = Vec::new();
    let mut offset = 0usize;
    while offset + 512 <= bytes.len() {
        let header = &bytes[offset..offset + 512];
        if header.iter().all(|b| *b == 0) {
            break;
        }
        let name = {
            let raw = &header[..100];
            let end = raw.iter().position(|b| *b == 0).unwrap_or(100);
            String::from_utf8_lossy(&raw[..end]).into_owned()
        };
        let size_str = String::from_utf8_lossy(&header[124..136])
            .trim_matches(|c| c == '\0' || c == ' ')
            .to_string();
        let size = usize::from_str_radix(&size_str, 8)
            .map_err(|_| format!("tar 条目 {name} 大小字段损坏"))?;
        let typeflag = header[156];
        if typeflag != b'0' && typeflag != 0 {
            return Err(format!("tar 条目 {name} 不是普通文件，拒绝"));
        }
        if name.contains('/')
            || name.contains('\\')
            || name.starts_with('.')
            || !allowed_package_file(&name)
        {
            return Err(format!("插件包含不允许的文件：{name}"));
        }
        if files.iter().any(|(n, _)| n == &name) {
            return Err(format!("插件包含重复文件：{name}"));
        }
        if size > MAX_FILE_BYTES {
            return Err(format!("{name} 超过 16MB 上限"));
        }
        let start = offset + 512;
        let end = start + size;
        if end > bytes.len() {
            return Err("tar 包截断".into());
        }
        files.push((name, bytes[start..end].to_vec()));
        offset = end + (512 - size % 512) % 512;
    }
    if files.is_empty() {
        return Err("插件包为空".into());
    }
    Ok(files)
}

// ---------------------------------------------------------------------------
// Signing
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignatureFile {
    pub algorithm: String,
    pub public_key: String,
    /// file name -> sha256 hex (excludes signature.json itself).
    pub files: BTreeMap<String, String>,
    pub signature: String,
}

fn canonical_payload(files: &BTreeMap<String, String>) -> Vec<u8> {
    let mut out = String::from("obnote-plugin-signature-v1\n");
    for (name, hash) in files {
        out.push_str(&format!("{name} {hash}\n"));
    }
    out.into_bytes()
}

pub fn sign_files(files: &[(String, Vec<u8>)], key: &SigningKey) -> SignatureFile {
    let hashes: BTreeMap<String, String> = files
        .iter()
        .filter(|(n, _)| n != "signature.json")
        .map(|(n, b)| (n.clone(), sha256_hex(b)))
        .collect();
    let signature = key.sign(&canonical_payload(&hashes));
    SignatureFile {
        algorithm: "ed25519".into(),
        public_key: to_hex(key.verifying_key().as_bytes()),
        files: hashes,
        signature: to_hex(&signature.to_bytes()),
    }
}

/// Verify a package's signature.json against its actual files.
/// Returns the signer public key hex. Any mismatch is a hard error.
pub fn verify_signature(files: &[(String, Vec<u8>)]) -> Result<Option<String>, String> {
    let Some((_, sig_bytes)) = files.iter().find(|(n, _)| n == "signature.json") else {
        return Ok(None);
    };
    let sig: SignatureFile =
        serde_json::from_slice(sig_bytes).map_err(|e| format!("signature.json 解析失败：{e}"))?;
    if sig.algorithm != "ed25519" {
        return Err(format!("不支持的签名算法：{}", sig.algorithm));
    }
    // File set must match exactly (no added/removed files).
    let actual: BTreeMap<String, String> = files
        .iter()
        .filter(|(n, _)| n != "signature.json")
        .map(|(n, b)| (n.clone(), sha256_hex(b)))
        .collect();
    if actual != sig.files {
        return Err("签名校验失败：包内文件与签名清单不一致（可能被篡改）".into());
    }
    let key_bytes: [u8; 32] = from_hex(&sig.public_key)?
        .try_into()
        .map_err(|_| "公钥长度不合法".to_string())?;
    let verifying = VerifyingKey::from_bytes(&key_bytes).map_err(|e| format!("公钥不合法：{e}"))?;
    let sig_bytes: [u8; 64] = from_hex(&sig.signature)?
        .try_into()
        .map_err(|_| "签名长度不合法".to_string())?;
    let signature = Signature::from_bytes(&sig_bytes);
    verifying
        .verify(&canonical_payload(&sig.files), &signature)
        .map_err(|_| "签名校验失败：Ed25519 签名无效".to_string())?;
    Ok(Some(sig.public_key))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustLevel {
    /// Bundled with the app or signed by an official key.
    Official,
    /// Signed by an author key the user confirmed before.
    TrustedAuthor,
    /// Valid signature, unknown key — confirm fingerprint first.
    UnknownSigner,
    /// No signature — warn explicitly.
    Unsigned,
}

impl TrustLevel {
    pub fn label(&self) -> &'static str {
        match self {
            TrustLevel::Official => "已验证（官方）",
            TrustLevel::TrustedAuthor => "已信任作者",
            TrustLevel::UnknownSigner => "未知签名者",
            TrustLevel::Unsigned => "未签名",
        }
    }
}

pub fn trust_level(
    signer: Option<&str>,
    official_keys: &[&str],
    trusted_author_keys: &[String],
) -> TrustLevel {
    match signer {
        None => TrustLevel::Unsigned,
        Some(key) if official_keys.iter().any(|k| k.eq_ignore_ascii_case(key)) => {
            TrustLevel::Official
        }
        Some(key)
            if trusted_author_keys
                .iter()
                .any(|k| k.eq_ignore_ascii_case(key)) =>
        {
            TrustLevel::TrustedAuthor
        }
        Some(_) => TrustLevel::UnknownSigner,
    }
}

// ---------------------------------------------------------------------------
// Author trust store (outside the vault)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustedAuthor {
    pub public_key: String,
    pub name: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct AuthorTrustFile {
    #[serde(default)]
    authors: Vec<TrustedAuthor>,
}

pub struct AuthorTrustStore {
    path: PathBuf,
    file: AuthorTrustFile,
}

impl AuthorTrustStore {
    pub fn load() -> AuthorTrustStore {
        Self::load_from(plugin_host::user_config_dir().join("trusted-authors.json"))
    }

    pub fn load_from(path: PathBuf) -> AuthorTrustStore {
        let file = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        AuthorTrustStore { path, file }
    }

    pub fn keys(&self) -> Vec<String> {
        self.file
            .authors
            .iter()
            .map(|a| a.public_key.clone())
            .collect()
    }

    pub fn authors(&self) -> &[TrustedAuthor] {
        &self.file.authors
    }

    pub fn trust(&mut self, public_key: &str, name: &str) {
        if !self
            .file
            .authors
            .iter()
            .any(|a| a.public_key.eq_ignore_ascii_case(public_key))
        {
            self.file.authors.push(TrustedAuthor {
                public_key: public_key.to_string(),
                name: name.to_string(),
            });
            self.save();
        }
    }

    pub fn revoke(&mut self, public_key: &str) {
        self.file
            .authors
            .retain(|a| !a.public_key.eq_ignore_ascii_case(public_key));
        self.save();
    }

    fn save(&self) {
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(&self.file) {
            let tmp = self.path.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
                }
                let _ = std::fs::rename(&tmp, &self.path);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Package validation + install / update / rollback / uninstall
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct VerifiedPackage {
    pub manifest: Manifest,
    pub files: Vec<(String, Vec<u8>)>,
    pub signer: Option<String>,
}

/// Parse + statically validate a package (signature verified if
/// present; manifest/kind checks; declarative DSL validation; wasm
/// magic). Does not write anything.
pub fn verify_package(bytes: &[u8]) -> Result<VerifiedPackage, String> {
    let files = tar_read(bytes)?;
    let signer = verify_signature(&files)?;
    let manifest_bytes = files
        .iter()
        .find(|(n, _)| n == "manifest.json")
        .map(|(_, b)| b)
        .ok_or("插件包缺少 manifest.json")?;
    let manifest: Manifest = serde_json::from_slice(manifest_bytes)
        .map_err(|e| format!("manifest.json 解析失败：{e}"))?;
    manifest.validate(plugin_host::APP_VERSION)?;
    match manifest.kind {
        PluginKind::Wasm => {
            let wasm = files
                .iter()
                .find(|(n, _)| n == "main.wasm")
                .map(|(_, b)| b)
                .ok_or("WASM 插件包缺少 main.wasm")?;
            if !wasm.starts_with(b"\0asm") {
                return Err("main.wasm 不是有效的 WASM 模块".into());
            }
        }
        PluginKind::Declarative => {
            let text = files
                .iter()
                .find(|(n, _)| n == "plugin.json")
                .map(|(_, b)| String::from_utf8_lossy(b).into_owned())
                .ok_or("声明式插件包缺少 plugin.json")?;
            crate::declarative::validate_package(&manifest, &text)?;
        }
        PluginKind::Tsx => {
            let sources: Vec<(String, String)> = files
                .iter()
                .filter(|(n, _)| n.ends_with(".tsx") || n.ends_with(".ts"))
                .map(|(n, b)| {
                    String::from_utf8(b.clone())
                        .map(|text| (n.clone(), text))
                        .map_err(|_| format!("{n} 不是 UTF-8 源码"))
                })
                .collect::<Result<_, _>>()?;
            crate::tsx::validate_tsx_package(&manifest, &sources)?;
        }
    }
    Ok(VerifiedPackage {
        manifest,
        files,
        signer,
    })
}

pub fn version_tuple(v: &str) -> Vec<u64> {
    v.split('.')
        .map(|p| p.trim().trim_start_matches('v').parse::<u64>().unwrap_or(0))
        .collect()
}

/// Permissions the new version asks for that the old did not.
pub fn permission_expansion(old: &Manifest, new: &Manifest) -> Vec<Permission> {
    new.permissions
        .iter()
        .filter(|p| !old.permissions.contains(p))
        .copied()
        .collect()
}

#[derive(Debug, Clone)]
pub struct InstallOutcome {
    pub manifest: Manifest,
    pub signer: Option<String>,
    /// Previous version backed up here (for rollback), if any.
    pub backup: Option<PathBuf>,
    /// Permissions expanded vs the previously installed version.
    pub expanded_permissions: Vec<Permission>,
    pub is_update: bool,
}

fn backups_dir(vault_root: &Path) -> PathBuf {
    vault_root.join(".obnote").join("plugin-backups")
}

fn preserved_data_path(vault_root: &Path, plugin_id: &str) -> PathBuf {
    vault_root
        .join(".obnote")
        .join("plugin-data")
        .join(format!("{plugin_id}.json"))
}

/// Install a verified package into `<vault>/.obnote/plugins/<id>/`.
/// Staged in a temp sibling then renamed; the previous install (if
/// any) moves to plugin-backups for rollback. Plugin data
/// (`data.json`) survives updates. Never enables the plugin.
pub fn install_package(
    vault_root: &Path,
    package: &VerifiedPackage,
) -> Result<InstallOutcome, String> {
    let id = &package.manifest.id;
    let plugins = plugin_host::plugins_dir(vault_root);
    std::fs::create_dir_all(&plugins).map_err(|e| format!("创建插件目录失败：{e}"))?;
    let dest = plugins.join(id);

    let old_manifest = std::fs::read_to_string(dest.join("manifest.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Manifest>(&s).ok());
    let expanded = old_manifest
        .as_ref()
        .map(|old| permission_expansion(old, &package.manifest))
        .unwrap_or_default();

    // Stage.
    let staging = plugins.join(format!(".staging-{id}"));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| format!("创建暂存目录失败：{e}"))?;
    for (name, bytes) in &package.files {
        std::fs::write(staging.join(name), bytes).map_err(|e| format!("写入 {name} 失败：{e}"))?;
    }
    // Preserve plugin data across updates / reinstall-after-keep-data.
    let old_data = dest.join("data.json");
    let preserved = preserved_data_path(vault_root, id);
    if old_data.is_file() {
        let _ = std::fs::copy(&old_data, staging.join("data.json"));
    } else if preserved.is_file() {
        let _ = std::fs::copy(&preserved, staging.join("data.json"));
    }

    // Back up previous version, then swap.
    let mut backup = None;
    if dest.is_dir() {
        let dir = backups_dir(vault_root);
        std::fs::create_dir_all(&dir).map_err(|e| format!("创建备份目录失败：{e}"))?;
        let version = old_manifest
            .as_ref()
            .map(|m| m.version.clone())
            .unwrap_or_else(|| "unknown".into());
        let target = dir.join(format!("{id}-{version}"));
        let _ = std::fs::remove_dir_all(&target);
        std::fs::rename(&dest, &target).map_err(|e| format!("备份旧版失败：{e}"))?;
        backup = Some(target);
    }
    if let Err(e) = std::fs::rename(&staging, &dest) {
        // Roll back the swap so the old version stays live.
        if let Some(target) = &backup {
            let _ = std::fs::rename(target, &dest);
        }
        return Err(format!("安装插件失败：{e}"));
    }
    Ok(InstallOutcome {
        manifest: package.manifest.clone(),
        signer: package.signer.clone(),
        backup,
        expanded_permissions: expanded,
        is_update: old_manifest.is_some(),
    })
}

/// Roll back to the newest backup of a plugin. Returns its version.
pub fn rollback(vault_root: &Path, plugin_id: &str) -> Result<String, String> {
    let dir = backups_dir(vault_root);
    let mut candidates: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .map(|n| n.to_string_lossy().starts_with(&format!("{plugin_id}-")))
                        .unwrap_or(false)
                })
                .collect()
        })
        .unwrap_or_default();
    candidates.sort();
    let backup = candidates
        .pop()
        .ok_or_else(|| format!("插件 {plugin_id} 没有可回滚的备份"))?;
    let dest = plugin_host::plugins_dir(vault_root).join(plugin_id);
    let version = std::fs::read_to_string(backup.join("manifest.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Manifest>(&s).ok())
        .map(|m| m.version)
        .unwrap_or_else(|| "unknown".into());
    // Keep current data.json across rollback too.
    let data = std::fs::read(dest.join("data.json")).ok();
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::rename(&backup, &dest).map_err(|e| format!("回滚失败：{e}"))?;
    if let Some(data) = data {
        let _ = std::fs::write(dest.join("data.json"), data);
    }
    Ok(version)
}

pub fn has_backup(vault_root: &Path, plugin_id: &str) -> bool {
    let dir = backups_dir(vault_root);
    std::fs::read_dir(&dir)
        .map(|entries| {
            entries.flatten().any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(&format!("{plugin_id}-"))
            })
        })
        .unwrap_or(false)
}

/// Uninstall; optionally preserve `data.json` so a reinstall restores
/// plugin state.
pub fn uninstall(vault_root: &Path, plugin_id: &str, keep_data: bool) -> Result<(), String> {
    let dest = plugin_host::plugins_dir(vault_root).join(plugin_id);
    if keep_data {
        let data = dest.join("data.json");
        if data.is_file() {
            let preserved = preserved_data_path(vault_root, plugin_id);
            if let Some(parent) = preserved.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::copy(&data, &preserved);
        }
    } else {
        let _ = std::fs::remove_file(preserved_data_path(vault_root, plugin_id));
    }
    std::fs::remove_dir_all(&dest).map_err(|e| format!("卸载失败：{e}"))
}

// ---------------------------------------------------------------------------
// Catalog / registry
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CatalogEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub permissions: Vec<Permission>,
    pub kind: PluginKind,
    /// Placeholder until the market backend counts real downloads.
    pub downloads: u64,
    pub package_url: Option<String>,
    pub homepage: Option<String>,
    /// Pinned source commit (7–64 hex). When present, `package_url`
    /// must reference this exact commit; a floating branch URL is
    /// refused at install time.
    pub commit: Option<String>,
    /// SHA-256 hex of the whole `.obnote-plugin` package bytes.
    /// Downloaded bytes that do not match are refused. Complements
    /// (never replaces) the Ed25519 signature inside the package.
    pub package_sha256: Option<String>,
    /// Per-file SHA-256 hex (`name -> hash`), same shape as
    /// signature.json's file map. Any mismatch refuses install.
    pub files_sha256: Option<BTreeMap<String, String>>,
    /// Ships inside the app; installs offline from embedded files.
    pub builtin: bool,
}

impl Default for CatalogEntry {
    fn default() -> Self {
        CatalogEntry {
            id: String::new(),
            name: String::new(),
            version: String::new(),
            author: String::new(),
            description: String::new(),
            permissions: Vec::new(),
            kind: PluginKind::Wasm,
            downloads: 0,
            package_url: None,
            homepage: None,
            commit: None,
            package_sha256: None,
            files_sha256: None,
            builtin: false,
        }
    }
}

/// One revocation record. `version: None` revokes every version of
/// the plugin; otherwise only that exact version.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RevokedEntry {
    pub id: String,
    pub version: Option<String>,
    pub reason: String,
}

impl Default for RevokedEntry {
    fn default() -> Self {
        RevokedEntry {
            id: String::new(),
            version: None,
            reason: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Registry {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub plugins: Vec<CatalogEntry>,
    /// Revoked plugins/versions. Checked before install/update and
    /// surfaced as a red warning for already-installed copies.
    #[serde(default)]
    pub revoked: Vec<RevokedEntry>,
}

/// The revocation record covering `id`@`version`, if any.
pub fn revocation_for<'a>(
    revoked: &'a [RevokedEntry],
    id: &str,
    version: &str,
) -> Option<&'a RevokedEntry> {
    revoked
        .iter()
        .find(|r| r.id == id && r.version.as_deref().map(|v| v == version).unwrap_or(true))
}

fn is_hex(s: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&s.len()) && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// Commit pinning: a pinned entry's package URL must reference the
/// pinned commit (e.g. raw.githubusercontent.com/<o>/<r>/<commit>/…),
/// never a floating branch.
pub fn check_commit_pin(entry: &CatalogEntry) -> Result<(), String> {
    let Some(commit) = &entry.commit else {
        return Ok(());
    };
    if !is_hex(commit, 7, 64) {
        return Err(format!("注册表 commit 字段不合法：{commit}"));
    }
    match &entry.package_url {
        Some(url) if url.contains(commit.as_str()) => Ok(()),
        _ => Err(format!(
            "packageUrl 未钉住 commit {commit}（浮动分支地址拒绝安装）"
        )),
    }
}

/// Digest pinning: verify downloaded package bytes (and, when given,
/// the per-file map) against the registry entry. Signature remains
/// the primary trust anchor; this catches a swapped/corrupted
/// download even before signature verification.
pub fn check_entry_digest(entry: &CatalogEntry, package_bytes: &[u8]) -> Result<(), String> {
    if let Some(expected) = &entry.package_sha256 {
        let actual = sha256_hex(package_bytes);
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(format!(
                "包摘要不符：注册表 {expected}，下载实际 {actual}，拒绝安装"
            ));
        }
    }
    if let Some(expected_files) = &entry.files_sha256 {
        let files = tar_read(package_bytes)?;
        let actual: BTreeMap<String, String> = files
            .iter()
            .map(|(n, b)| (n.clone(), sha256_hex(b)))
            .collect();
        for (name, expected) in expected_files {
            match actual.get(name) {
                Some(hash) if hash.eq_ignore_ascii_case(expected) => {}
                _ => {
                    return Err(format!(
                        "文件摘要不符：{name} 与注册表 filesSha256 不一致，拒绝安装"
                    ))
                }
            }
        }
    }
    Ok(())
}

/// True when `entry` is a usable update for `installed_version`:
/// newer and not revoked (update checks skip revoked versions).
pub fn update_available(
    entry: &CatalogEntry,
    installed_version: &str,
    revoked: &[RevokedEntry],
) -> bool {
    version_tuple(&entry.version) > version_tuple(installed_version)
        && revocation_for(revoked, &entry.id, &entry.version).is_none()
}

pub fn parse_registry(text: &str) -> Result<Registry, String> {
    let registry: Registry =
        serde_json::from_str(text).map_err(|e| format!("注册表解析失败：{e}"))?;
    for entry in &registry.plugins {
        if entry.id.is_empty() || entry.name.is_empty() {
            return Err("注册表条目缺少 id/name".into());
        }
        if let Some(commit) = &entry.commit {
            if !is_hex(commit, 7, 64) {
                return Err(format!("注册表条目 {} commit 不合法", entry.id));
            }
        }
        if let Some(digest) = &entry.package_sha256 {
            if !is_hex(digest, 64, 64) {
                return Err(format!("注册表条目 {} packageSha256 不合法", entry.id));
            }
        }
        if let Some(files) = &entry.files_sha256 {
            for (name, digest) in files {
                if !is_hex(digest, 64, 64) {
                    return Err(format!(
                        "注册表条目 {} filesSha256[{name}] 不合法",
                        entry.id
                    ));
                }
            }
        }
    }
    for revoked in &registry.revoked {
        if revoked.id.is_empty() {
            return Err("吊销记录缺少 id".into());
        }
    }
    Ok(registry)
}

fn builtin_entry(
    id: &str,
    name: &str,
    version: &str,
    description: &str,
    permissions: Vec<Permission>,
    kind: PluginKind,
    downloads: u64,
) -> CatalogEntry {
    CatalogEntry {
        id: id.into(),
        name: name.into(),
        version: version.into(),
        author: "ObNote 示例".into(),
        description: description.into(),
        permissions,
        kind,
        downloads,
        package_url: None,
        homepage: None,
        commit: None,
        package_sha256: None,
        files_sha256: None,
        builtin: true,
    }
}

/// Offline catalog bundled with the app.
pub fn builtin_catalog() -> Vec<CatalogEntry> {
    vec![
        builtin_entry(
            "word-stats",
            "字数统计",
            "0.1.0",
            "示例 WASM 插件：统计 Vault 笔记数、总字数与标签分布，侧边栏视图 + 插入统计命令 + wordstats 代码块。",
            vec![Permission::VaultRead, Permission::EditorWrite],
            PluginKind::Wasm,
            1280,
        ),
        builtin_entry(
            "note-browser",
            "笔记浏览器（声明式示例）",
            "1.0.0",
            "声明式插件示例：无代码，plugin.json 动作 DSL 列出全部笔记。",
            vec![Permission::VaultRead],
            PluginKind::Declarative,
            860,
        ),
        builtin_entry(
            "daily-review",
            "每日回顾",
            "1.0.0",
            "声明式示例：今日日期、笔记计数与每日一篇回顾。",
            vec![Permission::VaultRead],
            PluginKind::Declarative,
            640,
        ),
        builtin_entry(
            "tag-cloud",
            "标签云",
            "1.0.0",
            "声明式示例：按笔记列出标签分布。",
            vec![Permission::VaultRead],
            PluginKind::Declarative,
            512,
        ),
        builtin_entry(
            "daily-quote",
            "每日一句",
            "1.0.0",
            "声明式示例：net.fetch 域名白名单取一句（离线降级）+ 事件订阅 + 定时任务 + 编辑器菜单。",
            vec![
                Permission::VaultRead,
                Permission::EditorRead,
                Permission::EditorWrite,
                Permission::Network,
            ],
            PluginKind::Declarative,
            96,
        ),
        builtin_entry(
            "task-board",
            "任务看板（TSX 示例）",
            "1.0.0",
            "TSX 插件示例：聚合全 Vault 任务，侧边栏勾选写回原笔记，过滤与完成率。",
            vec![Permission::VaultRead, Permission::VaultWrite],
            PluginKind::Tsx,
            0,
        ),
        builtin_entry(
            "random-note",
            "随机笔记",
            "1.0.0",
            "声明式示例：轮换抽一篇笔记重读。",
            vec![Permission::VaultRead],
            PluginKind::Declarative,
            430,
        ),
    ]
}

/// Embedded package files for a built-in catalog entry.
pub fn builtin_package_files(id: &str) -> Option<Vec<(String, Vec<u8>)>> {
    let files: Vec<(&str, Vec<u8>)> = match id {
        "word-stats" => vec![
            (
                "manifest.json",
                include_str!("../examples/plugins/word-stats/manifest.json")
                    .as_bytes()
                    .to_vec(),
            ),
            (
                "main.wasm",
                plugin_host::decode_base64(include_str!(
                    "../examples/plugins/word-stats/main.wasm.b64"
                ))
                .ok()?,
            ),
            (
                "README.md",
                include_str!("../examples/plugins/word-stats/README.md")
                    .as_bytes()
                    .to_vec(),
            ),
        ],
        "note-browser" => vec![
            (
                "manifest.json",
                include_str!("../examples/plugins/note-browser/manifest.json")
                    .as_bytes()
                    .to_vec(),
            ),
            (
                "plugin.json",
                include_str!("../examples/plugins/note-browser/plugin.json")
                    .as_bytes()
                    .to_vec(),
            ),
            (
                "README.md",
                include_str!("../examples/plugins/note-browser/README.md")
                    .as_bytes()
                    .to_vec(),
            ),
        ],
        "daily-review" => vec![
            (
                "manifest.json",
                include_str!("../examples/plugins/daily-review/manifest.json")
                    .as_bytes()
                    .to_vec(),
            ),
            (
                "plugin.json",
                include_str!("../examples/plugins/daily-review/plugin.json")
                    .as_bytes()
                    .to_vec(),
            ),
            (
                "README.md",
                include_str!("../examples/plugins/daily-review/README.md")
                    .as_bytes()
                    .to_vec(),
            ),
        ],
        "tag-cloud" => vec![
            (
                "manifest.json",
                include_str!("../examples/plugins/tag-cloud/manifest.json")
                    .as_bytes()
                    .to_vec(),
            ),
            (
                "plugin.json",
                include_str!("../examples/plugins/tag-cloud/plugin.json")
                    .as_bytes()
                    .to_vec(),
            ),
            (
                "README.md",
                include_str!("../examples/plugins/tag-cloud/README.md")
                    .as_bytes()
                    .to_vec(),
            ),
        ],
        "daily-quote" => vec![
            (
                "manifest.json",
                include_str!("../examples/plugins/daily-quote/manifest.json")
                    .as_bytes()
                    .to_vec(),
            ),
            (
                "plugin.json",
                include_str!("../examples/plugins/daily-quote/plugin.json")
                    .as_bytes()
                    .to_vec(),
            ),
            (
                "README.md",
                include_str!("../examples/plugins/daily-quote/README.md")
                    .as_bytes()
                    .to_vec(),
            ),
        ],
        "task-board" => vec![
            (
                "manifest.json",
                include_str!("../examples/plugins/task-board/manifest.json")
                    .as_bytes()
                    .to_vec(),
            ),
            (
                "main.tsx",
                include_str!("../examples/plugins/task-board/main.tsx")
                    .as_bytes()
                    .to_vec(),
            ),
            (
                "README.md",
                include_str!("../examples/plugins/task-board/README.md")
                    .as_bytes()
                    .to_vec(),
            ),
        ],
        "random-note" => vec![
            (
                "manifest.json",
                include_str!("../examples/plugins/random-note/manifest.json")
                    .as_bytes()
                    .to_vec(),
            ),
            (
                "plugin.json",
                include_str!("../examples/plugins/random-note/plugin.json")
                    .as_bytes()
                    .to_vec(),
            ),
            (
                "README.md",
                include_str!("../examples/plugins/random-note/README.md")
                    .as_bytes()
                    .to_vec(),
            ),
        ],
        _ => return None,
    };
    Some(files.into_iter().map(|(n, b)| (n.to_string(), b)).collect())
}

// ---------------------------------------------------------------------------
// Last-known revocation list (persisted outside the vault so the
// settings page can warn about installed revoked plugins offline;
// refreshed on every successful registry fetch)
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Serialize, Deserialize)]
struct RevocationFile {
    #[serde(default)]
    revoked: Vec<RevokedEntry>,
    /// Unix secs of the fetch that produced this list.
    #[serde(default)]
    fetched_at: u64,
}

fn revocation_path() -> PathBuf {
    plugin_host::user_config_dir().join("market-revocations.json")
}

/// (revoked, fetched_at) from the last successful registry fetch;
/// empty + 0 when never fetched. Fetch failure never clears this:
/// stale revocation data warns, it does not silently un-revoke.
pub fn load_revocations() -> (Vec<RevokedEntry>, u64) {
    load_revocations_from(&revocation_path())
}

pub fn load_revocations_from(path: &Path) -> (Vec<RevokedEntry>, u64) {
    let file: RevocationFile = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    (file.revoked, file.fetched_at)
}

pub fn save_revocations(revoked: &[RevokedEntry]) {
    save_revocations_to(&revocation_path(), revoked);
}

pub fn save_revocations_to(path: &Path, revoked: &[RevokedEntry]) {
    let fetched_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let file = RevocationFile {
        revoked: revoked.to_vec(),
        fetched_at,
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(&file) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

/// Fetch a remote registry catalog (https only, except localhost for
/// development). Caller falls back to the built-in catalog on error.
pub fn fetch_registry(url: &str) -> Result<Registry, String> {
    let text = download_text(url, 2 * 1024 * 1024)?;
    parse_registry(&text)
}

pub fn download_package(url: &str) -> Result<Vec<u8>, String> {
    download_bytes(url, MAX_PACKAGE_BYTES)
}

fn check_url(url: &str) -> Result<(), String> {
    if url.starts_with("https://")
        || url.starts_with("http://127.0.0.1")
        || url.starts_with("http://localhost")
    {
        Ok(())
    } else {
        Err("只允许 https:// 下载（本地开发可用 http://127.0.0.1）".into())
    }
}

fn download_bytes(url: &str, cap: usize) -> Result<Vec<u8>, String> {
    check_url(url)?;
    let mut response = ureq::get(url)
        .call()
        .map_err(|e| format!("下载失败：{e}"))?;
    let mut reader = response.body_mut().as_reader();
    let mut out = Vec::new();
    use std::io::Read;
    let mut buf = [0u8; 8192];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("下载失败：{e}"))?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        if out.len() > cap {
            return Err(format!("下载内容超过 {}MB 上限", cap / 1024 / 1024));
        }
    }
    Ok(out)
}

fn download_text(url: &str, cap: usize) -> Result<String, String> {
    let bytes = download_bytes(url, cap)?;
    String::from_utf8(bytes).map_err(|_| "注册表不是 UTF-8 文本".to_string())
}

// ---------------------------------------------------------------------------
// Developer CLI: obnote plugin keygen/sign/verify/pack
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeyFile {
    public_key: String,
    /// Ed25519 seed hex. Keep secret; never commit or share.
    secret_seed: String,
}

fn load_signing_key(path: &Path) -> Result<SigningKey, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("读取密钥文件失败：{e}"))?;
    let key_file: KeyFile =
        serde_json::from_str(&text).map_err(|e| format!("密钥文件解析失败：{e}"))?;
    let seed: [u8; 32] = from_hex(&key_file.secret_seed)?
        .try_into()
        .map_err(|_| "secretSeed 长度不合法".to_string())?;
    Ok(SigningKey::from_bytes(&seed))
}

fn collect_package_files(dir: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut files = Vec::new();
    for name in ["manifest.json", "main.wasm", "plugin.json", "README.md"] {
        let path = dir.join(name);
        if path.is_file() {
            files.push((
                name.to_string(),
                std::fs::read(&path).map_err(|e| format!("读取 {name} 失败：{e}"))?,
            ));
        }
    }
    // TSX source modules (flat, same fence as tar_read).
    if let Ok(entries) = std::fs::read_dir(dir) {
        let mut sources: Vec<String> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                (e.path().is_file()
                    && (name.ends_with(".tsx") || name.ends_with(".ts"))
                    && allowed_package_file(&name))
                .then_some(name)
            })
            .collect();
        sources.sort();
        for name in sources {
            files.push((
                name.clone(),
                std::fs::read(dir.join(&name)).map_err(|e| format!("读取 {name} 失败：{e}"))?,
            ));
        }
    }
    if !files.iter().any(|(n, _)| n == "manifest.json") {
        return Err(format!("{} 缺少 manifest.json", dir.display()));
    }
    Ok(files)
}

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}

pub fn run_cli(args: &[String]) -> i32 {
    let Some(command) = args.get(2).map(|s| s.as_str()) else {
        eprintln!("usage: obnote plugin <keygen|pack|sign|verify> …");
        return 2;
    };
    let result: Result<String, String> = (|| {
        match command {
            "keygen" => {
                let out =
                    arg_value(args, "--out").unwrap_or_else(|| "obnote-signing-key.json".into());
                let mut seed = [0u8; 32];
                getrandom::fill(&mut seed).map_err(|e| format!("生成随机种子失败：{e}"))?;
                let key = SigningKey::from_bytes(&seed);
                let key_file = KeyFile {
                    public_key: to_hex(key.verifying_key().as_bytes()),
                    secret_seed: to_hex(&seed),
                };
                std::fs::write(&out, serde_json::to_string_pretty(&key_file).unwrap())
                    .map_err(|e| format!("写入密钥文件失败：{e}"))?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o600));
                }
                Ok(format!(
                    "已生成签名密钥：{out}\n公钥：{}\n指纹：{}\n⚠️ secretSeed 是私钥，勿提交到仓库、勿分享。",
                    key_file.public_key,
                    fingerprint(&key_file.public_key)
                ))
            }
            "pack" => {
                let dir = args.get(3).ok_or(
                    "usage: obnote plugin pack <插件目录> [--key 密钥文件] [--out 输出包]",
                )?;
                let mut files = collect_package_files(Path::new(dir))?;
                // Validate before packing so broken packages never ship.
                let probe = tar_write(&files);
                let verified = verify_package(&probe)?;
                if let Some(key_path) = arg_value(args, "--key") {
                    let key = load_signing_key(Path::new(&key_path))?;
                    let sig = sign_files(&files, &key);
                    files.push((
                        "signature.json".into(),
                        serde_json::to_string_pretty(&sig).unwrap().into_bytes(),
                    ));
                }
                let out = arg_value(args, "--out").unwrap_or_else(|| {
                    format!(
                        "{}-{}.{}",
                        verified.manifest.id, verified.manifest.version, PACKAGE_EXT
                    )
                });
                std::fs::write(&out, tar_write(&files))
                    .map_err(|e| format!("写入插件包失败：{e}"))?;
                Ok(format!(
                    "已打包 {} v{} → {out}{}",
                    verified.manifest.id,
                    verified.manifest.version,
                    if arg_value(args, "--key").is_some() {
                        "（已签名）"
                    } else {
                        "（未签名）"
                    }
                ))
            }
            "sign" => {
                let package_path = args
                    .get(3)
                    .ok_or("usage: obnote plugin sign <插件包> --key 密钥文件 [--out 输出包]")?;
                let key_path = arg_value(args, "--key").ok_or("缺少 --key 密钥文件")?;
                let bytes =
                    std::fs::read(package_path).map_err(|e| format!("读取插件包失败：{e}"))?;
                let mut files = tar_read(&bytes)?;
                files.retain(|(n, _)| n != "signature.json");
                let key = load_signing_key(Path::new(&key_path))?;
                let sig = sign_files(&files, &key);
                files.push((
                    "signature.json".into(),
                    serde_json::to_string_pretty(&sig).unwrap().into_bytes(),
                ));
                let out = arg_value(args, "--out").unwrap_or_else(|| package_path.clone());
                std::fs::write(&out, tar_write(&files))
                    .map_err(|e| format!("写入插件包失败：{e}"))?;
                Ok(format!(
                    "已签名 → {out}\n签名者指纹：{}",
                    fingerprint(&sig.public_key)
                ))
            }
            "verify" => {
                let package_path = args.get(3).ok_or("usage: obnote plugin verify <插件包>")?;
                let bytes =
                    std::fs::read(package_path).map_err(|e| format!("读取插件包失败：{e}"))?;
                let verified = verify_package(&bytes)?;
                let level = trust_level(
                    verified.signer.as_deref(),
                    OFFICIAL_PUBLIC_KEYS,
                    &AuthorTrustStore::load().keys(),
                );
                Ok(format!(
                    "{} v{}（{}）\n信任等级：{}{}",
                    verified.manifest.id,
                    verified.manifest.version,
                    verified.manifest.kind.label(),
                    level.label(),
                    verified
                        .signer
                        .as_ref()
                        .map(|k| format!("\n签名者指纹：{}", fingerprint(k)))
                        .unwrap_or_default()
                ))
            }
            other => Err(format!("未知子命令 {other}（keygen|pack|sign|verify）")),
        }
    })();
    match result {
        Ok(message) => {
            println!("{message}");
            0
        }
        Err(message) => {
            eprintln!("obnote plugin: {message}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn declarative_files(version: &str, permissions: &[&str]) -> Vec<(String, Vec<u8>)> {
        let manifest = serde_json::json!({
            "id": "acme.demo",
            "name": "演示插件",
            "version": version,
            "author": "Acme",
            "description": "测试",
            "minAppVersion": "0.1.0",
            "kind": "declarative",
            "permissions": permissions,
            "contributes": {
                "commands": [{"id": "open", "title": "打开"}],
                "views": [{"id": "main", "title": "主视图", "placement": "sidebar"}]
            }
        });
        let plugin = serde_json::json!({
            "commands": {"open": {"actions": [{"openView": "main"}]}},
            "views": {"main": {"actions": [
                {"call": "vault.listNotes", "as": "notes"}
            ], "schema": {"type": "text", "text": "共 {{notes.notes.length}} 篇"}}}
        });
        vec![
            ("manifest.json".into(), manifest.to_string().into_bytes()),
            ("plugin.json".into(), plugin.to_string().into_bytes()),
            ("README.md".into(), b"# demo".to_vec()),
        ]
    }

    fn temp_vault(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("obnote-market-test-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn tar_round_trip_and_confinement() {
        let files = declarative_files("1.0.0", &["vault:read"]);
        let bytes = tar_write(&files);
        assert_eq!(tar_read(&bytes).unwrap(), files);
        // Path escape / nested / unknown files refuse the package.
        for evil in [
            "../evil.json",
            "sub/manifest.json",
            "/etc/passwd",
            "evil.sh",
        ] {
            let bad = tar_write(&[(evil.to_string(), b"x".to_vec())]);
            assert!(tar_read(&bad).is_err(), "{evil} 应被拒绝");
        }
        let dup = tar_write(&[
            ("manifest.json".into(), b"{}".to_vec()),
            ("manifest.json".into(), b"{}".to_vec()),
        ]);
        assert!(tar_read(&dup).is_err());
    }

    #[test]
    fn signature_round_trip_tamper_and_trust_levels() {
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let mut files = declarative_files("1.0.0", &["vault:read"]);
        let sig = sign_files(&files, &key);
        files.push((
            "signature.json".into(),
            serde_json::to_string(&sig).unwrap().into_bytes(),
        ));
        let verified = verify_package(&tar_write(&files)).unwrap();
        let signer = verified.signer.clone().unwrap();
        assert_eq!(signer, to_hex(key.verifying_key().as_bytes()));
        assert_eq!(
            trust_level(Some(&signer), &[&signer], &[]),
            TrustLevel::Official
        );
        assert_eq!(
            trust_level(Some(&signer), &[], &[signer.clone()]),
            TrustLevel::TrustedAuthor
        );
        assert_eq!(
            trust_level(Some(&signer), &[], &[]),
            TrustLevel::UnknownSigner
        );
        assert_eq!(trust_level(None, &[], &[]), TrustLevel::Unsigned);
        assert!(fingerprint(&signer).contains('-'));

        // Tampering with any signed file refuses the package.
        let mut tampered = files.clone();
        tampered[1].1 = b"{\"commands\":{}}".to_vec();
        assert!(verify_package(&tar_write(&tampered)).is_err());
        // Adding a file after signing also refuses.
        let mut added = files.clone();
        added.retain(|(n, _)| n != "README.md");
        assert!(verify_package(&tar_write(&added)).is_err());
        // Unsigned package verifies but reports no signer.
        let unsigned =
            verify_package(&tar_write(&declarative_files("1.0.0", &["vault:read"]))).unwrap();
        assert!(unsigned.signer.is_none());
    }

    #[test]
    fn install_update_expansion_backup_rollback_uninstall() {
        let vault = temp_vault("install");
        let v1 = verify_package(&tar_write(&declarative_files("1.0.0", &["vault:read"]))).unwrap();
        let outcome = install_package(&vault, &v1).unwrap();
        assert!(!outcome.is_update);
        let dest = plugin_host::plugins_dir(&vault).join("acme.demo");
        assert!(dest.join("manifest.json").is_file());
        // Plugin data written after install survives the update.
        std::fs::write(dest.join("data.json"), "{\"count\":3}").unwrap();

        // v2 expands permissions (editor:read) — must be surfaced.
        let mut files2 = declarative_files("2.0.0", &["vault:read", "editor:read"]);
        // Declarative validation enforces permission minimization, so
        // the expanded permission must be backed by a real call.
        files2[1].1 = serde_json::json!({
            "commands": {"open": {"actions": [{"openView": "main"}]}},
            "views": {"main": {"actions": [
                {"call": "vault.listNotes", "as": "notes"},
                {"call": "editor.getActiveNote", "as": "active"}
            ], "schema": {"type": "text", "text": "x"}}}
        })
        .to_string()
        .into_bytes();
        let v2 = verify_package(&tar_write(&files2)).unwrap();
        let outcome = install_package(&vault, &v2).unwrap();
        assert!(outcome.is_update);
        assert_eq!(outcome.expanded_permissions, vec![Permission::EditorRead]);
        assert!(outcome.backup.is_some());
        assert_eq!(
            std::fs::read_to_string(dest.join("data.json")).unwrap(),
            "{\"count\":3}"
        );

        // Rollback restores v1, data still intact.
        assert_eq!(rollback(&vault, "acme.demo").unwrap(), "1.0.0");
        let manifest: Manifest =
            serde_json::from_str(&std::fs::read_to_string(dest.join("manifest.json")).unwrap())
                .unwrap();
        assert_eq!(manifest.version, "1.0.0");
        assert!(dest.join("data.json").is_file());

        // Uninstall keeping data, then reinstall restores it.
        uninstall(&vault, "acme.demo", true).unwrap();
        assert!(!dest.exists());
        install_package(&vault, &v1).unwrap();
        assert_eq!(
            std::fs::read_to_string(dest.join("data.json")).unwrap(),
            "{\"count\":3}"
        );
        // Uninstall deleting data removes the preserved copy too.
        uninstall(&vault, "acme.demo", false).unwrap();
        install_package(&vault, &v1).unwrap();
        assert!(!dest.join("data.json").exists());
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn catalog_parse_and_builtin_packages_verify() {
        let registry = parse_registry(
            r#"{"version":1,"plugins":[{"id":"x","name":"X","version":"1.0.0",
               "permissions":["vault:read"],"kind":"declarative",
               "packageUrl":"https://example.com/x.obnote-plugin"}]}"#,
        )
        .unwrap();
        assert_eq!(registry.plugins.len(), 1);
        assert!(parse_registry("{}").is_ok());
        assert!(parse_registry("not json").is_err());
        assert!(check_url("http://example.com/x").is_err());
        assert!(check_url("https://example.com/x").is_ok());

        // Every built-in catalog entry's embedded package verifies and
        // its manifest matches the catalog metadata.
        for entry in builtin_catalog() {
            let files = builtin_package_files(&entry.id)
                .unwrap_or_else(|| panic!("{} 缺少内置包文件", entry.id));
            let verified = verify_package(&tar_write(&files))
                .unwrap_or_else(|e| panic!("{} 内置包校验失败：{e}", entry.id));
            assert_eq!(verified.manifest.id, entry.id);
            assert_eq!(verified.manifest.version, entry.version);
            assert_eq!(verified.manifest.permissions, entry.permissions);
        }
    }

    #[test]
    fn digest_and_commit_pinning_refuse_mismatch() {
        let files = declarative_files("1.0.0", &["vault:read"]);
        let bytes = tar_write(&files);
        let mut entry = CatalogEntry::default();
        entry.id = "acme.demo".into();
        entry.version = "1.0.0".into();

        // Correct package + per-file digests pass; wrong ones refuse.
        entry.package_sha256 = Some(sha256_hex(&bytes));
        entry.files_sha256 = Some(
            files
                .iter()
                .map(|(n, b)| (n.clone(), sha256_hex(b)))
                .collect(),
        );
        assert!(check_entry_digest(&entry, &bytes).is_ok());
        entry.package_sha256 = Some("0".repeat(64));
        assert!(check_entry_digest(&entry, &bytes).is_err());
        entry.package_sha256 = None;
        entry
            .files_sha256
            .as_mut()
            .unwrap()
            .insert("plugin.json".into(), "f".repeat(64));
        assert!(check_entry_digest(&entry, &bytes).is_err());

        // Commit pin: URL must reference the pinned commit.
        entry.commit = Some("0123456789abcdef0123456789abcdef01234567".into());
        entry.package_url =
            Some("https://raw.githubusercontent.com/acme/demo/main/demo.obnote-plugin".into());
        assert!(check_commit_pin(&entry).is_err(), "floating branch refused");
        entry.package_url = Some(
            "https://raw.githubusercontent.com/acme/demo/0123456789abcdef0123456789abcdef01234567/demo.obnote-plugin"
                .into(),
        );
        assert!(check_commit_pin(&entry).is_ok());
        entry.commit = Some("not-hex!".into());
        assert!(check_commit_pin(&entry).is_err());
    }

    #[test]
    fn revocation_blocks_install_and_skips_update() {
        let registry = parse_registry(
            r#"{"version":1,"plugins":[
                 {"id":"acme.evil","name":"Evil","version":"2.0.0","kind":"declarative",
                  "commit":"0123456789abcdef0123456789abcdef01234567",
                  "packageSha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}],
               "revoked":[
                 {"id":"acme.evil","version":"2.0.0","reason":"数据外泄"},
                 {"id":"acme.gone","reason":"全版本吊销"}]}"#,
        )
        .unwrap();
        assert_eq!(registry.revoked.len(), 2);
        // Exact-version revocation hits only that version.
        assert!(revocation_for(&registry.revoked, "acme.evil", "2.0.0").is_some());
        assert!(revocation_for(&registry.revoked, "acme.evil", "1.9.0").is_none());
        // Version-less revocation hits everything.
        assert!(revocation_for(&registry.revoked, "acme.gone", "9.9.9").is_some());
        // Update check skips the revoked newer version.
        let entry = &registry.plugins[0];
        assert!(!update_available(entry, "1.0.0", &registry.revoked));
        assert!(update_available(entry, "1.0.0", &[]));
        // Malformed pinning fields refuse the whole registry.
        assert!(
            parse_registry(r#"{"plugins":[{"id":"x","name":"X","packageSha256":"zz"}]}"#).is_err()
        );
        assert!(parse_registry(r#"{"revoked":[{"reason":"no id"}]}"#).is_err());

        // Last-known list persists for offline settings warnings.
        let dir = temp_vault("revoked");
        let path = dir.join("market-revocations.json");
        save_revocations_to(&path, &registry.revoked);
        let (loaded, fetched_at) = load_revocations_from(&path);
        assert_eq!(loaded.len(), 2);
        assert!(fetched_at > 0);
        let (empty, zero) = load_revocations_from(&dir.join("missing.json"));
        assert!(empty.is_empty() && zero == 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn version_compare_and_author_trust_store() {
        assert!(version_tuple("1.2.0") > version_tuple("1.1.9"));
        assert!(version_tuple("v2.0") > version_tuple("1.9.9"));
        let dir = temp_vault("authors");
        let path = dir.join("trusted-authors.json");
        let mut store = AuthorTrustStore::load_from(path.clone());
        store.trust("aabb", "Acme");
        store.trust("aabb", "Acme");
        assert_eq!(store.keys().len(), 1);
        let reloaded = AuthorTrustStore::load_from(path);
        assert_eq!(reloaded.authors()[0].name, "Acme");
        let mut store = reloaded;
        store.revoke("AABB");
        assert!(store.keys().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

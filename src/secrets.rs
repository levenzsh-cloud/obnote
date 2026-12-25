//! System-keychain secret storage (Winc P1 borrowable, landed
//! 2026-12-25): AI provider API key, MCP tokens, and plugin
//! secrets (`secrets.*` host API) live in the OS credential store
//! instead of plaintext JSON next to the config.
//!
//! Backend choice (evaluated 2026-12-25, see docs/plugin-sdk.md
//! 「密钥存储」): the `keyring` crate was rejected — v3.6.3 pulls
//! zbus 4 / secret-service 4 / windows-sys 0.60 (the tree already
//! carries zbus 5+6 and windows-sys 0.52/0.61/0.101), its Linux
//! persistent mode silently falls back to the kernel keyring
//! (masking unavailability, which we must label), its sync Linux
//! path links libdbus via an rc crate, and v5 is alpha. Instead:
//! a small in-house abstraction with the minimum platform surface
//! per OS —
//! - macOS: `security-framework` generic passwords (Keychain);
//! - Windows: direct `advapi32` CredWrite/Read/Delete FFI
//!   (Credential Manager, stable ABI, no extra crate);
//! - Linux: `secret-service` 6 blocking API (freedesktop Secret
//!   Service over zbus 6, already in the tree; DH-encrypted
//!   session via crypto-rust).
//!
//! When the platform store is unavailable (headless Linux without
//! a session bus / secret service, locked keychain at startup,
//! other OSes, or `OBNOTE_SECRETS_BACKEND=file`), secrets fall
//! back to `secrets.json` in the user config dir (outside the
//! vault, mode 0600 on Unix) and the settings UI labels that
//! plainly. If the keychain later becomes available, values found
//! in the fallback file are migrated into it on first read
//! ([`LayeredStore`]).
//!
//! Namespaces isolate owners: core uses `core.ai` /
//! `core.mcp-server` / `core.mcp-client`; a plugin only ever
//! reaches `plugin.<its-id>` (host-enforced, see plugin_host).
//! Secret values never enter the vault, logs, sessions, or
//! diagnostics; error messages carry backend/OS errors only.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use crate::plugin_host::user_config_dir;

pub const CORE_AI_NS: &str = "core.ai";
pub const CORE_AI_KEY: &str = "api-key";
pub const CORE_MCP_SERVER_NS: &str = "core.mcp-server";
pub const CORE_MCP_SERVER_KEY: &str = "token";
pub const CORE_MCP_CLIENT_NS: &str = "core.mcp-client";

/// Keychain service name (macOS generic-password service;
/// Windows/Linux use their own target/attribute shapes).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const SERVICE: &str = "cloud.levenzsh.obnote";

pub fn plugin_namespace(plugin_id: &str) -> String {
    format!("plugin.{plugin_id}")
}

/// Namespace/key shape shared by all backends: short ASCII ids so
/// they are safe as keychain account names, Windows target names,
/// and Secret Service attributes on every platform.
pub fn validate_secret_id(namespace: &str, key: &str) -> Result<(), String> {
    let ok = |s: &str, max: usize| {
        !s.is_empty()
            && s.len() <= max
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            && !s.starts_with('.')
            && !s.contains("..")
    };
    if !ok(namespace, 128) {
        return Err(format!("secret namespace 不合法：{namespace}"));
    }
    if !ok(key, 64) {
        return Err(format!("secret key 不合法：{key}"));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreKind {
    /// OS credential store (Keychain / Credential Manager /
    /// Secret Service).
    Keychain,
    /// `secrets.json` in the user config dir (0600).
    File,
    /// Process memory only (tests / explicit opt-in).
    Memory,
}

impl StoreKind {
    /// Settings-UI label: where secrets actually live.
    pub fn label(&self) -> String {
        match self {
            StoreKind::Keychain => {
                #[cfg(target_os = "macos")]
                {
                    "系统钥匙串（macOS Keychain）".into()
                }
                #[cfg(target_os = "windows")]
                {
                    "系统凭据管理器（Windows Credential Manager）".into()
                }
                #[cfg(target_os = "linux")]
                {
                    "系统密钥环（Linux Secret Service）".into()
                }
                #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
                {
                    "系统钥匙串".into()
                }
            }
            StoreKind::File => "本地文件回退（Vault 外 secrets.json，0600）".into(),
            StoreKind::Memory => "内存（不持久化）".into(),
        }
    }
}

/// One secret backend. `get` returns `Ok(None)` for a missing
/// entry; `Err` means the backend itself failed (locked,
/// unavailable, IO) — callers must not treat that as "no secret"
/// when deciding to overwrite or delete config.
pub trait SecretStore: Send + Sync {
    fn kind(&self) -> StoreKind;
    fn get(&self, namespace: &str, key: &str) -> Result<Option<String>, String>;
    fn set(&self, namespace: &str, key: &str, value: &str) -> Result<(), String>;
    fn delete(&self, namespace: &str, key: &str) -> Result<(), String>;
    /// Remove every entry in a namespace (plugin uninstall).
    /// Returns how many entries were removed.
    fn delete_namespace(&self, namespace: &str) -> Result<usize, String>;
}

// ---------------------------------------------------------------------------
// Memory + file stores (fallback and tests)
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct MemoryStore {
    map: Mutex<BTreeMap<String, BTreeMap<String, String>>>,
}

impl SecretStore for MemoryStore {
    fn kind(&self) -> StoreKind {
        StoreKind::Memory
    }
    fn get(&self, namespace: &str, key: &str) -> Result<Option<String>, String> {
        validate_secret_id(namespace, key)?;
        Ok(self
            .map
            .lock()
            .unwrap()
            .get(namespace)
            .and_then(|m| m.get(key).cloned()))
    }
    fn set(&self, namespace: &str, key: &str, value: &str) -> Result<(), String> {
        validate_secret_id(namespace, key)?;
        self.map
            .lock()
            .unwrap()
            .entry(namespace.to_string())
            .or_default()
            .insert(key.to_string(), value.to_string());
        Ok(())
    }
    fn delete(&self, namespace: &str, key: &str) -> Result<(), String> {
        validate_secret_id(namespace, key)?;
        if let Some(m) = self.map.lock().unwrap().get_mut(namespace) {
            m.remove(key);
        }
        Ok(())
    }
    fn delete_namespace(&self, namespace: &str) -> Result<usize, String> {
        validate_secret_id(namespace, "x")?;
        Ok(self
            .map
            .lock()
            .unwrap()
            .remove(namespace)
            .map(|m| m.len())
            .unwrap_or(0))
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SecretsFile {
    #[serde(default = "one")]
    version: u32,
    #[serde(default)]
    secrets: BTreeMap<String, BTreeMap<String, String>>,
}

fn one() -> u32 {
    1
}

/// Plaintext fallback: `<user-config>/obnote/secrets.json`, atomic
/// replace, 0600 on Unix. Used only when the OS store is
/// unavailable; the UI labels it as a fallback.
pub struct FileStore {
    path: PathBuf,
    lock: Mutex<()>,
}

impl FileStore {
    pub fn new(path: PathBuf) -> FileStore {
        FileStore {
            path,
            lock: Mutex::new(()),
        }
    }
    #[cfg_attr(test, allow(dead_code))]
    pub fn default_path() -> PathBuf {
        user_config_dir().join("secrets.json")
    }
    fn read(&self) -> Result<SecretsFile, String> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|e| format!("secrets.json 解析失败（未覆盖原文件）：{e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(SecretsFile::default()),
            Err(e) => Err(format!("读取 secrets.json 失败：{e}")),
        }
    }
    fn write(&self, file: &SecretsFile) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败：{e}"))?;
        }
        let json = serde_json::to_string_pretty(file).map_err(|e| e.to_string())?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, json).map_err(|e| format!("写入 secrets.json 失败：{e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::rename(&tmp, &self.path).map_err(|e| format!("写入 secrets.json 失败：{e}"))
    }
}

impl SecretStore for FileStore {
    fn kind(&self) -> StoreKind {
        StoreKind::File
    }
    fn get(&self, namespace: &str, key: &str) -> Result<Option<String>, String> {
        validate_secret_id(namespace, key)?;
        let _guard = self.lock.lock().unwrap();
        Ok(self
            .read()?
            .secrets
            .get(namespace)
            .and_then(|m| m.get(key).cloned()))
    }
    fn set(&self, namespace: &str, key: &str, value: &str) -> Result<(), String> {
        validate_secret_id(namespace, key)?;
        let _guard = self.lock.lock().unwrap();
        let mut file = self.read()?;
        file.secrets
            .entry(namespace.to_string())
            .or_default()
            .insert(key.to_string(), value.to_string());
        self.write(&file)
    }
    fn delete(&self, namespace: &str, key: &str) -> Result<(), String> {
        validate_secret_id(namespace, key)?;
        let _guard = self.lock.lock().unwrap();
        let mut file = self.read()?;
        if let Some(m) = file.secrets.get_mut(namespace) {
            m.remove(key);
        }
        self.write(&file)
    }
    fn delete_namespace(&self, namespace: &str) -> Result<usize, String> {
        validate_secret_id(namespace, "x")?;
        let _guard = self.lock.lock().unwrap();
        let mut file = self.read()?;
        let removed = file.secrets.remove(namespace).map(|m| m.len()).unwrap_or(0);
        if removed > 0 {
            self.write(&file)?;
        }
        Ok(removed)
    }
}

/// Keychain primary + fallback-file legacy layer: a value written
/// while the keychain was unavailable is found on first read,
/// moved into the keychain, and removed from the file. Writes go
/// to the primary only and clear any legacy copy, so a secret
/// never lives in both places after a successful write.
pub struct LayeredStore {
    primary: Arc<dyn SecretStore>,
    legacy: FileStore,
}

impl SecretStore for LayeredStore {
    fn kind(&self) -> StoreKind {
        self.primary.kind()
    }
    fn get(&self, namespace: &str, key: &str) -> Result<Option<String>, String> {
        match self.primary.get(namespace, key)? {
            Some(value) => Ok(Some(value)),
            None => match self.legacy.get(namespace, key)? {
                Some(value) => {
                    // Best-effort migration; on failure keep the
                    // file copy and still return the value.
                    if self.primary.set(namespace, key, &value).is_ok() {
                        let _ = self.legacy.delete(namespace, key);
                    }
                    Ok(Some(value))
                }
                None => Ok(None),
            },
        }
    }
    fn set(&self, namespace: &str, key: &str, value: &str) -> Result<(), String> {
        self.primary.set(namespace, key, value)?;
        let _ = self.legacy.delete(namespace, key);
        Ok(())
    }
    fn delete(&self, namespace: &str, key: &str) -> Result<(), String> {
        self.primary.delete(namespace, key)?;
        let _ = self.legacy.delete(namespace, key);
        Ok(())
    }
    fn delete_namespace(&self, namespace: &str) -> Result<usize, String> {
        let removed = self.primary.delete_namespace(namespace)?;
        let legacy = self.legacy.delete_namespace(namespace).unwrap_or(0);
        Ok(removed + legacy)
    }
}

// ---------------------------------------------------------------------------
// Config-file migration state (shared by ai.json / mcp-server.json /
// mcp-clients.json)
// ---------------------------------------------------------------------------

/// Per-secret bookkeeping a config struct carries (never
/// serialized): which backend holds the value, the last migration
/// error for the settings UI, and the value known to be stored so
/// per-keystroke config saves do not rewrite the keychain.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SecretState {
    pub backend: Option<StoreKind>,
    pub error: Option<String>,
    saved_value: Option<String>,
    saved_id: Option<String>,
    load_failed: bool,
}

impl SecretState {
    pub fn label(&self) -> String {
        match (&self.backend, &self.error) {
            (Some(kind), Some(err)) => format!(
                "{}（迁移/写入失败：{err}，明文保留在配置文件中，保存时重试）",
                kind.label()
            ),
            (Some(kind), None) => kind.label(),
            (None, _) => storage_label(),
        }
    }

    /// Resolve the effective secret at config load. `plaintext`
    /// is whatever the config file still carries (legacy).
    /// Returns (effective value, file must be rewritten without
    /// the plaintext). Migration failure keeps the plaintext in
    /// the file and records the error — the secret is never lost.
    pub fn resolve_load(
        &mut self,
        store: &dyn SecretStore,
        namespace: &str,
        id: &str,
        plaintext: &str,
    ) -> (String, bool) {
        self.backend = Some(store.kind());
        if !plaintext.is_empty() {
            return match store.set(namespace, id, plaintext) {
                Ok(()) => {
                    self.saved_value = Some(plaintext.to_string());
                    self.saved_id = Some(id.to_string());
                    self.error = None;
                    self.load_failed = false;
                    (plaintext.to_string(), true)
                }
                Err(err) => {
                    self.error = Some(err);
                    self.saved_value = None;
                    self.saved_id = None;
                    (plaintext.to_string(), false)
                }
            };
        }
        match store.get(namespace, id) {
            Ok(value) => {
                let value = value.unwrap_or_default();
                self.saved_value = Some(value.clone());
                self.saved_id = Some(id.to_string());
                self.error = None;
                self.load_failed = false;
                (value, false)
            }
            Err(err) => {
                self.error = Some(err);
                self.load_failed = true;
                self.saved_value = None;
                self.saved_id = None;
                (String::new(), false)
            }
        }
    }

    /// Persist `value` into the store before the config file is
    /// written. Ok(true): the secret is safely in the store, the
    /// file must omit it. Err: store write failed — the caller
    /// writes the plaintext into the (0600) config file instead
    /// and surfaces the error; the next save retries.
    pub fn persist(
        &mut self,
        store: &dyn SecretStore,
        namespace: &str,
        id: &str,
        value: &str,
    ) -> Result<bool, String> {
        self.backend = Some(store.kind());
        if self.error.is_none()
            && self.saved_value.as_deref() == Some(value)
            && self.saved_id.as_deref() == Some(id)
        {
            return Ok(true);
        }
        // The store could not be read at load and the user has not
        // entered a replacement: never delete a secret we merely
        // failed to read.
        if self.load_failed && value.is_empty() {
            return Ok(true);
        }
        let result = if value.is_empty() {
            store.delete(namespace, id)
        } else {
            store.set(namespace, id, value)
        };
        match result {
            Ok(()) => {
                self.saved_value = Some(value.to_string());
                self.saved_id = Some(id.to_string());
                self.error = None;
                self.load_failed = false;
                Ok(true)
            }
            Err(err) => {
                self.error = Some(err.clone());
                Err(err)
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Platform backends
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
mod platform {
    use super::{SecretStore, StoreKind, SERVICE};
    use security_framework::item::{ItemClass, ItemSearchOptions, Limit};
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };

    const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;

    pub struct MacKeychain;

    fn account(namespace: &str, key: &str) -> String {
        format!("{namespace}/{key}")
    }

    impl SecretStore for MacKeychain {
        fn kind(&self) -> StoreKind {
            StoreKind::Keychain
        }
        fn get(&self, namespace: &str, key: &str) -> Result<Option<String>, String> {
            super::validate_secret_id(namespace, key)?;
            match get_generic_password(SERVICE, &account(namespace, key)) {
                Ok(bytes) => String::from_utf8(bytes)
                    .map(Some)
                    .map_err(|_| "钥匙串条目不是 UTF-8 文本".to_string()),
                Err(e) if e.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(None),
                Err(e) => Err(format!("读取 macOS 钥匙串失败：{e}")),
            }
        }
        fn set(&self, namespace: &str, key: &str, value: &str) -> Result<(), String> {
            super::validate_secret_id(namespace, key)?;
            set_generic_password(SERVICE, &account(namespace, key), value.as_bytes())
                .map_err(|e| format!("写入 macOS 钥匙串失败：{e}"))
        }
        fn delete(&self, namespace: &str, key: &str) -> Result<(), String> {
            super::validate_secret_id(namespace, key)?;
            match delete_generic_password(SERVICE, &account(namespace, key)) {
                Ok(()) => Ok(()),
                Err(e) if e.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(()),
                Err(e) => Err(format!("删除 macOS 钥匙串条目失败：{e}")),
            }
        }
        fn delete_namespace(&self, namespace: &str) -> Result<usize, String> {
            super::validate_secret_id(namespace, "x")?;
            let prefix = format!("{namespace}/");
            let mut options = ItemSearchOptions::new();
            options
                .class(ItemClass::generic_password())
                .service(SERVICE)
                .load_attributes(true)
                .limit(Limit::All);
            let results = match options.search() {
                Ok(results) => results,
                Err(e) if e.code() == ERR_SEC_ITEM_NOT_FOUND => return Ok(0),
                Err(e) => return Err(format!("枚举 macOS 钥匙串条目失败：{e}")),
            };
            let mut removed = 0;
            for result in &results {
                if let Some(dict) = result.simplify_dict() {
                    // kSecAttrAccount simplifies to "acct".
                    if let Some(acct) = dict.get("acct") {
                        if acct.starts_with(&prefix)
                            && delete_generic_password(SERVICE, acct).is_ok()
                        {
                            removed += 1;
                        }
                    }
                }
            }
            Ok(removed)
        }
    }

    pub fn store() -> Option<super::Arc<dyn SecretStore>> {
        Some(super::Arc::new(MacKeychain))
    }
}

#[cfg(windows)]
mod platform {
    //! Windows Credential Manager via direct advapi32 FFI.
    //! Target name `ObNote/{namespace}/{key}`, type GENERIC,
    //! persist LOCAL_MACHINE (per-user, survives reboot, does not
    //! roam). The blob is the UTF-8 secret.
    use super::{SecretStore, StoreKind};
    use std::ffi::c_void;

    const CRED_TYPE_GENERIC: u32 = 1;
    const CRED_PERSIST_LOCAL_MACHINE: u32 = 2;
    const ERROR_NOT_FOUND: u32 = 1168;

    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    #[repr(C)]
    struct CredentialW {
        flags: u32,
        cred_type: u32,
        target_name: *mut u16,
        comment: *mut u16,
        last_written: FileTime,
        credential_blob_size: u32,
        credential_blob: *mut u8,
        persist: u32,
        attribute_count: u32,
        attributes: *mut c_void,
        target_alias: *mut u16,
        user_name: *mut u16,
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn CredWriteW(credential: *const CredentialW, flags: u32) -> i32;
        fn CredReadW(
            target_name: *const u16,
            cred_type: u32,
            flags: u32,
            credential: *mut *mut CredentialW,
        ) -> i32;
        fn CredDeleteW(target_name: *const u16, cred_type: u32, flags: u32) -> i32;
        fn CredEnumerateW(
            filter: *const u16,
            flags: u32,
            count: *mut u32,
            credentials: *mut *mut *mut CredentialW,
        ) -> i32;
        fn CredFree(buffer: *mut c_void);
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetLastError() -> u32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn target(namespace: &str, key: &str) -> String {
        format!("ObNote/{namespace}/{key}")
    }

    fn last_error(action: &str) -> String {
        format!("{action} Windows 凭据管理器失败（错误码 {}）", unsafe {
            GetLastError()
        })
    }

    pub struct WindowsCredentials;

    impl SecretStore for WindowsCredentials {
        fn kind(&self) -> StoreKind {
            StoreKind::Keychain
        }
        fn get(&self, namespace: &str, key: &str) -> Result<Option<String>, String> {
            super::validate_secret_id(namespace, key)?;
            let name = wide(&target(namespace, key));
            let mut cred: *mut CredentialW = std::ptr::null_mut();
            let ok = unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred) };
            if ok == 0 {
                if unsafe { GetLastError() } == ERROR_NOT_FOUND {
                    return Ok(None);
                }
                return Err(last_error("读取"));
            }
            let value = unsafe {
                let blob = std::slice::from_raw_parts(
                    (*cred).credential_blob,
                    (*cred).credential_blob_size as usize,
                );
                String::from_utf8(blob.to_vec())
            };
            unsafe { CredFree(cred as *mut c_void) };
            value
                .map(Some)
                .map_err(|_| "凭据管理器条目不是 UTF-8 文本".to_string())
        }
        fn set(&self, namespace: &str, key: &str, value: &str) -> Result<(), String> {
            super::validate_secret_id(namespace, key)?;
            let mut name = wide(&target(namespace, key));
            let mut user = wide(namespace);
            let mut blob = value.as_bytes().to_vec();
            let cred = CredentialW {
                flags: 0,
                cred_type: CRED_TYPE_GENERIC,
                target_name: name.as_mut_ptr(),
                comment: std::ptr::null_mut(),
                last_written: FileTime { low: 0, high: 0 },
                credential_blob_size: blob.len() as u32,
                credential_blob: blob.as_mut_ptr(),
                persist: CRED_PERSIST_LOCAL_MACHINE,
                attribute_count: 0,
                attributes: std::ptr::null_mut(),
                target_alias: std::ptr::null_mut(),
                user_name: user.as_mut_ptr(),
            };
            if unsafe { CredWriteW(&cred, 0) } == 0 {
                return Err(last_error("写入"));
            }
            Ok(())
        }
        fn delete(&self, namespace: &str, key: &str) -> Result<(), String> {
            super::validate_secret_id(namespace, key)?;
            let name = wide(&target(namespace, key));
            if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
                if unsafe { GetLastError() } == ERROR_NOT_FOUND {
                    return Ok(());
                }
                return Err(last_error("删除"));
            }
            Ok(())
        }
        fn delete_namespace(&self, namespace: &str) -> Result<usize, String> {
            super::validate_secret_id(namespace, "x")?;
            let filter = wide(&format!("ObNote/{namespace}/*"));
            let mut count: u32 = 0;
            let mut creds: *mut *mut CredentialW = std::ptr::null_mut();
            let ok = unsafe { CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut creds) };
            if ok == 0 {
                if unsafe { GetLastError() } == ERROR_NOT_FOUND {
                    return Ok(0);
                }
                return Err(last_error("枚举"));
            }
            let mut targets: Vec<Vec<u16>> = Vec::new();
            unsafe {
                for i in 0..count as isize {
                    let cred = *creds.offset(i);
                    let mut len = 0usize;
                    while *(*cred).target_name.add(len) != 0 {
                        len += 1;
                    }
                    targets.push(std::slice::from_raw_parts((*cred).target_name, len + 1).to_vec());
                }
                CredFree(creds as *mut c_void);
            }
            let mut removed = 0;
            for name in &targets {
                if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } != 0 {
                    removed += 1;
                }
            }
            Ok(removed)
        }
    }

    pub fn store() -> Option<super::Arc<dyn SecretStore>> {
        Some(super::Arc::new(WindowsCredentials))
    }
}

#[cfg(target_os = "linux")]
mod platform {
    //! freedesktop Secret Service (GNOME Keyring / KWallet) via
    //! the `secret-service` crate's blocking API. The connection
    //! is cached so per-keystroke config saves do not renegotiate
    //! a DH session each time. Items carry attributes
    //! {application, namespace, key}; replace-on-create keeps one
    //! item per (namespace, key).
    use super::{SecretStore, StoreKind};
    use secret_service::blocking::SecretService;
    use secret_service::EncryptionType;
    use std::collections::HashMap;
    use std::sync::Mutex;

    pub struct LinuxSecretService {
        conn: Mutex<Option<SecretService<'static>>>,
    }

    fn attrs<'a>(namespace: &'a str, key: &'a str) -> HashMap<&'a str, &'a str> {
        HashMap::from([
            ("application", "obnote"),
            ("namespace", namespace),
            ("key", key),
        ])
    }

    impl LinuxSecretService {
        fn with_conn<T>(
            &self,
            f: impl FnOnce(&SecretService<'static>) -> Result<T, String>,
        ) -> Result<T, String> {
            let mut guard = self.conn.lock().unwrap();
            if guard.is_none() {
                let conn = SecretService::connect(EncryptionType::Dh)
                    .map_err(|e| format!("连接 Linux Secret Service 失败：{e}"))?;
                *guard = Some(conn);
            }
            match f(guard.as_ref().unwrap()) {
                Ok(value) => Ok(value),
                Err(err) => {
                    // A stale connection (keyring daemon restarted)
                    // should not poison the process: drop it so the
                    // next call reconnects.
                    *guard = None;
                    Err(err)
                }
            }
        }
    }

    impl SecretStore for LinuxSecretService {
        fn kind(&self) -> StoreKind {
            StoreKind::Keychain
        }
        fn get(&self, namespace: &str, key: &str) -> Result<Option<String>, String> {
            super::validate_secret_id(namespace, key)?;
            self.with_conn(|ss| {
                let found = ss
                    .search_items(attrs(namespace, key))
                    .map_err(|e| format!("搜索 Secret Service 失败：{e}"))?;
                // Locked item: ensure_unlocked prompts via the
                // keyring daemon, then the same item reads fine.
                let item = match found.unlocked.into_iter().next() {
                    Some(item) => Some(item),
                    None => match found.locked.into_iter().next() {
                        Some(item) => {
                            item.ensure_unlocked()
                                .map_err(|e| format!("解锁 Secret Service 条目失败：{e}"))?;
                            Some(item)
                        }
                        None => None,
                    },
                };
                match item {
                    None => Ok(None),
                    Some(item) => {
                        let bytes = item
                            .get_secret()
                            .map_err(|e| format!("读取 Secret Service 条目失败：{e}"))?;
                        String::from_utf8(bytes)
                            .map(Some)
                            .map_err(|_| "Secret Service 条目不是 UTF-8 文本".to_string())
                    }
                }
            })
        }
        fn set(&self, namespace: &str, key: &str, value: &str) -> Result<(), String> {
            super::validate_secret_id(namespace, key)?;
            self.with_conn(|ss| {
                let collection = ss
                    .get_default_collection()
                    .map_err(|e| format!("打开 Secret Service 默认集合失败：{e}"))?;
                collection
                    .ensure_unlocked()
                    .map_err(|e| format!("解锁 Secret Service 集合失败：{e}"))?;
                collection
                    .create_item(
                        &format!("ObNote {namespace}/{key}"),
                        attrs(namespace, key),
                        value.as_bytes(),
                        true,
                        "text/plain",
                    )
                    .map_err(|e| format!("写入 Secret Service 失败：{e}"))?;
                Ok(())
            })
        }
        fn delete(&self, namespace: &str, key: &str) -> Result<(), String> {
            super::validate_secret_id(namespace, key)?;
            self.with_conn(|ss| {
                let found = ss
                    .search_items(attrs(namespace, key))
                    .map_err(|e| format!("搜索 Secret Service 失败：{e}"))?;
                for item in found.unlocked.iter().chain(found.locked.iter()) {
                    item.delete()
                        .map_err(|e| format!("删除 Secret Service 条目失败：{e}"))?;
                }
                Ok(())
            })
        }
        fn delete_namespace(&self, namespace: &str) -> Result<usize, String> {
            super::validate_secret_id(namespace, "x")?;
            self.with_conn(|ss| {
                let found = ss
                    .search_items(HashMap::from([
                        ("application", "obnote"),
                        ("namespace", namespace),
                    ]))
                    .map_err(|e| format!("搜索 Secret Service 失败：{e}"))?;
                let mut removed = 0;
                for item in found.unlocked.iter().chain(found.locked.iter()) {
                    item.delete()
                        .map_err(|e| format!("删除 Secret Service 条目失败：{e}"))?;
                    removed += 1;
                }
                Ok(removed)
            })
        }
    }

    pub fn store() -> Option<super::Arc<dyn SecretStore>> {
        Some(super::Arc::new(LinuxSecretService {
            conn: Mutex::new(None),
        }))
    }
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
mod platform {
    pub fn store() -> Option<super::Arc<dyn super::SecretStore>> {
        None
    }
}

// ---------------------------------------------------------------------------
// Process-wide default store
// ---------------------------------------------------------------------------

static DEFAULT_STORE: OnceLock<Arc<dyn SecretStore>> = OnceLock::new();
static FALLBACK_REASON: OnceLock<Option<String>> = OnceLock::new();

/// The store the app uses: OS keychain when a probe read succeeds,
/// otherwise the labeled file fallback. `OBNOTE_SECRETS_BACKEND`
/// (`file` / `memory` / `keychain`) forces a backend — headless
/// runs, CI, and screenshot demos use `file`/`memory` so they
/// never touch the developer's real keychain. The choice is
/// sticky for the process; restarting re-probes.
pub fn default_store() -> Arc<dyn SecretStore> {
    DEFAULT_STORE
        .get_or_init(|| {
            // Tests never touch the developer's real keychain or
            // config-dir secrets (CI keychain prompts included);
            // store-specific tests inject Memory/File stores.
            #[cfg(test)]
            {
                let _ = FALLBACK_REASON.set(Some("test build: memory store".into()));
                return Arc::new(MemoryStore::default());
            }
            #[cfg(not(test))]
            {
                let forced = std::env::var("OBNOTE_SECRETS_BACKEND").unwrap_or_default();
                match forced.as_str() {
                    "memory" => {
                        let _ = FALLBACK_REASON.set(Some("OBNOTE_SECRETS_BACKEND=memory".into()));
                        return Arc::new(MemoryStore::default());
                    }
                    "file" => {
                        let _ = FALLBACK_REASON.set(Some("OBNOTE_SECRETS_BACKEND=file".into()));
                        return Arc::new(FileStore::new(FileStore::default_path()));
                    }
                    _ => {}
                }
                match platform::store() {
                    Some(store) => match store.get("__obnote_probe__", "availability") {
                        Ok(_) => {
                            let _ = FALLBACK_REASON.set(None);
                            Arc::new(LayeredStore {
                                primary: store,
                                legacy: FileStore::new(FileStore::default_path()),
                            })
                        }
                        Err(err) => {
                            let _ = FALLBACK_REASON.set(Some(err));
                            Arc::new(FileStore::new(FileStore::default_path()))
                        }
                    },
                    None => {
                        let _ = FALLBACK_REASON.set(Some("此平台无系统钥匙串后端".into()));
                        Arc::new(FileStore::new(FileStore::default_path()))
                    }
                }
            }
        })
        .clone()
}

/// Why the file fallback is in use, when it is.
pub fn fallback_reason() -> Option<String> {
    FALLBACK_REASON.get().cloned().flatten()
}

/// One-line storage location for settings/diagnostics (no values).
pub fn storage_label() -> String {
    let store = default_store();
    match (store.kind(), fallback_reason()) {
        (StoreKind::File, Some(reason)) => {
            format!("{}（原因：{reason}）", store.kind().label())
        }
        _ => store.kind().label(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("obnote-secrets-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn memory_store_namespace_isolation() {
        let store = MemoryStore::default();
        store.set("plugin.a", "token", "aaa").unwrap();
        store.set("plugin.b", "token", "bbb").unwrap();
        assert_eq!(
            store.get("plugin.a", "token").unwrap().as_deref(),
            Some("aaa")
        );
        assert_eq!(
            store.get("plugin.b", "token").unwrap().as_deref(),
            Some("bbb")
        );
        assert_eq!(store.get("plugin.a", "missing").unwrap(), None);
        assert_eq!(store.delete_namespace("plugin.a").unwrap(), 1);
        assert_eq!(store.get("plugin.a", "token").unwrap(), None);
        assert_eq!(
            store.get("plugin.b", "token").unwrap().as_deref(),
            Some("bbb")
        );
    }

    #[test]
    fn invalid_ids_rejected() {
        let store = MemoryStore::default();
        assert!(store.set("../evil", "k", "v").is_err());
        assert!(store.set("plugin.a", "a/b", "v").is_err());
        assert!(store.set("plugin.a", "", "v").is_err());
        assert!(store.get("plugin.a", &"x".repeat(65)).is_err());
    }

    #[test]
    fn file_store_roundtrip_and_permissions() {
        let dir = temp_dir("file");
        let path = dir.join("secrets.json");
        let store = FileStore::new(path.clone());
        assert_eq!(store.get("core.ai", "api-key").unwrap(), None);
        store.set("core.ai", "api-key", "sk-test-value").unwrap();
        assert_eq!(
            store.get("core.ai", "api-key").unwrap().as_deref(),
            Some("sk-test-value")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        store.delete("core.ai", "api-key").unwrap();
        assert_eq!(store.get("core.ai", "api-key").unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_store_corrupt_is_not_overwritten() {
        let dir = temp_dir("corrupt");
        let path = dir.join("secrets.json");
        std::fs::write(&path, "{not json").unwrap();
        let store = FileStore::new(path.clone());
        assert!(store.get("core.ai", "api-key").is_err());
        assert!(store.set("core.ai", "api-key", "x").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{not json");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn layered_store_migrates_legacy_file_value() {
        let dir = temp_dir("layered");
        let legacy = FileStore::new(dir.join("secrets.json"));
        legacy.set("core.ai", "api-key", "sk-legacy").unwrap();
        let primary = Arc::new(MemoryStore::default());
        let layered = LayeredStore {
            primary: primary.clone(),
            legacy: FileStore::new(dir.join("secrets.json")),
        };
        assert_eq!(
            layered.get("core.ai", "api-key").unwrap().as_deref(),
            Some("sk-legacy")
        );
        // Moved into primary, removed from the file.
        assert_eq!(
            primary.get("core.ai", "api-key").unwrap().as_deref(),
            Some("sk-legacy")
        );
        assert_eq!(
            FileStore::new(dir.join("secrets.json"))
                .get("core.ai", "api-key")
                .unwrap(),
            None
        );
        // Write goes to primary only.
        layered.set("core.ai", "api-key", "sk-new").unwrap();
        assert_eq!(
            FileStore::new(dir.join("secrets.json"))
                .get("core.ai", "api-key")
                .unwrap(),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct FailingStore;
    impl SecretStore for FailingStore {
        fn kind(&self) -> StoreKind {
            StoreKind::Keychain
        }
        fn get(&self, _ns: &str, _key: &str) -> Result<Option<String>, String> {
            Err("keychain locked".into())
        }
        fn set(&self, _ns: &str, _key: &str, _v: &str) -> Result<(), String> {
            Err("keychain locked".into())
        }
        fn delete(&self, _ns: &str, _key: &str) -> Result<(), String> {
            Err("keychain locked".into())
        }
        fn delete_namespace(&self, _ns: &str) -> Result<usize, String> {
            Err("keychain locked".into())
        }
    }

    #[test]
    fn secret_state_migration_failure_keeps_plaintext() {
        let mut state = SecretState::default();
        let (value, rewrite) = state.resolve_load(&FailingStore, "core.ai", "api-key", "sk-legacy");
        assert_eq!(value, "sk-legacy");
        assert!(!rewrite, "failed migration must not clear the file");
        assert!(state.error.is_some());
        // Persist also fails -> caller keeps plaintext in file.
        assert!(state
            .persist(&FailingStore, "core.ai", "api-key", "sk-legacy")
            .is_err());
    }

    #[test]
    fn secret_state_load_failure_never_deletes() {
        let mut state = SecretState::default();
        let (value, _) = state.resolve_load(&FailingStore, "core.ai", "api-key", "");
        assert_eq!(value, "");
        assert!(state.error.is_some());
        // Saving other settings with an empty (unread) value must
        // not delete the real secret from the store.
        assert_eq!(
            state
                .persist(&FailingStore, "core.ai", "api-key", "")
                .unwrap(),
            true
        );
        // Entering a replacement retries the store write.
        assert!(state
            .persist(&FailingStore, "core.ai", "api-key", "sk-new")
            .is_err());
    }

    #[test]
    fn secret_state_unchanged_value_skips_store_write() {
        let store = MemoryStore::default();
        let mut state = SecretState::default();
        let (value, rewrite) = state.resolve_load(&store, "core.ai", "api-key", "sk-x");
        assert_eq!(value, "sk-x");
        assert!(rewrite);
        // Even if the store now fails, an unchanged value is
        // already stored and save stays green.
        assert_eq!(
            state
                .persist(&FailingStore, "core.ai", "api-key", "sk-x")
                .unwrap(),
            true
        );
        // Clearing deletes from the store.
        assert_eq!(
            state.persist(&store, "core.ai", "api-key", "").unwrap(),
            true
        );
        assert_eq!(store.get("core.ai", "api-key").unwrap(), None);
    }

    /// Real platform probe: on this headless Linux VM there is no
    /// session bus, so the platform store must report Err (which
    /// is what makes default_store pick the labeled file
    /// fallback) instead of panicking or hanging. On a desktop
    /// with a secret service the probe may succeed; either way it
    /// must answer.
    #[test]
    fn platform_probe_answers() {
        if let Some(store) = platform::store() {
            let _ = store.get("__obnote_probe__", "availability");
        }
    }
}

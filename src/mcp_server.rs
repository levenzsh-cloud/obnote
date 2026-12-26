//! MCP Server (P4): expose the vault to external AI clients
//! (Claude Desktop, Cursor, …) as typed intents — no eval, no shell,
//! no arbitrary file access.
//!
//! Transports:
//! - stdio: `obnote mcp --vault <path>` speaks newline-delimited
//!   JSON-RPC 2.0 (MCP initialize/tools/resources/prompts subset).
//! - HTTP: optional in-app listener on 127.0.0.1 with a random bearer
//!   token (POST /mcp, JSON-RPC request → JSON response; no SSE).
//!
//! Safety: the server is **off by default**. The enable switch lives
//! in the user config dir (outside the vault), so a vault cannot
//! turn its own MCP server on; the HTTP token lives in the system
//! keychain (secrets.rs, labeled file fallback), migrated out of
//! `mcp-server.json` on first load. Read tools answer from the
//! resident index; write tools (note.create / note.update /
//! property.set, doc.*Block) never touch note files — they queue a ChangeSet in
//! `.obnote/changesets/` and return a `pending_review` receipt. The
//! user approves in the app's review center. Paths are confined by
//! vaultfs + the same note-path check plugins pass.

use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::ai::ChangeSet;
use crate::base::{self, BaseDef, Filter, NoteData};
use crate::changeset_store;
use crate::index::VaultIndex;
use crate::plugin_host::user_config_dir;
use crate::properties::PropValue;

/// MCP protocol versions we speak. Negotiation: echo the client's
/// version when supported, otherwise answer our latest supported one
/// (per MCP spec the client then decides whether to continue).
pub const SUPPORTED_PROTOCOLS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
const MAX_RESULT_CHARS: usize = 60_000;
const MAX_CONTENT_CHARS: usize = 200_000;

// ---------------------------------------------------------------------------
// Server config (outside the vault: a vault cannot enable itself)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct McpServerConfig {
    /// Master switch, default off. Applies to stdio and HTTP alike.
    pub enabled: bool,
    /// HTTP listener switch (only meaningful when `enabled`).
    pub http_enabled: bool,
    pub http_port: u16,
    /// Bearer token for HTTP; generated on first enable. Held in
    /// the system keychain (secrets.rs); the serialized form is
    /// empty once migrated.
    pub token: String,
    #[serde(skip)]
    pub secret_state: crate::secrets::SecretState,
}

impl Default for McpServerConfig {
    fn default() -> Self {
        McpServerConfig {
            enabled: false,
            http_enabled: false,
            http_port: 27182,
            token: String::new(),
            secret_state: Default::default(),
        }
    }
}

impl McpServerConfig {
    pub fn path() -> PathBuf {
        user_config_dir().join("mcp-server.json")
    }
    pub fn load() -> McpServerConfig {
        Self::load_from(&Self::path())
    }
    pub fn load_from(path: &Path) -> McpServerConfig {
        Self::load_from_with_store(path, &*crate::secrets::default_store())
    }
    pub fn load_from_with_store(
        path: &Path,
        store: &dyn crate::secrets::SecretStore,
    ) -> McpServerConfig {
        let mut config: McpServerConfig = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let plaintext = std::mem::take(&mut config.token);
        let (value, rewrite) = config.secret_state.resolve_load(
            store,
            crate::secrets::CORE_MCP_SERVER_NS,
            crate::secrets::CORE_MCP_SERVER_KEY,
            &plaintext,
        );
        config.token = value;
        if rewrite {
            let _ = config.save_to(path, store);
        }
        config
    }
    pub fn save(&mut self) -> Result<(), String> {
        self.save_to(&Self::path(), &*crate::secrets::default_store())
    }
    pub fn save_to(
        &mut self,
        path: &Path,
        store: &dyn crate::secrets::SecretStore,
    ) -> Result<(), String> {
        let stored = self.secret_state.persist(
            store,
            crate::secrets::CORE_MCP_SERVER_NS,
            crate::secrets::CORE_MCP_SERVER_KEY,
            &self.token,
        );
        let mut on_disk = self.clone();
        let mut result = Ok(());
        match stored {
            Ok(_) => on_disk.token = String::new(),
            Err(err) => {
                result = Err(format!(
                    "MCP token 写入密钥存储失败（已保留在 mcp-server.json）：{err}"
                ))
            }
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(&on_disk).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
        result
    }
    pub fn ensure_token(&mut self) {
        if self.token.len() < 24 {
            self.token = generate_token();
        }
    }
}

pub fn generate_token() -> String {
    // 32 hex chars from time+pid+address entropy; adequate for a
    // localhost bearer token, regenerated on demand in settings.
    let mut seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
        ^ (std::process::id() as u64) << 32;
    let mut out = String::new();
    for _ in 0..4 {
        // xorshift64*
        seed ^= seed >> 12;
        seed ^= seed << 25;
        seed ^= seed >> 27;
        out.push_str(&format!(
            "{:08x}",
            (seed.wrapping_mul(0x2545F4914F6CDD1D) >> 32) as u32
        ));
    }
    out
}

/// Client config snippet for Claude Desktop / Cursor (mcpServers JSON).
pub fn client_config_snippet(exe: &str, vault_root: &Path) -> String {
    json!({
        "mcpServers": {
            "obnote": {
                "command": exe,
                "args": ["mcp", "--vault", vault_root.to_string_lossy()]
            }
        }
    })
    .to_string()
}

pub fn client_config_snippet_pretty(exe: &str, vault_root: &Path) -> String {
    serde_json::to_string_pretty(
        &serde_json::from_str::<Value>(&client_config_snippet(exe, vault_root))
            .unwrap_or(Value::Null),
    )
    .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Tool definitions (typed intents with JSON Schemas)
// ---------------------------------------------------------------------------

pub fn tool_definitions() -> Vec<Value> {
    let obj = |props: Value, required: &[&str]| {
        json!({"type": "object", "properties": props, "required": required,
               "additionalProperties": false})
    };
    vec![
        json!({"name": "vault.search",
            "description": "按关键词检索 Vault 笔记，返回路径/标题/片段（只读）",
            "inputSchema": obj(json!({
                "query": {"type": "string", "maxLength": 500},
                "limit": {"type": "integer", "minimum": 1, "maximum": 50}
            }), &["query"])}),
        json!({"name": "note.read",
            "description": "读取一篇笔记的完整内容（只读）",
            "inputSchema": obj(json!({
                "path": {"type": "string", "maxLength": 500}
            }), &["path"])}),
        json!({"name": "note.list",
            "description": "列出笔记（可按文件夹过滤，只读）",
            "inputSchema": obj(json!({
                "folder": {"type": "string", "maxLength": 500},
                "limit": {"type": "integer", "minimum": 1, "maximum": 500}
            }), &[])}),
        json!({"name": "data.query",
            "description": "按属性/标签/文件夹查询结构化数据（Bases 表达式，只读）；带 source={kind:\"sqlite\",path,table?} 时查询多维表（fields/where/sort/order/limit/offset）",
            "inputSchema": obj(json!({
                "filter": {"type": "string", "maxLength": 1000},
                "folder": {"type": "string", "maxLength": 500},
                "tag": {"type": "string", "maxLength": 200},
                "source": {"type": "object", "properties": {
                    "kind": {"type": "string", "enum": ["sqlite"]},
                    "path": {"type": "string", "maxLength": 500},
                    "table": {"type": "string", "maxLength": 200}
                }, "required": ["kind", "path"], "additionalProperties": false},
                "fields": {"type": "array", "items": {"type": "string"}, "maxItems": 64},
                "where": {"type": "object"},
                "sort": {"type": "string", "maxLength": 200},
                "order": {"type": "string", "enum": ["asc", "desc"]},
                "limit": {"type": "integer", "minimum": 1, "maximum": 200},
                "offset": {"type": "integer", "minimum": 0, "maximum": 100000}
            }), &[])}),
        json!({"name": "graph.neighbors",
            "description": "一篇笔记的出链与反链邻居（只读）",
            "inputSchema": obj(json!({
                "path": {"type": "string", "maxLength": 500}
            }), &["path"])}),
        json!({"name": "note.create",
            "description": "提议新建笔记：生成待审核 ChangeSet，用户在 ObNote 审核中心批准后才落盘",
            "inputSchema": obj(json!({
                "path": {"type": "string", "maxLength": 500},
                "content": {"type": "string", "maxLength": MAX_CONTENT_CHARS}
            }), &["path", "content"])}),
        json!({"name": "note.update",
            "description": "提议修改笔记全文：生成待审核 ChangeSet，批准后才落盘",
            "inputSchema": obj(json!({
                "path": {"type": "string", "maxLength": 500},
                "content": {"type": "string", "maxLength": MAX_CONTENT_CHARS}
            }), &["path", "content"])}),
        json!({"name": "property.set",
            "description": "提议设置/删除笔记属性（value=null 删除）：生成待审核 ChangeSet",
            "inputSchema": obj(json!({
                "path": {"type": "string", "maxLength": 500},
                "key": {"type": "string", "maxLength": 100},
                "value": {}
            }), &["path", "key", "value"])}),
        json!({"name": "doc.getBlocks",
            "description": "读取富文档（.xml）块树：路径 id/type/text/props/readonly/children（只读）",
            "inputSchema": obj(json!({
                "path": {"type": "string", "maxLength": 500}
            }), &["path"])}),
        json!({"name": "doc.insertBlock",
            "description": "提议向富文档（.xml）插入块：生成待审核块 ChangeSet（投影 diff 预览），批准后落盘。block.type∈text/heading/bullet/ordered/todo/code/quote/callout/divider",
            "inputSchema": obj(json!({
                "path": {"type": "string", "maxLength": 500},
                "block": {"type": "object"},
                "afterId": {"type": "string", "maxLength": 100},
                "beforeId": {"type": "string", "maxLength": 100},
                "parentId": {"type": "string", "maxLength": 100},
                "index": {"type": "integer", "minimum": 0, "maximum": 100000}
            }), &["path", "block"])}),
        json!({"name": "doc.updateBlock",
            "description": "提议更新富文档块文本/类型/属性（未知块只读）：生成待审核块 ChangeSet",
            "inputSchema": obj(json!({
                "path": {"type": "string", "maxLength": 500},
                "id": {"type": "string", "maxLength": 100},
                "text": {"type": "string", "maxLength": 20000},
                "type": {"type": "string", "maxLength": 32},
                "props": {"type": "object"}
            }), &["path", "id"])}),
        json!({"name": "doc.deleteBlock",
            "description": "提议删除富文档块（含子树，含未知块时拒绝）：生成待审核块 ChangeSet",
            "inputSchema": obj(json!({
                "path": {"type": "string", "maxLength": 500},
                "id": {"type": "string", "maxLength": 100}
            }), &["path", "id"])}),
        json!({"name": "doc.moveBlock",
            "description": "提议移动富文档块到 afterId/beforeId/parentId 位置：生成待审核块 ChangeSet",
            "inputSchema": obj(json!({
                "path": {"type": "string", "maxLength": 500},
                "id": {"type": "string", "maxLength": 100},
                "afterId": {"type": "string", "maxLength": 100},
                "beforeId": {"type": "string", "maxLength": 100},
                "parentId": {"type": "string", "maxLength": 100},
                "index": {"type": "integer", "minimum": 0, "maximum": 100000}
            }), &["path", "id"])}),
    ]
}

fn tool_schema(name: &str) -> Option<Value> {
    tool_definitions()
        .into_iter()
        .find(|t| t.get("name").and_then(|n| n.as_str()) == Some(name))
        .and_then(|t| t.get("inputSchema").cloned())
}

/// Minimal JSON-Schema validation for tool arguments: required keys,
/// no additional properties, primitive types, string/integer bounds.
pub fn validate_args(schema: &Value, args: &Value) -> Result<(), String> {
    let args = args
        .as_object()
        .ok_or_else(|| "arguments 必须是对象".to_string())?;
    let props = schema
        .get("properties")
        .and_then(|p| p.as_object())
        .cloned()
        .unwrap_or_default();
    if schema.get("additionalProperties").and_then(|v| v.as_bool()) == Some(false) {
        for key in args.keys() {
            if !props.contains_key(key) {
                return Err(format!("未知参数 {key}"));
            }
        }
    }
    if let Some(required) = schema.get("required").and_then(|r| r.as_array()) {
        for key in required.iter().filter_map(|k| k.as_str()) {
            if !args.contains_key(key) {
                return Err(format!("缺少必填参数 {key}"));
            }
        }
    }
    for (key, value) in args {
        let Some(spec) = props.get(key) else { continue };
        match spec.get("type").and_then(|t| t.as_str()) {
            Some("string") => {
                let s = value
                    .as_str()
                    .ok_or_else(|| format!("参数 {key} 必须是字符串"))?;
                if let Some(max) = spec.get("maxLength").and_then(|m| m.as_u64()) {
                    if s.chars().count() as u64 > max {
                        return Err(format!("参数 {key} 超过 {max} 字符上限"));
                    }
                }
            }
            Some("integer") => {
                let n = value
                    .as_i64()
                    .ok_or_else(|| format!("参数 {key} 必须是整数"))?;
                if let Some(min) = spec.get("minimum").and_then(|m| m.as_i64()) {
                    if n < min {
                        return Err(format!("参数 {key} 小于下限 {min}"));
                    }
                }
                if let Some(max) = spec.get("maximum").and_then(|m| m.as_i64()) {
                    if n > max {
                        return Err(format!("参数 {key} 超过上限 {max}"));
                    }
                }
            }
            Some("boolean") => {
                if !value.is_boolean() {
                    return Err(format!("参数 {key} 必须是布尔"));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Server core
// ---------------------------------------------------------------------------

pub struct McpServer {
    vault_root: PathBuf,
    index: VaultIndex,
    last_build: std::time::Instant,
    initialized: bool,
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id,
           "error": {"code": code, "message": message}})
}

fn rpc_result(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn tool_result(structured: Value, is_error: bool) -> Value {
    let mut text = structured.to_string();
    if text.chars().count() > MAX_RESULT_CHARS {
        text = text.chars().take(MAX_RESULT_CHARS).collect();
        text.push_str("…(truncated)");
    }
    json!({
        "content": [{"type": "text", "text": text}],
        "structuredContent": structured,
        "isError": is_error,
    })
}

impl McpServer {
    pub fn new(vault_root: &Path) -> McpServer {
        McpServer {
            vault_root: vault_root.to_path_buf(),
            index: VaultIndex::build(vault_root),
            last_build: std::time::Instant::now(),
            initialized: false,
        }
    }

    fn refresh_index(&mut self) {
        if self.last_build.elapsed() > std::time::Duration::from_secs(5) {
            self.index = VaultIndex::build(&self.vault_root);
            self.last_build = std::time::Instant::now();
        }
    }

    fn note_data_all(&self) -> Vec<NoteData> {
        self.index
            .entries
            .values()
            .map(|n| NoteData {
                rel_path: n.rel_path.clone(),
                title: n.title.clone(),
                folder: n
                    .rel_path
                    .rsplit_once('/')
                    .map(|(d, _)| d.to_string())
                    .unwrap_or_default(),
                tags: n.tags.clone(),
                props: n.props.clone(),
                links: n
                    .outlinks
                    .iter()
                    .map(|l| {
                        self.index
                            .resolve_link(&l.target, Some(&n.rel_path))
                            .unwrap_or_else(|| l.target.clone())
                    })
                    .collect(),
                mtime: n
                    .mtime
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64),
                ctime: None,
                size: n.size,
            })
            .collect()
    }

    fn read_note(&self, rel: &str) -> Result<String, String> {
        let path = crate::vaultfs::confined_path(&self.vault_root, rel)?;
        let raw = std::fs::read_to_string(&path).map_err(|_| format!("笔记不存在：{rel}"))?;
        // .xml 读到 Markdown 形投影（与插件 vault.readNote 一致）。
        Ok(crate::plugin_host::projection_of(rel, raw))
    }

    /// Handle one JSON-RPC message. Returns None for notifications.
    pub fn handle(&mut self, msg: &Value) -> Option<Value> {
        let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let id = msg.get("id").cloned();
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
        if id.is_none() {
            // Notification (initialized / cancelled / …): no response.
            return None;
        }
        let id = id.unwrap();
        if method != "initialize" && method != "ping" && !self.initialized {
            return Some(rpc_error(id, -32002, "server not initialized"));
        }
        Some(match method {
            "initialize" => {
                let client_version = params
                    .get("protocolVersion")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let version = if SUPPORTED_PROTOCOLS.contains(&client_version) {
                    client_version
                } else {
                    SUPPORTED_PROTOCOLS[0]
                };
                self.initialized = true;
                rpc_result(
                    id,
                    json!({
                        "protocolVersion": version,
                        "capabilities": {
                            "tools": {"listChanged": false},
                            "resources": {"listChanged": false},
                            "prompts": {"listChanged": false}
                        },
                        "serverInfo": {"name": "obnote", "version": env!("CARGO_PKG_VERSION")},
                        "instructions": "ObNote Vault（本地优先笔记）。读工具直达；写工具生成待审核 ChangeSet，用户在审核中心批准后落盘。"
                    }),
                )
            }
            "ping" => rpc_result(id, json!({})),
            "tools/list" => rpc_result(id, json!({"tools": tool_definitions()})),
            "tools/call" => {
                let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match self.call_tool(name, &args) {
                    Ok(structured) => rpc_result(id, tool_result(structured, false)),
                    Err(message) => rpc_result(id, tool_result(json!({"error": message}), true)),
                }
            }
            "resources/list" => {
                self.refresh_index();
                let resources: Vec<Value> = self
                    .index
                    .entries
                    .values()
                    .take(500)
                    .map(|n| {
                        json!({
                            "uri": format!("obnote://note/{}", n.rel_path),
                            "name": n.title,
                            "mimeType": "text/markdown",
                        })
                    })
                    .collect();
                rpc_result(id, json!({"resources": resources}))
            }
            "resources/read" => {
                let uri = params.get("uri").and_then(|u| u.as_str()).unwrap_or("");
                match uri.strip_prefix("obnote://note/") {
                    Some(rel) => match crate::plugin_host::checked_note_path(rel)
                        .and_then(|rel| self.read_note(&rel).map(|c| (rel, c)))
                    {
                        Ok((rel, content)) => rpc_result(
                            id,
                            json!({"contents": [{
                                "uri": format!("obnote://note/{rel}"),
                                "mimeType": "text/markdown",
                                "text": content.chars().take(MAX_RESULT_CHARS).collect::<String>(),
                            }]}),
                        ),
                        Err(e) => rpc_error(id, -32002, &e),
                    },
                    None => rpc_error(id, -32002, "未知 resource uri（应为 obnote://note/<path>）"),
                }
            }
            "prompts/list" => rpc_result(
                id,
                json!({"prompts": [
                    {"name": "summarize-note", "description": "总结一篇笔记",
                     "arguments": [{"name": "path", "required": true}]},
                    {"name": "weekly-review", "description": "基于 Vault 近期笔记做周回顾",
                     "arguments": []}
                ]}),
            ),
            "prompts/get" => {
                let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
                let text = match name {
                    "summarize-note" => {
                        let path = params
                            .pointer("/arguments/path")
                            .and_then(|p| p.as_str())
                            .unwrap_or("");
                        format!("请用 note.read 读取 {path}，然后用简洁要点总结它，并列出其中的待办。")
                    }
                    "weekly-review" => "请用 note.list 与 vault.search 找出本周更新的笔记，做一份周回顾：完成、进行中、下周计划。".to_string(),
                    _ => return Some(rpc_error(id, -32602, "未知 prompt")),
                };
                rpc_result(
                    id,
                    json!({"messages": [{
                        "role": "user",
                        "content": {"type": "text", "text": text}
                    }]}),
                )
            }
            _ => rpc_error(id, -32601, &format!("method not found: {method}")),
        })
    }

    fn call_tool(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        let schema = tool_schema(name).ok_or_else(|| format!("未知工具 {name}"))?;
        validate_args(&schema, args)?;
        let s = |key: &str| {
            args.get(key)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        };
        match name {
            "vault.search" => {
                self.refresh_index();
                let limit = args.get("limit").and_then(|l| l.as_u64()).unwrap_or(10) as usize;
                let hits = self.index.search(&s("query"), limit);
                Ok(json!({"hits": hits.iter().map(|h| json!({
                    "path": h.rel_path, "title": h.title, "snippet": h.snippet,
                })).collect::<Vec<_>>()}))
            }
            "note.read" => {
                let rel = crate::plugin_host::checked_note_path(&s("path"))?;
                let content = self.read_note(&rel)?;
                let truncated = content.chars().count() > MAX_RESULT_CHARS;
                Ok(json!({
                    "path": rel,
                    "content": content.chars().take(MAX_RESULT_CHARS).collect::<String>(),
                    "truncated": truncated,
                }))
            }
            "note.list" => {
                self.refresh_index();
                let folder = s("folder");
                let limit = args.get("limit").and_then(|l| l.as_u64()).unwrap_or(100) as usize;
                let notes: Vec<Value> = self
                    .index
                    .entries
                    .values()
                    .filter(|n| {
                        folder.is_empty()
                            || n.rel_path
                                .starts_with(&format!("{}/", folder.trim_end_matches('/')))
                    })
                    .take(limit)
                    .map(|n| {
                        json!({
                            "path": n.rel_path, "title": n.title,
                            "tags": n.tags, "wordCount": n.word_count,
                        })
                    })
                    .collect();
                Ok(json!({"notes": notes, "total": self.index.entries.len()}))
            }
            "data.query" => {
                if args.get("source").is_some() {
                    return crate::qbase_query::query_qbase(&self.vault_root, args);
                }
                self.refresh_index();
                let mut filters = Vec::new();
                if !s("filter").trim().is_empty() {
                    filters.push(Filter::Expr(s("filter")));
                }
                if !s("folder").is_empty() {
                    filters.push(Filter::Expr(format!(
                        "file.inFolder({})",
                        serde_json::to_string(&s("folder")).unwrap_or_default()
                    )));
                }
                if !s("tag").is_empty() {
                    filters.push(Filter::Expr(format!(
                        "file.hasTag({})",
                        serde_json::to_string(s("tag").trim_start_matches('#')).unwrap_or_default()
                    )));
                }
                let def = BaseDef {
                    filters: if filters.is_empty() {
                        None
                    } else {
                        Some(Filter::And(filters))
                    },
                    formulas: Vec::new(),
                    display_names: Default::default(),
                    relations: Default::default(),
                    views: Vec::new(),
                    ..Default::default()
                };
                let limit = args.get("limit").and_then(|l| l.as_u64()).unwrap_or(50) as usize;
                let notes: Vec<Value> = self
                    .note_data_all()
                    .iter()
                    .filter(|n| base::matches(&def, n))
                    .take(limit)
                    .map(|n| {
                        json!({
                            "path": n.rel_path, "title": n.title, "tags": n.tags,
                            "properties": props_json(&n.props),
                        })
                    })
                    .collect();
                Ok(json!({"notes": notes}))
            }
            "graph.neighbors" => {
                self.refresh_index();
                let rel = crate::plugin_host::checked_note_path(&s("path"))?;
                if !self.index.entries.contains_key(&rel) {
                    return Err(format!("笔记不存在：{rel}"));
                }
                let map = |pairs: Vec<(String, String)>| {
                    pairs
                        .into_iter()
                        .map(|(path, title)| json!({"path": path, "title": title}))
                        .collect::<Vec<_>>()
                };
                Ok(json!({
                    "path": rel,
                    "outgoing": map(self.index.outgoing(&rel)),
                    "backlinks": map(self.index.backlinks(&rel)),
                }))
            }
            "note.create" | "note.update" => {
                let rel = crate::plugin_host::checked_note_path(&s("path"))?;
                if rel.ends_with(".xml") {
                    return Err("富文档不支持文本写工具，请在富文档编辑器中修改".into());
                }
                let content = s("content");
                let before = self.read_note(&rel).unwrap_or_default();
                if name == "note.create" && !before.is_empty() {
                    return Err(format!("{rel} 已存在，请用 note.update"));
                }
                if name == "note.update"
                    && before.is_empty()
                    && !self.index.entries.contains_key(&rel)
                {
                    // Updating a missing note is a create in disguise;
                    // still fine as a proposal (before = "").
                }
                let title = format!(
                    "MCP {} {}",
                    if name == "note.create" {
                        "新建"
                    } else {
                        "修改"
                    },
                    rel
                );
                let item = changeset_store::submit(
                    &self.vault_root,
                    "mcp",
                    &title,
                    ChangeSet::single(&rel, &title, &before, &content),
                )?;
                Ok(pending_receipt(&item.id, &rel))
            }
            "property.set" => {
                let rel = crate::plugin_host::checked_note_path(&s("path"))?;
                if rel.ends_with(".xml") {
                    return Err("富文档属性请在应用内 Properties 面板或 .base 中修改".into());
                }
                let key = s("key").trim().to_string();
                if key.is_empty() {
                    return Err("key 不能为空".into());
                }
                let value = args.get("value").cloned().unwrap_or(Value::Null);
                let before = self.read_note(&rel)?;
                let after = if value.is_null() {
                    crate::properties::remove_property(&before, &key)?
                } else {
                    let yaml = json_to_yaml(&key, &value)?;
                    crate::properties::set_property(&before, &key, &yaml)?
                };
                let title = format!("MCP 设置属性 {key}（{rel}）");
                let item = changeset_store::submit(
                    &self.vault_root,
                    "mcp",
                    &title,
                    ChangeSet::single(&rel, &title, &before, &after),
                )?;
                Ok(pending_receipt(&item.id, &rel))
            }
            "doc.getBlocks" | "doc.insertBlock" | "doc.updateBlock" | "doc.deleteBlock"
            | "doc.moveBlock" => {
                let rel = crate::plugin_host::checked_note_path(&s("path"))?;
                if !rel.ends_with(".xml") {
                    return Err(format!(
                        "not_block_document：{rel} 不是富文档（.xml），块工具只适用于 .xml"
                    ));
                }
                let xml = crate::vaultfs::confined_path(&self.vault_root, &rel).and_then(|p| {
                    std::fs::read_to_string(&p).map_err(|e| format!("读取失败：{e}"))
                })?;
                if name == "doc.getBlocks" {
                    let mut tree = crate::qdoc_blocks::blocks_json(&xml)
                        .map_err(|e| format!("{}：{}", e.code, e.message))?;
                    tree["path"] = json!(rel);
                    return Ok(tree);
                }
                let mut op = args.clone();
                if let Some(obj) = op.as_object_mut() {
                    obj.remove("path");
                }
                op["kind"] = json!(match name {
                    "doc.insertBlock" => "insert",
                    "doc.updateBlock" => "update",
                    "doc.deleteBlock" => "delete",
                    _ => "move",
                });
                let (after_xml, summary, _result) = crate::qdoc_blocks::apply_op(&xml, &op)
                    .map_err(|e| format!("{}：{}", e.code, e.message))?;
                let before = crate::qdoc_index::extract(&xml)
                    .map(|ex| ex.projection)
                    .unwrap_or_default();
                let after = crate::qdoc_index::extract(&after_xml)
                    .map(|ex| ex.projection)
                    .unwrap_or_default();
                let title = format!("MCP 块操作 {rel}：{summary}");
                let item = changeset_store::submit(
                    &self.vault_root,
                    "mcp",
                    &title,
                    crate::ai::block_changeset(&rel, &summary, &before, &after, op, &summary),
                )?;
                Ok(pending_receipt(&item.id, &rel))
            }
            _ => Err(format!("未知工具 {name}")),
        }
    }
}

fn pending_receipt(id: &str, rel: &str) -> Value {
    json!({
        "status": "pending_review",
        "changesetId": id,
        "path": rel,
        "message": "已生成待审核 ChangeSet，用户在 ObNote 审核中心批准后落盘；在此之前文件未被修改。",
    })
}

fn props_json(props: &std::collections::BTreeMap<String, PropValue>) -> Value {
    let mut map = serde_json::Map::new();
    for (k, v) in props {
        map.insert(
            k.clone(),
            match v {
                PropValue::Null => Value::Null,
                PropValue::Text(s) | PropValue::Date(s) | PropValue::DateTime(s) => json!(s),
                PropValue::Link(s) => json!(format!("[[{s}]]")),
                PropValue::Number(n) => json!(n),
                PropValue::Bool(b) => json!(b),
                PropValue::List(items) => json!(items),
            },
        );
    }
    Value::Object(map)
}

fn json_to_yaml(key: &str, value: &Value) -> Result<String, String> {
    use crate::properties::{format_value, infer_type, PropType};
    match value {
        Value::Bool(b) => format_value(PropType::Checkbox, &b.to_string()),
        Value::Number(n) => format_value(PropType::Number, &n.to_string()),
        Value::String(s) => {
            let ty = infer_type(key, s);
            format_value(
                if ty == PropType::List {
                    PropType::Text
                } else {
                    ty
                },
                s,
            )
        }
        Value::Array(items) => {
            let parts: Vec<String> = items
                .iter()
                .map(|i| match i {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .collect();
            format_value(PropType::List, &parts.join(", "))
        }
        _ => Err("value 只支持字符串/数字/布尔/数组/null".into()),
    }
}

// ---------------------------------------------------------------------------
// stdio transport: `obnote mcp --vault <path>`
// ---------------------------------------------------------------------------

/// Run the stdio server until stdin closes. Returns a process exit code.
/// Refuses (with a JSON-RPC error on initialize) when the user has not
/// enabled MCP in settings — default off.
pub fn run_stdio(vault_root: &Path) -> i32 {
    let config = McpServerConfig::load();
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    let mut server = McpServer::new(vault_root);
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                let resp = rpc_error(Value::Null, -32700, &format!("parse error: {e}"));
                let _ = writeln!(stdout, "{resp}");
                let _ = stdout.flush();
                continue;
            }
        };
        if !config.enabled {
            if let Some(id) = msg.get("id").cloned() {
                let resp = rpc_error(
                    id,
                    -32000,
                    "ObNote MCP 未启用：请先在 ObNote 设置 → MCP 中开启（默认关闭）",
                );
                let _ = writeln!(stdout, "{resp}");
                let _ = stdout.flush();
            }
            continue;
        }
        if let Some(resp) = server.handle(&msg) {
            let _ = writeln!(stdout, "{resp}");
            let _ = stdout.flush();
        }
    }
    0
}

// ---------------------------------------------------------------------------
// HTTP transport (in-app, 127.0.0.1 + bearer token)
// ---------------------------------------------------------------------------

pub struct HttpServerHandle {
    stop: Arc<AtomicBool>,
    pub port: u16,
}

impl HttpServerHandle {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        // Wake the accept loop.
        let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
    }
}

/// Start the HTTP listener on a background thread. Each POST /mcp with
/// `Authorization: Bearer <token>` carries one JSON-RPC message and
/// gets the JSON-RPC response (202 for notifications).
pub fn start_http(
    vault_root: PathBuf,
    port: u16,
    token: String,
) -> Result<HttpServerHandle, String> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", port))
        .map_err(|e| format!("MCP HTTP 监听 127.0.0.1:{port} 失败：{e}"))?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();
    std::thread::Builder::new()
        .name("obnote-mcp-http".into())
        .spawn(move || {
            let mut server = McpServer::new(&vault_root);
            for stream in listener.incoming() {
                if stop_thread.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(mut stream) = stream else { continue };
                handle_http(&mut stream, &mut server, &token);
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(HttpServerHandle { stop, port })
}

fn handle_http(stream: &mut std::net::TcpStream, server: &mut McpServer, token: &str) {
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    // Read headers, then Content-Length body (cap 1MB).
    let header_end;
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => return,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
                    header_end = pos + 4;
                    break;
                }
                if buf.len() > 64 * 1024 {
                    return;
                }
            }
            Err(_) => return,
        }
    }
    let headers = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = headers.lines();
    let request_line = lines.next().unwrap_or("");
    let mut content_length = 0usize;
    let mut authorized = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            match k.trim().to_ascii_lowercase().as_str() {
                "content-length" => content_length = v.trim().parse().unwrap_or(0),
                "authorization" => {
                    authorized = v.trim() == format!("Bearer {token}");
                }
                _ => {}
            }
        }
    }
    let respond = |stream: &mut std::net::TcpStream, code: u16, body: &str| {
        let status = match code {
            200 => "200 OK",
            202 => "202 Accepted",
            401 => "401 Unauthorized",
            404 => "404 Not Found",
            _ => "400 Bad Request",
        };
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.flush();
    };
    if !request_line.starts_with("POST /mcp") {
        respond(stream, 404, "{\"error\":\"POST /mcp only\"}");
        return;
    }
    if !authorized {
        respond(stream, 401, "{\"error\":\"missing or bad bearer token\"}");
        return;
    }
    if content_length > 1024 * 1024 {
        respond(stream, 400, "{\"error\":\"body too large\"}");
        return;
    }
    while buf.len() < header_end + content_length {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => return,
        }
    }
    let body = &buf[header_end..(header_end + content_length).min(buf.len())];
    let msg: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(e) => {
            respond(
                stream,
                400,
                &rpc_error(Value::Null, -32700, &e.to_string()).to_string(),
            );
            return;
        }
    };
    match server.handle(&msg) {
        Some(resp) => respond(stream, 200, &resp.to_string()),
        None => respond(stream, 202, ""),
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_token_migrates_to_secret_store() {
        use crate::secrets::{MemoryStore, SecretStore};
        let dir = temp_vault("token");
        let path = dir.join("mcp-server.json");
        std::fs::write(
            &path,
            r#"{"enabled":true,"http_enabled":true,"http_port":27182,"token":"legacy-token-value-123456"}"#,
        )
        .unwrap();
        let store = MemoryStore::default();
        let mut config = McpServerConfig::load_from_with_store(&path, &store);
        assert_eq!(config.token, "legacy-token-value-123456");
        assert!(config.enabled && config.http_enabled);
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("legacy-token-value"), "{raw}");
        assert_eq!(
            store
                .get(
                    crate::secrets::CORE_MCP_SERVER_NS,
                    crate::secrets::CORE_MCP_SERVER_KEY
                )
                .unwrap()
                .as_deref(),
            Some("legacy-token-value-123456")
        );
        config.token = generate_token();
        config.save_to(&path, &store).unwrap();
        assert!(!std::fs::read_to_string(&path)
            .unwrap()
            .contains(&config.token));
        let reloaded = McpServerConfig::load_from_with_store(&path, &store);
        assert_eq!(reloaded.token, config.token);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temp_vault(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("obnote-mcp-test-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("项目")).unwrap();
        std::fs::write(
            dir.join("项目/计划.md"),
            "---\nstatus: 进行中\npriority: 1\ntags: [项目]\n---\n# 计划\n\n插件沙箱与权限审批。见 [[欢迎]]。\n",
        )
        .unwrap();
        std::fs::write(dir.join("欢迎.md"), "# 欢迎\n\n链接到 [[计划]]。\n").unwrap();
        dir
    }

    fn rpc(server: &mut McpServer, method: &str, params: Value) -> Value {
        server
            .handle(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
            .unwrap()
    }

    #[test]
    fn jsonrpc_round_trip_and_tools() {
        let dir = temp_vault("roundtrip");
        let mut server = McpServer::new(&dir);
        // Before initialize: refused.
        let resp = rpc(&mut server, "tools/list", json!({}));
        assert_eq!(resp["error"]["code"], -32002);
        // Version negotiation echoes a supported client version.
        let resp = rpc(
            &mut server,
            "initialize",
            json!({"protocolVersion": "2025-03-26", "capabilities": {},
                   "clientInfo": {"name": "test", "version": "1"}}),
        );
        assert_eq!(resp["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(resp["result"]["serverInfo"]["name"], "obnote");
        // Notification gets no response.
        assert!(server
            .handle(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .is_none());

        let resp = rpc(&mut server, "tools/list", json!({}));
        let names: Vec<&str> = resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names.len(), 13);
        assert!(names.contains(&"note.create"));
        assert!(names.contains(&"doc.getBlocks"));

        let resp = rpc(
            &mut server,
            "tools/call",
            json!({"name": "vault.search", "arguments": {"query": "沙箱"}}),
        );
        let hits = &resp["result"]["structuredContent"]["hits"];
        assert_eq!(hits[0]["path"], "项目/计划.md");

        let resp = rpc(
            &mut server,
            "tools/call",
            json!({"name": "data.query",
                   "arguments": {"filter": "status == \"进行中\""}}),
        );
        let notes = &resp["result"]["structuredContent"]["notes"];
        assert_eq!(notes.as_array().unwrap().len(), 1);
        assert_eq!(notes[0]["properties"]["priority"], 1.0);

        let resp = rpc(
            &mut server,
            "tools/call",
            json!({"name": "graph.neighbors", "arguments": {"path": "欢迎.md"}}),
        );
        assert_eq!(
            resp["result"]["structuredContent"]["outgoing"][0]["path"],
            "项目/计划.md"
        );

        let resp = rpc(&mut server, "resources/list", json!({}));
        assert_eq!(resp["result"]["resources"].as_array().unwrap().len(), 2);
        let resp = rpc(
            &mut server,
            "resources/read",
            json!({"uri": "obnote://note/欢迎.md"}),
        );
        assert!(resp["result"]["contents"][0]["text"]
            .as_str()
            .unwrap()
            .contains("# 欢迎"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_tools_only_queue_changesets() {
        let dir = temp_vault("writes");
        let mut server = McpServer::new(&dir);
        rpc(
            &mut server,
            "initialize",
            json!({"protocolVersion": "2025-06-18"}),
        );

        let resp = rpc(
            &mut server,
            "tools/call",
            json!({"name": "note.create",
                   "arguments": {"path": "新笔记.md", "content": "# 新\n"}}),
        );
        let receipt = &resp["result"]["structuredContent"];
        assert_eq!(receipt["status"], "pending_review");
        assert!(
            !dir.join("新笔记.md").exists(),
            "must not write before approval"
        );
        assert_eq!(changeset_store::pending_count(&dir), 1);

        let resp = rpc(
            &mut server,
            "tools/call",
            json!({"name": "property.set",
                   "arguments": {"path": "项目/计划.md", "key": "status", "value": "已完成"}}),
        );
        assert_eq!(
            resp["result"]["structuredContent"]["status"],
            "pending_review"
        );
        assert!(std::fs::read_to_string(dir.join("项目/计划.md"))
            .unwrap()
            .contains("status: 进行中"));
        assert_eq!(changeset_store::pending_count(&dir), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn path_escape_and_schema_validation() {
        let dir = temp_vault("escape");
        let mut server = McpServer::new(&dir);
        rpc(
            &mut server,
            "initialize",
            json!({"protocolVersion": "2025-06-18"}),
        );
        for path in [
            "../evil.md",
            "/etc/passwd.md",
            ".obnote/settings.md",
            "x.txt",
        ] {
            let resp = rpc(
                &mut server,
                "tools/call",
                json!({"name": "note.read", "arguments": {"path": path}}),
            );
            assert_eq!(
                resp["result"]["isError"], true,
                "path {path} must be refused"
            );
        }
        // Schema: missing required, unknown param, wrong type, oversize.
        for args in [
            json!({}),
            json!({"query": "x", "bogus": 1}),
            json!({"query": 42}),
            json!({"query": "x", "limit": 999}),
        ] {
            let resp = rpc(
                &mut server,
                "tools/call",
                json!({"name": "vault.search", "arguments": args}),
            );
            assert_eq!(resp["result"]["isError"], true, "args {args}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_defaults_off_and_snippet() {
        let cfg = McpServerConfig::default();
        assert!(!cfg.enabled && !cfg.http_enabled);
        let snippet = client_config_snippet("/usr/bin/obnote", Path::new("/tmp/vault"));
        let parsed: Value = serde_json::from_str(&snippet).unwrap();
        assert_eq!(parsed["mcpServers"]["obnote"]["args"][0], "mcp");
        assert_eq!(parsed["mcpServers"]["obnote"]["args"][2], "/tmp/vault");
    }

    #[test]
    fn doc_block_tools_read_and_queue_changeset() {
        let dir = temp_vault("docblocks");
        let xml = "<title>演示</title>\n<p>第一段</p>\n";
        std::fs::write(dir.join("演示.xml"), xml).unwrap();
        let mut server = McpServer::new(&dir);
        rpc(
            &mut server,
            "initialize",
            json!({"protocolVersion": "2025-06-18"}),
        );
        // Read block tree.
        let resp = rpc(
            &mut server,
            "tools/call",
            json!({"name": "doc.getBlocks", "arguments": {"path": "演示.xml"}}),
        );
        let tree = &resp["result"]["structuredContent"];
        assert_eq!(tree["blocks"][0]["type"], "text", "{resp}");
        // .md path: explicit not_block_document error.
        let resp = rpc(
            &mut server,
            "tools/call",
            json!({"name": "doc.getBlocks", "arguments": {"path": "欢迎.md"}}),
        );
        assert!(
            resp["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .contains("not_block_document"),
            "{resp}"
        );
        // Write queues a block ChangeSet; file untouched until approve.
        let resp = rpc(
            &mut server,
            "tools/call",
            json!({"name": "doc.insertBlock",
                   "arguments": {"path": "演示.xml",
                                 "block": {"type": "todo", "text": "MCP 待办"}}}),
        );
        assert_eq!(
            resp["result"]["structuredContent"]["status"], "pending_review",
            "{resp}"
        );
        assert_eq!(std::fs::read_to_string(dir.join("演示.xml")).unwrap(), xml);
        let items = changeset_store::list(&dir);
        assert_eq!(items.len(), 1);
        assert!(items[0].changeset.files[0].block_op.is_some());
        assert!(items[0].changeset.files[0]
            .block_summary
            .as_deref()
            .unwrap_or("")
            .contains("插入待办块"));
        // Approve lands the block op.
        let (_item, written) = changeset_store::approve(&dir, &items[0].id).unwrap();
        assert_eq!(written, vec!["演示.xml".to_string()]);
        assert!(std::fs::read_to_string(dir.join("演示.xml"))
            .unwrap()
            .contains("MCP 待办"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

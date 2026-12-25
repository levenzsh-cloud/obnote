//! MCP Client (P4): connect external MCP servers and offer their tools
//! to the Agent as `ext.<server>.<tool>`.
//!
//! Safety model: servers are explicit user configuration stored
//! *outside* the vault (a vault cannot make the app spawn commands).
//! Stdio servers spawn exactly the configured command+args (no shell),
//! with request timeouts, output caps and crash isolation — a dead or
//! misbehaving server yields tool errors, never an app crash. Unless
//! the user marks a server trusted, every Agent call to its tools
//! requires per-call confirmation in the AI sidebar.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::plugin_host::user_config_dir;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_LINE_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum McpTransport {
    Stdio,
    Http,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct McpClientConfig {
    /// Registry name; tools register as ext.<name>.<tool>.
    pub name: String,
    pub transport: McpTransport,
    /// Stdio: executable (explicit, no shell). Args separate.
    pub command: String,
    pub args: Vec<String>,
    /// HTTP: endpoint URL.
    pub url: String,
    /// HTTP bearer token (optional). Held in the system keychain
    /// under the server name (secrets.rs); serialized empty once
    /// migrated.
    pub token: String,
    #[serde(skip)]
    pub secret_state: crate::secrets::SecretState,
    /// Trusted servers' tools run without per-call confirmation.
    pub trusted: bool,
    pub enabled: bool,
}

impl Default for McpClientConfig {
    fn default() -> Self {
        McpClientConfig {
            name: String::new(),
            transport: McpTransport::Stdio,
            command: String::new(),
            args: Vec::new(),
            url: String::new(),
            token: String::new(),
            secret_state: Default::default(),
            trusted: false,
            enabled: true,
        }
    }
}

impl McpClientConfig {
    pub fn validate(&self) -> Result<(), String> {
        if self.name.is_empty()
            || !self
                .name
                .chars()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || "-_".contains(ch))
        {
            return Err("server 名称只允许小写字母/数字/-_".into());
        }
        match self.transport {
            McpTransport::Stdio if self.command.trim().is_empty() => {
                Err("stdio server 需要 command".into())
            }
            McpTransport::Http
                if !(self.url.starts_with("http://") || self.url.starts_with("https://")) =>
            {
                Err("HTTP server 需要 http(s) URL".into())
            }
            _ => Ok(()),
        }
    }
    /// One-line summary for settings (never shows the token).
    pub fn summary(&self) -> String {
        match self.transport {
            McpTransport::Stdio => {
                format!("stdio · {} {}", self.command, self.args.join(" "))
            }
            McpTransport::Http => format!("http · {}", self.url),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct McpClientsFile {
    #[serde(default)]
    pub servers: Vec<McpClientConfig>,
    /// Server names present at load/last save, so removing a
    /// server also removes its keychain token.
    #[serde(skip)]
    known_names: Vec<String>,
}

impl McpClientsFile {
    pub fn path() -> PathBuf {
        user_config_dir().join("mcp-clients.json")
    }
    pub fn load() -> McpClientsFile {
        Self::load_from(&Self::path())
    }
    pub fn load_from(path: &Path) -> McpClientsFile {
        Self::load_from_with_store(path, &*crate::secrets::default_store())
    }
    pub fn load_from_with_store(
        path: &Path,
        store: &dyn crate::secrets::SecretStore,
    ) -> McpClientsFile {
        let mut file: McpClientsFile = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let mut rewrite = false;
        for server in &mut file.servers {
            let plaintext = std::mem::take(&mut server.token);
            let (value, migrated) = server.secret_state.resolve_load(
                store,
                crate::secrets::CORE_MCP_CLIENT_NS,
                &server.name.clone(),
                &plaintext,
            );
            server.token = value;
            rewrite |= migrated;
        }
        file.known_names = file.servers.iter().map(|s| s.name.clone()).collect();
        if rewrite {
            let _ = file.save_to(path, store);
        }
        file
    }
    pub fn save(&mut self) -> Result<(), String> {
        self.save_to(&Self::path(), &*crate::secrets::default_store())
    }
    pub fn save_to(
        &mut self,
        path: &Path,
        store: &dyn crate::secrets::SecretStore,
    ) -> Result<(), String> {
        let mut on_disk = self.clone();
        let mut result = Ok(());
        for (server, disk) in self.servers.iter_mut().zip(on_disk.servers.iter_mut()) {
            let stored = server.secret_state.persist(
                store,
                crate::secrets::CORE_MCP_CLIENT_NS,
                &server.name.clone(),
                &server.token,
            );
            match stored {
                Ok(_) => disk.token = String::new(),
                Err(err) => {
                    result = Err(format!(
                        "MCP 客户端 {} 的 token 写入密钥存储失败（已保留在 mcp-clients.json）：{err}",
                        server.name
                    ));
                }
            }
        }
        // Removed servers lose their keychain token too.
        for name in &self.known_names {
            if !self.servers.iter().any(|s| &s.name == name) {
                let _ = store.delete(crate::secrets::CORE_MCP_CLIENT_NS, name);
            }
        }
        self.known_names = self.servers.iter().map(|s| s.name.clone()).collect();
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
}

/// A tool discovered from an external server.
#[derive(Debug, Clone)]
pub struct ExtTool {
    pub server: String,
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

impl ExtTool {
    /// Registry identity: ext.<server>.<tool>.
    pub fn registry_name(&self) -> String {
        format!("ext.{}.{}", self.server, self.name)
    }
    /// Wire name for function calling (OpenAI-compatible APIs only
    /// allow [a-zA-Z0-9_-], so dots become double underscores).
    pub fn wire_name(&self) -> String {
        format!("ext__{}__{}", sanitize(&self.server), sanitize(&self.name))
    }
    pub fn to_function_def(&self) -> Value {
        json!({"type": "function", "function": {
            "name": self.wire_name(),
            "description": format!("[外部 MCP {}] {}", self.server, self.description),
            "parameters": self.input_schema,
        }})
    }
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

enum Transport {
    Stdio {
        child: Child,
        stdin: std::process::ChildStdin,
        lines: Receiver<String>,
    },
    Http {
        url: String,
        token: String,
    },
}

/// One connected external MCP server.
pub struct McpClient {
    pub config: McpClientConfig,
    pub tools: Vec<ExtTool>,
    transport: Transport,
    next_id: u64,
}

impl McpClient {
    /// Spawn/connect + initialize + tools/list discovery.
    pub fn connect(config: McpClientConfig) -> Result<McpClient, String> {
        config.validate()?;
        let transport = match config.transport {
            McpTransport::Stdio => {
                let mut child = Command::new(&config.command)
                    .args(&config.args)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                    .map_err(|e| format!("启动 MCP server {} 失败：{e}", config.command))?;
                let stdin = child.stdin.take().ok_or("子进程 stdin 不可用")?;
                let stdout = child.stdout.take().ok_or("子进程 stdout 不可用")?;
                let (tx, rx) = channel::<String>();
                std::thread::Builder::new()
                    .name(format!("obnote-mcp-client-{}", config.name))
                    .spawn(move || {
                        let mut reader = BufReader::new(stdout);
                        loop {
                            let mut line = String::new();
                            match reader.read_line(&mut line) {
                                Ok(0) | Err(_) => break,
                                Ok(_) => {
                                    if line.len() > MAX_LINE_BYTES {
                                        break;
                                    }
                                    if tx.send(line).is_err() {
                                        break;
                                    }
                                }
                            }
                        }
                    })
                    .map_err(|e| e.to_string())?;
                Transport::Stdio {
                    child,
                    stdin,
                    lines: rx,
                }
            }
            McpTransport::Http => Transport::Http {
                url: config.url.clone(),
                token: config.token.clone(),
            },
        };
        let mut client = McpClient {
            config,
            tools: Vec::new(),
            transport,
            next_id: 1,
        };
        client.request(
            "initialize",
            json!({
                "protocolVersion": crate::mcp_server::SUPPORTED_PROTOCOLS[0],
                "capabilities": {},
                "clientInfo": {"name": "obnote", "version": env!("CARGO_PKG_VERSION")},
            }),
        )?;
        client.notify("notifications/initialized", json!({}))?;
        let listed = client.request("tools/list", json!({}))?;
        client.tools = listed
            .get("tools")
            .and_then(|t| t.as_array())
            .map(|tools| {
                tools
                    .iter()
                    .filter_map(|t| {
                        Some(ExtTool {
                            server: client.config.name.clone(),
                            name: t.get("name")?.as_str()?.to_string(),
                            description: t
                                .get("description")
                                .and_then(|d| d.as_str())
                                .unwrap_or("")
                                .to_string(),
                            input_schema: t
                                .get("inputSchema")
                                .cloned()
                                .unwrap_or_else(|| json!({"type": "object", "properties": {}})),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(client)
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        let msg = json!({"jsonrpc": "2.0", "method": method, "params": params});
        match &mut self.transport {
            Transport::Stdio { stdin, .. } => {
                writeln!(stdin, "{msg}").map_err(|e| format!("写入 MCP server 失败：{e}"))?;
                stdin.flush().map_err(|e| e.to_string())
            }
            Transport::Http { url, token } => http_post(url, token, &msg).map(|_| ()),
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let resp = match &mut self.transport {
            Transport::Stdio { stdin, lines, .. } => {
                writeln!(stdin, "{msg}").map_err(|e| format!("写入 MCP server 失败：{e}"))?;
                stdin.flush().map_err(|e| e.to_string())?;
                // Skip notifications / other ids until our response.
                let deadline = std::time::Instant::now() + REQUEST_TIMEOUT;
                loop {
                    let remaining = deadline
                        .checked_duration_since(std::time::Instant::now())
                        .ok_or_else(|| format!("MCP 请求 {method} 超时"))?;
                    let line = lines
                        .recv_timeout(remaining)
                        .map_err(|_| format!("MCP server 无响应或已退出（{method}）"))?;
                    let value: Value = match serde_json::from_str(line.trim()) {
                        Ok(v) => v,
                        Err(_) => continue,
                    };
                    if value.get("id").and_then(|i| i.as_u64()) == Some(id) {
                        break value;
                    }
                }
            }
            Transport::Http { url, token } => http_post(url, token, &msg)?,
        };
        if let Some(err) = resp.get("error") {
            return Err(format!(
                "MCP server 错误：{}",
                err.get("message")
                    .and_then(|m| m.as_str())
                    .unwrap_or("unknown")
            ));
        }
        Ok(resp.get("result").cloned().unwrap_or(Value::Null))
    }

    /// Call one tool; returns the text content (structured content
    /// stringified when present). Errors are strings, never panics.
    pub fn call_tool(&mut self, name: &str, arguments: Value) -> Result<String, String> {
        let result = self.request("tools/call", json!({"name": name, "arguments": arguments}))?;
        if result.get("isError").and_then(|v| v.as_bool()) == Some(true) {
            let text = extract_text(&result);
            return Err(if text.is_empty() {
                "外部工具返回错误".into()
            } else {
                text
            });
        }
        let text = extract_text(&result);
        if !text.is_empty() {
            return Ok(text.chars().take(20_000).collect());
        }
        Ok(result
            .get("structuredContent")
            .map(|v| v.to_string())
            .unwrap_or_else(|| result.to_string()))
    }

    pub fn disconnect(&mut self) {
        if let Transport::Stdio { child, .. } = &mut self.transport {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for McpClient {
    fn drop(&mut self) {
        self.disconnect();
    }
}

fn extract_text(result: &Value) -> String {
    result
        .get("content")
        .and_then(|c| c.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|i| i.get("text").and_then(|t| t.as_str()))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

fn http_post(url: &str, token: &str, msg: &Value) -> Result<Value, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(REQUEST_TIMEOUT))
        .build()
        .into();
    let mut request = agent.post(url).header("Content-Type", "application/json");
    if !token.is_empty() {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let mut response = request
        .send(msg.to_string())
        .map_err(|e| format!("MCP HTTP 请求失败：{e}"))?;
    let text = response
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("读取 MCP HTTP 响应失败：{e}"))?;
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    if text.len() > MAX_LINE_BYTES {
        return Err("MCP HTTP 响应超过 1MB 上限".into());
    }
    serde_json::from_str(&text).map_err(|e| format!("MCP HTTP 响应不是 JSON：{e}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn client_tokens_migrate_and_removal_clears_secret() {
        use crate::secrets::{MemoryStore, SecretStore};
        let dir =
            std::env::temp_dir().join(format!("obnote-mcp-client-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mcp-clients.json");
        std::fs::write(
            &path,
            r#"{"servers":[{"name":"weather","transport":"http","command":"","args":[],"url":"http://127.0.0.1:8080/mcp","token":"client-secret-1","trusted":false,"enabled":true}]}"#,
        )
        .unwrap();
        let store = MemoryStore::default();
        let mut file = McpClientsFile::load_from_with_store(&path, &store);
        assert_eq!(file.servers[0].token, "client-secret-1");
        assert!(!std::fs::read_to_string(&path)
            .unwrap()
            .contains("client-secret-1"));
        assert_eq!(
            store
                .get(crate::secrets::CORE_MCP_CLIENT_NS, "weather")
                .unwrap()
                .as_deref(),
            Some("client-secret-1")
        );
        // Removing the server and saving clears its keychain token.
        file.servers.clear();
        file.save_to(&path, &store).unwrap();
        assert_eq!(
            store
                .get(crate::secrets::CORE_MCP_CLIENT_NS, "weather")
                .unwrap(),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    #[test]
    fn config_validation_and_names() {
        let mut cfg = McpClientConfig {
            name: "weather".into(),
            command: "npx".into(),
            args: vec!["-y".into(), "weather-mcp".into()],
            ..Default::default()
        };
        assert!(cfg.validate().is_ok());
        assert!(!cfg.summary().contains("token"));
        cfg.name = "Bad Name".into();
        assert!(cfg.validate().is_err());
        cfg.name = "ok".into();
        cfg.command = String::new();
        assert!(cfg.validate().is_err());

        let tool = ExtTool {
            server: "weather".into(),
            name: "get.forecast".into(),
            description: "预报".into(),
            input_schema: json!({"type": "object"}),
        };
        assert_eq!(tool.registry_name(), "ext.weather.get.forecast");
        assert_eq!(tool.wire_name(), "ext__weather__get_forecast");
    }

    #[test]
    fn http_client_against_own_server() {
        // Dogfood both directions: our MCP client discovers and calls
        // tools on our MCP server over HTTP + bearer token.
        let dir = std::env::temp_dir().join(format!("obnote-mcp-http-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.md"), "# A\n\n沙箱隔离说明。\n").unwrap();
        // Find a free port.
        let port = {
            let probe = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            probe.local_addr().unwrap().port()
        };
        let handle =
            crate::mcp_server::start_http(dir.clone(), port, "test-token-123".into()).unwrap();
        // Wrong token is refused.
        let bad = McpClientConfig {
            name: "self".into(),
            transport: McpTransport::Http,
            url: format!("http://127.0.0.1:{port}/mcp"),
            token: "wrong".into(),
            ..Default::default()
        };
        assert!(McpClient::connect(bad).is_err());
        let cfg = McpClientConfig {
            name: "self".into(),
            transport: McpTransport::Http,
            url: format!("http://127.0.0.1:{port}/mcp"),
            token: "test-token-123".into(),
            ..Default::default()
        };
        let mut client = McpClient::connect(cfg).unwrap();
        assert_eq!(client.tools.len(), 13);
        assert!(client
            .tools
            .iter()
            .any(|t| t.registry_name() == "ext.self.vault.search"));
        let text = client
            .call_tool("vault.search", json!({"query": "沙箱"}))
            .unwrap();
        assert!(text.contains("a.md"), "{text}");
        // Write tool via client only queues a ChangeSet.
        let text = client
            .call_tool("note.create", json!({"path": "b.md", "content": "# B\n"}))
            .unwrap();
        assert!(text.contains("pending_review"), "{text}");
        assert!(!dir.join("b.md").exists());
        client.disconnect();
        handle.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stdio_client_failure_isolation() {
        // Dogfood: connect to `obnote mcp` logic via a tiny shell-free
        // fixture — the test binary itself is not obnote, so use a
        // python-free approach: spawn `cat`-like echo is not MCP.
        // Instead verify failure isolation with a nonexistent command.
        let cfg = McpClientConfig {
            name: "nope".into(),
            command: "/nonexistent/obnote-mcp-fixture".into(),
            ..Default::default()
        };
        assert!(McpClient::connect(cfg).is_err());
    }
}

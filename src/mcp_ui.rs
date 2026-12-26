//! P4 UI surfaces: MCP settings page (server switch/token/clients),
//! ChangeSet review center (right sidebar), AI .base view generation
//! panel, and Agent external-tool confirmation. Logic lives in
//! mcp_server / mcp_client / ai_generate / changeset_store. (In-app
//! AI plugin generation was removed with the TSX-only track.)

use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver};

use gpui::prelude::*;
use gpui::{div, px, rgb, ClipboardItem, Context, Div, FontWeight, SharedString};

use crate::ai::{self, HunkState};
use crate::ai_generate;
use crate::changeset_store::{self, ReviewItem, ReviewStatus};
use crate::icons::icon;
use crate::mcp_client::{ExtTool, McpClient, McpClientConfig, McpClientsFile, McpTransport};
use crate::mcp_server::{self, HttpServerHandle, McpServerConfig};
use crate::{c, icon_button, AppView, RightView, TextField};

pub enum GenerateEvent {
    Base(Result<(String, bool), String>),
}

/// AI .base view generation panel state (plugin generation removed).
pub struct GenerateState {
    pub busy: bool,
    pub rx: Option<Receiver<GenerateEvent>>,
    pub base_yaml: Option<String>,
    pub base_mock: bool,
    pub error: Option<String>,
}

impl Default for GenerateState {
    fn default() -> Self {
        GenerateState {
            busy: false,
            rx: None,
            base_yaml: None,
            base_mock: false,
            error: None,
        }
    }
}

pub struct McpUiState {
    pub server: McpServerConfig,
    pub http: Option<HttpServerHandle>,
    pub clients_file: McpClientsFile,
    pub connected: HashMap<String, McpClient>,
    pub client_errors: HashMap<String, String>,
    // Add-client draft form.
    pub draft_name: String,
    pub draft_transport_http: bool,
    pub draft_command: String,
    pub draft_args: String,
    pub draft_url: String,
    pub draft_token: String,
    // Review center.
    pub review_items: Vec<ReviewItem>,
    pub review_expanded: Option<String>,
    pub review_seen_pending: usize,
    // AI generation panel (in AI sidebar).
    pub generate_open: bool,
    pub generate: GenerateState,
    /// Screenshot demo: description to generate once the index is ready.
    pub demo_generate: Option<String>,
}

impl McpUiState {
    pub fn new() -> McpUiState {
        McpUiState {
            server: McpServerConfig::load(),
            http: None,
            clients_file: McpClientsFile::load(),
            connected: HashMap::new(),
            client_errors: HashMap::new(),
            draft_name: String::new(),
            draft_transport_http: false,
            draft_command: String::new(),
            draft_args: String::new(),
            draft_url: String::new(),
            draft_token: String::new(),
            review_items: Vec::new(),
            review_expanded: None,
            review_seen_pending: 0,
            generate_open: false,
            generate: GenerateState::default(),
            demo_generate: None,
        }
    }

    pub fn ext_tools(&self) -> Vec<ExtTool> {
        let mut tools: Vec<ExtTool> = self
            .connected
            .values()
            .flat_map(|client| client.tools.clone())
            .collect();
        tools.sort_by_key(|t| t.registry_name());
        tools
    }
}

fn small_button(
    t: &crate::Theme,
    id: String,
    label: &str,
    primary: bool,
    danger: bool,
) -> gpui::Stateful<Div> {
    div()
        .id(SharedString::from(id))
        .px(px(10.))
        .py(px(4.))
        .rounded(px(6.))
        .border_1()
        .border_color(c(if primary { t.accent_deep } else { t.border }))
        .when(primary, |d| d.bg(c(t.accent_deep)))
        .hover(|s| s.opacity(0.88))
        .text_size(px(12.))
        .text_color(c(if primary {
            0xffffff
        } else if danger {
            0xe5534b
        } else {
            t.text
        }))
        .child(label.to_string())
}

impl AppView {
    // -----------------------------------------------------------------
    // Polling (called from the 120ms loop): generation results, review
    // queue changes (MCP stdio process writes while app runs).
    // -----------------------------------------------------------------
    pub fn mcp_poll(&mut self, _cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        if let Some(rx) = &self.assist.mcp.generate.rx {
            if let Ok(event) = rx.try_recv() {
                changed = true;
                self.assist.mcp.generate.busy = false;
                self.assist.mcp.generate.rx = None;
                match event {
                    GenerateEvent::Base(Ok((yaml, mock))) => {
                        self.assist.mcp.generate.base_yaml = Some(yaml);
                        self.assist.mcp.generate.base_mock = mock;
                        self.assist.mcp.generate.error = None;
                    }
                    GenerateEvent::Base(Err(err)) => {
                        self.assist.mcp.generate.error = Some(err);
                    }
                }
            }
        }
        // Review queue: cheap pending-count check; full reload when the
        // review center is open or the count changed (status badge).
        let pending = changeset_store::pending_count(&self.core.index.root);
        if pending != self.assist.mcp.review_seen_pending {
            self.assist.mcp.review_seen_pending = pending;
            self.refresh_review();
            changed = true;
        }
        changed
    }

    pub fn refresh_review(&mut self) {
        self.assist.mcp.review_items = changeset_store::list(&self.core.index.root);
        self.assist.mcp.review_seen_pending = self
            .assist
            .mcp
            .review_items
            .iter()
            .filter(|i| i.status == ReviewStatus::Pending)
            .count();
    }

    pub fn open_review_center(&mut self) {
        self.refresh_review();
        self.sidebar.right_visible = true;
        self.sidebar.right_view = RightView::Review;
        self.plugins.plugin_sidebar = None;
        self.persist_workspace();
    }

    fn review_decide(&mut self, id: &str, approve: bool, cx: &mut Context<Self>) {
        if approve {
            match changeset_store::approve(&self.core.index.root, id) {
                Ok((item, written)) => {
                    for rel in &written {
                        if let Ok(content) = std::fs::read_to_string(
                            crate::vaultfs::confined_path(&self.core.index.root, rel)
                                .unwrap_or_default(),
                        ) {
                            self.record_self_write(rel, &content);
                            self.core.index.upsert_content(rel, &content);
                            if rel.ends_with(".xml") {
                                self.qdoc_reload(rel);
                            }
                            if self.is_open(rel) && !self.rel_is_dirty(rel) {
                                self.refresh_editors(rel, &content);
                            } else if self.is_open(rel) {
                                self.sync.conflicts.insert(rel.clone(), content);
                            }
                        }
                    }
                    self.core.status_msg =
                        format!("已批准 {}（{} 个文件落盘）", item.title, written.len());
                }
                Err(err) => self.core.status_msg = format!("批准失败：{err}"),
            }
        } else {
            match changeset_store::reject(&self.core.index.root, id) {
                Ok(item) => self.core.status_msg = format!("已拒绝 {}", item.title),
                Err(err) => self.core.status_msg = format!("拒绝失败：{err}"),
            }
        }
        self.refresh_review();
        cx.notify();
    }

    // -----------------------------------------------------------------
    // MCP server settings actions
    // -----------------------------------------------------------------
    fn mcp_save_server(&mut self) {
        if let Err(err) = self.assist.mcp.server.save() {
            self.core.status_msg = format!("保存 MCP 配置失败：{err}");
        }
    }

    fn mcp_set_enabled(&mut self, enabled: bool) {
        self.assist.mcp.server.enabled = enabled;
        if enabled {
            self.assist.mcp.server.ensure_token();
        } else {
            self.mcp_stop_http();
        }
        self.mcp_save_server();
        self.core.status_msg = if enabled {
            "MCP Server 已开启（stdio 与 HTTP 均受此开关控制）".into()
        } else {
            "MCP Server 已关闭".into()
        };
    }

    fn mcp_stop_http(&mut self) {
        if let Some(handle) = self.assist.mcp.http.take() {
            handle.stop();
        }
    }

    fn mcp_set_http(&mut self, enabled: bool) {
        self.assist.mcp.server.http_enabled = enabled;
        if enabled {
            if !self.assist.mcp.server.enabled {
                self.assist.mcp.server.enabled = true;
            }
            self.assist.mcp.server.ensure_token();
            self.mcp_stop_http();
            match mcp_server::start_http(
                self.core.index.root.clone(),
                self.assist.mcp.server.http_port,
                self.assist.mcp.server.token.clone(),
            ) {
                Ok(handle) => {
                    self.core.status_msg = format!(
                        "MCP HTTP 已监听 127.0.0.1:{}（Bearer token 鉴权）",
                        handle.port
                    );
                    self.assist.mcp.http = Some(handle);
                }
                Err(err) => {
                    self.assist.mcp.server.http_enabled = false;
                    self.core.status_msg = err;
                }
            }
        } else {
            self.mcp_stop_http();
            self.core.status_msg = "MCP HTTP 已停止".into();
        }
        self.mcp_save_server();
    }

    fn mcp_copy_snippet(&mut self, cx: &mut Context<Self>) {
        let exe = std::env::current_exe()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "obnote".into());
        let snippet = mcp_server::client_config_snippet_pretty(&exe, &self.core.index.root);
        cx.write_to_clipboard(ClipboardItem::new_string(snippet));
        self.core.status_msg =
            "客户端配置已复制（粘贴到 Claude Desktop / Cursor 的 MCP 配置）".into();
    }

    // -----------------------------------------------------------------
    // MCP client actions
    // -----------------------------------------------------------------
    fn mcp_save_clients(&mut self) {
        if let Err(err) = self.assist.mcp.clients_file.save() {
            self.core.status_msg = format!("保存 MCP 客户端配置失败：{err}");
        }
    }

    fn mcp_connect(&mut self, name: &str) {
        let Some(config) = self
            .assist
            .mcp
            .clients_file
            .servers
            .iter()
            .find(|s| s.name == name)
            .cloned()
        else {
            return;
        };
        if let Some(mut old) = self.assist.mcp.connected.remove(name) {
            old.disconnect();
        }
        match McpClient::connect(config) {
            Ok(client) => {
                self.core.status_msg = format!(
                    "已连接 MCP server {name}，发现 {} 个工具（ext.{name}.*）",
                    client.tools.len()
                );
                self.assist.mcp.client_errors.remove(name);
                self.assist.mcp.connected.insert(name.to_string(), client);
            }
            Err(err) => {
                self.assist
                    .mcp
                    .client_errors
                    .insert(name.to_string(), err.clone());
                self.core.status_msg = format!("连接 {name} 失败：{err}");
            }
        }
    }

    fn mcp_disconnect(&mut self, name: &str) {
        if let Some(mut client) = self.assist.mcp.connected.remove(name) {
            client.disconnect();
            self.core.status_msg = format!("已断开 {name}，其工具已从 Agent 工具表移除");
        }
    }

    fn mcp_add_client(&mut self) {
        let config = McpClientConfig {
            name: self.assist.mcp.draft_name.trim().to_string(),
            transport: if self.assist.mcp.draft_transport_http {
                McpTransport::Http
            } else {
                McpTransport::Stdio
            },
            command: self.assist.mcp.draft_command.trim().to_string(),
            args: self
                .assist
                .mcp
                .draft_args
                .split_whitespace()
                .map(|s| s.to_string())
                .collect(),
            url: self.assist.mcp.draft_url.trim().to_string(),
            token: self.assist.mcp.draft_token.trim().to_string(),
            trusted: false,
            enabled: true,
            secret_state: Default::default(),
        };
        if let Err(err) = config.validate() {
            self.core.status_msg = err;
            return;
        }
        if self
            .assist
            .mcp
            .clients_file
            .servers
            .iter()
            .any(|s| s.name == config.name)
        {
            self.core.status_msg = format!("已有同名 server {}", config.name);
            return;
        }
        let name = config.name.clone();
        self.assist.mcp.clients_file.servers.push(config);
        self.mcp_save_clients();
        self.assist.mcp.draft_name.clear();
        self.assist.mcp.draft_command.clear();
        self.assist.mcp.draft_args.clear();
        self.assist.mcp.draft_url.clear();
        self.assist.mcp.draft_token.clear();
        self.mcp_connect(&name);
    }

    // -----------------------------------------------------------------
    // AI generation panel actions
    // -----------------------------------------------------------------
    pub fn open_generate(&mut self) {
        self.open_ai_sidebar(None);
        self.assist.mcp.generate_open = true;
    }

    /// Enter in the AI input while the generation panel is open.
    /// Generates a .base database view only (plugin generation was
    /// removed; plugins come from GitHub / the market as TSX source).
    pub fn generate_submit(&mut self, _cx: &mut Context<Self>) {
        let description = self.assist.ai.input.text.trim().to_string();
        if description.is_empty() || self.assist.mcp.generate.busy {
            return;
        }
        self.assist.ai.input = crate::editor::EditorState::new(String::new());
        self.assist.mcp.generate.busy = true;
        self.assist.mcp.generate.error = None;
        self.assist.mcp.generate.base_yaml = None;
        let config = self.assist.ai.config.clone();
        let (tx, rx) = channel::<GenerateEvent>();
        self.assist.mcp.generate.rx = Some(rx);
        std::thread::Builder::new()
            .name("obnote-ai-generate".into())
            .spawn(move || {
                let _ = tx.send(GenerateEvent::Base(ai_generate::generate_base(
                    &config,
                    &description,
                )));
            })
            .ok();
    }

    fn generate_write_base(&mut self, cx: &mut Context<Self>) {
        let Some(yaml) = self.assist.mcp.generate.base_yaml.clone() else {
            return;
        };
        // First free name: AI数据库.base, AI数据库-2.base, …
        let mut rel = "AI数据库.base".to_string();
        let mut n = 2;
        while self.core.index.contains_file(&rel) {
            rel = format!("AI数据库-{n}.base");
            n += 1;
        }
        match crate::vaultfs::atomic_write(&self.core.index.root, &rel, yaml.as_bytes()) {
            Ok(()) => {
                self.record_self_write(&rel, &yaml);
                self.core.index.upsert_other_file(&rel);
                self.core.status_msg = format!("已写入 {rel} 并打开");
                self.open_note(&rel);
                self.assist.mcp.generate.base_yaml = None;
            }
            Err(err) => self.assist.mcp.generate.error = Some(err),
        }
        cx.notify();
    }

    // -----------------------------------------------------------------
    // Settings page: MCP
    // -----------------------------------------------------------------
    pub fn mcp_settings_content(&self, cx: &mut Context<Self>) -> (String, Div) {
        let t = self.theme();
        let server = &self.assist.mcp.server;
        let mut body = div().flex().flex_col();

        body = body.child(self.setting_row(
            "MCP Server",
            "把 Vault 以 typed intents 暴露给 Claude Desktop / Cursor 等外部 AI。默认关闭；开关存在 Vault 之外，Vault 不能自行开启；token 存系统钥匙串。写工具只生成待审核 ChangeSet。",
            self.mcp_toggle("mcp-enabled", server.enabled, cx, |this, on| {
                this.mcp_set_enabled(on)
            })
            .into_any_element(),
        ));
        let exe = std::env::current_exe()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "obnote".into());
        let snippet = mcp_server::client_config_snippet_pretty(&exe, &self.core.index.root);
        body = body.child(
            self.setting_row(
                "stdio 客户端配置",
                &format!("命令：{exe} mcp --vault {}", self.core.index.root.display()),
                small_button(&t, "mcp-copy-snippet".into(), "复制配置片段", true, false)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.mcp_copy_snippet(cx);
                        cx.notify();
                    }))
                    .into_any_element(),
            ),
        );
        body = body.child(
            div()
                .px(px(2.))
                .py(px(8.))
                .rounded(px(8.))
                .bg(c(t.code_bg))
                .text_size(px(11.))
                .line_height(px(16.))
                .text_color(c(t.code_fg))
                .child(snippet),
        );
        body = body.child(
            self.setting_row(
                "HTTP 模式（127.0.0.1）",
                &format!(
                    "POST http://127.0.0.1:{}/mcp，Bearer token 鉴权。{}",
                    server.http_port,
                    if self.assist.mcp.http.is_some() {
                        "正在监听。"
                    } else {
                        "未监听。"
                    }
                ),
                self.mcp_toggle("mcp-http", server.http_enabled, cx, |this, on| {
                    this.mcp_set_http(on)
                })
                .into_any_element(),
            ),
        );
        let token_shown = if server.token.is_empty() {
            "开启后自动生成".to_string()
        } else {
            format!("{}••••••••", &server.token[..8.min(server.token.len())])
        };
        body = body.child(
            self.setting_row(
                "HTTP Token",
                &token_shown,
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        small_button(&t, "mcp-copy-token".into(), "复制 token", false, false)
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    this.assist.mcp.server.token.clone(),
                                ));
                                this.core.status_msg = "token 已复制".into();
                                cx.notify();
                            })),
                    )
                    .child(
                        small_button(&t, "mcp-regen-token".into(), "重新生成", false, false)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.assist.mcp.server.token = mcp_server::generate_token();
                                this.mcp_save_server();
                                if this.assist.mcp.server.http_enabled {
                                    this.mcp_set_http(true);
                                }
                                this.core.status_msg = "token 已重新生成".into();
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            ),
        );
        body = body.child(self.setting_row(
            "密钥存储",
            &format!(
                "HTTP token 与外部 server token 存储位置：{}。mcp-server.json / mcp-clients.json 只存非密配置。",
                server.secret_state.label()
            ),
            div().into_any_element(),
        ));
        body = body.child(
            self.setting_row(
                "审核中心",
                &format!(
                    "{} 个待审核 ChangeSet（MCP/Agent 提议的写操作在此批准）",
                    self.assist.mcp.review_seen_pending
                ),
                small_button(&t, "mcp-open-review".into(), "打开审核中心", false, false)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.prefs.settings_open = false;
                        this.open_review_center();
                        cx.notify();
                    }))
                    .into_any_element(),
            ),
        );

        // External clients.
        body = body.child(
            div()
                .pt(px(18.))
                .pb(px(4.))
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(t.text))
                .child("外部 MCP Server（客户端）"),
        );
        body = body.child(
            div()
                .pb(px(8.))
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(c(t.text_muted))
                .child(
                    "连接后其工具注册进 Agent 工具表为 ext.<名称>.<工具>。未标记信任的 server，每次 Agent 调用前需你逐次确认。配置存在 Vault 之外。",
                ),
        );
        for config in &self.assist.mcp.clients_file.servers {
            let name = config.name.clone();
            let connected = self.assist.mcp.connected.get(&name);
            let status = match connected {
                Some(client) => format!("已连接 · {} 个工具", client.tools.len()),
                None => match self.assist.mcp.client_errors.get(&name) {
                    Some(err) => format!("连接失败：{err}"),
                    None => "未连接".into(),
                },
            };
            let trusted = config.trusted;
            let name_c = name.clone();
            let name_d = name.clone();
            let name_t = name.clone();
            let name_x = name.clone();
            body = body.child(
                self.setting_row(
                    &name,
                    &format!("{} · {status}", config.summary()),
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(c(t.text_faint))
                                .child("信任"),
                        )
                        .child(self.mcp_toggle(
                            &format!("mcp-trust-{name}"),
                            trusted,
                            cx,
                            move |this, on| {
                                if let Some(cfg) = this
                                    .assist
                                    .mcp
                                    .clients_file
                                    .servers
                                    .iter_mut()
                                    .find(|s| s.name == name_t)
                                {
                                    cfg.trusted = on;
                                }
                                if let Some(client) = this.assist.mcp.connected.get_mut(&name_t) {
                                    client.config.trusted = on;
                                }
                                this.mcp_save_clients();
                            },
                        ))
                        .child(if connected.is_some() {
                            small_button(&t, format!("mcp-disc-{name}"), "断开", false, false)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.mcp_disconnect(&name_d);
                                    cx.notify();
                                }))
                                .into_any_element()
                        } else {
                            small_button(&t, format!("mcp-conn-{name}"), "连接", true, false)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.mcp_connect(&name_c);
                                    cx.notify();
                                }))
                                .into_any_element()
                        })
                        .child(
                            small_button(&t, format!("mcp-del-{name}"), "删除", false, true)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.mcp_disconnect(&name_x);
                                    this.assist
                                        .mcp
                                        .clients_file
                                        .servers
                                        .retain(|s| s.name != name_x);
                                    this.mcp_save_clients();
                                    cx.notify();
                                })),
                        )
                        .into_any_element(),
                ),
            );
            if let Some(client) = connected {
                let tools: Vec<String> = client
                    .tools
                    .iter()
                    .map(|tool| tool.registry_name())
                    .collect();
                if !tools.is_empty() {
                    body = body.child(
                        div()
                            .pb(px(10.))
                            .text_size(px(11.))
                            .line_height(px(16.))
                            .text_color(c(t.text_faint))
                            .child(tools.join(" · ")),
                    );
                }
            }
        }

        // Add-client form.
        let http = self.assist.mcp.draft_transport_http;
        body =
            body.child(
                self.setting_row(
                    "添加 server",
                    "名称只允许小写字母/数字/-_；stdio 为显式命令+参数（不经 shell）。",
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(
                            small_button(&t, "mcp-draft-stdio".into(), "stdio", !http, false)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.assist.mcp.draft_transport_http = false;
                                    cx.notify();
                                })),
                        )
                        .child(
                            small_button(&t, "mcp-draft-http".into(), "HTTP", http, false)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.assist.mcp.draft_transport_http = true;
                                    cx.notify();
                                })),
                        )
                        .into_any_element(),
                ),
            );
        body = body.child(
            self.setting_row(
                "名称",
                "如 weather、github",
                self.ai_text_field(
                    TextField::McpClientName,
                    &self.assist.mcp.draft_name,
                    "名称",
                    false,
                    cx,
                )
                .into_any_element(),
            ),
        );
        if http {
            body = body.child(
                self.setting_row(
                    "URL",
                    "MCP HTTP 端点，如 http://127.0.0.1:8080/mcp",
                    self.ai_text_field(
                        TextField::McpClientUrl,
                        &self.assist.mcp.draft_url,
                        "https://…/mcp",
                        false,
                        cx,
                    )
                    .into_any_element(),
                ),
            );
            body = body.child(
                self.setting_row(
                    "Token（可选）",
                    "Bearer token，存入系统钥匙串（不可用时 Vault 外 0600 文件回退）。",
                    self.ai_text_field(
                        TextField::McpClientToken,
                        &self.assist.mcp.draft_token,
                        "token",
                        true,
                        cx,
                    )
                    .into_any_element(),
                ),
            );
        } else {
            body = body.child(
                self.setting_row(
                    "命令",
                    "可执行文件，如 npx / uvx / 绝对路径",
                    self.ai_text_field(
                        TextField::McpClientCommand,
                        &self.assist.mcp.draft_command,
                        "npx",
                        false,
                        cx,
                    )
                    .into_any_element(),
                ),
            );
            body = body.child(
                self.setting_row(
                    "参数",
                    "空格分隔，如 -y @modelcontextprotocol/server-filesystem /tmp",
                    self.ai_text_field(
                        TextField::McpClientArgs,
                        &self.assist.mcp.draft_args,
                        "-y …",
                        false,
                        cx,
                    )
                    .into_any_element(),
                ),
            );
        }
        body = body.child(
            self.setting_row(
                "",
                "",
                small_button(&t, "mcp-add-client".into(), "添加并连接", true, false)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.mcp_add_client();
                        cx.notify();
                    }))
                    .into_any_element(),
            ),
        );
        ("MCP".into(), body)
    }

    fn mcp_toggle(
        &self,
        id: &str,
        on: bool,
        cx: &mut Context<Self>,
        apply: impl Fn(&mut AppView, bool) + 'static,
    ) -> gpui::Stateful<Div> {
        let t = self.theme();
        div()
            .id(SharedString::from(id.to_string()))
            .w(px(40.))
            .h(px(22.))
            .flex_none()
            .flex()
            .items_center()
            .px(px(2.))
            .rounded_full()
            .bg(c(if on { t.accent_deep } else { t.bg_active }))
            .hover(|s| s.opacity(0.85))
            .child(
                div()
                    .size(px(18.))
                    .rounded_full()
                    .bg(c(0xffffff))
                    .when(on, |d| d.ml(px(18.))),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                apply(this, !on);
                cx.notify();
            }))
    }

    // -----------------------------------------------------------------
    // Review center (right sidebar)
    // -----------------------------------------------------------------
    pub fn render_review_center(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme();
        let pending: Vec<&ReviewItem> = self
            .assist
            .mcp
            .review_items
            .iter()
            .filter(|i| i.status == ReviewStatus::Pending)
            .collect();
        let history: Vec<&ReviewItem> = self
            .assist
            .mcp
            .review_items
            .iter()
            .filter(|i| i.status != ReviewStatus::Pending)
            .take(20)
            .collect();
        let mut root = div()
            .w(px(self.sidebar.right_width))
            .flex_none()
            .flex()
            .flex_col()
            .bg(c(t.bg_secondary))
            .border_l_1()
            .border_color(c(t.border))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(12.))
                    .pt(px(10.))
                    .pb(px(6.))
                    .child(icon("square-check", 15., c(t.accent)))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(self.ui_fs()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text))
                            .child(format!("审核中心（{} 待审核）", pending.len())),
                    )
                    .child(
                        icon_button(&t, "review-refresh", "refresh-cw", false, "刷新").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.refresh_review();
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .px(px(12.))
                    .pb(px(8.))
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(c(t.text_faint))
                    .child("MCP / Agent 提议的写操作在此审核，批准后才落盘。"),
            );
        let mut scroll = div()
            .id("review-scroll")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .px(px(12.))
            .pb(px(16.))
            .flex()
            .flex_col()
            .gap(px(10.));
        if pending.is_empty() {
            scroll = scroll.child(
                div()
                    .p(px(14.))
                    .rounded(px(10.))
                    .bg(c(t.bg_primary))
                    .border_1()
                    .border_color(c(t.border))
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(c(t.text_muted))
                    .child("没有待审核的变更。外部 AI 通过 MCP 提议的写操作会出现在这里。"),
            );
        }
        for item in pending {
            scroll = scroll.child(self.render_review_item(item, cx));
        }
        if !history.is_empty() {
            scroll = scroll.child(
                div()
                    .pt(px(6.))
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(t.text_muted))
                    .child("历史"),
            );
            for item in history {
                scroll = scroll.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(8.))
                        .bg(c(t.bg_primary))
                        .border_1()
                        .border_color(c(t.border))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_size(px(12.))
                                .text_color(c(t.text_muted))
                                .child(item.title.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(c(if item.status == ReviewStatus::Approved {
                                    0x3fb950
                                } else {
                                    0xe5534b
                                }))
                                .child(item.status.label()),
                        ),
                );
            }
        }
        root = root.child(scroll);
        root
    }

    fn render_review_item(&self, item: &ReviewItem, cx: &mut Context<Self>) -> Div {
        let t = self.theme();
        let expanded = self.assist.mcp.review_expanded.as_deref() == Some(item.id.as_str());
        let id_toggle = item.id.clone();
        let id_approve = item.id.clone();
        let id_reject = item.id.clone();
        let mut card = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(10.))
            .bg(c(t.bg_primary))
            .border_1()
            .border_color(c(t.border))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded_full()
                            .bg(rgb(t.accent_deep).opacity(0.18))
                            .text_size(px(10.))
                            .text_color(c(t.accent))
                            .child(item.source.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(self.ui_fs()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text))
                            .child(item.title.clone()),
                    ),
            )
            .child(
                div().text_size(px(11.)).text_color(c(t.text_faint)).child(
                    item.changeset
                        .files
                        .iter()
                        .map(|f| {
                            format!(
                                "{}{}（{} 处变更）",
                                if f.is_new { "新建 " } else { "" },
                                f.rel_path,
                                f.hunks.len()
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(" · "),
                ),
            );
        if expanded {
            for (fi, file) in item.changeset.files.iter().enumerate() {
                if let Some(summary) = &file.block_summary {
                    card = card.child(div().text_size(px(11.)).text_color(c(t.accent)).child(
                        format!(
                            "块操作：{summary}（下方为文本投影 diff；拒绝任一段即拒绝整个块操作）"
                        ),
                    ));
                }
                for (hi, hunk) in file.hunks.iter().enumerate() {
                    let mut diff = div()
                        .flex()
                        .flex_col()
                        .rounded(px(6.))
                        .overflow_hidden()
                        .border_1()
                        .border_color(c(t.border));
                    for line in hunk.before.iter().take(12) {
                        diff = diff.child(
                            div()
                                .px(px(8.))
                                .py(px(1.))
                                .bg(rgb(0xe5534b).opacity(0.12))
                                .text_size(px(11.))
                                .line_height(px(16.))
                                .text_color(c(t.text_muted))
                                .child(format!("- {line}")),
                        );
                    }
                    for line in hunk.after.iter().take(12) {
                        diff = diff.child(
                            div()
                                .px(px(8.))
                                .py(px(1.))
                                .bg(rgb(0x3fb950).opacity(0.12))
                                .text_size(px(11.))
                                .line_height(px(16.))
                                .text_color(c(t.text))
                                .child(format!("+ {line}")),
                        );
                    }
                    let state_label = match hunk.state {
                        HunkState::Pending => "待定（批准时默认接受）",
                        HunkState::Accepted => "已接受",
                        HunkState::Rejected => "已拒绝此段",
                    };
                    let item_id = item.id.clone();
                    card = card.child(diff).child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(11.))
                                    .text_color(c(t.text_faint))
                                    .child(state_label),
                            )
                            .child(
                                small_button(
                                    &t,
                                    format!("hunk-rej-{}-{fi}-{hi}", item.id),
                                    if hunk.state == HunkState::Rejected {
                                        "恢复此段"
                                    } else {
                                        "拒绝此段"
                                    },
                                    false,
                                    false,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.review_toggle_hunk(&item_id, fi, hi);
                                        cx.notify();
                                    },
                                )),
                            ),
                    );
                }
            }
        }
        card.child(
            div()
                .flex()
                .gap(px(6.))
                .child(
                    small_button(
                        &t,
                        format!("review-toggle-{}", item.id),
                        if expanded {
                            "收起 diff"
                        } else {
                            "查看 diff"
                        },
                        false,
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.assist.mcp.review_expanded =
                            if this.assist.mcp.review_expanded.as_deref()
                                == Some(id_toggle.as_str())
                            {
                                None
                            } else {
                                Some(id_toggle.clone())
                            };
                        cx.notify();
                    })),
                )
                .child(div().flex_1())
                .child(
                    small_button(
                        &t,
                        format!("review-reject-{}", item.id),
                        "拒绝",
                        false,
                        true,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.review_decide(&id_reject, false, cx);
                    })),
                )
                .child(
                    small_button(
                        &t,
                        format!("review-approve-{}", item.id),
                        "批准并落盘",
                        true,
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.review_decide(&id_approve, true, cx);
                    })),
                ),
        )
    }

    fn review_toggle_hunk(&mut self, id: &str, file_idx: usize, hunk_idx: usize) {
        if let Some(item) = self.assist.mcp.review_items.iter_mut().find(|i| i.id == id) {
            if let Some(hunk) = item
                .changeset
                .files
                .get_mut(file_idx)
                .and_then(|f| f.hunks.get_mut(hunk_idx))
            {
                hunk.state = if hunk.state == HunkState::Rejected {
                    HunkState::Pending
                } else {
                    HunkState::Rejected
                };
            }
            let item = item.clone();
            let _ = changeset_store::save_hunk_states(&self.core.index.root, &item);
        }
    }

    // -----------------------------------------------------------------
    // AI generation panel (rendered inside AI sidebar)
    // -----------------------------------------------------------------
    pub fn render_generate_panel(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let t = self.theme();
        let gen = &self.assist.mcp.generate;
        let mut panel = div()
            .mx(px(12.))
            .mt(px(8.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(10.))
            .bg(c(t.bg_primary))
            .border_1()
            .border_color(c(t.accent));
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(icon("sparkles", 14., c(t.accent)))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(self.ui_fs()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(t.text))
                        .child("AI 生成数据库视图（.base）"),
                )
                .child(
                    icon_button(&t, "gen-close", "x", false, "关闭 (Esc)").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.assist.mcp.generate_open = false;
                            cx.notify();
                        },
                    )),
                ),
        );
        panel = panel.child(
            div()
                .text_size(px(11.))
                .line_height(px(16.))
                .text_color(c(t.text_faint))
                .child(
                    "在下方输入框描述需求并回车。生成的 .base 先预览，确认后才写入 Vault。插件请从市场/GitHub 安装 TSX 源码包。",
                ),
        );
        if gen.busy {
            panel = panel.child(
                div()
                    .text_size(px(12.))
                    .text_color(c(t.accent))
                    .child("生成中…"),
            );
        }
        if let Some(err) = &gen.error {
            panel = panel.child(
                div()
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(c(0xe5534b))
                    .child(err.clone()),
            );
        }
        if let Some(yaml) = &gen.base_yaml {
            panel = panel
                .child(
                    div()
                        .p(px(10.))
                        .rounded(px(8.))
                        .bg(c(t.code_bg))
                        .text_size(px(11.))
                        .line_height(px(16.))
                        .text_color(c(t.code_fg))
                        .child(format!(
                            "{}{yaml}",
                            if gen.base_mock {
                                "# Mock 模板生成\n"
                            } else {
                                ""
                            }
                        )),
                )
                .child(
                    small_button(&t, "gen-write-base".into(), "确认写入并打开", true, false)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.generate_write_base(cx);
                        })),
                );
        }
        div()
            .id("generate-panel-scroll")
            .max_h(px(560.))
            .overflow_y_scroll()
            .child(panel)
    }

    /// Agent tool table: built-ins + loaded plugin commands + ext MCP
    /// tools (command = tool, one registry).
    pub fn agent_tool_defs(&self) -> serde_json::Value {
        let mut tools = ai::agent_tools().as_array().cloned().unwrap_or_default();
        for cmd in &self.core.registry.commands {
            if let crate::plugin::CommandAction::PluginCommand {
                plugin_id,
                command_id,
            } = &cmd.action
            {
                tools.push(json!({"type": "function", "function": {
                    "name": format!("plugin__{}__{}",
                        plugin_id.replace(['.', '-'], "_"),
                        command_id.replace(['.', '-'], "_")),
                    "description": format!("[插件 {plugin_id}] {}（写操作生成待审核 ChangeSet）", cmd.title),
                    "parameters": {"type": "object", "properties": {}},
                }}));
            }
        }
        for tool in self.assist.mcp.ext_tools() {
            tools.push(tool.to_function_def());
        }
        serde_json::Value::Array(tools)
    }
}

use serde_json::json;

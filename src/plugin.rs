//! Plugin contribution registry + manifest contract (P1).
//!
//! Everything — core features and third-party TSX plugins — contributes
//! through the same registry shape: commands, ribbon icons, status bar
//! items, views, a settings page, and code-block processors. A third-party
//! plugin declares the same shape in `manifest.json` (see
//! `docs/plugin-sdk.md`); core plugins construct it in Rust. Commands carry
//! their permission annotation so the registry doubles as the tool
//! registry future AI/MCP surfaces will expose (command = tool).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Capabilities a plugin may request in its manifest. Unknown values fail
/// manifest parsing, so a plugin asking for something this build does not
/// understand is refused with a visible reason instead of silently loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Permission {
    #[serde(rename = "vault:read")]
    VaultRead,
    #[serde(rename = "vault:write")]
    VaultWrite,
    #[serde(rename = "editor:read")]
    EditorRead,
    #[serde(rename = "editor:write")]
    EditorWrite,
    #[serde(rename = "network")]
    Network,
    #[serde(rename = "clipboard")]
    Clipboard,
    #[serde(rename = "ai:invoke")]
    AiInvoke,
    #[serde(rename = "secrets")]
    Secrets,
}

impl Permission {
    pub fn as_str(&self) -> &'static str {
        match self {
            Permission::VaultRead => "vault:read",
            Permission::VaultWrite => "vault:write",
            Permission::EditorRead => "editor:read",
            Permission::EditorWrite => "editor:write",
            Permission::Network => "network",
            Permission::Clipboard => "clipboard",
            Permission::AiInvoke => "ai:invoke",
            Permission::Secrets => "secrets",
        }
    }
    /// (short label, plain-language explanation) for the approval dialog.
    pub fn describe(&self) -> (&'static str, &'static str) {
        match self {
            Permission::VaultRead => ("读取 Vault", "列出并读取 Vault 中的笔记内容"),
            Permission::VaultWrite => ("写入 Vault", "新建或修改 Vault 中的笔记（经安全写通道）"),
            Permission::EditorRead => ("读取编辑器", "读取当前笔记与选区"),
            Permission::EditorWrite => ("修改编辑器", "向当前笔记插入或替换文本"),
            Permission::Network => (
                "网络访问",
                "经宿主代理向已批准域名发起 HTTPS 请求（禁内网、限大小与速率）",
            ),
            Permission::Clipboard => ("剪贴板", "读取或写入系统剪贴板（读取会记入权限使用日志）"),
            Permission::AiInvoke => ("调用 AI", "通过宿主调用已配置的大模型（P3 起）"),
            Permission::Secrets => (
                "插件密钥",
                "在系统钥匙串中保存本插件自己的密钥（如第三方 API Key），只能读写本插件命名空间，卸载删除数据时一并清除",
            ),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CommandContrib {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub hint: String,
    /// Suggested hotkey in file form ("mod+shift+j"); enters the
    /// rebindable table as `plugin:<plugin-id>:<command-id>` when it
    /// does not collide with a built-in/fixed binding.
    #[serde(default)]
    pub hotkey: Option<String>,
    /// Context condition (see when.rs); false hides the command
    /// from the palette.
    #[serde(default)]
    pub when: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RibbonContrib {
    pub icon: String,
    pub tooltip: String,
    /// A command id from `commands`, or `view:<viewId>` to open a view.
    pub command: String,
    /// Optional command run on right-click of the ribbon icon.
    #[serde(default)]
    pub context_command: Option<String>,
    #[serde(default)]
    pub when: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StatusBarContrib {
    pub text: String,
    /// Optional command run when the status item is clicked.
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub when: Option<String>,
}

/// Context-menu contribution (editor / file-tree). `command` is a
/// command id from `commands`; the host passes the menu context
/// (active note / clicked file) in the command payload.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MenuContrib {
    pub id: String,
    pub title: String,
    pub command: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub when: Option<String>,
}

/// Text snippet contribution: typing `trigger` in the editor pops
/// a completion; accepting replaces the trigger with `body`
/// (template variables + `$0` caret supported). Contributing
/// snippets requires the `editor:write` permission — insertion is
/// an editor write the user approves up front.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SnippetContrib {
    pub id: String,
    pub name: String,
    pub trigger: String,
    pub body: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub when: Option<String>,
}

/// Extra keybinding for one of the plugin's commands, beyond the
/// single `commands[].hotkey` suggestion. Same rules: enters the
/// rebindable table, never steals an existing binding, user can
/// rebind/unbind; `when` scopes where it fires (two bindings may
/// share a key when their `when` clauses differ).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct KeybindingContrib {
    pub command: String,
    /// File form, e.g. "mod+shift+j" (see hotkeys.rs).
    pub key: String,
    #[serde(default)]
    pub when: Option<String>,
}

/// Plugin string tables by language code ("zh" / "en"):
/// `{ "zh": { "hello": "你好" }, "en": { "hello": "Hello" } }`.
/// Read via host `i18n.t`, declarative `{{t.hello}}`, TSX
/// `obnote.t("hello")`; follows the app language setting.
pub type Localizations = BTreeMap<String, BTreeMap<String, String>>;

/// Resolve a localized string: app language, then en, then zh,
/// then any table that has it, else the key itself.
pub fn localize<'a>(tables: &'a Localizations, language: &str, key: &'a str) -> &'a str {
    for lang in [language, "en", "zh"] {
        if let Some(value) = tables.get(lang).and_then(|t| t.get(key)) {
            return value;
        }
    }
    for table in tables.values() {
        if let Some(value) = table.get(key) {
            return value;
        }
    }
    key
}

/// Recurring task: `spec` is `every:15m`/`every:1h`/`every:30s`
/// (clamped to ≥60s) or a 5-field cron subset. Runs only while the
/// app is open; visible and pausable in plugin settings.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ScheduleContrib {
    pub id: String,
    pub title: String,
    pub spec: String,
    pub command: String,
}

/// Vault events a plugin may subscribe to (contributes.events) and
/// their permission mapping come from the contract
/// (docs/contract.json → src/contract_gen.rs).
pub fn event_permission(event: &str) -> Option<Permission> {
    crate::contract_gen::EVENT_PERMISSIONS
        .iter()
        .find(|(name, _)| *name == event)
        .map(|(_, perm)| *perm)
}

/// Parse a manifest `apiVersion` ("主.次"). None = malformed.
pub fn parse_api_version(raw: &str) -> Option<(u32, u32)> {
    let (major, minor) = raw.trim().split_once('.')?;
    if minor.contains('.') {
        return None;
    }
    Some((major.parse().ok()?, minor.parse().ok()?))
}

/// Why a declared `apiVersion` cannot run on this host, if it cannot.
/// Policy (docs/plugin-sdk.md「apiVersion 与弃用策略」): 1.x 只加不改 —
/// a plugin declaring a lower 1.y runs on any newer 1.x host; a higher
/// minor (uses methods this host does not have yet), a different
/// major, or below the supported floor is refused. Missing
/// apiVersion (pre-contract plugins) counts as the floor version.
pub fn api_version_refusal(declared: Option<&str>) -> Option<String> {
    use crate::contract_gen::{API_VERSION_CURRENT, API_VERSION_MIN_SUPPORTED};
    let fmt = |(a, b): (u32, u32)| format!("{a}.{b}");
    let Some(raw) = declared else {
        return None;
    };
    let Some(version) = parse_api_version(raw) else {
        return Some(format!(
            "manifest apiVersion {raw:?} 格式不合法（应为 \"主.次\"，如 \"{}\"）",
            fmt(API_VERSION_CURRENT)
        ));
    };
    if version.0 != API_VERSION_CURRENT.0 {
        return Some(format!(
            "插件声明 apiVersion {}，与本机 ObNote 的插件 API {} 主版本不同，无法运行；\
             请安装与 API {} 兼容的插件版本（作者需按新 contract 适配后重新发布）",
            fmt(version),
            fmt(API_VERSION_CURRENT),
            fmt(API_VERSION_CURRENT)
        ));
    }
    if version > API_VERSION_CURRENT {
        return Some(format!(
            "插件声明 apiVersion {}，高于本机 ObNote 的插件 API {}（可能用了本机还没有的 Host 方法）；\
             请先升级 ObNote，或安装声明 apiVersion ≤ {} 的插件版本",
            fmt(version),
            fmt(API_VERSION_CURRENT),
            fmt(API_VERSION_CURRENT)
        ));
    }
    if version < API_VERSION_MIN_SUPPORTED {
        return Some(format!(
            "插件声明 apiVersion {}，低于本机 ObNote 仍支持的最低插件 API {}，已停止兼容；\
             请安装更新的插件版本",
            fmt(version),
            fmt(API_VERSION_MIN_SUPPORTED)
        ));
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ViewPlacement {
    #[default]
    Sidebar,
    Center,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ViewContrib {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub placement: ViewPlacement,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CodeBlockContrib {
    pub language: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Contributes {
    pub commands: Vec<CommandContrib>,
    pub ribbon: Vec<RibbonContrib>,
    pub status_bar: Vec<StatusBarContrib>,
    pub views: Vec<ViewContrib>,
    pub settings_page: bool,
    pub code_block_processors: Vec<CodeBlockContrib>,
    #[serde(default)]
    pub editor_menu: Vec<MenuContrib>,
    #[serde(default)]
    pub file_menu: Vec<MenuContrib>,
    #[serde(default)]
    pub events: Vec<String>,
    #[serde(default)]
    pub schedules: Vec<ScheduleContrib>,
    #[serde(default)]
    pub snippets: Vec<SnippetContrib>,
    #[serde(default)]
    pub keybindings: Vec<KeybindingContrib>,
    #[serde(default)]
    pub localizations: Localizations,
}

/// Plugin implementation kind. TSX is the only public plugin track
/// (React-style `main.tsx` in a QuickJS sandbox, see tsx.rs; plugins
/// are distributed via GitHub / the market registry as auditable
/// source packages). `declarative` (action DSL in `plugin.json`, see
/// declarative.rs) is an internal compatibility track: already
/// installed declarative plugins keep running, but it is no longer
/// offered to new authors. `wasm` is retained only so old manifests
/// parse and can be refused with a migration message — the WASM
/// runtime was removed (see [`WASM_MIGRATION_MSG`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PluginKind {
    Wasm,
    Declarative,
    #[default]
    Tsx,
}

/// Refusal shown wherever a `kind: "wasm"` package surfaces (discovery,
/// market install, `plugin check`): the track is gone, TSX is the way.
pub const WASM_MIGRATION_MSG: &str = "WASM 插件轨道已移除，不再支持 kind: \"wasm\"（main.wasm）。\
请改用 TSX 插件轨道重写：manifest 里写 kind: \"tsx\"，入口为 main.tsx\
（React 式组件 + obnote.* Host API，见 docs/plugin-sdk.md）；\
可用 `obnote plugin scaffold <id>` 生成骨架后迁移逻辑。";

impl PluginKind {
    pub fn label(&self) -> &'static str {
        match self {
            PluginKind::Wasm => "WASM",
            PluginKind::Declarative => "声明式",
            PluginKind::Tsx => "TSX",
        }
    }
}

/// The `manifest.json` contract (docs/plugin-sdk.md). Core plugins build
/// the same struct in code with empty permissions (they are trusted).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub min_app_version: String,
    /// Host API contract version the plugin targets ("主.次", see
    /// docs/contract.json). Missing = pre-contract plugin, treated as
    /// the supported floor (API_VERSION_MIN_SUPPORTED).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_version: Option<String>,
    #[serde(default)]
    pub kind: PluginKind,
    #[serde(default)]
    pub permissions: Vec<Permission>,
    /// Domains the plugin may contact via net.fetch (exact host or
    /// `*.example.com`). Empty = any public host (still no intranet).
    /// Shown at approval; expanding the list requires re-approval.
    #[serde(default)]
    pub network_domains: Vec<String>,
    /// Explicitly request localhost/private-network access. Shown
    /// prominently at approval; default false.
    #[serde(default)]
    pub allow_local_network: bool,
    #[serde(default)]
    pub contributes: Contributes,
}

fn version_tuple(v: &str) -> Vec<u64> {
    v.split('.')
        .map(|p| p.trim().parse::<u64>().unwrap_or(0))
        .collect()
}

impl Manifest {
    /// Validate identity fields and the minimum app version. Returns a
    /// user-visible reason on failure (shown greyed in settings).
    pub fn validate(&self, app_version: &str) -> Result<(), String> {
        if self.kind == PluginKind::Wasm {
            return Err(WASM_MIGRATION_MSG.into());
        }
        if let Some(reason) = api_version_refusal(self.api_version.as_deref()) {
            return Err(reason);
        }
        if self.id.is_empty()
            || !self
                .id
                .chars()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || "-_.".contains(ch))
        {
            return Err(format!(
                "插件 id 不合法：{:?}（只允许小写字母/数字/-_.）",
                self.id
            ));
        }
        if self.name.trim().is_empty() {
            return Err("manifest 缺少 name".into());
        }
        if self.version.trim().is_empty() {
            return Err("manifest 缺少 version".into());
        }
        for domain in &self.network_domains {
            crate::plugin_api::validate_domain_pattern(domain)
                .map_err(|e| format!("networkDomains 不合法：{e}"))?;
        }
        if !self.network_domains.is_empty() && !self.permissions.contains(&Permission::Network) {
            return Err("声明了 networkDomains 但未声明 network 权限".into());
        }
        if self.allow_local_network && !self.permissions.contains(&Permission::Network) {
            return Err("声明了 allowLocalNetwork 但未声明 network 权限".into());
        }
        for event in &self.contributes.events {
            let Some(needed) = event_permission(event) else {
                return Err(format!("未知事件订阅：{event}"));
            };
            if !self.permissions.contains(&needed) {
                return Err(format!("订阅事件 {event} 需要 {} 权限", needed.as_str()));
            }
        }
        for sched in &self.contributes.schedules {
            crate::plugin_api::parse_schedule(&sched.spec)
                .map_err(|e| format!("定时任务 {} spec 不合法：{e}", sched.id))?;
            if !self
                .contributes
                .commands
                .iter()
                .any(|c| c.id == sched.command)
            {
                return Err(format!(
                    "定时任务 {} 引用了未声明的命令 {}",
                    sched.id, sched.command
                ));
            }
        }
        for menu in self
            .contributes
            .editor_menu
            .iter()
            .chain(self.contributes.file_menu.iter())
        {
            if !self
                .contributes
                .commands
                .iter()
                .any(|c| c.id == menu.command)
            {
                return Err(format!(
                    "菜单贡献 {} 引用了未声明的命令 {}",
                    menu.id, menu.command
                ));
            }
        }
        // when clauses everywhere must at least parse; unknown keys
        // degrade to false (check warns), syntax errors refuse load.
        let whens = self
            .contributes
            .commands
            .iter()
            .map(|c| ("命令", c.id.as_str(), c.when.as_deref()))
            .chain(
                self.contributes
                    .ribbon
                    .iter()
                    .map(|r| ("Ribbon", r.command.as_str(), r.when.as_deref())),
            )
            .chain(
                self.contributes
                    .status_bar
                    .iter()
                    .map(|r| ("状态栏", r.text.as_str(), r.when.as_deref())),
            )
            .chain(
                self.contributes
                    .editor_menu
                    .iter()
                    .chain(self.contributes.file_menu.iter())
                    .map(|m| ("菜单", m.id.as_str(), m.when.as_deref())),
            )
            .chain(
                self.contributes
                    .snippets
                    .iter()
                    .map(|s| ("片段", s.id.as_str(), s.when.as_deref())),
            )
            .chain(
                self.contributes
                    .keybindings
                    .iter()
                    .map(|k| ("快捷键", k.command.as_str(), k.when.as_deref())),
            );
        for (kind, id, when) in whens {
            if let Some(when) = when {
                crate::when::parse(when).map_err(|e| format!("{kind} {id} 的 when 不合法：{e}"))?;
            }
        }
        if !self.contributes.snippets.is_empty()
            && !self.permissions.contains(&Permission::EditorWrite)
        {
            return Err("贡献文本片段（snippets）需要 editor:write 权限".into());
        }
        let mut snippet_ids = std::collections::HashSet::new();
        let mut snippet_triggers = std::collections::HashSet::new();
        for snippet in &self.contributes.snippets {
            if snippet.id.trim().is_empty()
                || snippet.name.trim().is_empty()
                || snippet.body.is_empty()
            {
                return Err("文本片段缺少 id/name/body".into());
            }
            if snippet.trigger.trim().is_empty()
                || snippet.trigger.chars().any(|c| c.is_whitespace())
            {
                return Err(format!(
                    "文本片段 {} 的 trigger 不合法（不能为空或含空白）：{:?}",
                    snippet.id, snippet.trigger
                ));
            }
            if !snippet_ids.insert(snippet.id.clone()) {
                return Err(format!("文本片段 id 重复：{}", snippet.id));
            }
            if !snippet_triggers.insert(snippet.trigger.clone()) {
                return Err(format!("文本片段 trigger 重复：{}", snippet.trigger));
            }
        }
        for binding in &self.contributes.keybindings {
            if !self
                .contributes
                .commands
                .iter()
                .any(|c| c.id == binding.command)
            {
                return Err(format!("快捷键贡献引用了未声明的命令 {}", binding.command));
            }
            if crate::hotkeys::parse_binding(&binding.key).is_none() {
                return Err(format!(
                    "快捷键贡献 {} 的 key 不合法：{:?}（形如 mod+shift+j）",
                    binding.command, binding.key
                ));
            }
        }
        for (lang, table) in &self.contributes.localizations {
            if lang.trim().is_empty() || table.keys().any(|k| k.trim().is_empty()) {
                return Err("localizations 语言代码或字符串键不能为空".into());
            }
        }
        if !self.min_app_version.is_empty()
            && version_tuple(&self.min_app_version) > version_tuple(app_version)
        {
            return Err(format!(
                "需要 ObNote ≥ {}（当前 {}）",
                self.min_app_version, app_version
            ));
        }
        Ok(())
    }
}

/// What running a command does. Core actions are a closed enum; plugin
/// commands dispatch into the plugin host by (plugin_id, command_id).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandAction {
    OpenGraph,
    OpenLocalGraph,
    NewCanvas,
    NewNote,
    OpenDailyNote,
    ToggleLeftSidebar,
    ToggleRightSidebar,
    ToggleEditMode,
    OpenQuickSwitcher,
    SplitRight,
    SplitDown,
    CloseSplit,
    OpenSettings,
    InsertInspiration,
    NewBase,
    NewQBase,
    NewQDoc,
    /// Open the active .md note in the block editor as a converted
    /// .xml copy (original untouched).
    OpenInBlockEditor,
    OpenAssets,
    ImportCsv,
    OpenAi,
    InsertTemplate,
    OpenReviewCenter,
    OpenMcpSettings,
    PluginCommand {
        plugin_id: String,
        command_id: String,
    },
    OpenPluginView {
        plugin_id: String,
        view_id: String,
    },
}

#[derive(Debug, Clone)]
pub struct RibbonItem {
    pub plugin_id: String,
    pub icon: String,
    pub tooltip: String,
    pub action: CommandAction,
    pub context_action: Option<CommandAction>,
    pub when: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CommandDef {
    // plugin_id/id/permissions are the tool-registry identity surface
    // for P3/P4 AI/MCP exposure; palette dispatch uses `action` today.
    #[allow(dead_code)]
    pub plugin_id: String,
    #[allow(dead_code)]
    pub id: String,
    pub title: String,
    pub hint: String,
    pub action: CommandAction,
    /// Capability annotation (command = tool); empty for core commands.
    #[allow(dead_code)]
    pub permissions: Vec<Permission>,
    pub when: Option<String>,
}

#[derive(Debug, Clone)]
pub struct StatusItem {
    pub plugin_id: String,
    pub text: String,
    pub action: Option<CommandAction>,
    pub when: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MenuItemDef {
    pub plugin_id: String,
    pub id: String,
    pub title: String,
    pub icon: String,
    pub action: CommandAction,
    pub when: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SnippetDef {
    pub plugin_id: String,
    pub plugin_name: String,
    pub id: String,
    pub name: String,
    pub trigger: String,
    pub body: String,
    pub description: String,
    pub when: Option<String>,
}

#[derive(Debug, Clone)]
pub struct KeybindingDef {
    pub plugin_id: String,
    pub command_id: String,
    pub key: String,
    pub when: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ScheduleDef {
    pub plugin_id: String,
    pub id: String,
    pub title: String,
    pub spec: String,
    pub action: CommandAction,
}

#[derive(Debug, Clone)]
pub struct ViewDef {
    pub plugin_id: String,
    pub id: String,
    pub title: String,
    pub icon: String,
    pub placement: ViewPlacement,
}

#[derive(Debug, Clone)]
pub struct CodeBlockDef {
    pub plugin_id: String,
    pub language: String,
}

#[derive(Debug, Default, Clone)]
pub struct Registry {
    pub plugins: Vec<Manifest>,
    pub ribbon: Vec<RibbonItem>,
    pub commands: Vec<CommandDef>,
    pub status: Vec<StatusItem>,
    pub views: Vec<ViewDef>,
    pub code_blocks: Vec<CodeBlockDef>,
    pub editor_menu: Vec<MenuItemDef>,
    pub file_menu: Vec<MenuItemDef>,
    pub schedules: Vec<ScheduleDef>,
    pub snippets: Vec<SnippetDef>,
    pub keybindings: Vec<KeybindingDef>,
    /// Per-plugin string tables (plugin id -> localizations).
    pub localizations: Vec<(String, Localizations)>,
}

impl Registry {
    /// Fold one manifest's contributions into the registry. `action_for`
    /// maps a declared command id to its dispatch action (core enum for
    /// built-ins, host dispatch for third-party plugins).
    pub fn add_manifest(
        &mut self,
        manifest: &Manifest,
        action_for: &dyn Fn(&str) -> Option<CommandAction>,
    ) {
        self.plugins.push(manifest.clone());
        for cmd in &manifest.contributes.commands {
            if let Some(action) = action_for(&cmd.id) {
                self.commands.push(CommandDef {
                    plugin_id: manifest.id.clone(),
                    id: cmd.id.clone(),
                    title: cmd.title.clone(),
                    hint: if cmd.hint.is_empty() {
                        manifest.name.clone()
                    } else {
                        cmd.hint.clone()
                    },
                    action,
                    permissions: manifest.permissions.clone(),
                    when: cmd.when.clone(),
                });
            }
        }
        for item in &manifest.contributes.ribbon {
            let action = if let Some(view_id) = item.command.strip_prefix("view:") {
                Some(CommandAction::OpenPluginView {
                    plugin_id: manifest.id.clone(),
                    view_id: view_id.to_string(),
                })
            } else {
                action_for(&item.command)
            };
            if let Some(action) = action {
                let context_action = item.context_command.as_deref().and_then(|c| action_for(c));
                self.ribbon.push(RibbonItem {
                    plugin_id: manifest.id.clone(),
                    icon: item.icon.clone(),
                    tooltip: item.tooltip.clone(),
                    action,
                    context_action,
                    when: item.when.clone(),
                });
            }
        }
        for item in &manifest.contributes.status_bar {
            self.status.push(StatusItem {
                plugin_id: manifest.id.clone(),
                text: item.text.clone(),
                action: item.command.as_deref().and_then(|c| action_for(c)),
                when: item.when.clone(),
            });
        }
        for (menus, target) in [
            (&manifest.contributes.editor_menu, 0),
            (&manifest.contributes.file_menu, 1),
        ] {
            for menu in menus {
                if let Some(action) = action_for(&menu.command) {
                    let def = MenuItemDef {
                        plugin_id: manifest.id.clone(),
                        id: menu.id.clone(),
                        title: menu.title.clone(),
                        icon: menu.icon.clone(),
                        action,
                        when: menu.when.clone(),
                    };
                    if target == 0 {
                        self.editor_menu.push(def);
                    } else {
                        self.file_menu.push(def);
                    }
                }
            }
        }
        for sched in &manifest.contributes.schedules {
            if let Some(action) = action_for(&sched.command) {
                self.schedules.push(ScheduleDef {
                    plugin_id: manifest.id.clone(),
                    id: sched.id.clone(),
                    title: sched.title.clone(),
                    spec: sched.spec.clone(),
                    action,
                });
            }
        }
        for view in &manifest.contributes.views {
            self.views.push(ViewDef {
                plugin_id: manifest.id.clone(),
                id: view.id.clone(),
                title: view.title.clone(),
                icon: view.icon.clone(),
                placement: view.placement,
            });
        }
        for snippet in &manifest.contributes.snippets {
            self.snippets.push(SnippetDef {
                plugin_id: manifest.id.clone(),
                plugin_name: manifest.name.clone(),
                id: snippet.id.clone(),
                name: snippet.name.clone(),
                trigger: snippet.trigger.clone(),
                body: snippet.body.clone(),
                description: snippet.description.clone(),
                when: snippet.when.clone(),
            });
        }
        for binding in &manifest.contributes.keybindings {
            self.keybindings.push(KeybindingDef {
                plugin_id: manifest.id.clone(),
                command_id: binding.command.clone(),
                key: binding.key.clone(),
                when: binding.when.clone(),
            });
        }
        if !manifest.contributes.localizations.is_empty() {
            self.localizations.push((
                manifest.id.clone(),
                manifest.contributes.localizations.clone(),
            ));
        }
        for cb in &manifest.contributes.code_block_processors {
            self.code_blocks.push(CodeBlockDef {
                plugin_id: manifest.id.clone(),
                language: cb.language.clone(),
            });
        }
    }

    pub fn view(&self, plugin_id: &str, view_id: &str) -> Option<&ViewDef> {
        self.views
            .iter()
            .find(|v| v.plugin_id == plugin_id && v.id == view_id)
    }

    pub fn code_block_plugin(&self, language: &str) -> Option<&str> {
        self.code_blocks
            .iter()
            .find(|c| c.language == language)
            .map(|c| c.plugin_id.as_str())
    }
}

fn core_manifest(id: &str, name: &str, description: &str, contributes: Contributes) -> Manifest {
    Manifest {
        id: id.into(),
        name: name.into(),
        version: env!("CARGO_PKG_VERSION").into(),
        author: "ObNote".into(),
        description: description.into(),
        min_app_version: String::new(),
        api_version: Some(format!(
            "{}.{}",
            crate::contract_gen::API_VERSION_CURRENT.0,
            crate::contract_gen::API_VERSION_CURRENT.1
        )),
        kind: PluginKind::Tsx,
        permissions: Vec::new(),
        network_domains: Vec::new(),
        allow_local_network: false,
        contributes,
    }
}

fn cmd(id: &str, title: &str, hint: &str) -> CommandContrib {
    CommandContrib {
        id: id.into(),
        title: title.into(),
        hint: hint.into(),
        hotkey: None,
        when: None,
    }
}

/// Core plugins, expressed in the same manifest/contributes shape as
/// third-party plugins — the registry cannot tell them apart except for
/// dispatch. Graph/daily/inspiration are individually toggleable.
pub fn core_manifests(opts: PluginOptions) -> Vec<(Manifest, Vec<(&'static str, CommandAction)>)> {
    let mut out = Vec::new();
    out.push((
        core_manifest(
            "core.workspace",
            "核心功能",
            "工作区、快速切换、设置等内置命令",
            Contributes {
                commands: vec![
                    cmd("new-note", "新建笔记", "Create new note"),
                    cmd(
                        "open-in-block-editor",
                        "用块编辑器打开当前笔记",
                        "Open current note in block editor (converted copy)",
                    ),
                    cmd("toggle-left", "切换左侧边栏", "Toggle left sidebar"),
                    cmd("toggle-right", "切换右侧边栏", "Toggle right sidebar"),
                    cmd("toggle-edit", "切换编辑模式", "Toggle edit mode"),
                    cmd("quick-switcher", "快速切换笔记", "Quick switcher"),
                    cmd("split-right", "向右分屏", "Split right"),
                    cmd("split-down", "向下分屏", "Split down"),
                    cmd("close-split", "关闭当前分屏", "Close current split"),
                    cmd("open-settings", "打开设置", "Open settings"),
                ],
                ..Default::default()
            },
        ),
        vec![
            ("new-note", CommandAction::NewNote),
            ("open-in-block-editor", CommandAction::OpenInBlockEditor),
            ("toggle-left", CommandAction::ToggleLeftSidebar),
            ("toggle-right", CommandAction::ToggleRightSidebar),
            ("toggle-edit", CommandAction::ToggleEditMode),
            ("quick-switcher", CommandAction::OpenQuickSwitcher),
            ("split-right", CommandAction::SplitRight),
            ("split-down", CommandAction::SplitDown),
            ("close-split", CommandAction::CloseSplit),
            ("open-settings", CommandAction::OpenSettings),
        ],
    ));
    out.push((
        core_manifest(
            "core.data",
            "数据库与附件",
            "Properties、.base 数据库视图、附件面板与 CSV 导入",
            Contributes {
                commands: vec![
                    cmd("new-base", "新建数据库", "Create new base"),
                    cmd(
                        "new-qbase",
                        "新建多维表",
                        "Create new multidimensional table",
                    ),
                    cmd("new-qdoc", "新建富文档", "Create new rich document"),
                    cmd("open-assets", "打开附件面板", "Open attachments"),
                    cmd("import-csv", "导入 CSV", "Import CSV"),
                ],
                ribbon: vec![
                    RibbonContrib {
                        icon: "layout-grid".into(),
                        tooltip: "新建富文档（块编辑器）".into(),
                        command: "new-qdoc".into(),
                        context_command: None,
                        when: None,
                    },
                    RibbonContrib {
                        icon: "table".into(),
                        tooltip: "新建多维表".into(),
                        command: "new-qbase".into(),
                        context_command: None,
                        when: None,
                    },
                    RibbonContrib {
                        icon: "database".into(),
                        tooltip: "新建数据库".into(),
                        command: "new-base".into(),
                        context_command: None,
                        when: None,
                    },
                    RibbonContrib {
                        icon: "paperclip".into(),
                        tooltip: "附件面板".into(),
                        command: "open-assets".into(),
                        context_command: None,
                        when: None,
                    },
                ],
                ..Default::default()
            },
        ),
        vec![
            ("new-base", CommandAction::NewBase),
            ("new-qbase", CommandAction::NewQBase),
            ("new-qdoc", CommandAction::NewQDoc),
            ("open-assets", CommandAction::OpenAssets),
            ("import-csv", CommandAction::ImportCsv),
        ],
    ));
    out.push((
        core_manifest(
            "core.ai",
            "AI 助手",
            "AI 侧边栏（Ask/Edit/Agent）、行内 AI 与 Vault RAG",
            Contributes {
                commands: vec![cmd("open-ai", "打开 AI 侧边栏", "Open AI sidebar")],
                ribbon: vec![RibbonContrib {
                    icon: "sparkles".into(),
                    tooltip: "AI 助手".into(),
                    command: "open-ai".into(),
                    context_command: None,
                    when: None,
                }],
                ..Default::default()
            },
        ),
        vec![("open-ai", CommandAction::OpenAi)],
    ));
    out.push((
        core_manifest(
            "core.mcp",
            "MCP 与审核",
            "MCP Server/Client 与 ChangeSet 审核中心",
            Contributes {
                commands: vec![
                    cmd("open-review", "打开审核中心", "Open review center"),
                    cmd("open-mcp", "打开 MCP 设置", "Open MCP settings"),
                ],
                ribbon: vec![RibbonContrib {
                    icon: "shield-check".into(),
                    tooltip: "审核中心".into(),
                    command: "open-review".into(),
                    context_command: None,
                    when: None,
                }],
                ..Default::default()
            },
        ),
        vec![
            ("open-review", CommandAction::OpenReviewCenter),
            ("open-mcp", CommandAction::OpenMcpSettings),
        ],
    ));
    if opts.graph {
        out.push((
            core_manifest(
                "core.graph",
                "图谱视图",
                "Ribbon 图谱入口与「打开图谱」命令",
                Contributes {
                    commands: vec![
                        cmd("open-graph", "打开图谱", "Graph view"),
                        cmd("open-local-graph", "打开局部图谱", "Local graph"),
                    ],
                    ribbon: vec![RibbonContrib {
                        icon: "graph".into(),
                        tooltip: "打开图谱".into(),
                        command: "open-graph".into(),
                        context_command: None,
                        when: None,
                    }],
                    ..Default::default()
                },
            ),
            vec![
                ("open-graph", CommandAction::OpenGraph),
                ("open-local-graph", CommandAction::OpenLocalGraph),
            ],
        ));
    }
    if opts.canvas {
        out.push((
            core_manifest(
                "core.canvas",
                "Canvas 白板",
                "JSON Canvas 格式白板（与 Obsidian 互通）：文本/文件/链接/分组卡片与连线",
                Contributes {
                    commands: vec![cmd("new-canvas", "新建 Canvas", "Create new canvas")],
                    ribbon: vec![RibbonContrib {
                        icon: "shapes".into(),
                        tooltip: "新建 Canvas".into(),
                        command: "new-canvas".into(),
                        context_command: None,
                        when: None,
                    }],
                    ..Default::default()
                },
            ),
            vec![("new-canvas", CommandAction::NewCanvas)],
        ));
    }
    if opts.daily {
        out.push((
            core_manifest(
                "core.daily",
                "日记",
                "Ribbon 日记入口与「打开今日日记」命令",
                Contributes {
                    commands: vec![cmd("daily-note", "打开今日日记", "Daily note")],
                    ribbon: vec![RibbonContrib {
                        icon: "calendar-days".into(),
                        tooltip: "打开今日日记".into(),
                        command: "daily-note".into(),
                        context_command: None,
                        when: None,
                    }],
                    ..Default::default()
                },
            ),
            vec![("daily-note", CommandAction::OpenDailyNote)],
        ));
    }
    if opts.templates {
        out.push((
            core_manifest(
                "core.templates",
                "模板",
                "从模板文件夹插入模板（{{title}}/{{date}}/{{time}} 变量）",
                Contributes {
                    commands: vec![cmd("insert-template", "插入模板", "Insert template")],
                    ribbon: vec![RibbonContrib {
                        icon: "layout-template".into(),
                        tooltip: "插入模板".into(),
                        command: "insert-template".into(),
                        context_command: None,
                        when: None,
                    }],
                    ..Default::default()
                },
            ),
            vec![("insert-template", CommandAction::InsertTemplate)],
        ));
    }
    if opts.inspiration {
        out.push((
            core_manifest(
                "core.inspiration",
                "灵感卡片",
                "示例核心插件：一键插入灵感 callout",
                Contributes {
                    commands: vec![cmd("insert-inspiration", "插入灵感卡片", "灵感卡片插件")],
                    ribbon: vec![RibbonContrib {
                        icon: "lightbulb".into(),
                        tooltip: "插入灵感卡片".into(),
                        command: "insert-inspiration".into(),
                        context_command: None,
                        when: None,
                    }],
                    status_bar: vec![StatusBarContrib {
                        text: "灵感插件已启用".into(),
                        command: Some("insert-inspiration".into()),
                        when: None,
                    }],
                    ..Default::default()
                },
            ),
            vec![("insert-inspiration", CommandAction::InsertInspiration)],
        ));
    }
    out
}

#[derive(Debug, Clone, Copy)]
pub struct PluginOptions {
    pub inspiration: bool,
    pub graph: bool,
    pub canvas: bool,
    pub daily: bool,
    pub templates: bool,
}

impl Default for PluginOptions {
    fn default() -> Self {
        PluginOptions {
            inspiration: true,
            graph: true,
            canvas: true,
            daily: true,
            templates: true,
        }
    }
}

/// Build the unified registry: core plugins + enabled third-party
/// manifests (already trust/approval-checked by the plugin host).
pub fn build_registry_with(opts: PluginOptions, third_party: &[Manifest]) -> Registry {
    let mut registry = Registry::default();
    for (manifest, actions) in core_manifests(opts) {
        registry.add_manifest(&manifest, &|id| {
            actions
                .iter()
                .find(|(cid, _)| *cid == id)
                .map(|(_, a)| a.clone())
        });
    }
    for manifest in third_party {
        let pid = manifest.id.clone();
        registry.add_manifest(manifest, &|id| {
            Some(CommandAction::PluginCommand {
                plugin_id: pid.clone(),
                command_id: id.to_string(),
            })
        });
    }
    registry
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_plugins_use_contributes_shape() {
        let r = build_registry_with(PluginOptions::default(), &[]);
        // Graph/daily/inspiration contribute ribbon + command via registry.
        for pid in [
            "core.graph",
            "core.daily",
            "core.inspiration",
            "core.templates",
        ] {
            assert!(r.ribbon.iter().any(|i| i.plugin_id == pid), "{pid} ribbon");
            assert!(
                r.commands.iter().any(|c| c.plugin_id == pid),
                "{pid} command"
            );
        }
        assert!(r.status.iter().any(|s| s.plugin_id == "core.inspiration"));
        assert!(r.commands.len() >= 12);
        // Toggles remove contributions entirely.
        let off = build_registry_with(
            PluginOptions {
                inspiration: false,
                graph: false,
                canvas: false,
                daily: false,
                templates: false,
            },
            &[],
        );
        // Toggleable core plugins vanish; core.workspace/core.data stay.
        for pid in [
            "core.graph",
            "core.daily",
            "core.inspiration",
            "core.templates",
        ] {
            assert!(!off.ribbon.iter().any(|i| i.plugin_id == pid), "{pid} off");
        }
        assert!(off.ribbon.iter().any(|i| i.plugin_id == "core.data"));
        assert!(!off
            .commands
            .iter()
            .any(|c| c.action == CommandAction::OpenGraph));
    }

    #[test]
    fn third_party_manifest_folds_into_registry() {
        let manifest: Manifest = serde_json::from_str(
            r#"{
              "id": "word-stats", "name": "字数统计", "version": "0.1.0",
              "permissions": ["vault:read", "editor:write"],
              "contributes": {
                "commands": [{"id": "insert-stats", "title": "插入统计"}],
                "ribbon": [{"icon": "type", "tooltip": "字数统计", "command": "view:stats"}],
                "views": [{"id": "stats", "title": "字数统计", "placement": "sidebar"}],
                "codeBlockProcessors": [{"language": "wordstats"}]
              }
            }"#,
        )
        .unwrap();
        manifest.validate("0.1.0").unwrap();
        let r = build_registry_with(PluginOptions::default(), &[manifest]);
        let command = r
            .commands
            .iter()
            .find(|c| c.plugin_id == "word-stats")
            .unwrap();
        assert_eq!(command.permissions.len(), 2);
        assert!(matches!(
            command.action,
            CommandAction::PluginCommand { .. }
        ));
        assert!(r.ribbon.iter().any(|i| matches!(
            &i.action,
            CommandAction::OpenPluginView { view_id, .. } if view_id == "stats"
        )));
        assert_eq!(r.code_block_plugin("wordstats"), Some("word-stats"));
    }

    #[test]
    fn unknown_permission_is_rejected() {
        let err = serde_json::from_str::<Manifest>(
            r#"{"id":"x","name":"x","version":"1","permissions":["fs:root"]}"#,
        )
        .unwrap_err();
        assert!(err.to_string().contains("unknown variant"), "{err}");
    }

    #[test]
    fn new_contributions_fold_and_validate() {
        let manifest: Manifest = serde_json::from_str(
            r#"{
              "id": "demo", "name": "演示", "version": "0.1.0",
              "permissions": ["editor:write"],
              "contributes": {
                "commands": [{"id": "go", "title": "走",
                              "when": "view == 'markdown' && mode != 'reading'"}],
                "ribbon": [{"icon": "quote", "tooltip": "演示", "command": "go",
                            "when": "hasActiveNote"}],
                "snippets": [{"id": "q", "name": "引用", "trigger": ";quote",
                              "body": "> $0"}],
                "keybindings": [{"command": "go", "key": "mod+shift+u",
                                 "when": "editorHasSelection"}],
                "localizations": {
                  "zh": {"title": "演示"},
                  "en": {"title": "Demo", "only-en": "EN"}
                }
              }
            }"#,
        )
        .unwrap();
        manifest.validate("0.1.0").unwrap();
        let r = build_registry_with(PluginOptions::default(), &[manifest]);
        assert_eq!(r.snippets.len(), 1);
        assert_eq!(r.snippets[0].trigger, ";quote");
        assert_eq!(r.keybindings.len(), 1);
        assert_eq!(
            r.commands
                .iter()
                .find(|c| c.plugin_id == "demo")
                .unwrap()
                .when
                .as_deref(),
            Some("view == 'markdown' && mode != 'reading'")
        );
        let tables = &r.localizations[0].1;
        assert_eq!(localize(tables, "zh", "title"), "演示");
        assert_eq!(localize(tables, "en", "title"), "Demo");
        assert_eq!(localize(tables, "zh", "only-en"), "EN"); // en fallback
        assert_eq!(localize(tables, "en", "missing"), "missing");
    }

    #[test]
    fn contribution_validation_rejects_bad_shapes() {
        let base = |contributes: &str, perms: &str| -> Manifest {
            serde_json::from_str(&format!(
                r#"{{"id":"demo","name":"演示","version":"0.1.0",
                    "permissions":[{perms}],"contributes":{contributes}}}"#
            ))
            .unwrap()
        };
        // Snippets without editor:write.
        let m = base(
            r#"{"snippets":[{"id":"q","name":"引用","trigger":";q","body":"> $0"}]}"#,
            "",
        );
        assert!(m.validate("0.1.0").unwrap_err().contains("editor:write"));
        // Duplicate trigger.
        let m = base(
            r#"{"snippets":[
                {"id":"a","name":"A","trigger":";q","body":"x"},
                {"id":"b","name":"B","trigger":";q","body":"y"}]}"#,
            r#""editor:write""#,
        );
        assert!(m.validate("0.1.0").unwrap_err().contains("trigger 重复"));
        // Keybinding to undeclared command / bad key.
        let m = base(
            r#"{"keybindings":[{"command":"nope","key":"mod+shift+u"}]}"#,
            "",
        );
        assert!(m.validate("0.1.0").unwrap_err().contains("未声明的命令"));
        let m = base(
            r#"{"commands":[{"id":"go","title":"走"}],
                "keybindings":[{"command":"go","key":"u"}]}"#,
            "",
        );
        assert!(m.validate("0.1.0").unwrap_err().contains("key 不合法"));
        // when syntax error anywhere refuses load.
        let m = base(
            r#"{"commands":[{"id":"go","title":"走","when":"view =="}]}"#,
            "",
        );
        assert!(m.validate("0.1.0").unwrap_err().contains("when 不合法"));
    }

    #[test]
    fn api_version_policy() {
        let base = |api: Option<&str>| -> Manifest {
            let field = api
                .map(|v| format!(r#","apiVersion":"{v}""#))
                .unwrap_or_default();
            serde_json::from_str(&format!(
                r#"{{"id":"demo","name":"演示","version":"0.1.0"{field}}}"#
            ))
            .unwrap()
        };
        // Missing = pre-contract plugin, treated as the floor.
        assert!(base(None).validate("0.1.0").is_ok());
        // Current contract version runs.
        let (a, b) = crate::contract_gen::API_VERSION_CURRENT;
        assert!(base(Some(&format!("{a}.{b}"))).validate("0.1.0").is_ok());
        // Higher minor: uses methods this host does not have yet.
        let err = base(Some(&format!("{a}.{}", b + 1)))
            .validate("0.1.0")
            .unwrap_err();
        assert!(
            err.contains("apiVersion") && err.contains("升级 ObNote"),
            "{err}"
        );
        // Different major (too new or too old) refused.
        let err = base(Some(&format!("{}.0", a + 1)))
            .validate("0.1.0")
            .unwrap_err();
        assert!(err.contains("主版本不同"), "{err}");
        // Malformed refused with the expected shape.
        for bad in ["1", "v1.0", "1.0.0", "x.y", ""] {
            let err = base(Some(bad)).validate("0.1.0").unwrap_err();
            assert!(err.contains("格式不合法"), "{bad}: {err}");
        }
    }

    #[test]
    fn contract_json_matches_generated_tables() {
        // docs/contract.json is the single source of truth; the
        // generated Rust table (and, via gen-contract.py --check in
        // the gate, d.ts/SDK/schema/mock) must not drift from it.
        // This test keeps CI honest even where the gate script's
        // python check does not run.
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/contract.json");
        let contract: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let methods = contract["methods"].as_array().unwrap();
        let names: Vec<&str> = methods
            .iter()
            .map(|m| m["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, crate::contract_gen::HOST_METHODS);
        for m in methods {
            let expected = m["permission"].as_str();
            for name in std::iter::once(m["name"].as_str().unwrap()).chain(
                m["aliases"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|a| a.as_str().unwrap()),
            ) {
                let got = crate::contract_gen::HOST_METHOD_PERMISSIONS
                    .iter()
                    .find(|(n, _)| *n == name)
                    .unwrap_or_else(|| panic!("生成表缺方法 {name}"))
                    .1
                    .map(|p| p.as_str());
                assert_eq!(got, expected, "{name} 权限与 contract 不一致");
            }
            assert!(
                !m["zh"].as_str().unwrap().is_empty(),
                "{} 缺中文说明",
                m["name"]
            );
        }
        let declarative: Vec<&str> = methods
            .iter()
            .filter(|m| m["declarative"].as_bool() == Some(true))
            .map(|m| m["name"].as_str().unwrap())
            .collect();
        assert_eq!(declarative, crate::contract_gen::DECLARATIVE_HOST_METHODS);
        let events: Vec<(&str, &str)> = contract["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                (
                    e["name"].as_str().unwrap(),
                    e["permission"].as_str().unwrap(),
                )
            })
            .collect();
        let generated: Vec<(&str, &str)> = crate::contract_gen::EVENT_PERMISSIONS
            .iter()
            .map(|(n, p)| (*n, p.as_str()))
            .collect();
        assert_eq!(events, generated);
        let components: Vec<(&str, &str)> = contract["components"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| (c["name"].as_str().unwrap(), c["type"].as_str().unwrap()))
            .collect();
        assert_eq!(components, crate::contract_gen::COMPONENTS);
        assert!(components.contains(&("Calendar", "calendar")));
        let fmt = |(a, b): (u32, u32)| format!("{a}.{b}");
        assert_eq!(
            contract["apiVersion"]["current"].as_str().unwrap(),
            fmt(crate::contract_gen::API_VERSION_CURRENT)
        );
        assert_eq!(
            contract["apiVersion"]["minSupported"].as_str().unwrap(),
            fmt(crate::contract_gen::API_VERSION_MIN_SUPPORTED)
        );
        // Every shipped example declares an apiVersion the host
        // runs (minSupported..=current): older declarations prove
        // 1.x backward compatibility, block-outline declares 1.1.
        let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/plugins");
        let mut count = 0;
        for entry in std::fs::read_dir(examples).unwrap().flatten() {
            let manifest_path = entry.path().join("manifest.json");
            if !manifest_path.is_file() {
                continue;
            }
            count += 1;
            let manifest: Manifest =
                serde_json::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
            let declared = manifest
                .api_version
                .as_deref()
                .unwrap_or_else(|| panic!("{} 未声明 apiVersion", manifest_path.display()));
            let mut parts = declared.split('.');
            let declared = (
                parts.next().unwrap().parse::<u32>().unwrap(),
                parts.next().unwrap().parse::<u32>().unwrap(),
            );
            assert!(
                declared >= crate::contract_gen::API_VERSION_MIN_SUPPORTED
                    && declared <= crate::contract_gen::API_VERSION_CURRENT,
                "{} apiVersion {declared:?} 超出宿主支持范围",
                manifest_path.display()
            );
            manifest.validate("9999.0.0").unwrap();
        }
        assert_eq!(count, 11, "TSX 示例数量变化时同步更新本断言");
    }
}

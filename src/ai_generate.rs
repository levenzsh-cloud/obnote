//! AI-generated declarative plugins + .base views (P4).
//!
//! Pipeline: natural-language description → package JSON (real
//! provider, or deterministic Mock templates offline) → static
//! validation (schema / permission minimization / action whitelist,
//! see [`crate::declarative::validate_package`]) → dry-run trial
//! (writes captured as effects, never applied; ai.complete mocked) →
//! user reviews permissions → install into `.obnote/plugins/<id>/`
//! **disabled**; enabling goes through the existing approval flow.
//! A validation failure gets one AI repair round with the error fed
//! back. Generated code is never executed — declarative packages are
//! data interpreted by the host.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::ai::{self, AiConfig, ChatMessage, ProviderKind};
use crate::declarative::{self, DeclarativePlugin, PluginDef};
use crate::plugin::Manifest;
use crate::plugin_host::{Effect, HostContext};

#[derive(Debug, Clone)]
pub struct GeneratedPackage {
    pub manifest: Manifest,
    pub plugin_json: String,
    pub def: PluginDef,
    /// True when produced by Mock templates (offline demo).
    pub mock: bool,
}

#[derive(Debug, Clone, Default)]
pub struct TrialReport {
    /// Human-readable lines: what ran, what it would do.
    pub lines: Vec<String>,
    /// First view's rendered schema (preview in the UI).
    pub preview_schema: Option<Value>,
    pub ok: bool,
}

fn slug_id(description: &str) -> String {
    let hash = crate::vaultfs::content_hash(description.as_bytes()) as u32;
    format!("ai.plugin-{hash:06x}")
}

fn display_name(description: &str) -> String {
    let name: String = description.trim().chars().take(16).collect();
    if name.is_empty() {
        "AI 生成插件".into()
    } else {
        name
    }
}

// ---------------------------------------------------------------------------
// Mock templates (offline, deterministic, always valid packages)
// ---------------------------------------------------------------------------

fn mock_package(description: &str) -> (Value, Value) {
    let id = slug_id(description);
    let name = display_name(description);
    let desc = description.to_string();
    let manifest = |permissions: Value, commands: Value, views: Value| {
        json!({
            "id": id, "name": name, "version": "0.1.0",
            "author": "AI 生成（Mock）", "description": desc,
            "kind": "declarative", "permissions": permissions,
            "contributes": {
                "commands": commands,
                "ribbon": [{"icon": "sparkles", "tooltip": name,
                            "command": "view:main"}],
                "views": views,
            }
        })
    };
    let view = json!([{"id": "main", "title": name, "icon": "sparkles",
                       "placement": "sidebar"}]);

    if ["统计", "字数", "计数"].iter().any(|k| description.contains(k)) {
        return (
            manifest(
                json!(["vault:read"]),
                json!([{"id": "stats", "title": "查看统计"}]),
                view,
            ),
            json!({
                "commands": {"stats": {"actions": [
                    {"call": "vault.listNotes", "as": "notes"},
                    {"notice": "Vault 共 {{notes.notes.length}} 篇笔记"},
                    {"openView": "main"}
                ]}},
                "views": {"main": {
                    "actions": [
                        {"call": "vault.listNotes", "as": "notes"},
                        {"forEach": "{{notes.notes}}", "as": "n", "do": [],
                         "collect": "rows",
                         "value": {"label": "{{n.title}}",
                                   "hint": "{{n.wordCount}} 字"}}
                    ],
                    "schema": {"type": "column", "children": [
                        {"type": "heading", "text": "Vault 统计"},
                        {"type": "text", "muted": true,
                         "text": "共 {{notes.notes.length}} 篇笔记"},
                        {"type": "list", "items": "{{rows}}"}
                    ]}
                }}
            }),
        );
    }
    if ["待办", "任务", "项目", "看板", "状态"].iter().any(|k| description.contains(k)) {
        return (
            manifest(
                json!(["vault:read"]),
                json!([{"id": "open", "title": "打开清单"}]),
                view,
            ),
            json!({
                "commands": {"open": {"actions": [{"openView": "main"}]}},
                "views": {"main": {
                    "actions": [
                        {"call": "data.query",
                         "params": {"filter": "status != \"已完成\""},
                         "as": "rows", "optional": true},
                        {"forEach": "{{rows.notes}}", "as": "n", "do": [],
                         "collect": "items",
                         "value": {"label": "{{n.title}}",
                                   "hint": "{{n.properties.status}}"}}
                    ],
                    "schema": {"type": "column", "children": [
                        {"type": "heading", "text": "进行中"},
                        {"type": "text", "muted": true,
                         "text": "{{items.length}} 项未完成"},
                        {"type": "list", "items": "{{items}}"}
                    ]}
                }}
            }),
        );
    }
    if ["日记", "每日", "今天"].iter().any(|k| description.contains(k)) {
        return (
            manifest(
                json!(["vault:write"]),
                json!([{"id": "today", "title": "新建今日记录"}]),
                view,
            ),
            json!({
                "commands": {"today": {"actions": [
                    {"call": "vault.createNote",
                     "params": {"path": "日记/{{today}}.md",
                                "content": "# {{today}}\n\n## 记录\n\n- \n"},
                     "optional": true},
                    {"notice": "已提议创建 日记/{{today}}.md（已存在则跳过）"}
                ]}},
                "views": {"main": {
                    "schema": {"type": "column", "children": [
                        {"type": "heading", "text": "每日记录"},
                        {"type": "text", "muted": true,
                         "text": "今天是 {{today}}，运行命令新建今日记录。"},
                        {"type": "button", "text": "新建今日记录",
                         "event": "create", "variant": "primary"}
                    ]}
                }},
                "events": {"create": {"actions": [
                    {"call": "vault.createNote",
                     "params": {"path": "日记/{{today}}.md",
                                "content": "# {{today}}\n\n## 记录\n\n- \n"},
                     "optional": true},
                    {"notice": "已提议创建 日记/{{today}}.md"}
                ]}}
            }),
        );
    }
    if ["总结", "摘要", "改写", "翻译"].iter().any(|k| description.contains(k)) {
        return (
            manifest(
                json!(["editor:read", "ai:invoke"]),
                json!([{"id": "run", "title": "AI 处理选区"}]),
                view,
            ),
            json!({
                "commands": {"run": {"actions": [
                    {"call": "editor.getSelection", "as": "sel"},
                    {"if": "sel.text == \"\"",
                     "then": [{"notice": "请先在编辑器中选中文本"}],
                     "else": [
                        {"call": "ai.complete",
                         "params": {"prompt": "请处理以下文本（总结/改写）：\n{{sel.text}}"},
                         "as": "out"},
                        {"notice": "{{out.text}}"}
                     ]}
                ]}},
                "views": {"main": {
                    "schema": {"type": "column", "children": [
                        {"type": "heading", "text": "AI 选区助手"},
                        {"type": "text", "muted": true,
                         "text": "选中文本后运行命令，AI 结果以通知呈现。"}
                    ]}
                }}
            }),
        );
    }
    // Generic: note browser.
    (
        manifest(
            json!(["vault:read"]),
            json!([{"id": "open", "title": "打开"}]),
            view,
        ),
        json!({
            "commands": {"open": {"actions": [{"openView": "main"}]}},
            "views": {"main": {
                "actions": [
                    {"call": "vault.listNotes", "as": "notes"},
                    {"forEach": "{{notes.notes}}", "as": "n", "do": [],
                     "collect": "rows",
                     "value": {"label": "{{n.title}}", "hint": "{{n.path}}"}}
                ],
                "schema": {"type": "column", "children": [
                    {"type": "heading", "text": name},
                    {"type": "list", "items": "{{rows}}"}
                ]}
            }}
        }),
    )
}

// ---------------------------------------------------------------------------
// Real-provider generation
// ---------------------------------------------------------------------------

const GENERATE_SYSTEM: &str = "你是 ObNote 声明式插件生成器。只输出一个 JSON 对象，不要解释、不要代码围栏：\
{\"manifest\": {...}, \"plugin\": {...}}。\
manifest 字段：id（小写字母/数字/-_.，以 ai. 开头）、name、version \"0.1.0\"、description、\
kind 固定 \"declarative\"、permissions 数组（只能从 vault:read/vault:write/editor:read/editor:write/ai:invoke 中选，\
且必须与动作实际需要的权限完全一致，多一个少一个都会被拒绝）、\
contributes {commands:[{id,title}], ribbon:[{icon:\"sparkles\",tooltip,command:\"view:main\"}], \
views:[{id:\"main\",title,icon:\"sparkles\",placement:\"sidebar\"}]}。\
plugin 字段：commands {id:{actions:[步骤]}}, views {main:{actions:[步骤], schema:{...}}}。\
步骤只能是：{\"call\": host方法, \"params\": {...}, \"as\": \"变量名\"}、{\"set\":\"名\",\"value\":值}、\
{\"notice\":\"模板\"}、{\"openView\":\"main\"}、{\"if\":\"表达式\",\"then\":[...],\"else\":[...]}、\
{\"forEach\":\"{{变量}}\",\"as\":\"item\",\"do\":[...],\"collect\":\"rows\",\"value\":模板}、{\"return\":值}。\
host 方法白名单：vault.listNotes/vault.readNote/vault.createNote/vault.updateNote/vault.deleteNote/vault.renameNote/vault.search/data.query/data.getProperties/\
data.setProperty/editor.getActiveNote/editor.getSelection/editor.insertText/editor.replaceSelection/editor.setCursor/ui.notice/ui.setStatusBar/ui.openNote/ui.openView/ui.setViewTitle/\
storage.get/storage.set/net.fetch/clipboard.read/clipboard.write/ai.complete/log。权限映射：vault.listNotes/readNote/search/data.query/data.getProperties=vault:read；vault.deleteNote/renameNote=vault:write；net.fetch=network（manifest 需 networkDomains 限定域名）；clipboard.read/write=clipboard；\
vault.createNote/updateNote/data.setProperty=vault:write；editor.getActiveNote/getSelection=editor:read；\
editor.insertText=editor:write；ai.complete=ai:invoke；ui/storage/log 无需权限。\
模板 {{变量.字段}}、{{变量.length}}、{{today}}；整串模板保留类型。\
schema 节点 type 只能是 column/row/card/heading/text/badge/divider/progress/button/toggle/input/textarea/select/list/table，\
children/items/rows 用模板填充。vault.listNotes 结果为 {notes:[{path,title,wordCount,tags}]}；\
data.query 结果为 {notes:[{path,title,tags,properties}]}。";

fn extract_json(text: &str) -> Result<Value, String> {
    let trimmed = text.trim();
    let trimmed = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .map(|t| t.trim().trim_end_matches("```").trim())
        .unwrap_or(trimmed);
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        return Ok(value);
    }
    // Fall back to the outermost {...} span.
    let start = trimmed.find('{').ok_or("AI 回复中没有 JSON")?;
    let end = trimmed.rfind('}').ok_or("AI 回复中没有 JSON")?;
    serde_json::from_str(&trimmed[start..=end])
        .map_err(|e| format!("AI 生成的 JSON 解析失败：{e}"))
}

fn package_from_value(value: &Value, mock: bool) -> Result<GeneratedPackage, String> {
    let manifest_value = value
        .get("manifest")
        .ok_or("生成结果缺少 manifest")?
        .clone();
    let plugin_value = value.get("plugin").ok_or("生成结果缺少 plugin")?.clone();
    let manifest: Manifest = serde_json::from_value(manifest_value)
        .map_err(|e| format!("manifest 解析失败：{e}"))?;
    let plugin_json =
        serde_json::to_string_pretty(&plugin_value).map_err(|e| e.to_string())?;
    let def = declarative::validate_package(&manifest, &plugin_json)?;
    Ok(GeneratedPackage {
        manifest,
        plugin_json,
        def,
        mock,
    })
}

/// Generate a package from a description. Mock provider → templates;
/// real provider → one generation + at most one repair round.
pub fn generate_package(
    config: &AiConfig,
    description: &str,
) -> Result<GeneratedPackage, String> {
    let description = description.trim();
    if description.is_empty() {
        return Err("请先描述想要的插件".into());
    }
    if config.provider == ProviderKind::Mock {
        let (manifest, plugin) = mock_package(description);
        return package_from_value(&json!({"manifest": manifest, "plugin": plugin}), true);
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let mut messages = vec![
        ChatMessage::new("system", GENERATE_SYSTEM),
        ChatMessage::new("user", format!("插件需求：{description}")),
    ];
    let mut last_err = String::new();
    for attempt in 0..2 {
        let outcome = ai::complete(config, &messages, &cancel)
            .map_err(|e| e.describe())?;
        match extract_json(&outcome.text)
            .and_then(|v| package_from_value(&v, false))
        {
            Ok(package) => return Ok(package),
            Err(err) => {
                last_err = err.clone();
                if attempt == 0 {
                    // One repair round: feed the validation error back.
                    messages.push(ChatMessage::new("assistant", outcome.text));
                    messages.push(ChatMessage::new(
                        "user",
                        format!("校验失败：{err}。请修正后重新只输出完整 JSON。"),
                    ));
                }
            }
        }
    }
    Err(format!("AI 生成的插件未通过校验（已尝试修复一轮）：{last_err}"))
}

/// Dry-run every entry: commands, views, code blocks, settings page.
/// Writes are captured as effects and reported, never applied;
/// ai.complete returns mock text. `ctx` should be a realistic snapshot.
pub fn trial_run(
    vault_root: &Path,
    package: &GeneratedPackage,
    ctx: HostContext,
) -> TrialReport {
    let mut report = TrialReport::default();
    let dir = vault_root
        .join(".obnote")
        .join("plugins")
        .join(&package.manifest.id);
    let mut plugin = DeclarativePlugin::from_package(
        vault_root,
        &dir,
        package.manifest.clone(),
        package.def.clone(),
    );
    let mut run = |report: &mut TrialReport,
                   label: &str,
                   export: &str,
                   payload: Value|
     -> Option<Value> {
        match plugin.call_json_dry(export, &payload, ctx.clone(), true) {
            Ok((value, effects)) => {
                report.lines.push(format!("✓ {label} 试运行通过"));
                for effect in &effects {
                    report.lines.push(match effect {
                        Effect::Notice(m) => format!("  通知：{m}"),
                        Effect::CreateNote { path, .. } => {
                            format!("  将新建笔记 {path}（试运行未落盘）")
                        }
                        Effect::UpdateNote { path, .. } => {
                            format!("  将修改笔记 {path}（试运行未落盘）")
                        }
                        Effect::InsertText(_) => "  将向编辑器插入文本".into(),
                        Effect::SetStatus(t) => format!("  状态栏：{t}"),
                        Effect::Log(m) => format!("  日志：{m}"),
                        Effect::DeleteNote { path } => {
                            format!("  将删除笔记 {path}（移入 .trash，试运行未执行）")
                        }
                        Effect::RenameNote { from, to } => {
                            format!("  将重命名 {from} → {to}（试运行未执行）")
                        }
                        Effect::ReplaceSelection(_) => "  将替换选区".into(),
                        Effect::SetCursor { .. } => "  将移动光标".into(),
                        Effect::OpenNote { path, .. } => format!("  将打开 {path}"),
                        Effect::OpenView { view_id } => format!("  将打开视图 {view_id}"),
                        Effect::SetViewTitle { title, .. } => {
                            format!("  将设置视图标题「{title}」")
                        }
                        Effect::ClipboardWrite(_) => "  将写入剪贴板".into(),
                    });
                }
                Some(value)
            }
            Err(err) => {
                report.lines.push(format!("✗ {label} 试运行失败：{err}"));
                None
            }
        }
    };
    for cmd in &package.manifest.contributes.commands {
        run(
            &mut report,
            &format!("命令 {}", cmd.title),
            "obnote_on_command",
            json!({"commandId": cmd.id}),
        );
    }
    for view in &package.manifest.contributes.views {
        let schema = run(
            &mut report,
            &format!("视图 {}", view.title),
            "obnote_on_view_render",
            json!({"viewId": view.id}),
        );
        if report.preview_schema.is_none() {
            report.preview_schema = schema;
        }
    }
    for cb in &package.manifest.contributes.code_block_processors {
        run(
            &mut report,
            &format!("代码块 {}", cb.language),
            "obnote_on_code_block",
            json!({"language": cb.language, "source": "示例输入"}),
        );
    }
    if package.manifest.contributes.settings_page {
        run(
            &mut report,
            "设置页",
            "obnote_on_view_render",
            json!({"viewId": "__settings"}),
        );
    }
    report.ok = !report.lines.iter().any(|l| l.starts_with('✗'));
    report
}

/// Install a validated package into the vault, disabled. Refuses to
/// overwrite an existing plugin id.
pub fn install_package(vault_root: &Path, package: &GeneratedPackage) -> Result<(), String> {
    let id = &package.manifest.id;
    let dir = vault_root.join(".obnote").join("plugins").join(id);
    if dir.exists() {
        return Err(format!("插件 {id} 已存在，先卸载再安装"));
    }
    let manifest_json =
        serde_json::to_string_pretty(&package.manifest).map_err(|e| e.to_string())?;
    crate::vaultfs::atomic_write(
        vault_root,
        &format!(".obnote/plugins/{id}/manifest.json"),
        manifest_json.as_bytes(),
    )?;
    crate::vaultfs::atomic_write(
        vault_root,
        &format!(".obnote/plugins/{id}/plugin.json"),
        package.plugin_json.as_bytes(),
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// AI-generated .base database views
// ---------------------------------------------------------------------------

fn mock_base_yaml(description: &str) -> String {
    let folder = if description.contains("项目") {
        "项目"
    } else if description.contains("日记") {
        "日记"
    } else {
        ""
    };
    let mut yaml = String::new();
    if !folder.is_empty() {
        yaml.push_str(&format!(
            "filters:\n  and:\n    - file.inFolder(\"{folder}\")\n"
        ));
    }
    yaml.push_str(
        "formulas:\n  remaining: \"(date(due) - today()).days\"\n\
         properties:\n  status:\n    displayName: 状态\n  priority:\n    displayName: 优先级\n  due:\n    displayName: 截止\n  formula.remaining:\n    displayName: 剩余天数\n\
         views:\n  - type: table\n    name: 表格\n    order: [file.name, status, priority, due, formula.remaining]\n    sort:\n      - property: priority\n        direction: ASC\n",
    );
    if ["看板", "状态", "board"].iter().any(|k| description.contains(k)) {
        yaml.push_str(
            "  - type: board\n    name: 看板\n    groupBy: status\n    order: [file.name, priority, due]\n",
        );
    }
    yaml
}

const BASE_SYSTEM: &str = "你是 ObNote .base 数据库视图生成器。只输出 YAML，不要解释、不要围栏。\
支持：filters（and/or/not 列表，表达式如 file.inFolder(\"项目\")、file.hasTag(\"x\")、status == \"进行中\"）、\
formulas {名: 表达式}、properties {属性: {displayName: 显示名}}、\
views [{type: table|board, name, order: [file.name, 属性..., formula.名], \
sort: [{property, direction: ASC|DESC}], groupBy: 属性}]。";

/// Generate + validate a .base definition. Returns the YAML text;
/// the caller previews it and writes only after user confirmation.
pub fn generate_base(config: &AiConfig, description: &str) -> Result<(String, bool), String> {
    let description = description.trim();
    if description.is_empty() {
        return Err("请先描述想要的数据库视图".into());
    }
    if config.provider == ProviderKind::Mock {
        let yaml = mock_base_yaml(description);
        crate::base::parse_base(&yaml)?;
        return Ok((yaml, true));
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let mut messages = vec![
        ChatMessage::new("system", BASE_SYSTEM),
        ChatMessage::new("user", format!("数据库视图需求：{description}")),
    ];
    let mut last_err = String::new();
    for attempt in 0..2 {
        let outcome = ai::complete(config, &messages, &cancel).map_err(|e| e.describe())?;
        let yaml = outcome
            .text
            .trim()
            .trim_start_matches("```yaml")
            .trim_start_matches("```")
            .trim_end_matches("```")
            .trim()
            .to_string();
        match crate::base::parse_base(&yaml) {
            Ok(def) if !def.views.is_empty() => return Ok((yaml, false)),
            Ok(_) => last_err = "生成的 .base 没有可用视图".into(),
            Err(err) => last_err = err,
        }
        if attempt == 0 {
            messages.push(ChatMessage::new("assistant", outcome.text));
            messages.push(ChatMessage::new(
                "user",
                format!("校验失败：{last_err}。请修正后重新只输出 YAML。"),
            ));
        }
    }
    Err(format!("AI 生成的 .base 未通过校验（已尝试修复一轮）：{last_err}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin_host::NoteInfo;

    fn temp_vault(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("obnote-gen-test-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn mock_generation_trial_and_install() {
        let dir = temp_vault("mock");
        std::fs::write(dir.join("a.md"), "# A\n").unwrap();
        let config = AiConfig::default(); // Mock
        for description in [
            "统计 Vault 字数",
            "项目待办清单",
            "每日日记记录",
            "总结选中的文本",
            "随便一个工具",
        ] {
            let package = generate_package(&config, description).unwrap();
            assert!(package.mock);
            assert_eq!(package.manifest.kind, crate::plugin::PluginKind::Declarative);
            let ctx = HostContext {
                notes: vec![NoteInfo {
                    path: "a.md".into(),
                    title: "A".into(),
                    word_count: 5,
                    tags: vec![],
                }],
                ..Default::default()
            };
            let trial = trial_run(&dir, &package, ctx);
            assert!(trial.ok, "{description}: {:?}", trial.lines);
            assert!(trial.preview_schema.is_some());
            // Trial must not write note files.
            assert!(!dir.join("日记").exists());
        }
        // Install: disabled package on disk, discovery sees it clean.
        let package = generate_package(&config, "统计 Vault 字数").unwrap();
        install_package(&dir, &package).unwrap();
        assert!(install_package(&dir, &package).is_err(), "no overwrite");
        let discovered = crate::plugin_host::discover(&dir);
        let entry = discovered
            .iter()
            .find(|d| d.id() == package.manifest.id)
            .expect("discovered");
        assert!(entry.error.is_none(), "{:?}", entry.error);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bad_packages_rejected() {
        // Permission overreach.
        let (mut manifest, plugin) = mock_package("统计字数");
        manifest["permissions"] = json!(["vault:read", "vault:write", "network"]);
        assert!(package_from_value(&json!({"manifest": manifest, "plugin": plugin}), true).is_err());
        // Unknown host method.
        let (manifest, mut plugin) = mock_package("统计字数");
        plugin["commands"]["stats"]["actions"][0]["call"] = json!("os.exec");
        assert!(package_from_value(&json!({"manifest": manifest, "plugin": plugin}), true).is_err());
        // Unknown schema node.
        let (manifest, mut plugin) = mock_package("统计字数");
        plugin["views"]["main"]["schema"]["children"][0]["type"] = json!("iframe");
        assert!(package_from_value(&json!({"manifest": manifest, "plugin": plugin}), true).is_err());
    }

    #[test]
    fn mock_base_generation_validates() {
        let (yaml, mock) = generate_base(&AiConfig::default(), "项目看板，按状态分组").unwrap();
        assert!(mock);
        let def = crate::base::parse_base(&yaml).unwrap();
        assert_eq!(def.views.len(), 2);
    }
}

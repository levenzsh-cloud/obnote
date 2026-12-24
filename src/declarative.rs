//! Declarative plugin runtime (P4): `kind: "declarative"` packages.
//!
//! INTERNAL COMPATIBILITY TRACK: TSX is the only public plugin
//! track. Declarative left the public surface (no scaffold, no market
//! new installs, no SDK promotion); this runtime is kept so
//! already-installed declarative plugins keep running unchanged,
//! with the same security model (restricted mode, per-permission
//! approval/revocation, signing, network fence). Do not build new
//! public features on it.
//!
//! A declarative plugin is data, not code: `manifest.json` (same
//! contributes/permissions contract as TSX plugins) + `plugin.json`
//! describing behavior as an action DSL the host interprets:
//!
//! ```json
//! {
//!   "commands": { "hello": { "actions": [
//!     {"call": "vault.listNotes", "as": "notes"},
//!     {"notice": "共 {{notes.notes.length}} 篇笔记"},
//!     {"openView": "main"}
//!   ]}},
//!   "views": { "main": {
//!     "actions": [{"call": "data.query", "params": {"tag": "项目"}, "as": "rows"}],
//!     "schema": {"type": "column", "children": [
//!       {"type": "heading", "text": "项目"},
//!       {"type": "list", "items": "{{rows.notes}}"}
//!     ]}
//!   }},
//!   "codeBlocks": { "mylang": { "schema": {"type": "text", "text": "{{input.source}}"} } },
//!   "settingsPage": { "schema": {"type": "text", "text": "设置"} },
//!   "events": { "refresh": { "actions": [ ... ] } }
//! }
//! ```
//!
//! Steps: `call` (host API, whitelist + per-call permission recheck via
//! the same dispatch TSX plugins use), `set`, `notice`, `openView`,
//! `if`/`then`/`else`, `forEach`/`do`/`collect`, `return`. Templates
//! `{{expr}}` read variables; a whole-string template preserves the
//! value's JSON type. No eval, no loops beyond bounded forEach, step
//! budget enforced.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::plugin::{Manifest, Permission, PluginKind};
use crate::plugin_host::{
    required_permission, DiscoveredPlugin, Effect, HostContext, HostSession, PluginGrants,
};

/// Host methods a declarative plugin may call. Deliberately the same
/// surface as TSX plugins minus nothing — permission recheck is what
/// gates them, and validation computes the minimal permission set.
pub const HOST_METHODS: &[&str] = &[
    "vault.listNotes",
    "vault.readNote",
    "vault.createNote",
    "vault.updateNote",
    "vault.deleteNote",
    "vault.renameNote",
    "vault.search",
    "data.query",
    "data.getProperties",
    "data.setProperty",
    "editor.getActiveNote",
    "editor.getSelection",
    "editor.insertText",
    "editor.replaceSelection",
    "editor.setCursor",
    "ui.notice",
    "ui.setStatusBar",
    "ui.openNote",
    "ui.openView",
    "ui.setViewTitle",
    "storage.get",
    "storage.set",
    "net.fetch",
    "clipboard.read",
    "clipboard.write",
    "ai.complete",
    "i18n.t",
    "log",
];

pub const SCHEMA_TYPES: &[&str] = &[
    "column", "row", "card", "heading", "text", "badge", "divider", "progress", "button", "toggle",
    "input", "textarea", "select", "list", "table",
];

const MAX_STEPS: usize = 500;
const MAX_FOREACH: usize = 500;
const MAX_PACKAGE_BYTES: usize = 512 * 1024;

// ---------------------------------------------------------------------------
// Package definition + validation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct EntryDef {
    pub actions: Vec<Value>,
    pub schema: Option<Value>,
}

#[derive(Debug, Clone, Default)]
pub struct PluginDef {
    pub commands: BTreeMap<String, EntryDef>,
    pub views: BTreeMap<String, EntryDef>,
    pub code_blocks: BTreeMap<String, EntryDef>,
    pub settings_page: Option<EntryDef>,
    pub events: BTreeMap<String, EntryDef>,
}

fn parse_entry(value: &Value, what: &str) -> Result<EntryDef, String> {
    let obj = value
        .as_object()
        .ok_or_else(|| format!("{what} 必须是对象"))?;
    let actions = match obj.get("actions") {
        None => Vec::new(),
        Some(Value::Array(items)) => items.clone(),
        Some(_) => return Err(format!("{what}.actions 必须是数组")),
    };
    Ok(EntryDef {
        actions,
        schema: obj.get("schema").cloned(),
    })
}

fn parse_entries(
    root: &Map<String, Value>,
    key: &str,
) -> Result<BTreeMap<String, EntryDef>, String> {
    let mut out = BTreeMap::new();
    if let Some(value) = root.get(key) {
        let obj = value
            .as_object()
            .ok_or_else(|| format!("plugin.json.{key} 必须是对象"))?;
        for (id, entry) in obj {
            out.insert(id.clone(), parse_entry(entry, &format!("{key}.{id}"))?);
        }
    }
    Ok(out)
}

pub fn parse_plugin_def(text: &str) -> Result<PluginDef, String> {
    if text.len() > MAX_PACKAGE_BYTES {
        return Err("plugin.json 超过 512KB 上限".into());
    }
    let value: Value =
        serde_json::from_str(text).map_err(|e| format!("plugin.json 解析失败：{e}"))?;
    let root = value
        .as_object()
        .ok_or_else(|| "plugin.json 顶层必须是对象".to_string())?;
    for key in root.keys() {
        if !["commands", "views", "codeBlocks", "settingsPage", "events"].contains(&key.as_str()) {
            return Err(format!("plugin.json 未知顶层键 {key}"));
        }
    }
    Ok(PluginDef {
        commands: parse_entries(root, "commands")?,
        views: parse_entries(root, "views")?,
        code_blocks: parse_entries(root, "codeBlocks")?,
        settings_page: match root.get("settingsPage") {
            None => None,
            Some(v) => Some(parse_entry(v, "settingsPage")?),
        },
        events: parse_entries(root, "events")?,
    })
}

/// Validate every step recursively; collect host methods used.
fn validate_steps(steps: &[Value], methods: &mut Vec<String>, depth: usize) -> Result<(), String> {
    if depth > 8 {
        return Err("动作嵌套过深（>8）".into());
    }
    if steps.len() > MAX_STEPS {
        return Err(format!("动作步数超过 {MAX_STEPS} 上限"));
    }
    for (i, step) in steps.iter().enumerate() {
        let obj = step
            .as_object()
            .ok_or_else(|| format!("第 {} 步必须是对象", i + 1))?;
        if let Some(call) = obj.get("call") {
            let method = call
                .as_str()
                .ok_or_else(|| format!("第 {} 步 call 必须是字符串", i + 1))?;
            if !HOST_METHODS.contains(&method) {
                return Err(format!("动作白名单外 host 方法：{method}"));
            }
            methods.push(method.to_string());
        } else if obj.contains_key("set") {
            if obj.get("set").and_then(|v| v.as_str()).is_none() || !obj.contains_key("value") {
                return Err(format!("第 {} 步 set 需要变量名与 value", i + 1));
            }
        } else if obj.contains_key("notice") || obj.contains_key("openView") {
            // string template, checked at runtime
        } else if obj.contains_key("if") {
            for key in ["then", "else"] {
                if let Some(branch) = obj.get(key) {
                    let branch = branch
                        .as_array()
                        .ok_or_else(|| format!("第 {} 步 {key} 必须是数组", i + 1))?;
                    validate_steps(branch, methods, depth + 1)?;
                }
            }
        } else if obj.contains_key("forEach") {
            let body = obj
                .get("do")
                .and_then(|v| v.as_array())
                .ok_or_else(|| format!("第 {} 步 forEach 需要 do 数组", i + 1))?;
            validate_steps(body, methods, depth + 1)?;
        } else if obj.contains_key("return") {
            if let Some(schema) = obj.get("return") {
                validate_schema(schema, 0)?;
            }
        } else {
            return Err(format!(
                "第 {} 步未知动作（只允许 call/set/notice/openView/if/forEach/return）",
                i + 1
            ));
        }
    }
    Ok(())
}

/// Schema node whitelist + depth/size caps. Template strings are fine
/// anywhere a value is expected.
pub fn validate_schema(node: &Value, depth: usize) -> Result<(), String> {
    if depth > 16 {
        return Err("Schema 嵌套过深（>16）".into());
    }
    match node {
        Value::Object(obj) => {
            if let Some(kind) = obj.get("type") {
                let kind = kind.as_str().unwrap_or("");
                if !kind.is_empty() && !SCHEMA_TYPES.contains(&kind) {
                    return Err(format!("Schema 节点类型不在白名单：{kind}"));
                }
            }
            for value in obj.values() {
                validate_schema(value, depth + 1)?;
            }
            Ok(())
        }
        Value::Array(items) => {
            if items.len() > 500 {
                return Err("Schema 数组过长（>500）".into());
            }
            for item in items {
                validate_schema(item, depth + 1)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Minimal permission set implied by the host methods a package calls.
pub fn required_permissions(def: &PluginDef) -> Result<Vec<Permission>, String> {
    let mut methods = Vec::new();
    let mut check = |entry: &EntryDef| -> Result<(), String> {
        validate_steps(&entry.actions, &mut methods, 0)?;
        if let Some(schema) = &entry.schema {
            validate_schema(schema, 0)?;
        }
        Ok(())
    };
    for entry in def.commands.values() {
        check(entry)?;
    }
    for entry in def.views.values() {
        check(entry)?;
    }
    for entry in def.code_blocks.values() {
        check(entry)?;
    }
    for entry in def.events.values() {
        check(entry)?;
    }
    if let Some(entry) = &def.settings_page {
        check(entry)?;
    }
    let mut perms: Vec<Permission> = Vec::new();
    for method in &methods {
        if let Some(p) = required_permission(method) {
            if !perms.contains(&p) {
                perms.push(p);
            }
        }
    }
    perms.sort();
    Ok(perms)
}

/// Full package validation: manifest kind, contributes ↔ plugin.json
/// consistency, action whitelist, schema whitelist, and permission
/// minimization (manifest may not ask for more than the actions use —
/// this is what makes AI-generated packages safe to approve).
pub fn validate_package(manifest: &Manifest, plugin_json: &str) -> Result<PluginDef, String> {
    if manifest.kind != PluginKind::Declarative {
        return Err("manifest.kind 不是 declarative".into());
    }
    manifest.validate(crate::plugin_host::APP_VERSION)?;
    let def = parse_plugin_def(plugin_json)?;
    for cmd in &manifest.contributes.commands {
        if !def.commands.contains_key(&cmd.id) {
            return Err(format!(
                "manifest 声明了命令 {}，但 plugin.json 没有对应 actions",
                cmd.id
            ));
        }
    }
    for view in &manifest.contributes.views {
        if !def.views.contains_key(&view.id) {
            return Err(format!(
                "manifest 声明了视图 {}，但 plugin.json 没有对应定义",
                view.id
            ));
        }
    }
    for cb in &manifest.contributes.code_block_processors {
        if !def.code_blocks.contains_key(&cb.language) {
            return Err(format!(
                "manifest 声明了代码块 {}，但 plugin.json 没有对应定义",
                cb.language
            ));
        }
    }
    if manifest.contributes.settings_page && def.settings_page.is_none() {
        return Err("manifest 声明了 settingsPage，但 plugin.json 没有定义".into());
    }
    let mut needed = required_permissions(&def)?;
    // Event subscriptions imply their mapped permission even when no
    // action calls a host method needing it.
    for event in &manifest.contributes.events {
        if let Some(p) = crate::plugin::event_permission(event) {
            if !needed.contains(&p) {
                needed.push(p);
            }
        }
    }
    needed.sort();
    let extra: Vec<&str> = manifest
        .permissions
        .iter()
        .filter(|p| !needed.contains(p))
        .map(|p| p.as_str())
        .collect();
    if !extra.is_empty() {
        return Err(format!(
            "权限最小化校验失败：manifest 申请了动作不需要的权限 {}",
            extra.join(", ")
        ));
    }
    let missing: Vec<&str> = needed
        .iter()
        .filter(|p| !manifest.permissions.contains(p))
        .map(|p| p.as_str())
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "manifest 缺少动作需要的权限声明 {}（运行时会被拒绝）",
            missing.join(", ")
        ));
    }
    Ok(def)
}

// ---------------------------------------------------------------------------
// Template / expression evaluation (no eval: paths, literals, arithmetic,
// comparison, boolean logic only)
// ---------------------------------------------------------------------------

pub type Vars = BTreeMap<String, Value>;

fn lookup(vars: &Vars, path: &str) -> Value {
    let mut parts = path.split('.');
    let Some(first) = parts.next() else {
        return Value::Null;
    };
    let mut cur = vars.get(first).cloned().unwrap_or(Value::Null);
    for part in parts {
        cur = match (&cur, part) {
            (Value::Object(map), _) => map.get(part).cloned().unwrap_or(Value::Null),
            (Value::Array(items), "length") => json!(items.len()),
            (Value::Array(items), _) => part
                .parse::<usize>()
                .ok()
                .and_then(|i| items.get(i).cloned())
                .unwrap_or(Value::Null),
            (Value::String(s), "length") => json!(s.chars().count()),
            _ => Value::Null,
        };
    }
    cur
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(_) => true,
    }
}

fn display(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(f) = n.as_f64() {
                if f.fract() == 0. && f.abs() < 1e15 {
                    format!("{}", f as i64)
                } else {
                    format!("{f}")
                }
            } else {
                n.to_string()
            }
        }
        other => other.to_string(),
    }
}

/// Evaluate a small expression: `a.b`, literals, `!x`, `a == b`,
/// `a > 3`, `a + b`, `a && b`, `a contains b`, parentheses.
pub fn eval_expr(vars: &Vars, expr: &str) -> Value {
    let expr = expr.trim();
    // Lowest precedence first: ||, &&, comparisons, +-, */.
    for op in ["||", "&&"] {
        if let Some((l, r)) = split_top(expr, op) {
            let lv = truthy(&eval_expr(vars, l));
            let rv = truthy(&eval_expr(vars, r));
            return json!(if op == "||" { lv || rv } else { lv && rv });
        }
    }
    for op in ["==", "!=", ">=", "<=", ">", "<", " contains "] {
        if let Some((l, r)) = split_top(expr, op) {
            let lv = eval_expr(vars, l);
            let rv = eval_expr(vars, r);
            let result = match op.trim() {
                "==" => display(&lv) == display(&rv),
                "!=" => display(&lv) != display(&rv),
                "contains" => display(&lv).contains(&display(&rv)),
                _ => {
                    let (a, b) = (
                        lv.as_f64().unwrap_or(f64::NAN),
                        rv.as_f64().unwrap_or(f64::NAN),
                    );
                    match op {
                        ">=" => a >= b,
                        "<=" => a <= b,
                        ">" => a > b,
                        _ => a < b,
                    }
                }
            };
            return json!(result);
        }
    }
    for op in ["+", "-"] {
        if let Some((l, r)) = split_top(expr, op) {
            let lv = eval_expr(vars, l);
            let rv = eval_expr(vars, r);
            if op == "+" && (lv.is_string() || rv.is_string()) {
                return json!(format!("{}{}", display(&lv), display(&rv)));
            }
            let (a, b) = (lv.as_f64().unwrap_or(0.), rv.as_f64().unwrap_or(0.));
            return json!(if op == "+" { a + b } else { a - b });
        }
    }
    for op in ["*", "/"] {
        if let Some((l, r)) = split_top(expr, op) {
            let a = eval_expr(vars, l).as_f64().unwrap_or(0.);
            let b = eval_expr(vars, r).as_f64().unwrap_or(0.);
            return json!(if op == "*" {
                a * b
            } else if b == 0. {
                0.
            } else {
                a / b
            });
        }
    }
    if let Some(rest) = expr.strip_prefix('!') {
        return json!(!truthy(&eval_expr(vars, rest)));
    }
    if expr.starts_with('(') && expr.ends_with(')') {
        return eval_expr(vars, &expr[1..expr.len() - 1]);
    }
    if (expr.starts_with('"') && expr.ends_with('"') && expr.len() >= 2)
        || (expr.starts_with('\'') && expr.ends_with('\'') && expr.len() >= 2)
    {
        return json!(&expr[1..expr.len() - 1]);
    }
    match expr {
        "true" => return json!(true),
        "false" => return json!(false),
        "null" => return Value::Null,
        _ => {}
    }
    if let Ok(n) = expr.parse::<f64>() {
        return json!(n);
    }
    lookup(vars, expr)
}

/// Split at the last top-level occurrence of `op` (outside parens/quotes).
fn split_top<'a>(expr: &'a str, op: &str) -> Option<(&'a str, &'a str)> {
    let bytes = expr.as_bytes();
    let mut depth = 0i32;
    let mut in_quote: Option<u8> = None;
    let mut found: Option<usize> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        match in_quote {
            Some(q) if b == q => in_quote = None,
            Some(_) => {}
            None => match b {
                b'"' | b'\'' => in_quote = Some(b),
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ => {
                    if depth == 0 && expr[i..].starts_with(op) {
                        // Avoid splitting `>=` on `>`, `==` handled by
                        // caller order, and unary minus after operator.
                        if op == "-"
                            && (i == 0
                                || "+-*/(<>=!&|"
                                    .contains(expr[..i].trim_end().chars().last().unwrap_or(' ')))
                        {
                            // unary minus: not a binary split
                        } else if !(op == ">" && expr[i..].starts_with(">="))
                            && !(op == "<" && expr[i..].starts_with("<="))
                        {
                            found = Some(i);
                        }
                    }
                }
            },
        }
        i += 1;
    }
    found.map(|i| (expr[..i].trim(), expr[i + op.len()..].trim()))
}

/// Render `{{expr}}` templates inside a JSON value. A string that is
/// exactly one template keeps the value's type (arrays/objects/numbers
/// pass through); otherwise interpolation stringifies.
pub fn render_template(vars: &Vars, value: &Value) -> Value {
    match value {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.starts_with("{{")
                && trimmed.ends_with("}}")
                && trimmed.matches("{{").count() == 1
            {
                return eval_expr(vars, &trimmed[2..trimmed.len() - 2]);
            }
            let mut out = String::new();
            let mut rest = s.as_str();
            while let Some(start) = rest.find("{{") {
                out.push_str(&rest[..start]);
                let after = &rest[start + 2..];
                match after.find("}}") {
                    Some(end) => {
                        out.push_str(&display(&eval_expr(vars, &after[..end])));
                        rest = &after[end + 2..];
                    }
                    None => {
                        out.push_str("{{");
                        rest = after;
                    }
                }
            }
            out.push_str(rest);
            Value::String(out)
        }
        Value::Array(items) => {
            Value::Array(items.iter().map(|i| render_template(vars, i)).collect())
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), render_template(vars, v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

// ---------------------------------------------------------------------------
// Interpreter
// ---------------------------------------------------------------------------

struct Interpreter<'a> {
    session: &'a mut HostSession,
    vars: Vars,
    budget: usize,
}

impl<'a> Interpreter<'a> {
    fn run_steps(&mut self, steps: &[Value]) -> Result<Option<Value>, String> {
        for step in steps {
            if self.budget == 0 {
                return Err("动作步数预算耗尽".into());
            }
            self.budget -= 1;
            if let Some(value) = self.run_step(step)? {
                return Ok(Some(value));
            }
        }
        Ok(None)
    }

    fn run_step(&mut self, step: &Value) -> Result<Option<Value>, String> {
        let obj = step.as_object().ok_or("动作步必须是对象")?;
        if let Some(call) = obj.get("call").and_then(|v| v.as_str()) {
            let params = obj
                .get("params")
                .map(|p| render_template(&self.vars, p))
                .unwrap_or_else(|| json!({}));
            let response = self.session.call(call, params);
            let ok = response
                .get("ok")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if !ok {
                let message = response
                    .pointer("/error/message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("host 调用失败")
                    .to_string();
                if obj
                    .get("optional")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                {
                    if let Some(name) = obj.get("as").and_then(|v| v.as_str()) {
                        self.vars.insert(name.to_string(), Value::Null);
                    }
                    return Ok(None);
                }
                return Err(format!("{call} 失败：{message}"));
            }
            if let Some(name) = obj.get("as").and_then(|v| v.as_str()) {
                self.vars.insert(
                    name.to_string(),
                    response.get("result").cloned().unwrap_or(Value::Null),
                );
            }
            return Ok(None);
        }
        if let Some(name) = obj.get("set").and_then(|v| v.as_str()) {
            let value = obj
                .get("value")
                .map(|v| render_template(&self.vars, v))
                .unwrap_or(Value::Null);
            self.vars.insert(name.to_string(), value);
            return Ok(None);
        }
        if let Some(notice) = obj.get("notice") {
            let text = display(&render_template(&self.vars, notice));
            self.session.call("ui.notice", json!({"message": text}));
            return Ok(None);
        }
        if let Some(view) = obj.get("openView") {
            let view = display(&render_template(&self.vars, view));
            return Ok(Some(json!({"openView": view})));
        }
        if let Some(cond) = obj.get("if").and_then(|v| v.as_str()) {
            let branch = if truthy(&eval_expr(&self.vars, cond)) {
                obj.get("then")
            } else {
                obj.get("else")
            };
            if let Some(steps) = branch.and_then(|v| v.as_array()) {
                return self.run_steps(steps);
            }
            return Ok(None);
        }
        if let Some(source) = obj.get("forEach") {
            let items = render_template(&self.vars, source);
            let items = items.as_array().cloned().unwrap_or_default();
            if items.len() > MAX_FOREACH {
                return Err(format!("forEach 超过 {MAX_FOREACH} 项上限"));
            }
            let as_name = obj
                .get("as")
                .and_then(|v| v.as_str())
                .unwrap_or("item")
                .to_string();
            let body = obj
                .get("do")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let collect = obj
                .get("collect")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let mut collected = Vec::new();
            for (index, item) in items.into_iter().enumerate() {
                self.vars.insert(as_name.clone(), item);
                self.vars.insert("index".to_string(), json!(index));
                if let Some(value) = self.run_steps(&body)? {
                    return Ok(Some(value));
                }
                if collect.is_some() {
                    if let Some(template) = obj.get("value") {
                        collected.push(render_template(&self.vars, template));
                    }
                }
            }
            if let Some(name) = collect {
                self.vars.insert(name, Value::Array(collected));
            }
            return Ok(None);
        }
        if let Some(value) = obj.get("return") {
            return Ok(Some(render_template(&self.vars, value)));
        }
        Err("未知动作步".into())
    }
}

/// Run one entry (actions then schema template). `initial` vars carry
/// `input`/`event`/`args`. Effects are returned, not applied — the app
/// applies them; trial runs discard them.
pub fn run_entry(
    session: &mut HostSession,
    entry: &EntryDef,
    initial: Vars,
) -> Result<Value, String> {
    let mut interp = Interpreter {
        session,
        vars: initial,
        budget: MAX_STEPS,
    };
    if let Some(value) = interp.run_steps(&entry.actions)? {
        return Ok(value);
    }
    if let Some(schema) = &entry.schema {
        return Ok(render_template(&interp.vars, schema));
    }
    Ok(json!({}))
}

// ---------------------------------------------------------------------------
// Loaded declarative plugin (same entry surface as TSX plugins)
// ---------------------------------------------------------------------------

pub struct DeclarativePlugin {
    pub manifest: Manifest,
    pub def: PluginDef,
    vault_root: PathBuf,
    dir: PathBuf,
    last_usage: Vec<crate::plugin_api::UsageEntry>,
    /// Rate limiters persist across calls (a fresh HostSession per
    /// entry call would otherwise reset the window every time).
    net_limiter: crate::plugin_api::RateLimiter,
    clipboard_limiter: crate::plugin_api::RateLimiter,
    ai_calls: (std::time::Instant, u32),
    /// Effective grants (manifest ∩ approved); per-item revocation
    /// narrows this without unloading the plugin.
    grants: Option<PluginGrants>,
}

impl DeclarativePlugin {
    pub fn set_grants(&mut self, grants: PluginGrants) {
        self.grants = Some(grants);
    }

    pub fn load(
        vault_root: &Path,
        discovered: &DiscoveredPlugin,
    ) -> Result<DeclarativePlugin, String> {
        let manifest = discovered
            .manifest
            .clone()
            .ok_or_else(|| "manifest 不可用".to_string())?;
        if let Some(err) = &discovered.error {
            return Err(err.clone());
        }
        let text = std::fs::read_to_string(discovered.dir.join("plugin.json"))
            .map_err(|e| format!("读取 plugin.json 失败：{e}"))?;
        let def = validate_package(&manifest, &text)?;
        Ok(DeclarativePlugin {
            manifest,
            def,
            vault_root: vault_root.to_path_buf(),
            dir: discovered.dir.clone(),
            last_usage: Vec::new(),
            net_limiter: crate::plugin_api::RateLimiter::new(60),
            clipboard_limiter: crate::plugin_api::RateLimiter::new(30),
            ai_calls: (std::time::Instant::now(), 0),
            grants: None,
        })
    }

    pub fn take_usage(&mut self) -> Vec<crate::plugin_api::UsageEntry> {
        std::mem::take(&mut self.last_usage)
    }

    /// Construct directly (tests).
    #[cfg(test)]
    pub fn from_package(
        vault_root: &Path,
        dir: &Path,
        manifest: Manifest,
        def: PluginDef,
    ) -> DeclarativePlugin {
        DeclarativePlugin {
            manifest,
            def,
            vault_root: vault_root.to_path_buf(),
            dir: dir.to_path_buf(),
            last_usage: Vec::new(),
            net_limiter: crate::plugin_api::RateLimiter::new(60),
            clipboard_limiter: crate::plugin_api::RateLimiter::new(30),
            ai_calls: (std::time::Instant::now(), 0),
            grants: None,
        }
    }

    pub fn call_json(
        &mut self,
        export: &str,
        payload: &Value,
        ctx: HostContext,
    ) -> Result<(Value, Vec<Effect>), String> {
        self.call_json_dry(export, payload, ctx, false)
    }

    pub fn call_json_dry(
        &mut self,
        export: &str,
        payload: &Value,
        ctx: HostContext,
        dry_run: bool,
    ) -> Result<(Value, Vec<Effect>), String> {
        let grants = self
            .grants
            .clone()
            .unwrap_or_else(|| PluginGrants::of_manifest(&self.manifest));
        let language = if ctx.language.is_empty() {
            "zh".to_string()
        } else {
            ctx.language.clone()
        };
        let mut session = HostSession::new_with_grants(
            &self.vault_root,
            &self.dir,
            &self.manifest,
            ctx,
            dry_run,
            &grants,
        );
        session.set_limiters(
            std::mem::replace(
                &mut self.net_limiter,
                crate::plugin_api::RateLimiter::new(60),
            ),
            std::mem::replace(
                &mut self.clipboard_limiter,
                crate::plugin_api::RateLimiter::new(30),
            ),
            std::mem::replace(&mut self.ai_calls, (std::time::Instant::now(), 0)),
        );
        let mut vars = Vars::new();
        vars.insert("today".into(), json!(today_utc()));
        // {{t.key}} reads the plugin's localization table in the
        // app language (fallback en -> zh -> key, see plugin.rs).
        let tables = &self.manifest.contributes.localizations;
        let mut strings = serde_json::Map::new();
        for table in tables.values() {
            for key in table.keys() {
                strings.insert(
                    key.clone(),
                    json!(crate::plugin::localize(tables, &language, key)),
                );
            }
        }
        vars.insert("t".into(), Value::Object(strings));
        vars.insert("language".into(), json!(language));
        let entry = match export {
            "obnote_on_command" => {
                let id = payload
                    .get("commandId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                vars.insert("args".into(), payload.clone());
                self.def
                    .commands
                    .get(id)
                    .ok_or_else(|| format!("声明式插件没有命令 {id}"))?
                    .clone()
            }
            "obnote_on_view_render" => {
                let id = payload.get("viewId").and_then(|v| v.as_str()).unwrap_or("");
                if id == "__settings" {
                    self.def
                        .settings_page
                        .clone()
                        .ok_or_else(|| "声明式插件没有设置页".to_string())?
                } else {
                    self.def
                        .views
                        .get(id)
                        .ok_or_else(|| format!("声明式插件没有视图 {id}"))?
                        .clone()
                }
            }
            "obnote_on_event" => {
                let view_id = payload.get("viewId").and_then(|v| v.as_str()).unwrap_or("");
                let event_id = payload
                    .get("eventId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                vars.insert(
                    "event".into(),
                    payload.get("payload").cloned().unwrap_or_else(|| json!({})),
                );
                vars.insert("eventId".into(), json!(event_id));
                // Named event handler wins; otherwise re-run the view so
                // state (storage etc.) refreshes on event.
                if let Some(entry) = self.def.events.get(event_id) {
                    entry.clone()
                } else if view_id == "__settings" {
                    self.def
                        .settings_page
                        .clone()
                        .ok_or_else(|| "声明式插件没有设置页".to_string())?
                } else {
                    self.def
                        .views
                        .get(view_id)
                        .ok_or_else(|| format!("声明式插件没有视图 {view_id}"))?
                        .clone()
                }
            }
            "obnote_on_code_block" => {
                let lang = payload
                    .get("language")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                vars.insert("input".into(), payload.clone());
                self.def
                    .code_blocks
                    .get(lang)
                    .ok_or_else(|| format!("声明式插件没有代码块处理器 {lang}"))?
                    .clone()
            }
            other => return Err(format!("声明式插件不支持入口 {other}")),
        };
        let result = run_entry(&mut session, &entry, vars);
        self.last_usage = session.take_usage();
        let (net, clip, ai_calls) = session.take_limiters();
        self.net_limiter = net;
        self.clipboard_limiter = clip;
        self.ai_calls = ai_calls;
        let value = result?;
        Ok((value, session.take_effects()))
    }
}

/// Today as YYYY-MM-DD (UTC; pure std has no local timezone).
fn today_utc() -> String {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| (d.as_secs() / 86400) as i64)
        .unwrap_or(0);
    // Howard Hinnant civil-from-days.
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::{CommandContrib, Contributes, ViewContrib};

    fn manifest(perms: Vec<Permission>) -> Manifest {
        Manifest {
            id: "demo.decl".into(),
            name: "声明式示例".into(),
            version: "0.1.0".into(),
            kind: PluginKind::Declarative,
            permissions: perms,
            network_domains: Vec::new(),
            allow_local_network: false,
            contributes: Contributes {
                commands: vec![CommandContrib {
                    id: "hello".into(),
                    title: "打招呼".into(),
                    hint: String::new(),
                    hotkey: None,
                    when: None,
                }],
                views: vec![ViewContrib {
                    id: "main".into(),
                    title: "主视图".into(),
                    icon: "puzzle".into(),
                    placement: Default::default(),
                }],
                ..Default::default()
            },
            ..Default::default()
        }
    }

    const PACKAGE: &str = r#"{
      "commands": {"hello": {"actions": [
        {"call": "vault.listNotes", "as": "notes"},
        {"notice": "共 {{notes.notes.length}} 篇"},
        {"openView": "main"}
      ]}},
      "views": {"main": {
        "actions": [
          {"call": "vault.listNotes", "as": "notes"},
          {"forEach": "{{notes.notes}}", "as": "n", "do": [],
           "collect": "rows", "value": {"label": "{{n.title}}", "hint": "{{n.path}}"}}
        ],
        "schema": {"type": "column", "children": [
          {"type": "heading", "text": "笔记 {{rows.length}} 篇"},
          {"type": "list", "items": "{{rows}}"}
        ]}
      }}
    }"#;

    fn temp_vault(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("obnote-decl-test-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn validate_and_run_declarative_package() {
        let def = validate_package(&manifest(vec![Permission::VaultRead]), PACKAGE).unwrap();
        let dir = temp_vault("run");
        std::fs::write(dir.join("a.md"), "# A\n").unwrap();
        let mut plugin =
            DeclarativePlugin::from_package(&dir, &dir, manifest(vec![Permission::VaultRead]), def);
        let ctx = HostContext {
            notes: vec![crate::plugin_host::NoteInfo {
                path: "a.md".into(),
                title: "A".into(),
                word_count: 3,
                tags: vec![],
            }],
            ..Default::default()
        };
        let (value, effects) = plugin
            .call_json(
                "obnote_on_command",
                &json!({"commandId": "hello"}),
                ctx.clone(),
            )
            .unwrap();
        assert_eq!(value["openView"], "main");
        assert!(effects
            .iter()
            .any(|e| matches!(e, Effect::Notice(m) if m.contains("共 1 篇"))));

        let (schema, _) = plugin
            .call_json("obnote_on_view_render", &json!({"viewId": "main"}), ctx)
            .unwrap();
        let text = schema.to_string();
        assert!(text.contains("笔记 1 篇"), "{text}");
        assert!(text.contains("\"label\":\"A\""), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn permission_gate_and_minimization() {
        // Manifest asks for more than actions use -> rejected.
        let err = validate_package(
            &manifest(vec![Permission::VaultRead, Permission::Network]),
            PACKAGE,
        )
        .unwrap_err();
        assert!(err.contains("权限最小化"), "{err}");
        // Manifest missing a needed permission -> rejected.
        let err = validate_package(&manifest(vec![]), PACKAGE).unwrap_err();
        assert!(err.contains("缺少"), "{err}");
        // Unknown host method -> whitelist rejection.
        let bad = PACKAGE.replace("vault.listNotes", "os.exec");
        assert!(validate_package(&manifest(vec![Permission::VaultRead]), &bad).is_err());
        // Runtime gate: approved set without vault:read refuses the call.
        let def = validate_package(&manifest(vec![Permission::VaultRead]), PACKAGE).unwrap();
        let dir = temp_vault("gate");
        let mut plugin = DeclarativePlugin::from_package(&dir, &dir, manifest(vec![]), def);
        let err = plugin
            .call_json(
                "obnote_on_command",
                &json!({"commandId": "hello"}),
                HostContext::default(),
            )
            .unwrap_err();
        assert!(
            err.contains("permission") || err.contains("未批准"),
            "{err}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn expr_and_template_semantics() {
        let mut vars = Vars::new();
        vars.insert("n".into(), json!({"count": 3, "name": "插件"}));
        assert_eq!(eval_expr(&vars, "n.count + 2"), json!(5.));
        assert_eq!(
            eval_expr(&vars, "n.count > 2 && n.name contains \"插\""),
            json!(true)
        );
        assert_eq!(eval_expr(&vars, "!false"), json!(true));
        assert_eq!(
            render_template(&vars, &json!("共 {{n.count}} 个{{n.name}}")),
            json!("共 3 个插件")
        );
        assert_eq!(render_template(&vars, &json!("{{n.count}}")), json!(3));
    }
    #[test]
    fn legacy_declarative_package_still_validates_and_runs() {
        // Compatibility track: an already-installed declarative
        // package (daily-quote-shaped fixture; the shipped example is
        // TSX now) must keep validating and running unchanged.
        let manifest: Manifest = serde_json::from_str(
            r#"{
              "id": "daily-quote", "name": "每日一句", "version": "1.0.0",
              "kind": "declarative",
              "permissions": ["vault:read", "editor:read", "editor:write", "network"],
              "networkDomains": ["v1.hitokoto.cn"],
              "contributes": {
                "commands": [{"id": "insert-quote", "title": "插入每日一句"}],
                "views": [{"id": "main", "title": "每日一句", "placement": "sidebar"}],
                "events": ["noteChanged", "activeNoteChanged"]
              }
            }"#,
        )
        .unwrap();
        manifest.validate("0.1.0").unwrap();
        let def = validate_package(
            &manifest,
            r#"{
              "commands": {
                "insert-quote": { "actions": [
                  { "call": "net.fetch", "params": { "url": "https://v1.hitokoto.cn/?c=d" }, "as": "resp", "optional": true },
                  { "set": "quote", "value": "离线降级：把今天过成值得记录的一天。" },
                  { "if": "resp != null", "then": [ { "set": "quote", "value": "{{resp.json.hitokoto}}" } ] },
                  { "call": "editor.insertText", "params": { "text": "> {{quote}}\n" } },
                  { "call": "ui.notice", "params": { "message": "已插入每日一句" } }
                ] }
              },
              "views": {
                "main": {
                  "actions": [],
                  "schema": { "type": "text", "text": "每日一句" }
                }
              },
              "events": {
                "noteChanged": { "actions": [
                  { "call": "ui.setStatusBar", "params": { "text": "每日一句 · 笔记已更新" } }
                ] },
                "activeNoteChanged": { "actions": [
                  { "call": "log", "params": { "message": "activeNoteChanged 事件收到" } }
                ] }
              }
            }"#,
        )
        .unwrap();
        let dir = temp_vault("daily-quote");
        let mut plugin = DeclarativePlugin::from_package(&dir, &dir, manifest, def);
        // Dry run: net.fetch returns the mock, insert still queues.
        let (_value, effects) = plugin
            .call_json_dry(
                "obnote_on_command",
                &json!({"commandId": "insert-quote"}),
                HostContext::default(),
                true,
            )
            .unwrap();
        assert!(
            effects.iter().any(|e| matches!(e, Effect::InsertText(_))),
            "{effects:?}"
        );
        // Host event handler by name.
        let (_value, effects) = plugin
            .call_json(
                "obnote_on_event",
                &json!({"viewId": "__event", "eventId": "noteChanged",
                        "payload": {"path": "a.md"}}),
                HostContext::default(),
            )
            .unwrap();
        assert!(
            effects.iter().any(|e| matches!(e, Effect::SetStatus(_))),
            "{effects:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

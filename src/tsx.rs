//! TSX plugin runtime: `kind: "tsx"` packages (`main.tsx` + optional
//! flat sibling modules).
//!
//! Why this track exists: AI models (and humans) write React-style TSX
//! far more reliably than our private declarative DSL. TSX plugins get
//! the same deal as the other two tracks — restricted mode, per-
//! permission approval, per-call recheck through the shared
//! [`HostSession`], market signing, hot reload — the only difference
//! is the authoring surface:
//!
//! ```tsx
//! import { useState, View, Text, Button } from "obnote";
//! obnote.views.register("main", () => {
//!   const [n, setN] = useState(0);
//!   return <View><Text>{n}</Text>
//!     <Button onClick={() => setN(n + 1)}>+1</Button></View>;
//! });
//! obnote.commands.register("open", async () => { obnote.ui.openView("main"); });
//! ```
//!
//! Contributions (commands/views/ribbon/status bar/menus/events/
//! schedules/hotkeys) are still **declared in manifest.json** — that
//! is what approval, the registry, and permission review read. Code
//! registers the handlers; registering something the manifest does
//! not declare (or failing to register a declared command/view) is a
//! load error, so the manifest can never understate the surface.
//!
//! Engine: QuickJS via rquickjs, one Runtime+Context per plugin,
//! 32MiB memory cap, 512KiB stack, per-entry interrupt deadline
//! (render 1.5s, command/event 5s, load 5s). No file/network access
//! from JS: the only bridge is `__host(method, paramsJson)` into
//! [`HostSession::call`], exactly like the
//! declarative interpreter. Long host calls (`net.fetch`,
//! `ai.complete`) run on a worker thread with their own session and
//! resolve the JS Promise from the app's 120ms plugin tick, so the
//! UI thread never blocks on the network; every other host call is
//! synchronous inside the entry invocation and wrapped in a Promise
//! for `async/await` ergonomics. Microtasks are pumped after every
//! entry and on every tick; `setTimeout`/`setInterval` are host-
//! pumped timers (capped), not a background thread.
//!
//! Rendering: JSX compiles to `__h(...)` vnodes (see
//! tsx_transpile.rs); the prelude below renders function components
//! with a minimal hooks model (useState/useEffect/useMemo/useRef/
//! useCallback, instance identity = render path + key) into the same
//! Schema UI JSON the other tracks return, so theming, tooltips,
//! focus handling, and the 1:1 frame are inherited, not re-done.
//! State updates mark the view dirty; the tick re-renders dirty open
//! views. Hot reload preserves JSON-serializable useState values by
//! instance path (best effort; storage via `obnote.storage` is the
//! durable path).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::plugin::{Manifest, Permission};
use crate::plugin_host::{DiscoveredPlugin, Effect, HostContext, HostSession, PluginGrants};

const MEMORY_LIMIT: usize = 32 * 1024 * 1024;
const STACK_LIMIT: usize = 512 * 1024;
const LOAD_TIMEOUT: Duration = Duration::from_secs(5);
const RENDER_TIMEOUT: Duration = Duration::from_millis(1500);
const ENTRY_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_SOURCE_FILES: usize = 32;
const MAX_SOURCE_BYTES: usize = 512 * 1024;
const MAX_TOTAL_SOURCE_BYTES: usize = 2 * 1024 * 1024;

/// Host methods that may block (network / model): run on a worker
/// thread, resolve via poll. Everything else is in-memory or a
/// single confined file write.
const ASYNC_METHODS: &[&str] = &["net.fetch", "network.fetch", "ai.complete", "ai.invoke"];

/// What a poll tick harvested from a TSX plugin: effects to apply,
/// views whose hook state changed (re-render if open), finished
/// async command results (e.g. `{openView}`), and a fatal error
/// (timeout/memory) that should unload the plugin.
#[derive(Debug, Default)]
pub struct TsxPoll {
    pub effects: Vec<Effect>,
    /// Effects from async work an Agent invocation started: the
    /// caller must route writes to ChangeSet review, never apply
    /// directly (same rule as synchronous Agent plugin calls).
    pub quarantined_effects: Vec<Effect>,
    pub dirty_views: Vec<String>,
    pub command_results: Vec<Value>,
    pub fatal: Option<String>,
}

struct AsyncJobResult {
    id: u64,
    envelope: Value,
    effects: Vec<Effect>,
    usage: Vec<crate::plugin_api::UsageEntry>,
    limiters: Limiters,
}

/// Worker → UI messages. Stream chunks (ai.complete onChunk)
/// always precede their job's Done: the worker joins its chunk
/// forwarder before sending Done, so the plugin never sees a
/// delta after the Promise settles.
enum AsyncMsg {
    Chunk { id: u64, delta: String },
    Done(AsyncJobResult),
}

type Limiters = (
    crate::plugin_api::RateLimiter,
    crate::plugin_api::RateLimiter,
    (Instant, u32),
);

fn fresh_limiters() -> Limiters {
    (
        crate::plugin_api::RateLimiter::new(60),
        crate::plugin_api::RateLimiter::new(30),
        (Instant::now(), 0),
    )
}

struct Shared {
    /// Session for the current/last entry call. Host calls from
    /// promise continuations and effects reuse it (fresh ctx is
    /// installed at every entry dispatch).
    session: Option<HostSession>,
    dry_run: bool,
    async_tx: Sender<AsyncMsg>,
    next_async_id: u64,
    /// Context snapshot for worker-thread sessions.
    async_ctx: HostContext,
    vault_root: PathBuf,
    dir: PathBuf,
    manifest: Manifest,
    /// Rate limiters have exactly one owner at a time: the entry
    /// session, this slot, or an in-flight async job. That is what
    /// keeps net/clipboard/ai windows honest across worker threads.
    limiters: Option<Limiters>,
    async_in_flight: usize,
    /// True while an Agent-invoked command dispatch is running;
    /// async jobs spawned then are quarantined on completion.
    agent_dispatch: bool,
    quarantined_jobs: std::collections::HashSet<u64>,
    /// Effective grants (manifest ∩ approved) for entry + async
    /// worker sessions; per-item revocation narrows this.
    grants: Option<PluginGrants>,
    /// In-flight ai.complete cancellation reasons by async job id
    /// (0 running / 1 plugin-cancelled / 2 timeout; see
    /// plugin_host). The JS handle's cancel() sets reason 1 via
    /// the internal `__ai_cancel` bridge call.
    cancels: HashMap<u64, std::sync::Arc<std::sync::atomic::AtomicU8>>,
}

pub struct TsxPlugin {
    pub manifest: Manifest,
    vault_root: PathBuf,
    dir: PathBuf,
    // Runtime must outlive Context; field order = drop order.
    context: rquickjs::Context,
    #[allow(dead_code)]
    runtime: rquickjs::Runtime,
    shared: Rc<RefCell<Shared>>,
    deadline: Rc<Cell<Option<Instant>>>,
    async_rx: Receiver<AsyncMsg>,
    last_usage: Vec<crate::plugin_api::UsageEntry>,
    /// Set when an entry hit the interrupt deadline / memory cap:
    /// the runtime is no longer trustworthy, unload it.
    fatal: Option<String>,
}

fn js_error(ctx: &rquickjs::Ctx, err: rquickjs::Error) -> String {
    let text = match rquickjs::CaughtError::catch(ctx, Err::<(), _>(err)) {
        Err(caught) => format!("{caught}"),
        Ok(()) => "未知 JS 错误".to_string(),
    };
    // QuickJS stacks include our prelude frames; keep the head.
    let mut lines: Vec<&str> = text.lines().take(6).collect();
    if lines.is_empty() {
        lines.push("未知 JS 错误");
    }
    lines.join("\n")
}

impl TsxPlugin {
    /// Load from an installed plugin directory. Caller must have
    /// passed `can_load` (trust + enablement + approval) first.
    pub fn load_with_state(
        vault_root: &Path,
        discovered: &DiscoveredPlugin,
        restored_state: Option<&Value>,
    ) -> Result<TsxPlugin, String> {
        let manifest = discovered
            .manifest
            .clone()
            .ok_or_else(|| "manifest 不可用".to_string())?;
        if let Some(err) = &discovered.error {
            return Err(err.clone());
        }
        let files = read_source_files(&discovered.dir)?;
        Self::from_sources(
            vault_root,
            &discovered.dir,
            manifest,
            &files,
            false,
            restored_state,
        )
    }

    /// Construct from in-memory sources (AI-generation trial runs,
    /// tests). `dry_run` sessions capture writes as effects only.
    pub fn from_sources(
        vault_root: &Path,
        dir: &Path,
        manifest: Manifest,
        files: &[(String, String)],
        dry_run: bool,
        restored_state: Option<&Value>,
    ) -> Result<TsxPlugin, String> {
        validate_tsx_package(&manifest, files)?;
        // Transpile everything up front: syntax errors grey the
        // plugin out at load with a file:line:col reason instead of
        // exploding on first click.
        let mut modules: HashMap<String, String> = HashMap::new();
        for (name, source) in files {
            let js = crate::tsx_transpile::transpile(source, name)
                .map_err(|e| format!("{name}:{}:{} {}", e.line, e.col, e.message))?;
            modules.insert(name.clone(), js);
        }

        let runtime =
            rquickjs::Runtime::new().map_err(|e| format!("QuickJS 运行时初始化失败：{e}"))?;
        runtime.set_memory_limit(MEMORY_LIMIT);
        runtime.set_max_stack_size(STACK_LIMIT);
        let deadline: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
        {
            let deadline = deadline.clone();
            runtime.set_interrupt_handler(Some(Box::new(move || {
                deadline
                    .get()
                    .map(|limit| Instant::now() > limit)
                    .unwrap_or(false)
            })));
        }
        let context = rquickjs::Context::full(&runtime)
            .map_err(|e| format!("QuickJS 上下文初始化失败：{e}"))?;

        let (async_tx, async_rx) = channel::<AsyncMsg>();
        let shared = Rc::new(RefCell::new(Shared {
            session: None,
            dry_run,
            async_tx,
            next_async_id: 1,
            async_ctx: HostContext::default(),
            vault_root: vault_root.to_path_buf(),
            dir: dir.to_path_buf(),
            manifest: manifest.clone(),
            limiters: Some(fresh_limiters()),
            async_in_flight: 0,
            agent_dispatch: false,
            quarantined_jobs: std::collections::HashSet::new(),
            grants: None,
            cancels: HashMap::new(),
        }));

        let mut plugin = TsxPlugin {
            manifest,
            vault_root: vault_root.to_path_buf(),
            dir: dir.to_path_buf(),
            context,
            runtime,
            shared,
            deadline,
            async_rx,
            last_usage: Vec::new(),
            fatal: None,
        };
        plugin.install_bridge(&modules)?;
        // Load-time host calls get a default-ctx session; effects
        // from module evaluation are not applied (registration is
        // the point of load; side effects belong in commands).
        plugin.begin_entry(HostContext::default(), LOAD_TIMEOUT);
        let registered = plugin.eval_json("__obnoteLoad()");
        plugin.end_entry();
        plugin.reclaim_limiters();
        let registered = registered?;
        plugin.validate_registrations(&registered)?;
        if let Some(state) = restored_state {
            plugin.deadline.set(Some(Instant::now() + RENDER_TIMEOUT));
            let _ = plugin.eval_json(&format!(
                "__obnoteRestoreState({})",
                serde_json::to_string(state).unwrap_or_else(|_| "null".into())
            ));
            plugin.deadline.set(None);
        }
        Ok(plugin)
    }

    fn install_bridge(&mut self, modules: &HashMap<String, String>) -> Result<(), String> {
        let shared = self.shared.clone();
        let modules_json = serde_json::to_string(modules).map_err(|e| e.to_string())?;
        self.context.with(|ctx| {
            let host = rquickjs::Function::new(
                ctx.clone(),
                move |method: String, params_json: String| -> String {
                    host_bridge(&shared, &method, &params_json)
                },
            )
            .map_err(|e| js_error(&ctx, e))?;
            ctx.globals()
                .set("__host", host)
                .map_err(|e| js_error(&ctx, e))?;
            ctx.globals()
                .set("__modulesJson", modules_json)
                .map_err(|e| js_error(&ctx, e))?;
            ctx.eval::<(), _>(PRELUDE)
                .map_err(|e| format!("TSX 运行时预置脚本失败：{}", js_error(&ctx, e)))?;
            Ok::<(), String>(())
        })
    }

    fn validate_registrations(&self, registered: &Value) -> Result<(), String> {
        let ids = |key: &str| -> Vec<String> {
            registered
                .get(key)
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default()
        };
        let m = &self.manifest;
        let check = |what: &str,
                     declared: Vec<String>,
                     got: Vec<String>,
                     require_all: bool|
         -> Result<(), String> {
            for id in &got {
                if !declared.contains(id) {
                    return Err(format!(
                        "TSX 插件注册了 manifest 未声明的{what} {id}（贡献点必须先在 manifest 声明）"
                    ));
                }
            }
            if require_all {
                for id in &declared {
                    if !got.contains(id) {
                        return Err(format!(
                            "TSX 插件未注册 manifest 声明的{what} {id}（用 obnote 注册 API 补上）"
                        ));
                    }
                }
            }
            Ok(())
        };
        check(
            "命令",
            m.contributes
                .commands
                .iter()
                .map(|c| c.id.clone())
                .collect(),
            ids("commands"),
            true,
        )?;
        check(
            "视图",
            m.contributes.views.iter().map(|v| v.id.clone()).collect(),
            ids("views"),
            true,
        )?;
        check("事件", m.contributes.events.clone(), ids("events"), false)?;
        check(
            "代码块处理器",
            m.contributes
                .code_block_processors
                .iter()
                .map(|c| c.language.clone())
                .collect(),
            ids("codeBlocks"),
            true,
        )?;
        let has_settings = registered
            .get("settings")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if has_settings && !m.contributes.settings_page {
            return Err("TSX 插件注册了设置页但 manifest 未声明 settingsPage".into());
        }
        if m.contributes.settings_page && !has_settings {
            return Err("TSX 插件未注册 manifest 声明的设置页（obnote.settings.register）".into());
        }
        Ok(())
    }

    /// Install a fresh host session + deadline for one entry call.
    fn begin_entry(&mut self, ctx: HostContext, timeout: Duration) {
        let grants = self
            .shared
            .borrow()
            .grants
            .clone()
            .unwrap_or_else(|| PluginGrants::of_manifest(&self.manifest));
        let mut session = HostSession::new_with_grants(
            &self.vault_root,
            &self.dir,
            &self.manifest,
            ctx.clone(),
            self.shared.borrow().dry_run,
            &grants,
        );
        let limiters = self
            .shared
            .borrow_mut()
            .limiters
            .take()
            .unwrap_or_else(fresh_limiters);
        session.set_limiters(limiters.0, limiters.1, limiters.2);
        {
            let mut shared = self.shared.borrow_mut();
            shared.session = Some(session);
            shared.async_ctx = ctx;
        }
        self.deadline.set(Some(Instant::now() + timeout));
    }

    /// Harvest effects/usage after an entry call. The session stays
    /// installed so promise continuations and effects can keep
    /// calling the host until the next entry replaces it.
    fn end_entry(&mut self) -> Vec<Effect> {
        self.deadline.set(None);
        let mut shared = self.shared.borrow_mut();
        match shared.session.as_mut() {
            Some(session) => {
                self.last_usage = session.take_usage();
                session.take_effects()
            }
            None => Vec::new(),
        }
    }

    fn reclaim_limiters(&mut self) {
        let mut shared = self.shared.borrow_mut();
        if shared.async_in_flight > 0 {
            // The real limiters are with the worker job; the
            // session holds placeholders. Poll adopts the job's.
            return;
        }
        if let Some(session) = shared.session.as_mut() {
            shared.limiters = Some(session.take_limiters());
        }
    }

    fn eval_json(&mut self, script: &str) -> Result<Value, String> {
        let result = self.context.with(|ctx| {
            let text: String = ctx.eval(script).map_err(|e| js_error(&ctx, e))?;
            // Pump microtasks so async handlers progress; bounded
            // by the interrupt deadline.
            ctx.drain_jobs()
                .map_err(|e| format!("JS 任务泵失败：{e}"))?;
            Ok::<String, String>(text)
        });
        match result {
            Ok(text) => {
                serde_json::from_str(&text).map_err(|e| format!("TSX 运行时返回了非法 JSON：{e}"))
            }
            Err(err) => {
                if self
                    .deadline
                    .get()
                    .map(|d| Instant::now() > d)
                    .unwrap_or(false)
                {
                    self.fatal = Some(format!("TSX 插件执行超时已被终止：{err}"));
                }
                Err(err)
            }
        }
    }

    pub fn call_json(
        &mut self,
        export: &str,
        payload: &Value,
        ctx: HostContext,
    ) -> Result<(Value, Vec<Effect>), String> {
        let dry_run = self.shared.borrow().dry_run;
        self.call_json_dry(export, payload, ctx, dry_run)
    }

    pub fn call_json_dry(
        &mut self,
        export: &str,
        payload: &Value,
        ctx: HostContext,
        dry_run: bool,
    ) -> Result<(Value, Vec<Effect>), String> {
        if let Some(fatal) = &self.fatal {
            return Err(fatal.clone());
        }
        self.shared.borrow_mut().dry_run = dry_run;
        let timeout = if export == "obnote_on_view_render" {
            RENDER_TIMEOUT
        } else {
            ENTRY_TIMEOUT
        };
        self.begin_entry(ctx, timeout);
        let script = format!(
            "__obnoteDispatch({}, {})",
            serde_json::to_string(export).unwrap(),
            serde_json::to_string(&payload.to_string()).unwrap()
        );
        let result = self.eval_json(&script);
        let effects = self.end_entry();
        self.reclaim_limiters();
        let value = result?;
        if let Some(err) = value.get("__error").and_then(|v| v.as_str()) {
            // View renders already degrade to an error schema in
            // JS; anything reaching here is command/event/code-block.
            return Err(err.to_string());
        }
        Ok((value, effects))
    }

    /// Tick: resolve finished async host calls, run due timers,
    /// pump microtasks, collect dirty views + stray effects.
    pub fn poll(&mut self) -> TsxPoll {
        let mut out = TsxPoll::default();
        if let Some(fatal) = &self.fatal {
            out.fatal = Some(fatal.clone());
            return out;
        }
        let mut msgs = Vec::new();
        while let Ok(msg) = self.async_rx.try_recv() {
            msgs.push(msg);
        }
        self.deadline.set(Some(Instant::now() + ENTRY_TIMEOUT));
        // Stream chunks coalesce per poll tick (120ms): one JS
        // callback per job per tick with the concatenated delta,
        // flushed before that job's completion resolves.
        let mut chunk_buffers: Vec<(u64, String)> = Vec::new();
        let flush_chunks = |plugin: &mut TsxPlugin,
                            buffers: &mut Vec<(u64, String)>,
                            only: Option<u64>,
                            out: &mut TsxPoll| {
            let mut i = 0;
            while i < buffers.len() {
                if only.map(|id| id != buffers[i].0).unwrap_or(false) {
                    i += 1;
                    continue;
                }
                let (id, delta) = buffers.remove(i);
                if delta.is_empty() {
                    continue;
                }
                let script = format!(
                    "__obnoteStreamChunk({}, {})",
                    id,
                    serde_json::to_string(&delta).unwrap()
                );
                if let Err(err) = plugin.eval_json(&script) {
                    out.effects
                        .push(Effect::Log(format!("TSX 流式回调失败：{err}")));
                }
            }
        };
        let mut quarantined_this_poll = false;
        for msg in msgs {
            let done = match msg {
                AsyncMsg::Chunk { id, delta } => {
                    match chunk_buffers.iter_mut().find(|(bid, _)| *bid == id) {
                        Some((_, buf)) => buf.push_str(&delta),
                        None => chunk_buffers.push((id, delta)),
                    }
                    continue;
                }
                AsyncMsg::Done(done) => done,
            };
            flush_chunks(self, &mut chunk_buffers, Some(done.id), &mut out);
            self.shared.borrow_mut().cancels.remove(&done.id);
            if self.shared.borrow_mut().quarantined_jobs.remove(&done.id) {
                quarantined_this_poll = true;
                out.quarantined_effects.extend(done.effects);
            } else {
                out.effects.extend(done.effects);
            }
            self.last_usage.extend(done.usage);
            // Limiters travelled with the job; adopt them (the JS
            // bridge serializes async host calls per plugin, so
            // this never rewinds another job).
            {
                let mut shared = self.shared.borrow_mut();
                shared.async_in_flight = shared.async_in_flight.saturating_sub(1);
                match shared.session.as_mut() {
                    Some(session) => {
                        session.set_limiters(done.limiters.0, done.limiters.1, done.limiters.2);
                    }
                    None => shared.limiters = Some(done.limiters),
                }
            }
            let script = format!(
                "__obnoteAsyncResolve({}, {})",
                done.id,
                serde_json::to_string(&done.envelope.to_string()).unwrap()
            );
            if let Err(err) = self.eval_json(&script) {
                out.effects
                    .push(Effect::Log(format!("TSX 异步回调失败：{err}")));
            }
        }
        flush_chunks(self, &mut chunk_buffers, None, &mut out);
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        match self.eval_json(&format!("__obnoteTick({now_ms})")) {
            Ok(value) => {
                if let Some(views) = value.get("dirtyViews").and_then(|v| v.as_array()) {
                    out.dirty_views = views
                        .iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect();
                }
                if let Some(results) = value.get("commandResults").and_then(|v| v.as_array()) {
                    out.command_results = results.clone();
                }
                if let Some(errors) = value.get("errors").and_then(|v| v.as_array()) {
                    for err in errors {
                        if let Some(text) = err.as_str() {
                            out.effects
                                .push(Effect::Log(format!("TSX 插件错误：{text}")));
                        }
                    }
                }
            }
            Err(err) => {
                if self.fatal.is_some() {
                    out.fatal = self.fatal.clone();
                } else {
                    out.effects
                        .push(Effect::Log(format!("TSX 插件 tick 失败：{err}")));
                }
            }
        }
        self.deadline.set(None);
        // Effects produced by continuations/effects/timers. If a
        // quarantined job resolved this tick, continuation effects
        // in the same tick inherit the quarantine.
        {
            let mut shared = self.shared.borrow_mut();
            if let Some(session) = shared.session.as_mut() {
                if quarantined_this_poll {
                    out.quarantined_effects.extend(session.take_effects());
                } else {
                    out.effects.extend(session.take_effects());
                }
                let usage = session.take_usage();
                if !usage.is_empty() {
                    self.last_usage = usage;
                }
            }
        }
        self.reclaim_limiters();
        out
    }

    /// Mark the next dispatch as Agent-invoked so async work it
    /// spawns stays quarantined (writes go to review).
    pub fn set_grants(&mut self, grants: PluginGrants) {
        self.shared.borrow_mut().grants = Some(grants);
    }

    pub fn set_agent_dispatch(&mut self, on: bool) {
        self.shared.borrow_mut().agent_dispatch = on;
    }

    pub fn take_usage(&mut self) -> Vec<crate::plugin_api::UsageEntry> {
        std::mem::take(&mut self.last_usage)
    }

    /// Best-effort hooks-state snapshot for hot reload.
    pub fn snapshot_state(&mut self) -> Option<Value> {
        self.deadline.set(Some(Instant::now() + RENDER_TIMEOUT));
        let value = self.eval_json("__obnoteSnapshotState()").ok();
        self.deadline.set(None);
        value.filter(|v| !v.is_null())
    }

    pub fn unload(&mut self) {
        // Stop in-flight model generation: the worker observes
        // the reason between chunks and exits; its completion is
        // dropped with the plugin.
        for reason in self.shared.borrow().cancels.values() {
            reason.store(1, std::sync::atomic::Ordering::Relaxed);
        }
        self.deadline.set(Some(Instant::now() + RENDER_TIMEOUT));
        let _ = self.eval_json("__obnoteUnload()");
        self.deadline.set(None);
    }
}

/// Discovery-time validation: sources exist and transpile.
pub fn discover_validate(manifest: &Manifest, dir: &Path) -> Result<(), String> {
    let files = read_source_files(dir)?;
    validate_tsx_package(manifest, &files)
}

/// Read flat `.tsx`/`.ts` sources from a plugin directory.
fn read_source_files(dir: &Path) -> Result<Vec<(String, String)>, String> {
    let mut files = Vec::new();
    let entries = std::fs::read_dir(dir).map_err(|e| format!("读取插件目录失败：{e}"))?;
    let mut total = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().map(|s| s.to_string_lossy().into_owned()) else {
            continue;
        };
        if !(name.ends_with(".tsx") || name.ends_with(".ts")) || !path.is_file() {
            continue;
        }
        let source =
            std::fs::read_to_string(&path).map_err(|e| format!("读取 {name} 失败：{e}"))?;
        if source.len() > MAX_SOURCE_BYTES {
            return Err(format!(
                "{name} 超过 {}KB 源码上限",
                MAX_SOURCE_BYTES / 1024
            ));
        }
        total += source.len();
        files.push((name, source));
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    if files.len() > MAX_SOURCE_FILES {
        return Err(format!("TSX 插件源码文件超过 {MAX_SOURCE_FILES} 个上限"));
    }
    if total > MAX_TOTAL_SOURCE_BYTES {
        return Err("TSX 插件源码总大小超过 2MB 上限".into());
    }
    if !files.iter().any(|(n, _)| n == "main.tsx") {
        return Err("缺少 main.tsx".into());
    }
    Ok(files)
}

/// Static package validation shared by discovery, market verify,
/// and AI generation: entry exists, every module transpiles, and
/// statically-visible host calls only use declared permissions
/// (dynamic dispatch is still gated per-call at runtime).
pub fn validate_tsx_package(manifest: &Manifest, files: &[(String, String)]) -> Result<(), String> {
    if !files.iter().any(|(n, _)| n == "main.tsx") {
        return Err("TSX 插件包缺少 main.tsx".into());
    }
    for (name, source) in files {
        if source.len() > MAX_SOURCE_BYTES {
            return Err(format!(
                "{name} 超过 {}KB 源码上限",
                MAX_SOURCE_BYTES / 1024
            ));
        }
        crate::tsx_transpile::transpile(source, name)
            .map_err(|e| format!("{name}:{}:{} {}", e.line, e.col, e.message))?;
        for needed in static_permissions(source) {
            if !manifest.permissions.contains(&needed) {
                return Err(format!(
                    "{name} 调用了需要 {} 权限的 Host API，但 manifest 未声明该权限",
                    needed.as_str()
                ));
            }
        }
    }
    Ok(())
}

/// Permissions implied by statically visible `obnote.<ns>.<fn>` /
/// host-method string usage. Best effort by design.
pub(crate) fn static_permissions(source: &str) -> Vec<Permission> {
    let mut out: Vec<Permission> = Vec::new();
    for (needle, perm) in crate::contract_gen::HOST_METHOD_PERMISSIONS {
        let Some(perm) = perm else { continue };
        if source.contains(needle) && !out.contains(perm) {
            out.push(*perm);
        }
    }
    // Global fetch() goes through net.fetch.
    if (source.contains("fetch(") || source.contains("fetch ("))
        && !out.contains(&Permission::Network)
    {
        out.push(Permission::Network);
    }
    out
}

/// Author unit-test runner (`obnote plugin test <file.ts>`): runs a
/// test module (plus flat sibling .ts/.tsx modules, same module rules
/// as plugins) in QuickJS with the host transpiler — no Node needed.
/// Tests register via global `test(name, fn)` and use `assert` /
/// `assertEqual`; the mock host (examples/mock-host/obnote-mock.ts)
/// is imported by the test itself. Returns a human report; Err when
/// any test fails or the module does not load.
pub fn run_plugin_test_file(path: &Path) -> Result<String, String> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let entry = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or("测试文件路径不合法")?;
    let mut modules: HashMap<String, String> = HashMap::new();
    for item in std::fs::read_dir(dir).map_err(|e| format!("读取 {} 失败：{e}", dir.display()))?
    {
        let item = item.map_err(|e| e.to_string())?;
        let name = item.file_name().to_string_lossy().into_owned();
        if (name.ends_with(".ts") || name.ends_with(".tsx")) && item.path().is_file() {
            let source = std::fs::read_to_string(item.path())
                .map_err(|e| format!("读取 {name} 失败：{e}"))?;
            let js = crate::tsx_transpile::transpile(&source, &name)
                .map_err(|e| format!("{name}:{}:{} {}", e.line, e.col, e.message))?;
            modules.insert(name, js);
        }
    }
    if !modules.contains_key(&entry) {
        return Err(format!("找不到测试文件 {}", path.display()));
    }
    let runtime = rquickjs::Runtime::new().map_err(|e| format!("QuickJS 运行时初始化失败：{e}"))?;
    runtime.set_memory_limit(MEMORY_LIMIT);
    runtime.set_max_stack_size(STACK_LIMIT);
    let deadline = Rc::new(Cell::new(Some(Instant::now() + Duration::from_secs(30))));
    {
        let deadline = deadline.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || {
            deadline
                .get()
                .map(|limit| Instant::now() > limit)
                .unwrap_or(false)
        })));
    }
    let context =
        rquickjs::Context::full(&runtime).map_err(|e| format!("QuickJS 上下文初始化失败：{e}"))?;
    let modules_json = serde_json::to_string(&modules).map_err(|e| e.to_string())?;
    let entry_json = serde_json::to_string(&entry).unwrap();
    context.with(|ctx| {
        ctx.globals()
            .set("__modulesJson", modules_json)
            .map_err(|e| js_error(&ctx, e))?;
        ctx.globals()
            .set("__entryName", entry_json)
            .map_err(|e| js_error(&ctx, e))?;
        ctx.eval::<(), _>(TEST_HARNESS)
            .map_err(|e| format!("测试运行器初始化失败：{}", js_error(&ctx, e)))?;
        Ok::<(), String>(())
    })?;
    // Pump microtasks + timers until the harness reports done.
    let started = Instant::now();
    loop {
        let done = context.with(|ctx| {
            let _ = ctx.drain_jobs();
            ctx.eval::<bool, _>("__pumpTimers(); __testState.done")
                .map_err(|e| js_error(&ctx, e))
        })?;
        if done {
            break;
        }
        if started.elapsed() > Duration::from_secs(30) {
            return Err("插件测试超时（30s）：有 Promise/timer 一直未完成".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let logs = context.with(|ctx| {
        ctx.eval::<String, _>("JSON.stringify(__testState.logs)")
            .map_err(|e| js_error(&ctx, e))
    })?;
    let report = context.with(|ctx| {
        ctx.eval::<String, _>("JSON.stringify(__testState.results)")
            .map_err(|e| js_error(&ctx, e))
    })?;
    let results: Value = serde_json::from_str(&report).map_err(|e| e.to_string())?;
    let rows = results.as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        return Err(format!(
            "{entry} 没有注册任何 test(...) 用例（用全局 test(name, fn) 注册）"
        ));
    }
    let mut out = String::new();
    if let Ok(lines) = serde_json::from_str::<Vec<String>>(&logs) {
        for line in lines {
            out.push_str(&format!("  log: {line}\n"));
        }
    }
    let mut failed = 0;
    for row in &rows {
        let name = row.get("name").and_then(|v| v.as_str()).unwrap_or("?");
        match row.get("error").and_then(|v| v.as_str()) {
            None => out.push_str(&format!("✓ {name}\n")),
            Some(err) => {
                failed += 1;
                out.push_str(&format!("✗ {name}\n  {err}\n"));
            }
        }
    }
    out.push_str(&format!(
        "{} 个用例，{} 通过，{} 失败",
        rows.len(),
        rows.len() - failed,
        failed
    ));
    if failed > 0 {
        Err(out)
    } else {
        Ok(out)
    }
}

const TEST_HARNESS: &str = r#"
const __modules = JSON.parse(__modulesJson);
const __moduleCache = {};
const __testState = { done: false, results: [], logs: [] };
const __tests = [];
function test(name, fn) { __tests.push({ name: String(name), fn: fn }); }
function assert(cond, msg) {
  if (!cond) throw new Error(msg || "断言失败");
}
function assertEqual(actual, expected, msg) {
  const a = JSON.stringify(actual), b = JSON.stringify(expected);
  if (a !== b) throw new Error((msg || "assertEqual 失败") + "：期望 " + b + "，实际 " + a);
}
const console = {
  log: function () { __testState.logs.push(Array.prototype.map.call(arguments, String).join(" ")); },
  warn: function () {}, error: function () {},
};
const __timers = new Map();
let __timerSeq = 1;
function setTimeout(fn, delay) {
  const id = __timerSeq++;
  __timers.set(id, { fn: fn, due: Date.now() + Math.max(0, Number(delay) || 0), interval: 0 });
  return id;
}
function setInterval(fn, delay) {
  const every = Math.max(50, Number(delay) || 0);
  const id = __timerSeq++;
  __timers.set(id, { fn: fn, due: Date.now() + every, interval: every });
  return id;
}
function clearTimeout(id) { __timers.delete(id); }
function clearInterval(id) { __timers.delete(id); }
function __pumpTimers() {
  const now = Date.now();
  for (const entry of Array.from(__timers.entries())) {
    const id = entry[0], t = entry[1];
    if (t.due <= now) {
      if (t.interval) t.due = now + t.interval; else __timers.delete(id);
      t.fn();
    }
  }
}
function __h(type, props) {
  const children = [];
  for (let i = 2; i < arguments.length; i++) children.push(arguments[i]);
  return { __vnode: true, type: type, props: props || {}, children: children };
}
const __Fragment = "__fragment";
// "obnote" 模块在测试里只有组件/hooks 桩：真正的 host 行为请用
// mock-host 的 createMockHost 注入被测逻辑，不要 import 全局 obnote。
function __stubComponent(name) {
  const fn = function () { return { __vnode: true, type: name, props: {}, children: [] }; };
  fn.__hostName = name;
  return fn;
}
const __obnoteModule = { Fragment: __Fragment };
for (const n of ["View","Row","Column","Card","Text","Heading","Button","Input","Textarea","Toggle","Checkbox","Select","List","Table","Badge","Progress","Divider","Image","Calendar","Menu","DatePicker","Editable","Markdown","Composer","VirtualList"]) {
  __obnoteModule[n] = __stubComponent(n);
}
for (const n of ["useState","useEffect","useMemo","useRef","useCallback"]) {
  __obnoteModule[n] = function () { throw new Error(n + " 需要视图渲染运行时，mock-host 不渲染组件；请把逻辑抽成纯函数再测"); };
}
function __require(spec) {
  if (spec === "obnote" || spec === "react") return __obnoteModule;
  const base = String(spec).split("/").pop();
  const candidates = [base, base + ".tsx", base + ".ts",
    base.replace(/\.jsx?$/, ".tsx"), base.replace(/\.jsx?$/, ".ts")];
  let name = null;
  for (const c of candidates) if (__modules[c] !== undefined) { name = c; break; }
  if (!name) throw new Error("找不到模块 " + spec + "（只支持同目录相对模块）");
  if (__moduleCache[name]) return __moduleCache[name];
  const exports = {};
  __moduleCache[name] = exports;
  const module = { exports: exports };
  const factory = new Function("__exports", "__require", "__h", "__Fragment", "module",
    __modules[name] + "\n//# sourceURL=" + name);
  factory(exports, __require, __h, __Fragment, module);
  if (module.exports !== exports) __moduleCache[name] = module.exports;
  return __moduleCache[name];
}
(async function () {
  try {
    __require("./" + JSON.parse(__entryName));
  } catch (e) {
    __testState.results.push({ name: "加载测试模块", error: String(e && e.message || e) + "\n" + String(e && e.stack || "") });
    __testState.done = true;
    return;
  }
  for (const t of __tests) {
    try {
      await t.fn();
      __testState.results.push({ name: t.name });
    } catch (e) {
      __testState.results.push({ name: t.name, error: String(e && e.message || e) });
    }
  }
  __testState.done = true;
})();
"#;

/// The one bridge from JS to the host. Returns an envelope JSON
/// string: `{ok,result}` / `{ok:false,error:{code,message}}` /
/// `{__async:id}` for worker-thread methods.
fn host_bridge(shared: &Rc<RefCell<Shared>>, method: &str, params_json: &str) -> String {
    let params: Value = serde_json::from_str(params_json).unwrap_or_else(|_| json!({}));
    if method == "__ai_cancel" {
        // Internal: ai.complete handle.cancel(). Not a contract
        // method — plugins cannot call it directly (the prelude
        // owns the async id), and it only ever cancels this
        // plugin's own in-flight generation.
        if let Some(id) = params.get("id").and_then(|v| v.as_u64()) {
            if let Some(reason) = shared.borrow().cancels.get(&id) {
                reason.store(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
        return json!({"ok": true, "result": {}}).to_string();
    }
    if ASYNC_METHODS.contains(&method) {
        return spawn_async(shared, method, params);
    }
    let mut shared = shared.borrow_mut();
    match shared.session.as_mut() {
        Some(session) => session.call(method, params).to_string(),
        None => json!({
            "ok": false,
            "error": {"code": "no_session", "message": "插件尚未进入可调用 Host API 的入口"}
        })
        .to_string(),
    }
}

fn spawn_async(shared: &Rc<RefCell<Shared>>, method: &str, params: Value) -> String {
    let is_ai = method == "ai.complete" || method == "ai.invoke";
    let want_stream = is_ai
        && params
            .get("__stream")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
    let (id, tx, vault_root, dir, manifest, ctx, dry_run, limiters, grants, cancel_reason) = {
        let mut shared = shared.borrow_mut();
        let id = shared.next_async_id;
        shared.next_async_id += 1;
        shared.async_in_flight += 1;
        if shared.agent_dispatch {
            shared.quarantined_jobs.insert(id);
        }
        // Take the limiters from wherever they live; the entry
        // session keeps placeholders until poll returns them.
        let limiters = match shared.session.as_mut() {
            Some(session) => session.take_limiters(),
            None => shared.limiters.take().unwrap_or_else(fresh_limiters),
        };
        let cancel_reason = if is_ai {
            let reason = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0));
            shared.cancels.insert(id, reason.clone());
            Some(reason)
        } else {
            None
        };
        (
            id,
            shared.async_tx.clone(),
            shared.vault_root.clone(),
            shared.dir.clone(),
            shared.manifest.clone(),
            shared.async_ctx.clone(),
            shared.dry_run,
            limiters,
            shared
                .grants
                .clone()
                .unwrap_or_else(|| PluginGrants::of_manifest(&shared.manifest)),
            cancel_reason,
        )
    };
    let method = method.to_string();
    std::thread::Builder::new()
        .name("obnote-tsx-async".into())
        .spawn(move || {
            let mut session =
                HostSession::new_with_grants(&vault_root, &dir, &manifest, ctx, dry_run, &grants);
            session.set_limiters(limiters.0, limiters.1, limiters.2);
            // Chunk forwarder: session sink → AsyncMsg::Chunk.
            // Joined before Done is sent so deltas never arrive
            // after the Promise settles.
            let forwarder = if want_stream {
                let (chunk_tx, chunk_rx) = channel::<String>();
                session.set_ai_stream(Some(chunk_tx), cancel_reason.clone());
                let tx = tx.clone();
                std::thread::Builder::new()
                    .name("obnote-tsx-stream".into())
                    .spawn(move || {
                        while let Ok(delta) = chunk_rx.recv() {
                            if tx.send(AsyncMsg::Chunk { id, delta }).is_err() {
                                break;
                            }
                        }
                    })
                    .ok()
            } else {
                session.set_ai_stream(None, cancel_reason.clone());
                None
            };
            let envelope = session.call(&method, params);
            let effects = session.take_effects();
            let usage = session.take_usage();
            let limiters = session.take_limiters();
            drop(session);
            if let Some(forwarder) = forwarder {
                let _ = forwarder.join();
            }
            let _ = tx.send(AsyncMsg::Done(AsyncJobResult {
                id,
                envelope,
                effects,
                usage,
                limiters,
            }));
        })
        .ok();
    json!({ "__async": id }).to_string()
}

/// The JS prelude: vnode factory, host components, hooks, module
/// loader, `obnote` host API, timers, and the entry dispatch the
/// Rust side calls. Kept dependency-free and ES2020 (QuickJS).
const PRELUDE: &str = r##"
"use strict";
const __modules = JSON.parse(__modulesJson);
const __moduleCache = {};
const __registry = { commands: {}, views: {}, events: {}, codeBlocks: {}, settings: null };
const __instances = {};
const __handlers = {};
const __dirtyViews = new Set();
const __commandResults = [];
const __errors = [];
const __pendingAsync = new Map();
let __asyncChain = Promise.resolve();
const __timers = new Map();
let __timerSeq = 1;
let __renderCtx = null;
let __restoredState = null;

function __errText(e) {
  const message = String(e && e.message ? e.message : e);
  if (e && e.stack) {
    return message + "\n" + String(e.stack).split("\n").slice(0, 4).join("\n");
  }
  return message;
}
function __reportError(e) { __errors.push(__errText(e)); }

// ---------- vnode + components ----------
function __h(type, props) {
  const children = [];
  for (let i = 2; i < arguments.length; i++) {
    const c = arguments[i];
    if (Array.isArray(c)) { for (const x of c) children.push(x); }
    else children.push(c);
  }
  return { __vnode: true, type: type, props: props || {}, children: children };
}
const __Fragment = "__fragment";
function __makeComponent(name) {
  const fn = function () { throw new Error(name + " 是宿主组件，只能在 JSX 中使用"); };
  fn.__hostName = name;
  return fn;
}
const View = __makeComponent("View");
const Column = __makeComponent("Column");
const Row = __makeComponent("Row");
const Card = __makeComponent("Card");
const Text = __makeComponent("Text");
const Heading = __makeComponent("Heading");
const Button = __makeComponent("Button");
const Input = __makeComponent("Input");
const Textarea = __makeComponent("Textarea");
const Toggle = __makeComponent("Toggle");
const Checkbox = __makeComponent("Checkbox");
const Select = __makeComponent("Select");
const List = __makeComponent("List");
const Table = __makeComponent("Table");
const Badge = __makeComponent("Badge");
const Progress = __makeComponent("Progress");
const Divider = __makeComponent("Divider");
const Image = __makeComponent("Image");
const Calendar = __makeComponent("Calendar");
const Menu = __makeComponent("Menu");
const DatePicker = __makeComponent("DatePicker");
const Editable = __makeComponent("Editable");
const Markdown = __makeComponent("Markdown");
const Composer = __makeComponent("Composer");
const VirtualList = __makeComponent("VirtualList");

// ---------- hooks ----------
function __hookSlot(kind) {
  if (!__renderCtx) throw new Error("hooks 只能在视图组件函数中调用");
  const inst = __renderCtx.instance;
  const idx = inst.idx++;
  if (idx >= inst.hooks.length) {
    if (inst.mounted) throw new Error("hooks 数量在重渲染间变化（不要在条件分支里调用 hooks）");
    inst.hooks.push({ kind: kind, index: idx });
  }
  const slot = inst.hooks[idx];
  if (slot.kind !== kind) throw new Error("hooks 顺序在重渲染间变化");
  return slot;
}
function __depsChanged(prev, next) {
  if (!prev || !next || prev.length !== next.length) return true;
  for (let i = 0; i < prev.length; i++) if (!Object.is(prev[i], next[i])) return true;
  return false;
}
function useState(init) {
  const slot = __hookSlot("state");
  const inst = __renderCtx.instance;
  if (!("value" in slot)) {
    slot.value = typeof init === "function" ? init() : init;
    const restored = __restoredState && __restoredState[inst.viewId] &&
      __restoredState[inst.viewId][inst.path];
    if (Array.isArray(restored) && restored.length > slot.index) {
      slot.value = restored[slot.index];
    }
    slot.set = function (next) {
      const value = typeof next === "function" ? next(slot.value) : next;
      if (Object.is(value, slot.value)) return;
      slot.value = value;
      __dirtyViews.add(inst.viewId);
    };
  }
  return [slot.value, slot.set];
}
function useEffect(fn, deps) {
  const slot = __hookSlot("effect");
  if (!("deps" in slot) || deps === undefined || __depsChanged(slot.deps, deps)) {
    slot.pending = fn;
    slot.deps = deps ? deps.slice() : undefined;
    __renderCtx.effects.push(slot);
  }
}
function useMemo(fn, deps) {
  const slot = __hookSlot("memo");
  if (!("value" in slot) || deps === undefined || __depsChanged(slot.deps, deps)) {
    slot.value = fn();
    slot.deps = deps ? deps.slice() : undefined;
  }
  return slot.value;
}
function useRef(init) {
  const slot = __hookSlot("ref");
  if (!("ref" in slot)) slot.ref = { current: init };
  return slot.ref;
}
function useCallback(fn, deps) { return useMemo(function () { return fn; }, deps); }

// ---------- rendering to Schema UI ----------
function __childrenText(children) {
  let out = "";
  for (const c of children) {
    if (c === null || c === undefined || c === false || c === true) continue;
    if (Array.isArray(c)) { out += __childrenText(c); continue; }
    if (typeof c === "object") continue;
    out += String(c);
  }
  return out;
}
function __registerHandler(viewId, path, prop, fn, adapt) {
  if (typeof fn !== "function") return undefined;
  const id = "tsx:" + viewId + ":" + path + ":" + prop;
  __handlers[viewId][id] = function (payload) {
    const result = adapt ? fn(adapt(payload)) : fn(payload || {});
    if (result && typeof result.catch === "function") result.catch(__reportError);
  };
  return id;
}
function __styleOf(props) {
  const style = {};
  if (props.style && typeof props.style === "object") Object.assign(style, props.style);
  if (props.gap !== undefined && style.gap === undefined) style.gap = props.gap;
  if (props.padding !== undefined && style.padding === undefined) style.padding = props.padding;
  return Object.keys(style).length ? style : undefined;
}
function __renderChildren(children, viewId, path, inst) {
  const out = [];
  children.forEach(function (child, i) {
    const rendered = __renderNode(child, viewId, path + "." + i, inst);
    if (Array.isArray(rendered)) { for (const r of rendered) if (r) out.push(r); }
    else if (rendered) out.push(rendered);
  });
  return out;
}
function __hostNode(name, props, children, viewId, path, inst) {
  const style = __styleOf(props);
  const base = {};
  if (style) base.style = style;
  if (props.tooltip) base.tooltip = String(props.tooltip);
  if (props.disabled) base.disabled = true;
  if (typeof props.pinBottom === "number") base.pinBottom = props.pinBottom;
  if (props.key !== undefined && props.key !== null) base.key = String(props.key);
  // Drag surface (all host components): payload stays inside
  // this plugin; host enforces the size cap + owner check.
  if (props.draggable) {
    base.draggable = true;
    if (props.dragPayload !== undefined) base.dragPayload = props.dragPayload;
    if (props.dragLabel) base.dragLabel = String(props.dragLabel);
    base.eventDragStart = __registerHandler(viewId, path, "onDragStart",
      props.onDragStart, function (payload) { return payload ? payload.payload : undefined; });
    base.eventDragEnd = __registerHandler(viewId, path, "onDragEnd",
      props.onDragEnd, function (payload) { return payload; });
  }
  if (props.dropTarget) {
    base.dropTarget = true;
    if (props.dropPayload !== undefined) base.dropPayload = props.dropPayload;
    base.eventDragOver = __registerHandler(viewId, path, "onDragOver",
      props.onDragOver, function (payload) { return payload; });
    base.eventDrop = __registerHandler(viewId, path, "onDrop",
      props.onDrop, function (payload) { return payload; });
  }
  switch (name) {
    case "View": case "Column":
      return Object.assign(base, { type: "column",
        children: __renderChildren(children, viewId, path, inst) });
    case "Row":
      return Object.assign(base, { type: "row",
        children: __renderChildren(children, viewId, path, inst) });
    case "Card":
      return Object.assign(base, { type: "card", title: props.title || undefined,
        children: __renderChildren(children, viewId, path, inst) });
    case "Text":
      return Object.assign(base, { type: "text", text: __childrenText(children),
        muted: !!props.muted, size: props.size });
    case "Heading":
      return Object.assign(base, { type: "heading", text: __childrenText(children),
        level: props.level || 2 });
    case "Badge":
      return Object.assign(base, { type: "badge", text: __childrenText(children) });
    case "Divider":
      return Object.assign(base, { type: "divider" });
    case "Button":
      return Object.assign(base, { type: "button",
        label: props.label || __childrenText(children) || "按钮",
        variant: props.variant,
        event: __registerHandler(viewId, path, "onClick", props.onClick) });
    case "Input": case "Textarea": {
      const event = __registerHandler(viewId, path, "onChange", function (value) {
        if (props.onChange) props.onChange(value);
        if (props.onSubmit) props.onSubmit(value);
      }, function (payload) { return payload ? payload.value : ""; });
      return Object.assign(base, { type: name === "Input" ? "input" : "textarea",
        value: props.value === undefined || props.value === null ? "" : String(props.value),
        placeholder: props.placeholder, label: props.label,
        rows: props.rows, event: event });
    }
    case "Toggle": case "Checkbox":
      return Object.assign(base, { type: name === "Toggle" ? "toggle" : "checkbox",
        checked: !!props.checked, label: props.label || __childrenText(children) || undefined,
        event: __registerHandler(viewId, path, "onChange", props.onChange,
          function (payload) { return !!(payload && payload.value); }) });
    case "Select": {
      const options = (props.options || []).map(function (o) {
        return typeof o === "object" && o !== null
          ? { value: String(o.value), label: String(o.label !== undefined ? o.label : o.value) }
          : { value: String(o), label: String(o) };
      });
      return Object.assign(base, { type: "select",
        value: props.value === undefined ? undefined : String(props.value),
        options: options, label: props.label,
        event: __registerHandler(viewId, path, "onChange", props.onChange,
          function (payload) { return payload ? payload.value : ""; }) });
    }
    case "List": {
      if (Array.isArray(props.items)) {
        const items = props.items.map(function (item, i) {
          if (typeof item === "string") return { label: item };
          const out = { label: String(item.label !== undefined ? item.label : item),
            hint: item.hint };
          if (item.onClick) out.event = __registerHandler(viewId, path + "." + i,
            "onClick", item.onClick);
          return out;
        });
        return Object.assign(base, { type: "list", items: items });
      }
      return Object.assign(base, { type: "column",
        children: __renderChildren(children, viewId, path, inst) });
    }
    case "Table":
      return Object.assign(base, { type: "table",
        columns: (props.columns || []).map(String),
        rows: (props.rows || []).map(function (row) {
          return (row || []).map(function (cell) {
            return cell === null || cell === undefined ? "" : String(cell);
          });
        }) });
    case "Progress": {
      let value = Number(props.value) || 0;
      if (value > 1) value = value / 100;
      return Object.assign(base, { type: "progress",
        value: Math.max(0, Math.min(1, value)), label: props.label });
    }
    case "Image":
      return Object.assign(base, { type: "image", src: props.src,
        alt: props.alt, width: props.width });
    case "Calendar": {
      const entries = (props.entries || []).map(function (e) {
        return { id: String(e.id), title: String(e.title || ""),
          start: String(e.start || ""), end: e.end ? String(e.end) : undefined,
          color: e.color, allDay: e.allDay, draggable: e.draggable };
      });
      const now = new Date();
      return Object.assign(base, { type: "calendar",
        view: props.view || "month", anchor: props.anchor,
        today: props.today, selected: props.selected,
        weekStart: props.weekStart, entries: entries,
        snapMinutes: props.snapMinutes,
        eventDrop: __registerHandler(viewId, path, "onEventDrop",
          props.onEventDrop, function (payload) { return payload; }),
        nowMinutes: now.getHours() * 60 + now.getMinutes(),
        eventSelect: __registerHandler(viewId, path, "onSelect", props.onSelect,
          function (payload) { return payload ? payload.date : ""; }),
        eventOpen: __registerHandler(viewId, path, "onOpenEntry", props.onOpenEntry,
          function (payload) { return payload ? payload.entryId : ""; }),
        eventNavigate: __registerHandler(viewId, path, "onNavigate", props.onNavigate,
          function (payload) { return payload ? payload.anchor : ""; }),
        eventView: __registerHandler(viewId, path, "onViewChange", props.onViewChange,
          function (payload) { return payload ? payload.view : ""; }),
        eventDouble: __registerHandler(viewId, path, "onDoubleClickDate",
          props.onDoubleClickDate,
          function (payload) { return payload ? payload.date : ""; }) });
    }
    case "Menu": {
      const items = (props.items || []).map(function (item) {
        if (typeof item === "string") return item;
        if (!item || typeof item !== "object") return String(item);
        if (item.separator) return { separator: true };
        return { id: item.id !== undefined ? String(item.id) : undefined,
          label: String(item.label !== undefined ? item.label : (item.id || "")),
          icon: item.icon, shortcut: item.shortcut,
          checked: !!item.checked, disabled: !!item.disabled,
          danger: !!item.danger, separatorBefore: !!item.separatorBefore,
          payload: item.payload };
      });
      return Object.assign(base, { type: "menu",
        label: props.label, icon: props.icon, items: items,
        event: __registerHandler(viewId, path, "onSelect", props.onSelect,
          function (payload) {
            return { id: payload ? payload.id : "",
              payload: payload ? payload.payload : undefined };
          }) });
    }
    case "DatePicker": {
      const now = new Date();
      const pad = function (n) { return n < 10 ? "0" + n : String(n); };
      const localToday = now.getFullYear() + "-" + pad(now.getMonth() + 1) +
        "-" + pad(now.getDate());
      return Object.assign(base, { type: "date-picker",
        value: props.value === undefined || props.value === null ? "" : String(props.value),
        placeholder: props.placeholder, label: props.label,
        today: props.today || localToday, weekStart: props.weekStart,
        allowClear: props.allowClear !== false,
        clearLabel: props.clearLabel, todayLabel: props.todayLabel,
        event: __registerHandler(viewId, path, "onChange", props.onChange,
          function (payload) { return payload ? payload.value : null; }) });
    }
    case "Editable":
      return Object.assign(base, { type: "editable",
        value: props.value === undefined || props.value === null
          ? __childrenText(children) : String(props.value),
        placeholder: props.placeholder, muted: !!props.muted,
        event: __registerHandler(viewId, path, "onSubmit", props.onSubmit,
          function (payload) { return payload ? payload.value : ""; }),
        eventCancel: __registerHandler(viewId, path, "onCancel", props.onCancel) });
    case "Markdown":
      return Object.assign(base, { type: "markdown",
        text: props.text !== undefined && props.text !== null
          ? String(props.text) : __childrenText(children),
        selectable: props.selectable !== false,
        eventLink: __registerHandler(viewId, path, "onLink", props.onLink,
          function (payload) { return payload; }) });
    case "Composer": {
      const chips = (props.chips || []).map(function (chip) {
        return { id: String(chip.id !== undefined ? chip.id : chip.label),
          label: String(chip.label || ""), icon: chip.icon };
      });
      return Object.assign(base, { type: "composer",
        value: props.value === undefined || props.value === null ? "" : String(props.value),
        placeholder: props.placeholder, hint: props.hint,
        busy: !!props.busy, maxLength: props.maxLength, maxRows: props.maxRows,
        chips: chips, attachLabel: props.attachLabel,
        event: __registerHandler(viewId, path, "onSubmit", props.onSubmit,
          function (payload) { return payload ? payload.value : ""; }),
        eventStop: __registerHandler(viewId, path, "onStop", props.onStop),
        eventAttach: __registerHandler(viewId, path, "onAttach", props.onAttach),
        eventChipRemove: __registerHandler(viewId, path, "onChipRemove",
          props.onChipRemove,
          function (payload) { return payload ? payload.id : ""; }) });
    }
    case "VirtualList":
      return Object.assign(base, { type: "virtual-list",
        estimatedItemHeight: props.estimatedItemHeight,
        followTail: props.followTail,
        children: __renderChildren(children, viewId, path, inst) });
    default:
      return { type: "text", muted: true, text: "未知组件 <" + name + ">" };
  }
}
function __renderNode(node, viewId, path, inst) {
  if (node === null || node === undefined || node === false || node === true) return null;
  if (typeof node === "string" || typeof node === "number") {
    return { type: "text", text: String(node) };
  }
  if (Array.isArray(node)) return __renderChildren(node, viewId, path, inst);
  if (!node.__vnode) return { type: "text", muted: true, text: String(node) };
  const props = node.props || {};
  if (node.type === __Fragment) return __renderChildren(node.children, viewId, path, inst);
  if (typeof node.type === "function" && node.type.__hostName) {
    return __hostNode(node.type.__hostName, props, node.children, viewId, path, inst);
  }
  if (typeof node.type === "function") {
    const key = path + "|" + (props.key !== undefined ? String(props.key) : "") +
      "|" + (node.type.name || "component");
    let child = inst.children[key];
    if (!child) {
      child = { hooks: [], idx: 0, children: {}, viewId: viewId, path: key, mounted: false };
      inst.children[key] = child;
    }
    const prev = __renderCtx;
    __renderCtx = { instance: child, effects: prev.effects };
    child.idx = 0;
    child.hooks.forEach(function (slot, i) { slot.index = i; });
    let result;
    try {
      const fnProps = Object.assign({}, props, { children: node.children });
      result = node.type(fnProps);
    } finally {
      __renderCtx = prev;
    }
    if (child.mounted && child.idx !== child.hooks.length) {
      throw new Error("hooks 数量在重渲染间变化（不要在条件分支里调用 hooks）");
    }
    child.mounted = true;
    return __renderNode(result, viewId, path + ".c", child);
  }
  // Unknown lowercase/host tag: degrade with a hint, keep children.
  const kids = __renderChildren(node.children, viewId, path, inst);
  return [{ type: "text", muted: true,
    text: "未知组件 <" + String(node.type) + ">（请使用 View/Text/Button 等宿主组件）" }].concat(kids);
}
function __renderView(viewId, props) {
  const component = viewId === "__settings" ? __registry.settings
    : __registry.views[viewId];
  if (!component) {
    // No settings component is normal (manifest may not declare
    // one); degrade quietly instead of an error banner.
    if (viewId === "__settings")
      return { type: "text", muted: true, text: "该插件没有设置页" };
    throw new Error("视图 " + viewId + " 未注册");
  }
  let root = __instances[viewId];
  if (!root) {
    root = { hooks: [], idx: 0, children: {}, viewId: viewId, path: "root", mounted: false };
    __instances[viewId] = root;
  }
  __handlers[viewId] = {};
  const effects = [];
  const prev = __renderCtx;
  __renderCtx = { instance: root, effects: effects };
  root.idx = 0;
  root.hooks.forEach(function (slot, i) { slot.index = i; });
  let result;
  let schema;
  try {
    result = component(props || {});
    if (root.mounted && root.idx !== root.hooks.length) {
      throw new Error("hooks 数量在重渲染间变化（不要在条件分支里调用 hooks）");
    }
    root.mounted = true;
    // Nested function components read the effects collector from
    // the active render context, so render before restoring.
    schema = __renderNode(result, viewId, "r", root);
  } finally {
    __renderCtx = prev;
  }
  // Effects run after render; cleanups first.
  for (const slot of effects) {
    if (slot.cleanup) { try { slot.cleanup(); } catch (e) { __reportError(e); } }
    slot.cleanup = undefined;
    const fn = slot.pending;
    slot.pending = undefined;
    try {
      const cleanup = fn();
      if (typeof cleanup === "function") slot.cleanup = cleanup;
      else if (cleanup && typeof cleanup.catch === "function") cleanup.catch(__reportError);
    } catch (e) { __reportError(e); }
  }
  if (Array.isArray(schema)) return { type: "column", children: schema.filter(Boolean) };
  if (!schema) return { type: "column", children: [] };
  return schema;
}
function __errorSchema(title, e) {
  return { type: "column", children: [
    { type: "heading", level: 3, text: title },
    { type: "text", muted: true, text: __errText(e) },
  ] };
}

// ---------- host bridge ----------
const __ASYNC_METHODS = { "net.fetch": 1, "network.fetch": 1, "ai.complete": 1, "ai.invoke": 1 };
function __hostCall(method, params, onChunk, onAsyncId) {
  const invoke = function () {
    return new Promise(function (resolve, reject) {
      let envelope;
      try {
        envelope = JSON.parse(__host(method, JSON.stringify(params || {})));
      } catch (e) { reject(e); return; }
      if (envelope.__async !== undefined) {
        __pendingAsync.set(envelope.__async,
          { resolve: resolve, reject: reject, onChunk: onChunk || null });
        if (onAsyncId) onAsyncId(envelope.__async);
      } else if (envelope.ok) {
        resolve(envelope.result);
      } else {
        const err = new Error((envelope.error && envelope.error.message) || (method + " 失败"));
        err.code = envelope.error && envelope.error.code;
        reject(err);
      }
    });
  };
  if (__ASYNC_METHODS[method]) {
    // Serialize long calls per plugin: rate limiters travel with
    // the worker job, and one in flight keeps that accounting exact.
    const run = __asyncChain.then(invoke, invoke);
    __asyncChain = run.then(function () {}, function () {});
    return run;
  }
  return invoke();
}
function __obnoteAsyncResolve(id, envelopeJson) {
  const pending = __pendingAsync.get(id);
  if (!pending) return "{}";
  __pendingAsync.delete(id);
  let envelope;
  try { envelope = JSON.parse(envelopeJson); } catch (e) { pending.reject(e); return "{}"; }
  if (envelope.ok) pending.resolve(envelope.result);
  else {
    const err = new Error((envelope.error && envelope.error.message) || "异步 Host 调用失败");
    err.code = envelope.error && envelope.error.code;
    pending.reject(err);
  }
  return "{}";
}

function __obnoteStreamChunk(id, delta) {
  // delta arrives as a plain JS string (Rust JSON-encodes it
  // into the eval script), not as JSON text.
  const pending = __pendingAsync.get(id);
  if (!pending || !pending.onChunk) return "{}";
  try { pending.onChunk(String(delta)); } catch (e) { __reportError(e); }
  return "{}";
}

const obnote = {
  vault: {
    listNotes: function () { return __hostCall("vault.listNotes", {}); },
    readNote: function (path) { return __hostCall("vault.readNote", { path: path }); },
    createNote: function (path, content) {
      return __hostCall("vault.createNote", { path: path, content: content }); },
    updateNote: function (path, content) {
      return __hostCall("vault.updateNote", { path: path, content: content }); },
    deleteNote: function (path) { return __hostCall("vault.deleteNote", { path: path }); },
    renameNote: function (from, to) {
      return __hostCall("vault.renameNote", { from: from, to: to }); },
    search: function (query, limit) {
      return __hostCall("vault.search", { query: query, limit: limit }); },
  },
  data: {
    query: function (params) { return __hostCall("data.query", params || {}); },
    getProperties: function (path) {
      return __hostCall("data.getProperties", { path: path }); },
    setProperty: function (path, key, value) {
      return __hostCall("data.setProperty", { path: path, key: key, value: value }); },
  },
  editor: {
    getActiveNote: function () { return __hostCall("editor.getActiveNote", {}); },
    getSelection: function () { return __hostCall("editor.getSelection", {}); },
    insertText: function (text) { return __hostCall("editor.insertText", { text: text }); },
    replaceSelection: function (text) {
      return __hostCall("editor.replaceSelection", { text: text }); },
    setCursor: function (pos) { return __hostCall("editor.setCursor", pos || {}); },
    getBlocks: function () { return __hostCall("editor.getBlocks", {}); },
    insertBlock: function (params) { return __hostCall("editor.insertBlock", params || {}); },
    updateBlock: function (params) { return __hostCall("editor.updateBlock", params || {}); },
    deleteBlock: function (id) { return __hostCall("editor.deleteBlock", { id: id }); },
    moveBlock: function (params) { return __hostCall("editor.moveBlock", params || {}); },
  },
  ui: {
    notice: function (message) { return __hostCall("ui.notice", { message: String(message) }); },
    setStatusBar: function (text) { return __hostCall("ui.setStatusBar", { text: String(text) }); },
    openNote: function (path, opts) {
      return __hostCall("ui.openNote", { path: path, newTab: !!(opts && opts.newTab) }); },
    openView: function (viewId) { return __hostCall("ui.openView", { viewId: viewId }); },
    setViewTitle: function (viewId, title, icon) {
      return __hostCall("ui.setViewTitle", { viewId: viewId, title: title, icon: icon }); },
  },
  storage: {
    get: function (key) {
      return __hostCall("storage.get", { key: key }).then(function (r) {
        return r ? r.value : null; }); },
    set: function (key, value) { return __hostCall("storage.set", { key: key, value: value }); },
  },
  // System-keychain secrets (permission "secrets", own namespace
  // only). Use for third-party API keys instead of storage.
  secrets: {
    get: function (key) {
      return __hostCall("secrets.get", { key: key }).then(function (r) {
        return r ? r.value : null; }); },
    set: function (key, value) {
      return __hostCall("secrets.set", { key: key, value: String(value) }); },
    delete: function (key) { return __hostCall("secrets.delete", { key: key }); },
  },
  net: {
    fetch: function (url, opts) {
      opts = opts || {};
      return __hostCall("net.fetch", { url: url, method: opts.method,
        headers: opts.headers, body: opts.body }); },
  },
  clipboard: {
    read: function () { return __hostCall("clipboard.read", {}); },
    write: function (text) { return __hostCall("clipboard.write", { text: String(text) }); },
  },
  ai: {
    // onChunk(delta) receives provider text as it streams
    // (coalesced per host tick, ~120ms). The returned Promise
    // carries cancel(): generation stops between chunks and the
    // Promise rejects with err.code "cancelled" (or "timeout"
    // when timeoutMs elapses); partial text already delivered
    // via onChunk stays with the caller. Without onChunk this
    // behaves exactly as before (stream:true returns chunks[]).
    complete: function (params) {
      params = params || {};
      const onChunk = typeof params.onChunk === "function" ? params.onChunk : null;
      const clean = {};
      for (const k of Object.keys(params)) {
        if (k !== "onChunk") clean[k] = params[k];
      }
      if (onChunk) clean.__stream = true;
      let asyncId = null;
      let cancelRequested = false;
      const doCancel = function () {
        if (asyncId !== null) {
          try { __host("__ai_cancel", JSON.stringify({ id: asyncId })); } catch (e) {}
        }
      };
      const promise = __hostCall("ai.complete", clean, onChunk, function (id) {
        asyncId = id;
        if (cancelRequested) doCancel();
      });
      promise.cancel = function () {
        cancelRequested = true;
        doCancel();
      };
      return promise;
    },
  },
  log: function (message) {
    try { __host("log", JSON.stringify({ message: String(message) })); } catch (e) {}
  },
  // Plugin localizations (contributes.localizations) in the app
  // language; resolves to the string (key itself when untranslated).
  t: function (key) {
    return __hostCall("i18n.t", { key: String(key) }).then(function (r) {
      return r ? r.text : String(key); }); },
  locale: function () {
    return __hostCall("i18n.t", { key: "" }).then(function (r) {
      return r ? r.language : "zh"; }); },
  commands: {
    register: function (id, handler) { __registry.commands[id] = handler; },
  },
  views: {
    register: function (id, component) { __registry.views[id] = component; },
  },
  settings: {
    register: function (component) { __registry.settings = component; },
  },
  events: {
    on: function (name, handler) { __registry.events[name] = handler; },
  },
  codeBlocks: {
    register: function (language, handler) { __registry.codeBlocks[language] = handler; },
  },
};

// Browser-habit fetch, routed through the permission-gated bridge.
function fetch(url, opts) {
  return obnote.net.fetch(url, opts).then(function (r) {
    return {
      ok: r.status >= 200 && r.status < 300,
      status: r.status,
      headers: r.headers,
      json: function () { return Promise.resolve(r.json !== undefined ? r.json : JSON.parse(r.body)); },
      text: function () { return Promise.resolve(r.body); },
    };
  });
}
const console = {
  log: function () { obnote.log(Array.prototype.map.call(arguments, String).join(" ")); },
  warn: function () { obnote.log(Array.prototype.map.call(arguments, String).join(" ")); },
  error: function () { obnote.log(Array.prototype.map.call(arguments, String).join(" ")); },
};
function setTimeout(fn, delay) {
  if (__timers.size >= 64) throw new Error("定时器超过 64 个上限");
  const id = __timerSeq++;
  __timers.set(id, { fn: fn, due: Date.now() + Math.max(0, Number(delay) || 0), interval: 0 });
  return id;
}
function setInterval(fn, delay) {
  if (__timers.size >= 64) throw new Error("定时器超过 64 个上限");
  const every = Math.max(50, Number(delay) || 0);
  const id = __timerSeq++;
  __timers.set(id, { fn: fn, due: Date.now() + every, interval: every });
  return id;
}
function clearTimeout(id) { __timers.delete(id); }
function clearInterval(id) { __timers.delete(id); }

// ---------- modules ----------
const __obnoteModule = {
  default: obnote, obnote: obnote,
  useState: useState, useEffect: useEffect, useMemo: useMemo,
  useRef: useRef, useCallback: useCallback,
  View: View, Column: Column, Row: Row, Card: Card, Text: Text,
  Heading: Heading, Button: Button, Input: Input, Textarea: Textarea,
  Toggle: Toggle, Checkbox: Checkbox, Select: Select, List: List,
  Table: Table, Badge: Badge, Progress: Progress, Divider: Divider,
  Image: Image, Calendar: Calendar, Menu: Menu,
  DatePicker: DatePicker, Editable: Editable,
  Markdown: Markdown, Composer: Composer, VirtualList: VirtualList,
  Fragment: __Fragment,
};
function __require(spec) {
  if (spec === "obnote" || spec === "react") return __obnoteModule;
  const base = String(spec).split("/").pop();
  const candidates = [base, base + ".tsx", base + ".ts",
    base.replace(/\.jsx?$/, ".tsx"), base.replace(/\.jsx?$/, ".ts")];
  let name = null;
  for (const c of candidates) if (__modules[c] !== undefined) { name = c; break; }
  if (!name) throw new Error("找不到模块 " + spec + "（TSX 插件只支持同目录相对模块）");
  if (__moduleCache[name]) return __moduleCache[name];
  const exports = {};
  __moduleCache[name] = exports;
  const module = { exports: exports };
  const factory = new Function("__exports", "__require", "__h", "__Fragment", "module",
    __modules[name] + "\n//# sourceURL=" + name);
  factory(exports, __require, __h, __Fragment, module);
  if (module.exports !== exports) __moduleCache[name] = module.exports;
  return __moduleCache[name];
}

// ---------- entry points called from Rust ----------
function __obnoteLoad() {
  const main = __require("./main.tsx");
  if (main && typeof main.default === "function") {
    const result = main.default(obnote);
    if (result && typeof result.catch === "function") result.catch(__reportError);
  }
  return JSON.stringify({
    commands: Object.keys(__registry.commands),
    views: Object.keys(__registry.views),
    events: Object.keys(__registry.events),
    codeBlocks: Object.keys(__registry.codeBlocks),
    settings: !!__registry.settings,
  });
}
function __obnoteDispatch(exportName, payloadJson) {
  let payload = {};
  try { payload = JSON.parse(payloadJson); } catch (e) {}
  try {
    if (exportName === "obnote_on_view_render") {
      try {
        return JSON.stringify(__renderView(payload.viewId, payload));
      } catch (e) {
        obnote.log("视图渲染失败：" + __errText(e));
        return JSON.stringify(__errorSchema("插件视图出错", e));
      }
    }
    if (exportName === "obnote_on_command") {
      const handler = __registry.commands[payload.commandId];
      if (!handler) throw new Error("命令 " + payload.commandId + " 未注册");
      const result = handler(payload);
      if (result && typeof result.then === "function") {
        result.then(function (value) {
          if (value && typeof value === "object") __commandResults.push(value);
        }, __reportError);
        return "{}";
      }
      return JSON.stringify(result && typeof result === "object" ? result : {});
    }
    if (exportName === "obnote_on_event") {
      if (payload.viewId === "__event") {
        const handler = __registry.events[payload.eventId];
        if (handler) {
          const result = handler(payload.payload || {});
          if (result && typeof result.catch === "function") result.catch(__reportError);
        }
        return "{}";
      }
      const handlers = __handlers[payload.viewId] || {};
      const fn = handlers[payload.eventId];
      if (fn) fn(payload.payload || {});
      try {
        return JSON.stringify(__renderView(payload.viewId, {}));
      } catch (e) {
        obnote.log("视图渲染失败：" + __errText(e));
        return JSON.stringify(__errorSchema("插件视图出错", e));
      }
    }
    if (exportName === "obnote_on_code_block") {
      const handler = __registry.codeBlocks[payload.language];
      if (!handler) throw new Error("代码块处理器 " + payload.language + " 未注册");
      const viewId = "__codeblock:" + payload.language;
      __registry.views[viewId] = function () {
        const out = handler({ source: payload.source, language: payload.language });
        if (typeof out === "string") return __h(Text, null, out);
        return out;
      };
      try {
        return JSON.stringify(__renderView(viewId, {}));
      } catch (e) {
        return JSON.stringify(__errorSchema("代码块渲染出错", e));
      }
    }
    throw new Error("未知入口 " + exportName);
  } catch (e) {
    return JSON.stringify({ __error: __errText(e) });
  }
}
function __obnoteTick(nowMs) {
  const due = [];
  __timers.forEach(function (timer, id) {
    if (timer.due <= nowMs) due.push([id, timer]);
  });
  for (const pair of due) {
    const id = pair[0], timer = pair[1];
    if (timer.interval) timer.due = nowMs + timer.interval;
    else __timers.delete(id);
    try {
      const result = timer.fn();
      if (result && typeof result.catch === "function") result.catch(__reportError);
    } catch (e) { __reportError(e); }
  }
  const dirty = Array.from(__dirtyViews);
  __dirtyViews.clear();
  const results = __commandResults.splice(0, __commandResults.length);
  const errors = __errors.splice(0, __errors.length);
  return JSON.stringify({ dirtyViews: dirty, commandResults: results, errors: errors });
}
function __snapshotInstance(inst, out) {
  const states = [];
  let any = false;
  for (const slot of inst.hooks) {
    if (slot.kind === "state") {
      try {
        const text = JSON.stringify(slot.value);
        states.push(text === undefined ? null : JSON.parse(text));
        any = true;
      } catch (e) { states.push(null); }
    } else states.push(null);
  }
  if (any) out[inst.path] = states;
  for (const key of Object.keys(inst.children)) __snapshotInstance(inst.children[key], out);
}
function __obnoteSnapshotState() {
  const out = {};
  for (const viewId of Object.keys(__instances)) {
    const perView = {};
    __snapshotInstance(__instances[viewId], perView);
    if (Object.keys(perView).length) out[viewId] = perView;
  }
  return JSON.stringify(Object.keys(out).length ? out : null);
}
function __obnoteRestoreState(state) { __restoredState = state; return "{}"; }
function __obnoteUnload() {
  for (const viewId of Object.keys(__instances)) {
    const walk = function (inst) {
      for (const slot of inst.hooks) {
        if (slot.cleanup) { try { slot.cleanup(); } catch (e) {} }
      }
      for (const key of Object.keys(inst.children)) walk(inst.children[key]);
    };
    walk(__instances[viewId]);
  }
  __timers.clear();
  return "{}";
}
globalThis.obnote = obnote;
globalThis.__h = __h;
globalThis.__Fragment = __Fragment;
globalThis.View = View; globalThis.Column = Column; globalThis.Row = Row;
globalThis.Card = Card; globalThis.Text = Text; globalThis.Heading = Heading;
globalThis.Button = Button; globalThis.Input = Input;
globalThis.Textarea = Textarea; globalThis.Toggle = Toggle;
globalThis.Checkbox = Checkbox; globalThis.Select = Select;
globalThis.List = List; globalThis.Table = Table; globalThis.Badge = Badge;
globalThis.Progress = Progress; globalThis.Divider = Divider;
globalThis.Image = Image; globalThis.Fragment = __Fragment;
globalThis.useState = useState; globalThis.useEffect = useEffect;
globalThis.useMemo = useMemo; globalThis.useRef = useRef;
globalThis.useCallback = useCallback;
globalThis.console = console;
globalThis.setTimeout = setTimeout; globalThis.setInterval = setInterval;
globalThis.clearTimeout = clearTimeout; globalThis.clearInterval = clearInterval;
globalThis.fetch = fetch;
"##;

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(permissions: &[&str]) -> Manifest {
        serde_json::from_value(json!({
            "id": "test-tsx",
            "name": "测试 TSX",
            "version": "0.1.0",
            "kind": "tsx",
            "permissions": permissions,
            "contributes": {
                "commands": [{"id": "open", "title": "打开"}],
                "views": [{"id": "main", "title": "主视图", "location": "sidebar"}]
            }
        }))
        .unwrap()
    }

    fn plugin(source: &str, permissions: &[&str]) -> TsxPlugin {
        let dir = std::env::temp_dir().join(format!(
            "obnote-tsx-test-{}-{}",
            std::process::id(),
            source.len()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        TsxPlugin::from_sources(
            &dir,
            &dir,
            manifest(permissions),
            &[("main.tsx".into(), source.into())],
            false,
            None,
        )
        .unwrap()
    }

    fn render(plugin: &mut TsxPlugin) -> Value {
        plugin
            .call_json(
                "obnote_on_view_render",
                &json!({"viewId": "main"}),
                HostContext::default(),
            )
            .unwrap()
            .0
    }

    fn find_event(schema: &Value) -> String {
        if let Some(event) = schema.get("event").and_then(|v| v.as_str()) {
            return event.to_string();
        }
        if let Some(children) = schema.get("children").and_then(|v| v.as_array()) {
            for child in children {
                let found = find_event(child);
                if !found.is_empty() {
                    return found;
                }
            }
        }
        String::new()
    }

    const COUNTER: &str = r#"
        import { useState, useEffect, View, Text, Button } from "obnote";
        obnote.commands.register("open", async () => { await obnote.ui.openView("main"); });
        obnote.views.register("main", () => {
          const [n, setN] = useState<number>(0);
          useEffect(() => { obnote.log("effect " + n); }, [n]);
          return (
            <View>
              <Text>计数 {n}</Text>
              <Button onClick={() => setN(n + 1)}>加一</Button>
            </View>
          );
        });
    "#;

    #[test]
    fn hooks_counter_render_and_click() {
        let mut plugin = plugin(COUNTER, &[]);
        let schema = render(&mut plugin);
        assert!(schema.to_string().contains("计数 0"), "{schema}");
        let event = find_event(&schema);
        assert!(event.starts_with("tsx:main:"), "{event}");
        let (schema, effects) = plugin
            .call_json(
                "obnote_on_event",
                &json!({"viewId": "main", "eventId": event, "payload": {}}),
                HostContext::default(),
            )
            .unwrap();
        assert!(schema.to_string().contains("计数 1"), "{schema}");
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::Log(m) if m.contains("effect"))),
            "{effects:?}"
        );
    }

    #[test]
    fn bridge_permission_denied_per_call() {
        let mut plugin = plugin(
            r#"
            obnote.commands.register("open", async () => {
              try {
                await obnote["vault"]["readNote"]("秘密.md"); // 动态分发绕过静态扫描，运行时复检兜底
                await obnote.ui.notice("不该成功");
              } catch (e) {
                await obnote.ui.notice("拒绝:" + e.code);
              }
            });
            obnote.views.register("main", () => <View><Text>x</Text></View>);
            "#,
            &[],
        );
        let (_, effects) = plugin
            .call_json(
                "obnote_on_command",
                &json!({"commandId": "open"}),
                HostContext::default(),
            )
            .unwrap();
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::Notice(m) if m == "拒绝:permission_denied")),
            "{effects:?}"
        );
    }

    #[test]
    fn static_permission_scan_rejects_undeclared() {
        let dir = std::env::temp_dir();
        let err = TsxPlugin::from_sources(
            &dir,
            &dir,
            manifest(&[]),
            &[(
                "main.tsx".into(),
                "obnote.commands.register('open', async () => { await obnote.net.fetch('https://example.com'); }); obnote.views.register('main', () => null);"
                    .into(),
            )],
            false,
            None,
        )
        .err()
        .unwrap();
        assert!(err.contains("network"), "{err}");
    }

    #[test]
    fn undeclared_registration_is_load_error() {
        let dir = std::env::temp_dir();
        let err = TsxPlugin::from_sources(
            &dir,
            &dir,
            manifest(&[]),
            &[(
                "main.tsx".into(),
                "obnote.commands.register('sneaky', () => {}); obnote.commands.register('open', () => {}); obnote.views.register('main', () => null);"
                    .into(),
            )],
            false,
            None,
        )
        .err()
        .unwrap();
        assert!(err.contains("sneaky"), "{err}");
    }

    #[test]
    fn timeout_interrupts_and_marks_fatal() {
        let mut plugin = plugin(
            r#"
            obnote.commands.register("open", () => { while (true) {} });
            obnote.views.register("main", () => <View><Text>x</Text></View>);
            "#,
            &[],
        );
        let err = plugin
            .call_json(
                "obnote_on_command",
                &json!({"commandId": "open"}),
                HostContext::default(),
            )
            .err()
            .unwrap();
        assert!(!err.is_empty());
        assert!(plugin.poll().fatal.is_some());
    }

    #[test]
    fn relative_module_import_and_unknown_tag_degrade() {
        let dir = std::env::temp_dir().join(format!("obnote-tsx-mod-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut plugin = TsxPlugin::from_sources(
            &dir,
            &dir,
            manifest(&[]),
            &[
                (
                    "main.tsx".into(),
                    r#"
                    import { label } from "./util";
                    obnote.commands.register("open", () => {});
                    obnote.views.register("main", () => (
                      <View><Text>{label}</Text><div>裸标签</div></View>
                    ));
                    "#
                    .into(),
                ),
                (
                    "util.ts".into(),
                    "export const label: string = '来自模块';".into(),
                ),
            ],
            false,
            None,
        )
        .unwrap();
        let schema = render(&mut plugin);
        let text = schema.to_string();
        assert!(text.contains("来自模块"), "{text}");
        assert!(text.contains("未知组件"), "{text}");
    }

    #[test]
    fn async_host_call_resolves_via_poll() {
        let dir = std::env::temp_dir().join(format!("obnote-tsx-async-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut plugin = TsxPlugin::from_sources(
            &dir,
            &dir,
            manifest(&["ai:invoke"]),
            &[(
                "main.tsx".into(),
                r#"
                obnote.commands.register("open", async () => {
                  const r = await obnote.ai.complete({ prompt: "hi" });
                  await obnote.ui.notice("AI:" + r.text);
                  return { openView: "main" };
                });
                obnote.views.register("main", () => <View><Text>x</Text></View>);
                "#
                .into(),
            )],
            true, // dry run: ai.complete is simulated, no network
            None,
        )
        .unwrap();
        plugin
            .call_json(
                "obnote_on_command",
                &json!({"commandId": "open"}),
                HostContext::default(),
            )
            .unwrap();
        let mut noticed = false;
        let mut opened = false;
        for _ in 0..200 {
            let poll = plugin.poll();
            noticed |= poll
                .effects
                .iter()
                .any(|e| matches!(e, Effect::Notice(m) if m.contains("试运行")));
            opened |= poll
                .command_results
                .iter()
                .any(|v| v.get("openView").and_then(|x| x.as_str()) == Some("main"));
            if noticed && opened {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(noticed && opened);
    }

    #[test]
    fn ai_streaming_chunks_arrive_in_order_before_resolve() {
        let dir = std::env::temp_dir().join(format!("obnote-tsx-stream-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut plugin = TsxPlugin::from_sources(
            &dir,
            &dir,
            manifest(&["ai:invoke"]),
            &[(
                "main.tsx".into(),
                r#"
                obnote.commands.register("open", async () => {
                  const parts = [];
                  const r = await obnote.ai.complete({
                    prompt: "hi",
                    onChunk: (d) => { parts.push(d); },
                  });
                  await obnote.ui.notice(
                    "chunks=" + parts.length + " joined=" + parts.join("") +
                    " text=" + r.text);
                });
                obnote.views.register("main", () => <View><Text>x</Text></View>);
                "#
                .into(),
            )],
            true, // dry run: two mock chunks through the stream sink
            None,
        )
        .unwrap();
        plugin
            .call_json(
                "obnote_on_command",
                &json!({"commandId": "open"}),
                HostContext::default(),
            )
            .unwrap();
        let mut notice = String::new();
        for _ in 0..200 {
            let poll = plugin.poll();
            for e in &poll.effects {
                if let Effect::Notice(m) = e {
                    notice = m.clone();
                }
            }
            if !notice.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            notice.contains("joined=（试运行 Mock AI 回复）"),
            "{notice}"
        );
        assert!(notice.contains("text=（试运行 Mock AI 回复）"), "{notice}");
    }

    #[test]
    fn ai_streaming_cancel_rejects_with_cancelled_code() {
        // Real Mock provider (not dry run): generation takes
        // ~100ms of chunked emits; cancel() right after starting
        // must stop it and reject with code "cancelled", keeping
        // whatever partial text already streamed.
        let dir = std::env::temp_dir().join(format!("obnote-tsx-cancel-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut plugin = TsxPlugin::from_sources(
            &dir,
            &dir,
            manifest(&["ai:invoke"]),
            &[(
                "main.tsx".into(),
                r#"
                obnote.commands.register("open", async () => {
                  let partial = "";
                  const handle = obnote.ai.complete({
                    prompt: "请详细介绍一下插件系统",
                    onChunk: (d) => { partial += d; },
                  });
                  handle.cancel();
                  try {
                    await handle;
                    await obnote.ui.notice("not-cancelled partial=" + partial);
                  } catch (e) {
                    await obnote.ui.notice(
                      "code=" + e.code + " partial=" + partial.length);
                  }
                });
                obnote.views.register("main", () => <View><Text>x</Text></View>);
                "#
                .into(),
            )],
            false,
            None,
        )
        .unwrap();
        let ctx = HostContext {
            ai_config: Some(crate::ai::AiConfig::default()),
            ..Default::default()
        };
        plugin
            .call_json("obnote_on_command", &json!({"commandId": "open"}), ctx)
            .unwrap();
        let mut notice = String::new();
        for _ in 0..300 {
            let poll = plugin.poll();
            for e in &poll.effects {
                if let Effect::Notice(m) = e {
                    notice = m.clone();
                }
            }
            if !notice.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(notice.starts_with("code=cancelled"), "{notice}");
    }

    #[test]
    fn ai_chat_example_end_to_end() {
        // First-party chat plugin: seeded conversation renders
        // Markdown + Composer nodes; submitting streams a Mock
        // reply (with vault citation) into the view.
        let dir = std::env::temp_dir().join(format!("obnote-tsx-aichat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("data.json"),
            json!({"chat": {
                "messages": [
                    {"id": "u1", "role": "user", "text": "插件系统怎么设计？", "status": "done"},
                    {"id": "a1", "role": "assistant",
                     "text": "## 要点\n\n- 能力审批\n- 沙箱隔离\n\n```rust\nfn main() {}\n```",
                     "status": "done",
                     "citations": [{"path": "项目/插件系统设计.md", "title": "插件系统设计"}]},
                ],
                "settings": {"citeVault": true, "systemPrompt": "你是助手。"},
            }})
            .to_string(),
        )
        .unwrap();
        let manifest: Manifest =
            serde_json::from_str(include_str!("../examples/plugins/ai-chat/manifest.json"))
                .unwrap();
        let mut plugin = TsxPlugin::from_sources(
            &dir,
            &dir,
            manifest,
            &[
                (
                    "main.tsx".into(),
                    include_str!("../examples/plugins/ai-chat/main.tsx").into(),
                ),
                (
                    "chat-core.ts".into(),
                    include_str!("../examples/plugins/ai-chat/chat-core.ts").into(),
                ),
            ],
            false,
            None,
        )
        .unwrap();
        let ctx = HostContext {
            notes: vec![crate::plugin_host::NoteInfo {
                path: "项目/插件系统设计.md".into(),
                title: "插件系统设计".into(),
                word_count: 100,
                tags: vec![],
            }],
            ai_config: Some(crate::ai::AiConfig::default()),
            ..Default::default()
        };
        fn find_node_event(schema: &Value, kind: &str) -> String {
            if schema.get("type").and_then(|v| v.as_str()) == Some(kind) {
                if let Some(event) = schema.get("event").and_then(|v| v.as_str()) {
                    return event.to_string();
                }
            }
            if let Some(children) = schema.get("children").and_then(|v| v.as_array()) {
                for child in children {
                    let found = find_node_event(child, kind);
                    if !found.is_empty() {
                        return found;
                    }
                }
            }
            String::new()
        }
        let mut schema = plugin
            .call_json(
                "obnote_on_view_render",
                &json!({"viewId": "main"}),
                ctx.clone(),
            )
            .unwrap()
            .0;
        // Load effect restores the seeded conversation.
        for _ in 0..100 {
            if schema.to_string().contains("能力审批") {
                break;
            }
            let poll = plugin.poll();
            if poll.dirty_views.iter().any(|v| v == "main") {
                schema = plugin
                    .call_json(
                        "obnote_on_view_render",
                        &json!({"viewId": "main"}),
                        ctx.clone(),
                    )
                    .unwrap()
                    .0;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let text = schema.to_string();
        assert!(text.contains("\"markdown\""), "{text}");
        assert!(text.contains("\"composer\""), "{text}");
        assert!(text.contains("能力审批"), "{text}");
        assert!(text.contains("插件系统设计"), "{text}");
        // Submit a new question through the Composer event; the
        // Mock reply streams in and lands as a done message.
        let submit_event = find_node_event(&schema, "composer");
        assert!(!submit_event.is_empty(), "{text}");
        plugin
            .call_json(
                "obnote_on_event",
                &json!({
                    "viewId": "main",
                    "eventId": submit_event,
                    "payload": {"value": "插件系统设计要点是什么"},
                }),
                ctx.clone(),
            )
            .unwrap();
        let mut final_text = String::new();
        for _ in 0..300 {
            let poll = plugin.poll();
            if poll.dirty_views.iter().any(|v| v == "main") {
                schema = plugin
                    .call_json(
                        "obnote_on_view_render",
                        &json!({"viewId": "main"}),
                        ctx.clone(),
                    )
                    .unwrap()
                    .0;
                final_text = schema.to_string();
                if final_text.contains("Mock") && final_text.contains("[1]") {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            final_text.contains("插件系统设计要点是什么"),
            "{final_text}"
        );
        assert!(final_text.contains("Mock"), "{final_text}");
        assert!(final_text.contains("[1]"), "citation card: {final_text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn task_board_example_end_to_end() {
        let dir = std::env::temp_dir().join(format!("obnote-tsx-taskboard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("任务.md"),
            "# 任务\n\n- [ ] 写周报\n- [x] 开会\n- [ ] 买菜\n",
        )
        .unwrap();
        let manifest: Manifest =
            serde_json::from_str(include_str!("../examples/plugins/task-board/manifest.json"))
                .unwrap();
        let mut plugin = TsxPlugin::from_sources(
            &dir,
            &dir,
            manifest,
            &[(
                "main.tsx".into(),
                include_str!("../examples/plugins/task-board/main.tsx").into(),
            )],
            false,
            None,
        )
        .unwrap();
        let ctx = HostContext {
            notes: vec![crate::plugin_host::NoteInfo {
                path: "任务.md".into(),
                title: "任务".into(),
                word_count: 10,
                tags: vec![],
            }],
            ..Default::default()
        };
        let (schema, _) = plugin
            .call_json(
                "obnote_on_view_render",
                &json!({"viewId": "main"}),
                ctx.clone(),
            )
            .unwrap();
        assert!(!schema.to_string().contains("插件视图出错"), "{schema}");
        // Effects load tasks async; poll then re-render dirty view.
        let mut schema = schema;
        for _ in 0..50 {
            let poll = plugin.poll();
            if poll.dirty_views.iter().any(|v| v == "main") {
                schema = plugin
                    .call_json(
                        "obnote_on_view_render",
                        &json!({"viewId": "main"}),
                        ctx.clone(),
                    )
                    .unwrap()
                    .0;
                if schema.to_string().contains("写周报") {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let text = schema.to_string();
        assert!(text.contains("任务看板"), "{text}");
        assert!(text.contains("写周报"), "{text}");
        assert!(text.contains("checkbox"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn calendar_drop_writes_back_properties_end_to_end() {
        // First-party calendar plugin: host onEventDrop payload
        // in, Properties writeback (UpdateNote effects) out,
        // cross-day span preserved.
        let dir = std::env::temp_dir().join(format!("obnote-tsx-calendar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("项目")).unwrap();
        std::fs::write(
            dir.join("项目/验收.md"),
            "---\ndate: 2026-12-24\nend: 2026-12-26\n---\n\n# 验收\n",
        )
        .unwrap();
        let manifest: Manifest =
            serde_json::from_str(include_str!("../examples/plugins/calendar/manifest.json"))
                .unwrap();
        let mut plugin = TsxPlugin::from_sources(
            &dir,
            &dir,
            manifest,
            &[
                (
                    "main.tsx".into(),
                    include_str!("../examples/plugins/calendar/main.tsx").into(),
                ),
                (
                    "calendar-core.ts".into(),
                    include_str!("../examples/plugins/calendar/calendar-core.ts").into(),
                ),
            ],
            false,
            None,
        )
        .unwrap();
        let mut props = std::collections::BTreeMap::new();
        props.insert(
            "date".to_string(),
            crate::properties::PropValue::Text("2026-12-24".into()),
        );
        props.insert(
            "end".to_string(),
            crate::properties::PropValue::Text("2026-12-26".into()),
        );
        let ctx = HostContext {
            notes: vec![crate::plugin_host::NoteInfo {
                path: "项目/验收.md".into(),
                title: "验收".into(),
                word_count: 5,
                tags: vec![],
            }],
            data_notes: vec![crate::base::NoteData {
                rel_path: "项目/验收.md".into(),
                title: "验收".into(),
                folder: "项目".into(),
                tags: vec![],
                props,
                links: vec![],
                mtime: None,
                ctime: None,
                size: 0,
            }],
            ..Default::default()
        };
        fn find_drop_event(schema: &Value) -> String {
            if let Some(event) = schema.get("eventDrop").and_then(|v| v.as_str()) {
                if !event.is_empty() {
                    return event.to_string();
                }
            }
            if let Some(children) = schema.get("children").and_then(|v| v.as_array()) {
                for child in children {
                    let found = find_drop_event(child);
                    if !found.is_empty() {
                        return found;
                    }
                }
            }
            String::new()
        }
        let mut schema = plugin
            .call_json(
                "obnote_on_view_render",
                &json!({"viewId": "main"}),
                ctx.clone(),
            )
            .unwrap()
            .0;
        let mut drop_event = String::new();
        for _ in 0..100 {
            drop_event = find_drop_event(&schema);
            if !drop_event.is_empty() && schema.to_string().contains("验收") {
                break;
            }
            let poll = plugin.poll();
            if poll.dirty_views.iter().any(|v| v == "main") {
                schema = plugin
                    .call_json(
                        "obnote_on_view_render",
                        &json!({"viewId": "main"}),
                        ctx.clone(),
                    )
                    .unwrap()
                    .0;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !drop_event.is_empty(),
            "calendar schema must carry eventDrop: {schema}"
        );
        let (_, entry_effects) = plugin
            .call_json(
                "obnote_on_event",
                &json!({
                    "viewId": "main",
                    "eventId": drop_event,
                    "payload": {
                        "entryId": "note:项目/验收.md",
                        "from": {"start": "2026-12-24", "end": "2026-12-26", "allDay": true, "hadEnd": true},
                        "to": {"start": "2026-12-28", "end": "2026-12-30", "allDay": true}
                    }
                }),
                ctx.clone(),
            )
            .unwrap();
        let mut updates: Vec<String> = entry_effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::UpdateNote { content, .. } => Some(content.clone()),
                _ => None,
            })
            .collect();
        for _ in 0..100 {
            let poll = plugin.poll();
            for effect in &poll.effects {
                if let Effect::UpdateNote { content, .. } = effect {
                    updates.push(content.clone());
                }
            }
            if updates.iter().any(|c| c.contains("2026-12-30")) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            updates.iter().any(|c| c.contains("date: 2026-12-28")),
            "start writeback missing: {updates:?}"
        );
        assert!(
            updates.iter().any(|c| c.contains("end: 2026-12-30")),
            "end writeback missing: {updates:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tasks_plugin_menu_editable_datepicker_end_to_end() {
        // First-party tasks plugin: Menu / DatePicker / Editable
        // host nodes render, menu select + editable submit write
        // back to the original task lines.
        let dir = std::env::temp_dir().join(format!("obnote-tsx-tasks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("项目")).unwrap();
        std::fs::write(
            dir.join("项目/计划.md"),
            "# 计划\n\n- [ ] 逾期任务 📅 2020-01-01 ⏫ #插件\n- [ ] 待改名任务 📅 2020-01-02\n",
        )
        .unwrap();
        let manifest: Manifest =
            serde_json::from_str(include_str!("../examples/plugins/tasks/manifest.json")).unwrap();
        let mut plugin = TsxPlugin::from_sources(
            &dir,
            &dir,
            manifest,
            &[
                (
                    "main.tsx".into(),
                    include_str!("../examples/plugins/tasks/main.tsx").into(),
                ),
                (
                    "tasks-core.ts".into(),
                    include_str!("../examples/plugins/tasks/tasks-core.ts").into(),
                ),
            ],
            false,
            None,
        )
        .unwrap();
        let ctx = HostContext {
            notes: vec![crate::plugin_host::NoteInfo {
                path: "项目/计划.md".into(),
                title: "计划".into(),
                word_count: 10,
                tags: vec![],
            }],
            data_notes: vec![crate::base::NoteData {
                rel_path: "项目/计划.md".into(),
                title: "计划".into(),
                folder: "项目".into(),
                tags: vec![],
                props: std::collections::BTreeMap::new(),
                links: vec![],
                mtime: None,
                ctime: None,
                size: 0,
            }],
            ..Default::default()
        };
        fn find_node<'a>(schema: &'a Value, kind: &str, needle: &str) -> Option<&'a Value> {
            if schema.get("type").and_then(|v| v.as_str()) == Some(kind)
                && schema.to_string().contains(needle)
            {
                return Some(schema);
            }
            if let Some(children) = schema.get("children").and_then(|v| v.as_array()) {
                for child in children {
                    if let Some(found) = find_node(child, kind, needle) {
                        return Some(found);
                    }
                }
            }
            None
        }
        let mut schema = plugin
            .call_json(
                "obnote_on_view_render",
                &json!({"viewId": "main"}),
                ctx.clone(),
            )
            .unwrap()
            .0;
        for _ in 0..100 {
            if schema.to_string().contains("逾期任务") {
                break;
            }
            let poll = plugin.poll();
            if poll.dirty_views.iter().any(|v| v == "main") {
                schema = plugin
                    .call_json(
                        "obnote_on_view_render",
                        &json!({"viewId": "main"}),
                        ctx.clone(),
                    )
                    .unwrap()
                    .0;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let text = schema.to_string();
        assert!(text.contains("逾期任务"), "{text}");
        assert!(find_node(&schema, "menu", "delete").is_some(), "{text}");
        assert!(find_node(&schema, "date-picker", "").is_some(), "{text}");
        let editable = find_node(&schema, "editable", "待改名任务")
            .unwrap_or_else(|| panic!("editable node missing: {text}"))
            .clone();
        let editable_event = editable["event"].as_str().unwrap().to_string();
        let menu = find_node(&schema, "menu", "delete").unwrap().clone();
        let menu_event = menu["event"].as_str().unwrap().to_string();

        let mut updates: Vec<String> = Vec::new();
        let collect = |effects: &[Effect], updates: &mut Vec<String>| {
            for effect in effects {
                if let Effect::UpdateNote { content, .. } = effect {
                    updates.push(content.clone());
                }
            }
        };
        // Editable submit renames the second task line only.
        let (_, effects) = plugin
            .call_json(
                "obnote_on_event",
                &json!({
                    "viewId": "main",
                    "eventId": editable_event,
                    "payload": {"value": "已改名任务"}
                }),
                ctx.clone(),
            )
            .unwrap();
        collect(&effects, &mut updates);
        // Menu select "today" reschedules the first task.
        let (_, effects) = plugin
            .call_json(
                "obnote_on_event",
                &json!({
                    "viewId": "main",
                    "eventId": menu_event,
                    "payload": {"id": "today", "payload": {}}
                }),
                ctx.clone(),
            )
            .unwrap();
        collect(&effects, &mut updates);
        for _ in 0..100 {
            let poll = plugin.poll();
            collect(&poll.effects, &mut updates);
            if updates.iter().any(|c| c.contains("已改名任务"))
                && updates
                    .iter()
                    .any(|c| c.contains("逾期任务") && !c.contains("2020-01-01"))
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            updates
                .iter()
                .any(|c| c.contains("- [ ] 已改名任务 📅 2020-01-02")),
            "editable writeback missing: {updates:?}"
        );
        assert!(
            updates
                .iter()
                .any(|c| c.contains("逾期任务") && c.contains("📅 ") && !c.contains("2020-01-01")),
            "menu set-today writeback missing: {updates:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hot_reload_snapshot_restores_state() {
        let mut plugin = plugin(COUNTER, &[]);
        let schema = render(&mut plugin);
        let event = find_event(&schema);
        plugin
            .call_json(
                "obnote_on_event",
                &json!({"viewId": "main", "eventId": event, "payload": {}}),
                HostContext::default(),
            )
            .unwrap();
        let snapshot = plugin.snapshot_state().expect("snapshot");
        let dir = std::env::temp_dir();
        let mut reloaded = TsxPlugin::from_sources(
            &dir,
            &dir,
            manifest(&[]),
            &[("main.tsx".into(), COUNTER.into())],
            false,
            Some(&snapshot),
        )
        .unwrap();
        let schema = render(&mut reloaded);
        assert!(schema.to_string().contains("计数 1"), "{schema}");
    }

    #[test]
    fn mock_host_example_tests_pass() {
        // The shipped mock-host example must run green through the
        // same runner authors use (`obnote plugin test`).
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/mock-host/example.test.ts");
        let report = run_plugin_test_file(&file).unwrap();
        assert!(report.contains("6 通过"), "{report}");
    }

    #[test]
    fn plugin_test_runner_reports_failures() {
        let dir = std::env::temp_dir().join(format!("obnote-plugin-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("bad.test.ts");
        std::fs::write(
            &file,
            "test('会失败', () => { assertEqual(1, 2, '一不等于二'); });",
        )
        .unwrap();
        let err = run_plugin_test_file(&file).unwrap_err();
        assert!(
            err.contains("会失败") && err.contains("一不等于二"),
            "{err}"
        );
        std::fs::write(&file, "const x = 1;").unwrap();
        let err = run_plugin_test_file(&file).unwrap_err();
        assert!(err.contains("没有注册"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

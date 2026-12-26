//! AI sidebar UI + orchestration (P3): Ask/Edit/Agent modes, context
//! chips, streaming over a worker thread, ChangeSet review cards, and
//! the AI settings page. Provider/retrieval/diff logic lives in
//! [`crate::ai`]; this module is the GPUI surface + job state machine.

use std::cell::RefCell;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{div, px, rgb, Context, Div, FontWeight, MouseButton, ScrollHandle, SharedString};

use crate::ai::{
    self, AiConfig, AiError, AiMode, AiMsg, AiSession, ChangeSet, ChatMessage, ChatOutcome,
    Citation, FileChange, HunkState, ProviderKind, StreamEvent,
};
use crate::editor::EditorState;
use crate::icons::icon;
use crate::markdown::Block;
use crate::{
    c, icon_button, styled_spans, ActiveInput, AppView, RightView, SettingsPage, TextField,
};

pub struct AiState {
    pub config: AiConfig,
    pub mode: AiMode,
    pub sessions: Vec<AiSession>,
    pub current_id: Option<String>,
    /// Chat input reuses the editor kernel so IME composition works.
    pub input: EditorState,
    pub input_focused: bool,
    pub ctx_current: bool,
    pub ctx_selection: bool,
    pub ctx_tabs: bool,
    pub ctx_vault: bool,
    pub streaming: bool,
    pub cancel: Arc<AtomicBool>,
    pub rx: Option<Receiver<AiJobEvent>>,
    pub job: Option<AiJob>,
    pub test_result: Option<String>,
    pub show_sessions: bool,
    pub scroll: ScrollHandle,
    /// Window rect of the input box (IME candidate window anchor).
    pub input_rect: RefCell<(f32, f32, f32, f32)>,
    /// Screenshot demo: prompt to send once the index is ready.
    pub demo_pending: Option<String>,
    /// Agent paused awaiting per-call confirmation for an untrusted
    /// external MCP tool (P4).
    pub pending_confirm: Option<PendingConfirm>,
}

/// Agent loop paused on an untrusted ext.* tool call.
pub struct PendingConfirm {
    pub job: AiJob,
    /// Tool calls not yet executed (after `call`).
    pub remaining: Vec<ai::ToolCall>,
    pub call: ai::ToolCall,
    pub server: String,
    pub tool: String,
}

impl AiState {
    pub fn new(vault_root: &std::path::Path) -> AiState {
        let sessions = ai::load_sessions(vault_root);
        let current_id = sessions.first().map(|s| s.id.clone());
        AiState {
            config: AiConfig::load(),
            mode: AiMode::Ask,
            sessions,
            current_id,
            input: EditorState::new(String::new()),
            input_focused: false,
            ctx_current: true,
            ctx_selection: true,
            ctx_tabs: false,
            ctx_vault: true,
            streaming: false,
            cancel: Arc::new(AtomicBool::new(false)),
            rx: None,
            job: None,
            test_result: None,
            show_sessions: false,
            scroll: ScrollHandle::new(),
            input_rect: RefCell::new((0., 0., 0., 0.)),
            demo_pending: None,
            pending_confirm: None,
        }
    }
    pub fn current(&self) -> Option<&AiSession> {
        self.sessions
            .iter()
            .find(|s| Some(&s.id) == self.current_id.as_ref())
    }
    pub fn current_mut(&mut self) -> Option<&mut AiSession> {
        let id = self.current_id.clone()?;
        self.sessions.iter_mut().find(|s| s.id == id)
    }
}

pub enum AiJobEvent {
    Delta(String),
    ToolStarted(String),
    Done(Result<ChatOutcome, AiError>),
    TestDone(Result<String, AiError>),
}

pub struct EditTarget {
    pub rel: String,
    pub before_full: String,
    /// Selection range inside before_full; None = whole note / new note.
    pub range: Option<Range<usize>>,
    pub is_new_note: bool,
}

pub struct AiJob {
    #[allow(dead_code)] // kept for session-switch safety checks
    pub session_id: String,
    pub mode: AiMode,
    pub citations: Vec<Citation>,
    /// Full API message history for agent continuation.
    pub messages: Vec<ChatMessage>,
    pub step: usize,
    pub tool_trace: Vec<String>,
    pub proposed: Vec<FileChange>,
    pub edit_target: Option<EditTarget>,
    pub title: String,
}

impl AppView {
    pub fn open_ai_sidebar(&mut self, mode: Option<AiMode>) {
        self.sidebar.right_visible = true;
        self.sidebar.right_view = RightView::Ai;
        self.plugins.plugin_sidebar = None;
        if let Some(mode) = mode {
            self.assist.ai.mode = mode;
        }
        self.set_active_input(ActiveInput::Ai);
        self.persist_workspace();
    }

    fn ai_ensure_session(&mut self) -> String {
        if let Some(session) = self.assist.ai.current() {
            return session.id.clone();
        }
        let session = AiSession::new(self.assist.ai.mode);
        let id = session.id.clone();
        self.assist.ai.sessions.insert(0, session);
        self.assist.ai.current_id = Some(id.clone());
        id
    }

    fn ai_save_current(&mut self) {
        if let Some(session) = self.assist.ai.current().cloned() {
            ai::save_session(&self.core.index.root, &session);
        }
    }

    fn ai_new_session(&mut self) {
        let session = AiSession::new(self.assist.ai.mode);
        self.assist.ai.current_id = Some(session.id.clone());
        self.assist.ai.sessions.insert(0, session);
        self.assist.ai.show_sessions = false;
    }

    /// Context chips -> (retrieval scope, extra context text).
    fn ai_context(&mut self, query: &str) -> (Vec<Citation>, String) {
        let mut scope: Vec<String> = Vec::new();
        let mut extra = String::new();
        if self.assist.ai.ctx_selection {
            if let Some((ed, rel)) = self.focused_editor() {
                let sel = ed.selected_text().to_string();
                if !sel.trim().is_empty() {
                    extra.push_str(&format!(
                        "用户当前选区（来自《{}》）：\n{}\n",
                        crate::index::title_of(&rel),
                        sel.chars().take(4000).collect::<String>()
                    ));
                }
            }
        }
        if self.assist.ai.ctx_current {
            if let Some(rel) = self.active_rel() {
                if self.core.index.note(&rel).is_some() {
                    scope.push(rel);
                }
            }
        }
        if self.assist.ai.ctx_tabs {
            for rel in self.all_open_rels() {
                if self.core.index.note(&rel).is_some() && !scope.contains(&rel) {
                    scope.push(rel);
                }
            }
        }
        let citations = if self.assist.ai.ctx_vault {
            ai::retrieve(&self.core.index, query, &[], 6)
        } else if !scope.is_empty() {
            ai::retrieve(&self.core.index, query, &scope, 6)
        } else {
            Vec::new()
        };
        // Optional vector fusion when an embedding model is configured.
        let citations = self.ai_fuse_embeddings(query, citations);
        (citations, extra)
    }

    fn ai_fuse_embeddings(&mut self, query: &str, citations: Vec<Citation>) -> Vec<Citation> {
        if self.assist.ai.config.embedding_model.trim().is_empty() || citations.is_empty() {
            return citations;
        }
        // Refresh stale note embeddings lazily (bounded batch), then fuse.
        // Runs on the UI thread only when the user configured embeddings;
        // failures degrade to pure BM25.
        let mut emb = ai::EmbeddingIndex::load(&self.core.index.root);
        if emb.model != self.assist.ai.config.embedding_model {
            emb = ai::EmbeddingIndex {
                model: self.assist.ai.config.embedding_model.clone(),
                entries: Default::default(),
            };
        }
        let stale: Vec<(String, u64, String)> = self
            .core
            .index
            .entries
            .values()
            .filter_map(|n| {
                let content = n.content.as_ref()?;
                match emb.entries.get(&n.rel_path) {
                    Some((hash, _)) if *hash == n.hash => None,
                    _ => Some((
                        n.rel_path.clone(),
                        n.hash,
                        format!(
                            "{}\n{}",
                            n.title,
                            content.chars().take(2000).collect::<String>()
                        ),
                    )),
                }
            })
            .take(64)
            .collect();
        if !stale.is_empty() {
            let texts: Vec<String> = stale.iter().map(|(_, _, t)| t.clone()).collect();
            if let Ok(vectors) = ai::embed(&self.assist.ai.config, &texts) {
                for ((rel, hash, _), vec) in stale.into_iter().zip(vectors) {
                    emb.entries.insert(rel, (hash, vec));
                }
                emb.save(&self.core.index.root);
            }
        }
        match ai::embed(&self.assist.ai.config, &[query.to_string()]) {
            Ok(mut qv) if !qv.is_empty() => {
                ai::fuse_vector_scores(citations, &emb.vectors(), &qv.remove(0))
            }
            _ => citations,
        }
    }

    pub fn ai_send(&mut self, cx: &mut Context<Self>) {
        if self.assist.mcp.generate_open {
            self.generate_submit(cx);
            return;
        }
        if self.assist.ai.streaming {
            return;
        }
        let prompt = self.assist.ai.input.text.trim().to_string();
        if prompt.is_empty() {
            return;
        }
        self.assist.ai.input = EditorState::new(String::new());
        self.ai_send_prompt(prompt, cx);
    }

    pub fn ai_send_prompt(&mut self, prompt: String, cx: &mut Context<Self>) {
        if self.assist.ai.streaming {
            return;
        }
        let session_id = self.ai_ensure_session();
        let mode = self.assist.ai.mode;
        let (messages, citations, edit_target, title) = match mode {
            AiMode::Ask => {
                let (citations, extra) = self.ai_context(&prompt);
                let mut msgs = vec![ChatMessage::new(
                    "system",
                    ai::rag_system_prompt(&citations, &extra),
                )];
                msgs.extend(self.ai_history(&session_id));
                msgs.push(ChatMessage::new("user", prompt.clone()));
                (msgs, citations, None, String::new())
            }
            AiMode::Edit => match self.ai_edit_request(&prompt) {
                Ok((msgs, target, title)) => (msgs, Vec::new(), Some(target), title),
                Err(err) => {
                    self.ai_push_error(&session_id, &prompt, &err);
                    cx.notify();
                    return;
                }
            },
            AiMode::Agent => {
                let mut msgs = vec![ChatMessage::new("system", ai::SYSTEM_AGENT)];
                msgs.extend(self.ai_history(&session_id));
                msgs.push(ChatMessage::new("user", prompt.clone()));
                (msgs, Vec::new(), None, String::new())
            }
        };
        // Record user + streaming assistant placeholder.
        if let Some(session) = self.assist.ai.current_mut() {
            if session.messages.is_empty() {
                session.title = prompt.chars().take(24).collect();
            }
            session.mode = mode;
            session.messages.push(AiMsg::user(prompt));
            session.messages.push(AiMsg::assistant(String::new()));
            session.updated = now_secs();
        }
        self.ai_save_current();
        self.assist.ai.job = Some(AiJob {
            session_id,
            mode,
            citations,
            messages,
            step: 0,
            tool_trace: Vec::new(),
            proposed: Vec::new(),
            edit_target,
            title,
        });
        self.ai_spawn_completion(cx);
    }

    fn ai_history(&self, session_id: &str) -> Vec<ChatMessage> {
        let Some(session) = self.assist.ai.sessions.iter().find(|s| s.id == session_id) else {
            return Vec::new();
        };
        session
            .messages
            .iter()
            .filter(|m| m.role == "user" || m.role == "assistant")
            .filter(|m| !m.content.is_empty())
            .rev()
            .take(10)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|m| ChatMessage::new(&m.role, m.content.clone()))
            .collect()
    }

    fn ai_edit_request(
        &mut self,
        prompt: &str,
    ) -> Result<(Vec<ChatMessage>, EditTarget, String), String> {
        // "新建笔记：<主题>" generates a new-note ChangeSet.
        if let Some(topic) = prompt
            .strip_prefix("新建笔记")
            .map(|s| s.trim_start_matches(['：', ':', ' ']).to_string())
            .filter(|s| !s.is_empty())
        {
            let rel = format!("{}.md", topic.chars().take(40).collect::<String>());
            let msgs = vec![
                ChatMessage::new(
                    "system",
                    format!(
                        "{} [[obnote:new-note]] 只输出笔记 Markdown 全文。",
                        ai::SYSTEM_EDIT
                    ),
                ),
                ChatMessage::new("user", topic.clone()),
            ];
            return Ok((
                msgs,
                EditTarget {
                    rel: rel.clone(),
                    before_full: String::new(),
                    range: None,
                    is_new_note: true,
                },
                format!("新建笔记 {rel}"),
            ));
        }
        let Some(rel) = self
            .active_rel()
            .filter(|r| self.core.index.note(r).is_some())
        else {
            return Err("Edit 模式需要先打开一篇笔记（或用「新建笔记：主题」）".into());
        };
        let leaf = self.space.focused_leaf;
        self.ensure_editor(leaf, &rel);
        let (full, selection) = {
            let ed = self.edit.editors.get(&(leaf, rel.clone())).unwrap();
            (ed.text.clone(), ed.selection())
        };
        let use_selection = self.assist.ai.ctx_selection && selection.start < selection.end;
        let (target_text, range) = if use_selection {
            (full[selection.clone()].to_string(), Some(selection))
        } else {
            (full.clone(), None)
        };
        let msgs = vec![
            ChatMessage::new("system", ai::SYSTEM_EDIT),
            ChatMessage::new(
                "user",
                format!("指令：{prompt}\n<target>\n{target_text}\n</target>"),
            ),
        ];
        Ok((
            msgs,
            EditTarget {
                rel: rel.clone(),
                before_full: full,
                range,
                is_new_note: false,
            },
            format!(
                "{}《{}》",
                prompt.chars().take(16).collect::<String>(),
                crate::index::title_of(&rel)
            ),
        ))
    }

    fn ai_push_error(&mut self, _session_id: &str, prompt: &str, err: &str) {
        self.ai_ensure_session();
        if let Some(session) = self.assist.ai.current_mut() {
            session.messages.push(AiMsg::user(prompt.to_string()));
            let mut msg = AiMsg::assistant(err.to_string());
            msg.role = "error".into();
            session.messages.push(msg);
        }
        self.ai_save_current();
    }

    fn ai_spawn_completion(&mut self, _cx: &mut Context<Self>) {
        let Some(job) = &self.assist.ai.job else {
            return;
        };
        let config = self.assist.ai.config.clone();
        let messages = job.messages.clone();
        let tools = if job.mode == AiMode::Agent {
            // Unified tool table: built-ins + plugin commands + ext MCP.
            Some(self.agent_tool_defs())
        } else {
            None
        };
        self.assist.ai.cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.assist.ai.cancel.clone();
        let (tx, rx) = channel::<AiJobEvent>();
        self.assist.ai.rx = Some(rx);
        self.assist.ai.streaming = true;
        std::thread::Builder::new()
            .name("obnote-ai".into())
            .spawn(move || {
                let tx2 = tx.clone();
                let result =
                    ai::stream_chat(&config, &messages, tools.as_ref(), &cancel, &mut |event| {
                        match event {
                            StreamEvent::Text(text) => {
                                let _ = tx2.send(AiJobEvent::Delta(text));
                            }
                            StreamEvent::ToolCallStarted(name) => {
                                let _ = tx2.send(AiJobEvent::ToolStarted(name));
                            }
                        }
                    });
                let _ = tx.send(AiJobEvent::Done(result));
            })
            .ok();
    }

    pub fn ai_stop(&mut self) {
        self.assist.ai.cancel.store(true, Ordering::Relaxed);
    }

    /// Drain worker events; called from the 120ms poll loop.
    pub fn ai_poll(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        let events: Vec<AiJobEvent> = match &self.assist.ai.rx {
            Some(rx) => rx.try_iter().collect(),
            None => Vec::new(),
        };
        for event in events {
            changed = true;
            match event {
                AiJobEvent::Delta(text) => {
                    if let Some(session) = self.assist.ai.current_mut() {
                        if let Some(last) = session.messages.last_mut() {
                            if last.role == "assistant" {
                                last.content.push_str(&text);
                            }
                        }
                    }
                }
                AiJobEvent::ToolStarted(name) => {
                    if let Some(job) = &mut self.assist.ai.job {
                        job.tool_trace.push(format!("调用工具 {name}…"));
                    }
                    if let Some(session) = self.assist.ai.current_mut() {
                        if let Some(last) = session.messages.last_mut() {
                            last.tool_trace.push(format!("调用工具 {name}…"));
                        }
                    }
                }
                AiJobEvent::TestDone(result) => {
                    self.assist.ai.test_result = Some(match result {
                        Ok(msg) => msg,
                        Err(err) => err.describe(),
                    });
                }
                AiJobEvent::Done(result) => {
                    self.assist.ai.streaming = false;
                    self.assist.ai.rx = None;
                    self.ai_finish(result, cx);
                }
            }
        }
        if changed {
            self.assist.ai.scroll.scroll_to_bottom();
        }
        changed
    }

    fn ai_finish(&mut self, result: Result<ChatOutcome, AiError>, cx: &mut Context<Self>) {
        let Some(mut job) = self.assist.ai.job.take() else {
            return;
        };
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(err) => {
                if let Some(session) = self.assist.ai.current_mut() {
                    if let Some(last) = session.messages.last_mut() {
                        if last.content.is_empty() {
                            last.content = err.describe();
                            last.role = "error".into();
                        } else {
                            last.content
                                .push_str(&format!("\n\n（{}）", err.describe()));
                        }
                    }
                }
                self.ai_save_current();
                return;
            }
        };
        match job.mode {
            AiMode::Ask => {
                if let Some(session) = self.assist.ai.current_mut() {
                    if let Some(last) = session.messages.last_mut() {
                        if last.content.is_empty() {
                            last.content = outcome.text.clone();
                        }
                        last.citations = job.citations.clone();
                        last.tool_trace = job.tool_trace.clone();
                    }
                }
            }
            AiMode::Edit => {
                let target = job.edit_target.take().unwrap();
                let after_full = if target.is_new_note {
                    outcome.text.clone()
                } else if let Some(range) = &target.range {
                    let mut text = target.before_full.clone();
                    text.replace_range(range.clone(), outcome.text.trim_end_matches('\n'));
                    text
                } else {
                    outcome.text.clone()
                };
                let changeset =
                    ChangeSet::single(&target.rel, &job.title, &target.before_full, &after_full);
                if let Some(session) = self.assist.ai.current_mut() {
                    if let Some(last) = session.messages.last_mut() {
                        last.content = format!(
                            "已生成修改预览（{} 处变更），逐段接受/拒绝后点「应用」落盘：",
                            changeset.files[0].hunks.len()
                        );
                        last.changeset = Some(changeset);
                    }
                }
            }
            AiMode::Agent => {
                if !outcome.tool_calls.is_empty()
                    && job.step < self.assist.ai.config.agent_max_steps.max(1)
                {
                    let mut assistant = ChatMessage::new("assistant", outcome.text.clone());
                    assistant.tool_calls = outcome.tool_calls.clone();
                    job.messages.push(assistant);
                    let calls = outcome.tool_calls.clone();
                    self.ai_run_agent_calls(job, calls, cx);
                    return;
                }
                if let Some(session) = self.assist.ai.current_mut() {
                    if let Some(last) = session.messages.last_mut() {
                        if last.content.is_empty() {
                            last.content = outcome.text.clone();
                        }
                        last.tool_trace = job.tool_trace.clone();
                        if !job.proposed.is_empty() {
                            last.content.push_str(&format!(
                                "\n\nAgent 提议了 {} 个文件变更，审核后应用：",
                                job.proposed.len()
                            ));
                            last.changeset = Some(ChangeSet {
                                id: format!("cs-agent-{}", now_secs()),
                                title: "Agent 提议的变更".into(),
                                files: job.proposed.clone(),
                                applied: false,
                            });
                        }
                    }
                }
            }
        }
        if let Some(session) = self.assist.ai.current_mut() {
            session.updated = now_secs();
        }
        self.ai_save_current();
    }

    /// Execute agent tool calls sequentially. Untrusted external MCP
    /// tools pause the loop for per-call user confirmation (P4);
    /// everything else runs immediately on the UI thread.
    fn ai_run_agent_calls(
        &mut self,
        mut job: AiJob,
        calls: Vec<ai::ToolCall>,
        cx: &mut Context<Self>,
    ) {
        let mut iter = calls.into_iter().peekable();
        while let Some(call) = iter.next() {
            if let Some((server, tool)) = self.ext_tool_for_wire(&call.name) {
                let trusted = self
                    .assist
                    .mcp
                    .connected
                    .get(&server)
                    .map(|c| c.config.trusted)
                    .unwrap_or(false);
                if !trusted {
                    let trace = format!("等待确认：ext.{server}.{tool}");
                    job.tool_trace.push(trace.clone());
                    if let Some(session) = self.assist.ai.current_mut() {
                        if let Some(last) = session.messages.last_mut() {
                            last.tool_trace.push(trace);
                        }
                    }
                    self.assist.ai.pending_confirm = Some(PendingConfirm {
                        job,
                        remaining: iter.collect(),
                        call,
                        server,
                        tool,
                    });
                    cx.notify();
                    return;
                }
            }
            let (result_text, trace) = self.ai_exec_tool(&call, &mut job);
            job.tool_trace.push(trace.clone());
            if let Some(session) = self.assist.ai.current_mut() {
                if let Some(last) = session.messages.last_mut() {
                    last.tool_trace.push(trace);
                }
            }
            let mut tool_msg = ChatMessage::new("tool", result_text);
            tool_msg.tool_call_id = Some(call.id.clone());
            job.messages.push(tool_msg);
        }
        job.step += 1;
        self.assist.ai.job = Some(job);
        self.ai_spawn_completion(cx);
    }

    /// User approved/denied a paused external tool call.
    pub fn ai_resolve_confirm(&mut self, approved: bool, cx: &mut Context<Self>) {
        let Some(mut pending) = self.assist.ai.pending_confirm.take() else {
            return;
        };
        let (result_text, trace) = if approved {
            self.ai_exec_tool(&pending.call, &mut pending.job)
        } else {
            (
                "用户拒绝了这次外部工具调用。".to_string(),
                format!("已拒绝 ext.{}.{}", pending.server, pending.tool),
            )
        };
        pending.job.tool_trace.push(trace.clone());
        if let Some(session) = self.assist.ai.current_mut() {
            if let Some(last) = session.messages.last_mut() {
                last.tool_trace.push(trace);
            }
        }
        let mut tool_msg = ChatMessage::new("tool", result_text);
        tool_msg.tool_call_id = Some(pending.call.id.clone());
        pending.job.messages.push(tool_msg);
        let remaining = std::mem::take(&mut pending.remaining);
        self.ai_run_agent_calls(pending.job, remaining, cx);
    }

    fn ext_tool_for_wire(&self, wire_name: &str) -> Option<(String, String)> {
        self.assist
            .mcp
            .ext_tools()
            .into_iter()
            .find(|t| t.wire_name() == wire_name)
            .map(|t| (t.server, t.name))
    }

    /// Execute one agent tool; writes become proposed ChangeSet files.
    fn ai_exec_tool(&mut self, call: &ai::ToolCall, job: &mut AiJob) -> (String, String) {
        let args: serde_json::Value =
            serde_json::from_str(&call.arguments).unwrap_or(serde_json::json!({}));
        let arg = |key: &str| {
            args.get(key)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        };
        match call.name.as_str() {
            "vault_search" => {
                let query = arg("query");
                let hits = ai::retrieve(&self.core.index, &query, &[], 6);
                let text = if hits.is_empty() {
                    "无结果".to_string()
                } else {
                    hits.iter()
                        .enumerate()
                        .map(|(i, h)| {
                            format!(
                                "[{}] 《{}》（{}）\n{}",
                                i + 1,
                                h.title,
                                h.rel_path,
                                h.snippet.chars().take(300).collect::<String>()
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n\n")
                };
                (text, format!("vault_search「{query}」→ {} 条", hits.len()))
            }
            "note_read" => {
                let path = arg("path");
                match self.core.index.note(&path).and_then(|n| n.content.clone()) {
                    Some(content) => (
                        content.chars().take(8000).collect(),
                        format!("note_read {path}"),
                    ),
                    None => (
                        format!("笔记不存在：{path}"),
                        format!("note_read {path}（不存在）"),
                    ),
                }
            }
            "data_query" => {
                let notes = self.note_data_all();
                let mut filters = Vec::new();
                if !arg("filter").is_empty() {
                    filters.push(crate::base::Filter::Expr(arg("filter")));
                }
                if !arg("folder").is_empty() {
                    filters.push(crate::base::Filter::Expr(format!(
                        "file.inFolder({})",
                        serde_json::to_string(&arg("folder")).unwrap_or_default()
                    )));
                }
                if !arg("tag").is_empty() {
                    filters.push(crate::base::Filter::Expr(format!(
                        "file.hasTag({})",
                        serde_json::to_string(arg("tag").trim_start_matches('#'))
                            .unwrap_or_default()
                    )));
                }
                let def = crate::base::BaseDef {
                    filters: if filters.is_empty() {
                        None
                    } else {
                        Some(crate::base::Filter::And(filters))
                    },
                    formulas: Vec::new(),
                    display_names: Default::default(),
                    relations: Default::default(),
                    views: Vec::new(),
                    ..Default::default()
                };
                let matched: Vec<String> = notes
                    .iter()
                    .filter(|n| crate::base::matches(&def, n))
                    .take(50)
                    .map(|n| format!("{}（{}）", n.title, n.rel_path))
                    .collect();
                (
                    if matched.is_empty() {
                        "无匹配".into()
                    } else {
                        matched.join("\n")
                    },
                    format!("data_query → {} 条", matched.len()),
                )
            }
            "note_create" | "note_update" => {
                let path = arg("path");
                let content = arg("content");
                if !path.ends_with(".md") || path.starts_with(".obnote/") {
                    return (
                        format!("路径不合法：{path}"),
                        format!("{} 拒绝 {path}", call.name),
                    );
                }
                let before = self
                    .core
                    .index
                    .note(&path)
                    .and_then(|n| n.content.clone())
                    .unwrap_or_default();
                job.proposed.push(ai::diff_file(&path, &before, &content));
                (
                    "已生成待审核 ChangeSet，用户批准后落盘。".into(),
                    format!("{} 提议 {}（待审核）", call.name, path),
                )
            }
            other if other.starts_with("ext__") => match self.ext_tool_for_wire(other) {
                Some((server, tool)) => {
                    let result = match self.assist.mcp.connected.get_mut(&server) {
                        Some(client) => client.call_tool(&tool, args.clone()),
                        None => Err(format!("MCP server {server} 未连接")),
                    };
                    match result {
                        Ok(text) => (text, format!("ext.{server}.{tool} → ok")),
                        Err(err) => (
                            format!("外部工具失败：{err}"),
                            format!("ext.{server}.{tool} → 失败"),
                        ),
                    }
                }
                None => (format!("未知外部工具 {other}"), format!("未知工具 {other}")),
            },
            other if other.starts_with("plugin__") => {
                // Plugin command via the unified registry. Write
                // effects become proposed ChangeSet files — Agent
                // invocation never writes directly.
                let target = self.core.registry.commands.iter().find_map(|cmd| {
                    if let crate::plugin::CommandAction::PluginCommand {
                        plugin_id,
                        command_id,
                    } = &cmd.action
                    {
                        let wire = format!(
                            "plugin__{}__{}",
                            plugin_id.replace(['.', '-'], "_"),
                            command_id.replace(['.', '-'], "_")
                        );
                        if wire == other {
                            return Some((
                                plugin_id.clone(),
                                command_id.clone(),
                                cmd.title.clone(),
                            ));
                        }
                    }
                    None
                });
                match target {
                    Some((plugin_id, command_id, title)) => {
                        let mut plugin = match self.plugins.loaded_plugins.remove(&plugin_id) {
                            Some(p) => p,
                            None => {
                                return (
                                    format!("插件 {plugin_id} 未加载"),
                                    format!("plugin {plugin_id} 未加载"),
                                )
                            }
                        };
                        let ctx = self.host_context();
                        plugin.set_agent_dispatch(true);
                        let outcome = plugin.call_json(
                            "obnote_on_command",
                            &serde_json::json!({"commandId": command_id}),
                            ctx,
                        );
                        plugin.set_agent_dispatch(false);
                        match outcome {
                            Ok((_value, effects)) => {
                                self.plugins
                                    .loaded_plugins
                                    .insert(plugin_id.clone(), plugin);
                                let mut notes = Vec::new();
                                for effect in effects {
                                    match effect {
                                        crate::plugin_host::Effect::CreateNote {
                                            path,
                                            content,
                                        }
                                        | crate::plugin_host::Effect::UpdateNote {
                                            path,
                                            content,
                                        } => {
                                            let before = self
                                                .core
                                                .index
                                                .note(&path)
                                                .and_then(|n| n.content.clone())
                                                .unwrap_or_default();
                                            job.proposed
                                                .push(ai::diff_file(&path, &before, &content));
                                            notes.push(format!("提议修改 {path}（待审核）"));
                                        }
                                        crate::plugin_host::Effect::BlockWrite {
                                            path,
                                            xml,
                                            op,
                                            summary,
                                            ..
                                        } => {
                                            // Block writes review as a
                                            // block ChangeSet (projection
                                            // diff + op), never direct.
                                            let before_xml = std::fs::read_to_string(
                                                self.core.index.root.join(&path),
                                            )
                                            .unwrap_or_default();
                                            let before = crate::qdoc_index::extract(&before_xml)
                                                .map(|ex| ex.projection)
                                                .unwrap_or_default();
                                            let after = crate::qdoc_index::extract(&xml)
                                                .map(|ex| ex.projection)
                                                .unwrap_or_default();
                                            let mut file = ai::diff_file(&path, &before, &after);
                                            file.block_op = Some(op);
                                            file.block_summary = Some(summary.clone());
                                            job.proposed.push(file);
                                            notes.push(format!(
                                                "提议块操作 {path}：{summary}（待审核）"
                                            ));
                                        }
                                        crate::plugin_host::Effect::Notice(m) => notes.push(m),
                                        crate::plugin_host::Effect::SetStatus(t) => {
                                            self.plugins.plugin_status.insert(plugin_id.clone(), t);
                                        }
                                        crate::plugin_host::Effect::Log(m) => {
                                            eprintln!("obnote: plugin {plugin_id}: {m}");
                                        }
                                        crate::plugin_host::Effect::InsertText(_)
                                        | crate::plugin_host::Effect::ReplaceSelection(_) => {
                                            notes.push("（编辑器写入请求已忽略：Agent 调用不直接改编辑器）".into());
                                        }
                                        crate::plugin_host::Effect::DeleteNote { path } => {
                                            notes.push(format!("（删除 {path} 请求已忽略：Agent 调用不直接删文件）"));
                                        }
                                        crate::plugin_host::Effect::RenameNote { from, to } => {
                                            notes.push(format!("（重命名 {from} → {to} 请求已忽略：Agent 调用不直接改文件）"));
                                        }
                                        crate::plugin_host::Effect::ClipboardWrite(_) => {
                                            notes.push("（剪贴板写入请求已忽略）".into());
                                        }
                                        crate::plugin_host::Effect::SetCursor { .. }
                                        | crate::plugin_host::Effect::OpenNote { .. }
                                        | crate::plugin_host::Effect::OpenView { .. }
                                        | crate::plugin_host::Effect::SetViewTitle { .. } => {}
                                    }
                                }
                                (
                                    if notes.is_empty() {
                                        format!("插件命令「{title}」已执行")
                                    } else {
                                        notes.join("\n")
                                    },
                                    format!("plugin {plugin_id}.{command_id} → ok"),
                                )
                            }
                            Err(err) => {
                                self.plugins
                                    .plugin_errors
                                    .insert(plugin_id.clone(), err.clone());
                                self.rebuild_registry();
                                (
                                    format!("插件命令失败：{err}"),
                                    format!("plugin {plugin_id}.{command_id} → 失败"),
                                )
                            }
                        }
                    }
                    None => (format!("未知插件工具 {other}"), format!("未知工具 {other}")),
                }
            }
            other => (format!("未知工具 {other}"), format!("未知工具 {other}")),
        }
    }

    /// Apply the accepted hunks of a message's ChangeSet to disk.
    pub fn ai_apply_changeset(&mut self, msg_idx: usize, cx: &mut Context<Self>) {
        let changeset = {
            let Some(session) = self.assist.ai.current() else {
                return;
            };
            let Some(msg) = session.messages.get(msg_idx) else {
                return;
            };
            let Some(cs) = &msg.changeset else { return };
            if cs.applied {
                return;
            }
            cs.clone()
        };
        let mut applied_files = 0;
        for file in &changeset.files {
            if file.rel_path.ends_with(".xml") {
                self.core.status_msg =
                    "富文档不支持文本 ChangeSet 落盘，请在富文档编辑器中修改".into();
                continue;
            }
            let result = ai::apply_file_change(file);
            if result == file.before {
                continue;
            }
            // Open + clean editor: replace through the buffer so the
            // change lands in the undo stack.
            let leaf = self.space.focused_leaf;
            let open_clean = self
                .edit
                .editors
                .get(&(leaf, file.rel_path.clone()))
                .map(|ed| !ed.dirty && !ed.is_composing())
                .unwrap_or(false);
            if open_clean {
                if let Some(ed) = self.edit.editors.get_mut(&(leaf, file.rel_path.clone())) {
                    ed.anchor = 0;
                    ed.head = ed.text.len();
                    ed.insert_text(&result);
                }
                self.after_edit(cx);
                self.save_rel(&file.rel_path);
            } else {
                match crate::vaultfs::atomic_write(
                    &self.core.index.root,
                    &file.rel_path,
                    result.as_bytes(),
                ) {
                    Ok(()) => {
                        self.record_self_write(&file.rel_path, &result);
                        self.core.index.upsert_content(&file.rel_path, &result);
                        if self.is_open(&file.rel_path) && !self.rel_is_dirty(&file.rel_path) {
                            self.refresh_editors(&file.rel_path, &result);
                        } else if self.is_open(&file.rel_path) {
                            self.sync
                                .conflicts
                                .insert(file.rel_path.clone(), result.clone());
                        }
                    }
                    Err(err) => {
                        self.core.status_msg = format!("AI 变更落盘失败：{err}");
                        continue;
                    }
                }
            }
            applied_files += 1;
        }
        if let Some(session) = self.assist.ai.current_mut() {
            if let Some(msg) = session.messages.get_mut(msg_idx) {
                if let Some(cs) = &mut msg.changeset {
                    cs.applied = true;
                }
            }
        }
        self.ai_save_current();
        self.core.status_msg = if applied_files > 0 {
            format!("AI 变更已应用（{applied_files} 个文件），可在编辑器撤销")
        } else {
            "没有已接受的变更，未落盘".into()
        };
    }

    pub fn ai_test_connection(&mut self) {
        if self.assist.ai.streaming {
            return;
        }
        let config = self.assist.ai.config.clone();
        self.assist.ai.test_result = Some("测试中…".into());
        let (tx, rx) = channel::<AiJobEvent>();
        self.assist.ai.rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(AiJobEvent::TestDone(ai::test_connection(&config)));
        });
    }

    pub fn ai_save_config(&mut self) {
        match self.assist.ai.config.save() {
            Ok(()) => {}
            Err(err) => self.core.status_msg = err,
        }
    }

    /// Inline AI entry (editor context menu / shortcut).
    pub fn ai_inline(&mut self, action: &str, cx: &mut Context<Self>) {
        let instruction = match action {
            "rewrite" => "改写以下文本，保持原意，表达更简洁流畅",
            "continue" => "续写以下文本，自然衔接",
            "summarize" => "总结以下文本为简洁要点",
            "translate" => "翻译以下文本（中英互译）",
            _ => "改写以下文本",
        };
        self.open_ai_sidebar(Some(AiMode::Edit));
        self.assist.ai.ctx_selection = true;
        self.ai_send_prompt(instruction.to_string(), cx);
    }
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

impl AppView {
    pub fn render_ai_sidebar(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme();
        let mut root = div()
            .w(px(self.sidebar.right_width))
            .flex_none()
            .flex()
            .flex_col()
            .bg(c(t.bg_secondary));

        // Header: title + session actions.
        root = root.child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(12.))
                .pt(px(10.))
                .pb(px(6.))
                .child(icon("sparkles", 15., c(t.accent)))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(px(self.ui_fs()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(t.text))
                        .child(
                            self.assist
                                .ai
                                .current()
                                .map(|s| s.title.clone())
                                .unwrap_or_else(|| "AI 助手".into()),
                        ),
                )
                .child(
                    icon_button(
                        &t,
                        "ai-sessions",
                        "list",
                        self.assist.ai.show_sessions,
                        "会话列表",
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.assist.ai.show_sessions = !this.assist.ai.show_sessions;
                        cx.notify();
                    })),
                )
                .child(
                    icon_button(&t, "ai-new", "plus", false, "新建会话").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.ai_new_session();
                            cx.notify();
                        },
                    )),
                ),
        );

        // Mode segmented control.
        let mut modes = div()
            .mx(px(12.))
            .flex()
            .gap(px(2.))
            .p(px(3.))
            .rounded(px(8.))
            .bg(c(t.bg_primary_alt))
            .border_1()
            .border_color(c(t.border));
        for mode in [AiMode::Ask, AiMode::Edit, AiMode::Agent] {
            let selected = self.assist.ai.mode == mode;
            modes = modes.child(
                div()
                    .id(SharedString::from(format!("ai-mode-{}", mode.label())))
                    .flex_1()
                    .py(px(4.))
                    .rounded(px(6.))
                    .flex()
                    .justify_center()
                    .when(selected, |d| d.bg(c(t.bg_active)))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .text_size(px(12.))
                    .font_weight(if selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(c(if selected { t.text } else { t.text_muted }))
                    .child(mode.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.assist.ai.mode = mode;
                        cx.notify();
                    })),
            );
        }
        root = root.child(modes);

        // Generation entry: .base database view only (in-app AI
        // plugin generation removed; plugins are TSX source from
        // GitHub / the market).
        root = root.child(
            div().mx(px(12.)).mt(px(8.)).flex().gap(px(6.)).child(
                div()
                    .id("ai-gen-base")
                    .flex_1()
                    .py(px(5.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(c(t.border))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .flex()
                    .justify_center()
                    .text_size(px(12.))
                    .text_color(c(t.text_muted))
                    .child("✦ 生成数据库视图")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_generate();
                        cx.notify();
                    })),
            ),
        );
        if self.assist.mcp.generate_open {
            root = root.child(self.render_generate_panel(cx));
        }
        if let Some(pending) = &self.assist.ai.pending_confirm {
            let server = pending.server.clone();
            let tool = pending.tool.clone();
            let args_preview: String = pending.call.arguments.chars().take(200).collect();
            root = root.child(
                div()
                    .mx(px(12.))
                    .mt(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .p(px(12.))
                    .rounded(px(10.))
                    .bg(c(t.bg_primary))
                    .border_1()
                    .border_color(c(0xe0a030))
                    .child(
                        div()
                            .text_size(px(self.ui_fs()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text))
                            .child(format!("确认外部工具调用 ext.{server}.{tool}")),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .line_height(px(16.))
                            .text_color(c(t.text_muted))
                            .child(format!("该 MCP server 未标记信任。参数：{args_preview}")),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(
                                div()
                                    .id("ext-confirm-deny")
                                    .px(px(12.))
                                    .py(px(5.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(c(t.border))
                                    .text_size(px(12.))
                                    .text_color(c(0xe5534b))
                                    .child("拒绝")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.ai_resolve_confirm(false, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("ext-confirm-allow")
                                    .px(px(12.))
                                    .py(px(5.))
                                    .rounded(px(6.))
                                    .bg(c(t.accent_deep))
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(0xffffff))
                                    .child("允许这一次")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.ai_resolve_confirm(true, cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }

        if self.assist.ai.show_sessions {
            root = root.child(self.render_ai_sessions(cx));
        }

        // Messages.
        let mut scroll = div()
            .id("ai-scroll")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .track_scroll(&self.assist.ai.scroll)
            .px(px(12.))
            .py(px(10.))
            .flex()
            .flex_col()
            .gap(px(12.));
        let session = self.assist.ai.current().cloned();
        match &session {
            None => {
                scroll = scroll.child(self.render_ai_welcome(cx));
            }
            Some(session) if session.messages.is_empty() => {
                scroll = scroll.child(self.render_ai_welcome(cx));
            }
            Some(session) => {
                for (idx, msg) in session.messages.iter().enumerate() {
                    scroll = scroll.child(self.render_ai_message(idx, msg, cx));
                }
                if self.assist.ai.streaming {
                    scroll = scroll.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.))
                            .text_color(c(t.text_faint))
                            .child(icon("sparkles", 12., c(t.accent)))
                            .child("生成中…"),
                    );
                }
            }
        }
        root = root.child(scroll);

        // Context chips: exactly what the AI can see.
        root = root.child(self.render_ai_chips(cx));

        // Input box.
        root = root.child(self.render_ai_input(cx));
        root
    }

    fn render_ai_welcome(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme();
        let configured = self.assist.ai.config.is_configured();
        let is_mock = self.assist.ai.config.provider == ProviderKind::Mock;
        let mut card = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(14.))
            .rounded(px(10.))
            .bg(c(t.bg_primary))
            .border_1()
            .border_color(c(t.border))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(icon("sparkles", 16., c(t.accent)))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text))
                            .child("AI 原生助手"),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(c(t.text_muted))
                    .child(
                        "Ask 基于 Vault 检索带引用回答；Edit 生成逐段审核的修改；\
                         Agent 调用工具检索与提议变更，写操作必经你批准。",
                    ),
            );
        if is_mock {
            card = card.child(
                div()
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(c(t.accent))
                    .child("当前为 Mock 离线演示（摘录拼装，非模型生成）。配置真实 Provider 后体验完整能力。"),
            );
        } else if !configured {
            card = card.child(
                div()
                    .text_size(px(12.))
                    .text_color(c(0xe0a030))
                    .child("尚未配置 Provider 的 API Key。"),
            );
        }
        card = card.child(
            div()
                .flex()
                .gap(px(8.))
                .child(
                    div()
                        .id("ai-goto-settings")
                        .px(px(12.))
                        .py(px(6.))
                        .rounded(px(6.))
                        .bg(c(t.accent_deep))
                        .text_size(px(12.))
                        .text_color(c(0xffffff))
                        .child("去设置配置")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.prefs.settings_open = true;
                            this.prefs.settings_page = SettingsPage::Ai;
                            cx.notify();
                        })),
                )
                .when(!is_mock, |d| {
                    d.child(
                        div()
                            .id("ai-use-mock")
                            .px(px(12.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .bg(c(t.bg_hover))
                            .text_size(px(12.))
                            .text_color(c(t.text))
                            .child("先用 Mock 体验")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.assist.ai.config.apply_preset(ProviderKind::Mock);
                                this.ai_save_config();
                                cx.notify();
                            })),
                    )
                }),
        );
        card
    }

    fn render_ai_sessions(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme();
        let mut list = div()
            .mx(px(12.))
            .mt(px(8.))
            .flex()
            .flex_col()
            .gap(px(1.))
            .p(px(4.))
            .rounded(px(8.))
            .bg(c(t.bg_primary))
            .border_1()
            .border_color(c(t.border));
        if self.assist.ai.sessions.is_empty() {
            list = list.child(
                div()
                    .px(px(8.))
                    .py(px(6.))
                    .text_size(px(12.))
                    .text_color(c(t.text_faint))
                    .child("暂无会话"),
            );
        }
        for session in self.assist.ai.sessions.clone() {
            let active = Some(&session.id) == self.assist.ai.current_id.as_ref();
            let id = session.id.clone();
            let del_id = session.id.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("ai-session-{id}")))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(5.))
                    .when(active, |d| d.bg(c(t.bg_active)))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(12.))
                            .text_color(c(if active { t.text } else { t.text_muted }))
                            .child(format!("{} · {}", session.mode.label(), session.title)),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("ai-session-del-{del_id}")))
                            .px(px(4.))
                            .text_size(px(12.))
                            .text_color(c(t.text_faint))
                            .hover(|s| s.text_color(c(0xe5534b)))
                            .child("×")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                ai::delete_session(&this.core.index.root, &del_id);
                                this.assist.ai.sessions.retain(|s| s.id != del_id);
                                if this.assist.ai.current_id.as_deref() == Some(del_id.as_str()) {
                                    this.assist.ai.current_id =
                                        this.assist.ai.sessions.first().map(|s| s.id.clone());
                                }
                                cx.notify();
                            })),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.assist.ai.current_id = Some(id.clone());
                        if let Some(s) = this.assist.ai.current() {
                            this.assist.ai.mode = s.mode;
                        }
                        this.assist.ai.show_sessions = false;
                        cx.notify();
                    })),
            );
        }
        list
    }

    fn render_ai_chips(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme();
        let chip = |id: &'static str, label: String, on: bool, cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(4.))
                .px(px(8.))
                .py(px(3.))
                .rounded_full()
                .border_1()
                .border_color(c(if on { t.accent } else { t.border }))
                .when(on, |d| d.bg(rgb(t.accent_deep).opacity(0.18)))
                .hover(|s| s.bg(c(t.bg_hover)))
                .text_size(px(11.))
                .text_color(c(if on { t.accent } else { t.text_faint }))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    match id {
                        "chip-current" => this.assist.ai.ctx_current = !this.assist.ai.ctx_current,
                        "chip-selection" => {
                            this.assist.ai.ctx_selection = !this.assist.ai.ctx_selection
                        }
                        "chip-tabs" => this.assist.ai.ctx_tabs = !this.assist.ai.ctx_tabs,
                        "chip-vault" => this.assist.ai.ctx_vault = !this.assist.ai.ctx_vault,
                        _ => {}
                    }
                    cx.notify();
                }))
        };
        let current_label = self
            .active_rel()
            .map(|rel| format!("当前笔记《{}》", crate::index::title_of(&rel)))
            .unwrap_or_else(|| "当前笔记".into());
        div()
            .px(px(12.))
            .pt(px(8.))
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .child(chip(
                "chip-current",
                current_label,
                self.assist.ai.ctx_current,
                cx,
            ))
            .child(chip(
                "chip-selection",
                "选区".into(),
                self.assist.ai.ctx_selection,
                cx,
            ))
            .child(chip(
                "chip-tabs",
                "打开的 Tab".into(),
                self.assist.ai.ctx_tabs,
                cx,
            ))
            .child(chip(
                "chip-vault",
                "整个 Vault 检索".into(),
                self.assist.ai.ctx_vault,
                cx,
            ))
    }

    fn render_ai_input(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme();
        let text = self.assist.ai.input.text.clone();
        let marked = self.assist.ai.input.marked.clone();
        let placeholder = if self.assist.mcp.generate_open {
            "描述数据库视图，如「项目看板按状态分组」…（Enter 生成）"
        } else {
            match self.assist.ai.mode {
                AiMode::Ask => "问 Vault 里的任何事…（Enter 发送）",
                AiMode::Edit => "编辑指令，如「改写得更简洁」或「新建笔记：主题」",
                AiMode::Agent => "让 Agent 检索/整理，如「查一下插件沙箱设计」",
            }
        };
        let display = if text.is_empty() {
            div()
                .text_size(px(self.ui_fs()))
                .line_height(px(19.))
                .text_color(c(t.text_faint))
                .child(placeholder)
        } else {
            // Marked (IME composition) range underlined.
            let mut lines = div().flex().flex_col();
            for line in text.split('\n') {
                lines = lines.child(
                    div()
                        .text_size(px(self.ui_fs()))
                        .line_height(px(19.))
                        .text_color(c(t.text))
                        .child(if line.is_empty() {
                            " ".to_string()
                        } else {
                            line.to_string()
                        }),
                );
            }
            if marked.is_some() {
                lines = lines.child(
                    div()
                        .text_size(px(11.))
                        .text_color(c(t.accent))
                        .child("组词中…"),
                );
            }
            lines
        };
        let streaming = self.assist.ai.streaming;
        let this_gen_open = self.assist.mcp.generate_open;
        div().p(px(12.)).child(
            div()
                .id("ai-input")
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(10.))
                .rounded(px(10.))
                .bg(c(t.bg_primary))
                .border_1()
                .border_color(c(if self.assist.ai.input_focused {
                    t.accent
                } else {
                    t.border
                }))
                .cursor_text()
                .child(display)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(11.))
                                .text_color(c(t.text_faint))
                                .child(format!(
                                    "{} · {}",
                                    self.assist.ai.config.provider.label(),
                                    self.assist.ai.config.model
                                )),
                        )
                        .when(streaming, |d| {
                            d.child(
                                div()
                                    .id("ai-stop")
                                    .px(px(12.))
                                    .py(px(5.))
                                    .rounded(px(6.))
                                    .bg(c(0xc93a32))
                                    .text_size(px(12.))
                                    .text_color(c(0xffffff))
                                    .child("停止")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.ai_stop();
                                        cx.notify();
                                    })),
                            )
                        })
                        .when(!streaming, |d| {
                            d.child(
                                div()
                                    .id("ai-send")
                                    .px(px(12.))
                                    .py(px(5.))
                                    .rounded(px(6.))
                                    .bg(c(t.accent_deep))
                                    .hover(|s| s.opacity(0.88))
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(0xffffff))
                                    .child(if this_gen_open { "生成" } else { "发送" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.ai_send(cx);
                                        cx.notify();
                                    })),
                            )
                        }),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                        this.set_active_input(ActiveInput::Ai);
                        let x = f32::from(event.position.x);
                        let y = f32::from(event.position.y);
                        *this.assist.ai.input_rect.borrow_mut() = (x, y, 240., 60.);
                        cx.notify();
                    }),
                ),
        )
    }

    fn render_ai_message(&self, idx: usize, msg: &AiMsg, cx: &mut Context<Self>) -> Div {
        let t = self.theme();
        if msg.role == "user" {
            return div().flex().justify_end().child(
                div()
                    .max_w(px(self.sidebar.right_width - 64.))
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(12.))
                    .bg(rgb(t.accent_deep).opacity(0.22))
                    .text_size(px(self.ui_fs()))
                    .line_height(px(19.))
                    .text_color(c(t.text))
                    .child(msg.content.clone()),
            );
        }
        let mut body = div().flex().flex_col().gap(px(6.));
        if !msg.tool_trace.is_empty() {
            let mut trace = div().flex().flex_col().gap(px(2.));
            for line in &msg.tool_trace {
                trace = trace.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_size(px(11.))
                        .text_color(c(t.text_faint))
                        .child(icon("sliders", 11., c(t.text_faint)))
                        .child(line.clone()),
                );
            }
            body = body.child(trace);
        }
        if msg.role == "error" {
            body = body.child(
                div()
                    .p(px(10.))
                    .rounded(px(8.))
                    .bg(rgb(0xc93a32).opacity(0.12))
                    .border_1()
                    .border_color(rgb(0xc93a32).opacity(0.4))
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(c(0xe5534b))
                    .child(msg.content.clone()),
            );
        } else if !msg.content.is_empty() {
            body = body.child(self.render_chat_markdown(&msg.content));
        }
        if !msg.citations.is_empty() {
            let mut cards = div().flex().flex_col().gap(px(6.)).mt(px(2.));
            for (i, citation) in msg.citations.iter().enumerate() {
                let rel = citation.rel_path.clone();
                cards = cards.child(
                    div()
                        .id(SharedString::from(format!("ai-cite-{idx}-{i}")))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .p(px(9.))
                        .rounded(px(8.))
                        .bg(c(t.bg_primary))
                        .border_1()
                        .border_color(c(t.border))
                        .hover(|s| s.border_color(c(t.accent)))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .px(px(5.))
                                        .py(px(1.))
                                        .rounded(px(4.))
                                        .bg(rgb(t.accent_deep).opacity(0.2))
                                        .text_size(px(10.))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(c(t.accent))
                                        .child(format!("{}", i + 1)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(c(t.text))
                                        .child(citation.title.clone()),
                                )
                                .child(icon("link", 11., c(t.text_faint))),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .line_height(px(16.))
                                .text_color(c(t.text_muted))
                                .child(
                                    citation
                                        .snippet
                                        .replace("**", "")
                                        .replace("[[", "")
                                        .replace("]]", "")
                                        .chars()
                                        .filter(|ch| *ch != '#' && *ch != '`')
                                        .take(110)
                                        .collect::<String>()
                                        .replace('\n', " "),
                                ),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_note(&rel);
                            cx.notify();
                        })),
                );
            }
            body = body.child(cards);
        }
        if let Some(changeset) = &msg.changeset {
            body = body.child(self.render_changeset(idx, changeset, cx));
        }
        div()
            .flex()
            .gap(px(8.))
            .child(
                div()
                    .size(px(24.))
                    .flex_none()
                    .rounded_full()
                    .bg(rgb(t.accent_deep).opacity(0.2))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("sparkles", 13., c(t.accent))),
            )
            .child(div().flex_1().min_w(px(0.)).child(body))
    }

    fn render_chat_markdown(&self, text: &str) -> Div {
        let t = self.theme();
        let mut out = div().flex().flex_col().gap(px(4.));
        for block in crate::markdown::parse(text) {
            out = out.child(match block {
                Block::Heading { level, spans, .. } => div()
                    .mt(px(6.))
                    .text_size(px(if level <= 2 { 15. } else { 13.5 }))
                    .font_weight(FontWeight::BOLD)
                    .text_color(c(t.text))
                    .child(styled_spans(&spans, &t)),
                Block::Paragraph(spans) => div()
                    .text_size(px(self.ui_fs()))
                    .line_height(px(20.))
                    .text_color(c(t.text))
                    .child(styled_spans(&spans, &t)),
                Block::ListItem {
                    indent,
                    ordered,
                    spans,
                    ..
                } => div()
                    .flex()
                    .gap(px(6.))
                    .pl(px(indent as f32 * 14.))
                    .text_size(px(self.ui_fs()))
                    .line_height(px(20.))
                    .text_color(c(t.text))
                    .child(
                        div()
                            .flex_none()
                            .text_color(c(t.text_faint))
                            .child(ordered.unwrap_or_else(|| "•".into())),
                    )
                    .child(div().flex_1().min_w(px(0.)).child(styled_spans(&spans, &t))),
                Block::Quote(spans) => div()
                    .pl(px(10.))
                    .border_l_2()
                    .border_color(c(t.accent))
                    .text_size(px(self.ui_fs()))
                    .line_height(px(20.))
                    .text_color(c(t.text_muted))
                    .child(styled_spans(&spans, &t)),
                Block::Code { lang, text } => div()
                    .flex()
                    .flex_col()
                    .rounded(px(8.))
                    .bg(c(t.code_bg))
                    .border_1()
                    .border_color(c(t.border))
                    .child(
                        div()
                            .px(px(10.))
                            .pt(px(6.))
                            .text_size(px(10.))
                            .text_color(c(t.text_faint))
                            .child(if lang.is_empty() {
                                "code".to_string()
                            } else {
                                lang
                            }),
                    )
                    .child(
                        div()
                            .px(px(10.))
                            .pb(px(8.))
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .font(crate::mono_font())
                            .text_color(c(t.code_fg))
                            .child(text),
                    ),
                Block::Callout { title, body, .. } => {
                    let mut d = div()
                        .p(px(10.))
                        .rounded(px(8.))
                        .bg(rgb(t.accent_deep).opacity(0.12))
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(t.accent))
                                .child(title),
                        );
                    for spans in body {
                        d = d.child(
                            div()
                                .text_size(px(self.ui_fs()))
                                .line_height(px(19.))
                                .text_color(c(t.text))
                                .child(styled_spans(&spans, &t)),
                        );
                    }
                    d
                }
                Block::Table { headers, rows } => {
                    let mut d = div()
                        .flex()
                        .flex_col()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(c(t.border))
                        .overflow_hidden();
                    let row_div = |cells: Vec<String>, bold: bool| {
                        let mut r = div().flex();
                        for cell in cells {
                            r = r.child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .px(px(8.))
                                    .py(px(4.))
                                    .text_size(px(12.))
                                    .when(bold, |d| d.font_weight(FontWeight::SEMIBOLD))
                                    .text_color(c(t.text))
                                    .child(cell),
                            );
                        }
                        r
                    };
                    d = d.child(row_div(headers, true).bg(c(t.bg_primary)));
                    for row in rows {
                        d = d.child(row_div(row, false));
                    }
                    d
                }
                Block::Rule => div().my(px(6.)).h(px(1.)).bg(c(t.border)),
                Block::Properties(props) => {
                    let mut d = div().flex().flex_col().gap(px(2.));
                    for (k, v) in props {
                        d = d.child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .text_size(px(12.))
                                .child(div().text_color(c(t.text_muted)).child(k))
                                .child(div().text_color(c(t.text)).child(v)),
                        );
                    }
                    d
                }
                Block::Embed { target, .. } => div()
                    .text_size(px(12.))
                    .text_color(c(t.accent))
                    .child(format!("![[{target}]]")),
                Block::Image { alt, .. } => div()
                    .text_size(px(12.))
                    .text_color(c(t.text_muted))
                    .child(format!("[图片 {alt}]")),
            });
        }
        out
    }

    fn render_changeset(
        &self,
        msg_idx: usize,
        changeset: &ChangeSet,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme();
        let mut card = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(10.))
            .rounded(px(10.))
            .bg(c(t.bg_primary))
            .border_1()
            .border_color(c(t.border))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon("columns", 13., c(t.accent)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text))
                            .child(changeset.title.clone()),
                    )
                    .when(!changeset.applied && changeset.pending_count() > 0, |d| {
                        d.child(
                            div()
                                .text_size(px(11.))
                                .text_color(c(t.text_faint))
                                .child(format!("待审核 {}", changeset.pending_count())),
                        )
                    })
                    .when(changeset.applied, |d| {
                        d.child(
                            div()
                                .text_size(px(11.))
                                .text_color(c(0x3fb950))
                                .child("已应用"),
                        )
                    }),
            );
        for (fi, file) in changeset.files.iter().enumerate() {
            card = card.child(
                div()
                    .text_size(px(11.))
                    .text_color(c(t.text_muted))
                    .child(format!(
                        "{}{}",
                        if file.is_new { "新建 " } else { "" },
                        file.rel_path
                    )),
            );
            for (hi, hunk) in file.hunks.iter().enumerate() {
                let state = hunk.state;
                let mut hunk_div = div()
                    .flex()
                    .flex_col()
                    .rounded(px(6.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(c(match state {
                        HunkState::Accepted => 0x3fb950,
                        HunkState::Rejected => 0xc93a32,
                        HunkState::Pending => t.border,
                    }));
                for line in hunk.before.iter().take(12) {
                    hunk_div = hunk_div.child(
                        div()
                            .px(px(8.))
                            .py(px(2.))
                            .bg(rgb(0xc93a32).opacity(0.10))
                            .text_size(px(11.5))
                            .line_height(px(16.))
                            .font(crate::mono_font())
                            .text_color(c(t.text_muted))
                            .child(format!("- {}", if line.is_empty() { " " } else { line })),
                    );
                }
                if hunk.before.len() > 12 {
                    hunk_div = hunk_div.child(
                        div()
                            .px(px(8.))
                            .text_size(px(11.))
                            .text_color(c(t.text_faint))
                            .child(format!("… 省略 {} 行", hunk.before.len() - 12)),
                    );
                }
                for line in hunk.after.iter().take(12) {
                    hunk_div = hunk_div.child(
                        div()
                            .px(px(8.))
                            .py(px(2.))
                            .bg(rgb(0x3fb950).opacity(0.10))
                            .text_size(px(11.5))
                            .line_height(px(16.))
                            .font(crate::mono_font())
                            .text_color(c(t.text))
                            .child(format!("+ {}", if line.is_empty() { " " } else { line })),
                    );
                }
                if hunk.after.len() > 12 {
                    hunk_div = hunk_div.child(
                        div()
                            .px(px(8.))
                            .text_size(px(11.))
                            .text_color(c(t.text_faint))
                            .child(format!("… 省略 {} 行", hunk.after.len() - 12)),
                    );
                }
                if !changeset.applied {
                    hunk_div = hunk_div.child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .px(px(8.))
                            .py(px(6.))
                            .bg(c(t.bg_primary_alt))
                            .child(self.hunk_button(
                                msg_idx,
                                fi,
                                hi,
                                HunkState::Accepted,
                                "接受",
                                state,
                                cx,
                            ))
                            .child(self.hunk_button(
                                msg_idx,
                                fi,
                                hi,
                                HunkState::Rejected,
                                "拒绝",
                                state,
                                cx,
                            )),
                    );
                }
                card = card.child(hunk_div);
            }
        }
        if !changeset.applied {
            card = card.child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(
                        div()
                            .id(SharedString::from(format!("cs-accept-all-{msg_idx}")))
                            .px(px(10.))
                            .py(px(5.))
                            .rounded(px(6.))
                            .bg(c(t.bg_hover))
                            .text_size(px(12.))
                            .text_color(c(t.text))
                            .child("全部接受")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.ai_set_hunks(msg_idx, HunkState::Accepted);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("cs-reject-all-{msg_idx}")))
                            .px(px(10.))
                            .py(px(5.))
                            .rounded(px(6.))
                            .bg(c(t.bg_hover))
                            .text_size(px(12.))
                            .text_color(c(t.text))
                            .child("全部拒绝")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.ai_set_hunks(msg_idx, HunkState::Rejected);
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .id(SharedString::from(format!("cs-apply-{msg_idx}")))
                            .px(px(14.))
                            .py(px(5.))
                            .rounded(px(6.))
                            .bg(c(t.accent_deep))
                            .hover(|s| s.opacity(0.88))
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(0xffffff))
                            .child("应用")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.ai_apply_changeset(msg_idx, cx);
                                cx.notify();
                            })),
                    ),
            );
        }
        card
    }

    fn hunk_button(
        &self,
        msg_idx: usize,
        fi: usize,
        hi: usize,
        target: HunkState,
        label: &'static str,
        current: HunkState,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let t = self.theme();
        let active = current == target;
        div()
            .id(SharedString::from(format!(
                "hunk-{msg_idx}-{fi}-{hi}-{}",
                if target == HunkState::Accepted {
                    "a"
                } else {
                    "r"
                }
            )))
            .px(px(10.))
            .py(px(3.))
            .rounded(px(5.))
            .when(active, |d| {
                d.bg(rgb(if target == HunkState::Accepted {
                    0x3fb950
                } else {
                    0xc93a32
                })
                .opacity(0.25))
            })
            .when(!active, |d| d.bg(c(t.bg_hover)))
            .hover(|s| s.opacity(0.85))
            .text_size(px(11.))
            .font_weight(if active {
                FontWeight::BOLD
            } else {
                FontWeight::NORMAL
            })
            .text_color(c(t.text))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(session) = this.assist.ai.current_mut() {
                    if let Some(cs) = session
                        .messages
                        .get_mut(msg_idx)
                        .and_then(|m| m.changeset.as_mut())
                    {
                        if let Some(hunk) = cs.files.get_mut(fi).and_then(|f| f.hunks.get_mut(hi)) {
                            hunk.state = target;
                        }
                    }
                }
                this.ai_save_current();
                cx.notify();
            }))
    }

    fn ai_set_hunks(&mut self, msg_idx: usize, state: HunkState) {
        if let Some(session) = self.assist.ai.current_mut() {
            if let Some(cs) = session
                .messages
                .get_mut(msg_idx)
                .and_then(|m| m.changeset.as_mut())
            {
                cs.set_all(state);
            }
        }
        self.ai_save_current();
    }

    // -- AI settings page ---------------------------------------------------

    pub fn ai_settings_content(&self, cx: &mut Context<Self>) -> (String, Div) {
        let t = self.theme();
        let config = &self.assist.ai.config;
        let mut body = div().flex().flex_col();

        // Provider picker (chips).
        let mut providers = div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .w(px(320.))
            .justify_end();
        for kind in ProviderKind::all() {
            let selected = config.provider == kind;
            providers = providers.child(
                div()
                    .id(SharedString::from(format!("ai-provider-{}", kind.label())))
                    .px(px(10.))
                    .py(px(5.))
                    .rounded_full()
                    .border_1()
                    .border_color(c(if selected { t.accent } else { t.border }))
                    .when(selected, |d| d.bg(rgb(t.accent_deep).opacity(0.2)))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .text_size(px(12.))
                    .text_color(c(if selected { t.accent } else { t.text_muted }))
                    .child(kind.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.assist.ai.config.apply_preset(kind);
                        this.assist.ai.test_result = None;
                        this.ai_save_config();
                        cx.notify();
                    })),
            );
        }
        body = body.child(self.setting_row(
            "Provider",
            "OpenAI 兼容接口；Ollama 走本地 http://localhost:11434/v1。Mock 为离线演示（摘录拼装）。",
            providers.into_any_element(),
        ));
        body = body.child(
            self.setting_row(
                "Base URL",
                "接口根地址，如 https://api.deepseek.com/v1。",
                self.ai_text_field(
                    TextField::AiBaseUrl,
                    &config.base_url,
                    "https://…/v1",
                    false,
                    cx,
                )
                .into_any_element(),
            ),
        );
        body = body.child(
            self.setting_row(
                "模型",
                "Chat 模型名，如 deepseek-chat / qwen-plus / gpt-4o-mini。",
                self.ai_text_field(TextField::AiModel, &config.model, "model", false, cx)
                    .into_any_element(),
            ),
        );
        let key_storage = format!(
            "存储位置：{}。不进 Vault/日志/插件，ai.json 只存非密设置。",
            config.secret_state.label()
        );
        body = body.child(
            self.setting_row(
                "API Key",
                &key_storage,
                self.ai_text_field(
                    TextField::AiApiKey,
                    &config.api_key,
                    if config.provider.needs_key() {
                        "sk-…"
                    } else {
                        "本地/Mock 无需 Key"
                    },
                    true,
                    cx,
                )
                .into_any_element(),
            ),
        );
        body = body.child(self.setting_row(
            "Embedding 模型（可选）",
            "配置后 Ask 检索融合向量相似度（索引存 .obnote/embeddings.json，可重建）；留空纯 BM25。",
            self.ai_text_field(
                TextField::AiEmbedding,
                &config.embedding_model,
                "如 text-embedding-3-small",
                false,
                cx,
            )
            .into_any_element(),
        ));
        body = body.child(
            self.setting_row(
                "温度",
                "0–2，越高越发散（默认 0.7）。",
                self.ai_text_field(
                    TextField::AiTemperature,
                    &format!("{}", config.temperature),
                    "0.7",
                    false,
                    cx,
                )
                .into_any_element(),
            ),
        );
        body = body.child(
            self.setting_row(
                "Max tokens",
                "单次回复上限（默认 2048）。",
                self.ai_text_field(
                    TextField::AiMaxTokens,
                    &format!("{}", config.max_tokens),
                    "2048",
                    false,
                    cx,
                )
                .into_any_element(),
            ),
        );
        body = body.child(
            self.setting_row(
                "Agent 步数上限",
                "单次 Agent 任务的工具调用轮数预算（1–30，默认 6）。轨迹保存在会话中。",
                self.ai_text_field(
                    TextField::AiAgentSteps,
                    &format!("{}", config.agent_max_steps),
                    "6",
                    false,
                    cx,
                )
                .into_any_element(),
            ),
        );
        let test_label = self
            .assist
            .ai
            .test_result
            .clone()
            .unwrap_or_else(|| "尚未测试".into());
        body = body.child(
            self.setting_row(
                "连接测试",
                &test_label,
                div()
                    .id("ai-test-conn")
                    .px(px(14.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .bg(c(t.accent_deep))
                    .hover(|s| s.opacity(0.88))
                    .text_size(px(self.ui_fs()))
                    .text_color(c(0xffffff))
                    .child("测试连接")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ai_test_connection();
                        cx.notify();
                    }))
                    .into_any_element(),
            ),
        );
        ("AI".into(), body)
    }

    pub fn ai_text_field(
        &self,
        field: TextField,
        value: &str,
        placeholder: &str,
        secret: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let t = self.theme();
        let editing = self.edit.editing_field == Some(field);
        let shown = if value.is_empty() {
            placeholder.to_string()
        } else if secret && !editing {
            format!("{}••••", value.chars().take(3).collect::<String>())
        } else if editing {
            format!("{value}▌")
        } else {
            value.to_string()
        };
        div()
            .id(SharedString::from(format!("ai-field-{field:?}")))
            .w(px(320.))
            .px(px(10.))
            .py(px(6.))
            .rounded(px(6.))
            .bg(c(t.bg_primary))
            .border_1()
            .border_color(c(if editing { t.accent } else { t.border }))
            .cursor_text()
            .text_size(px(self.ui_fs()))
            .text_color(c(if value.is_empty() {
                t.text_faint
            } else {
                t.text
            }))
            .child(shown)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.edit.editing_field = Some(field);
                cx.notify();
            }))
    }
}

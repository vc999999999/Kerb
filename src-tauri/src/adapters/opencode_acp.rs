//! OpenCode ACP (Agent Client Protocol) NDJSON JSON-RPC 2.0 client.
//!
//! Protocol contract matches `refs/opencode/packages/cli-rs/crates/acp/src/`:
//! - Client requests: `initialize`, `session/new`, `session/load`, `session/prompt`
//! - Client notification: `session/cancel`
//! - Server notifications: `session/update` (`tool_call`, `tool_call_update`, `agent_message_chunk`, `agent_thought_chunk`)
//! - Server requests: `session/request_permission` (replied asynchronously via oneshot so stdout never deadlocks)
//!
//! M2 integrations:
//! - Automatic Shadow Git Tree Checkpoints before and after each live turn (`refs/kerb/checkpoints/...`)
//! - Real-time Quota-as-Attention circuit breakers (disk delta, command timeout, consecutive errors)

use crate::attention::evaluate_toast;
use crate::event_hub::EventHub;
use crate::protocol::{new_id, EventKind, EventSource, HubEnvelope, NewEvent, Task};
use crate::quota::{QuotaBreach, QuotaLimits, QuotaTracker};
use crate::store::EventStore;
use crate::worktree;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

const TOOL_BATCH_MAX_ITEMS: usize = 6;
const TOOL_BATCH_FLUSH_INTERVAL: Duration = Duration::from_millis(2500);

#[derive(Debug, Clone)]
pub struct AcpSpawnConfig {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
}

impl AcpSpawnConfig {
    pub fn for_opencode(program: PathBuf, worktree_path: PathBuf) -> Self {
        // OpenCode V2 (`opencode2 acp`) does not accept `--cwd`; cwd is passed via
        // subprocess `current_dir` and `session/new` / `session/load` params (V1 & V2 compatible).
        Self {
            program,
            args: vec!["acp".to_string()],
            cwd: worktree_path,
            env: Vec::new(),
        }
    }
}

/// Resolves the `opencode2` (preferred) or `opencode` binary path, including standard
/// macOS user/Homebrew locations that may be absent from a GUI app's default `PATH`.
pub fn resolve_opencode_binary() -> Option<PathBuf> {
    resolve_opencode_binary_with_override(None)
}

pub fn resolve_opencode_binary_with_override(override_bin: Option<&str>) -> Option<PathBuf> {
    super::resolve_named_binary(
        override_bin,
        "KERB_OPENCODE_BIN",
        &["opencode2", "opencode"],
    )
}

#[derive(Debug, Clone)]
struct TrackedTool {
    tool: String,
    summary: String,
    status: String,
    started_at: Instant,
    duration_ms: Option<i64>,
    finished: bool,
}

#[derive(Default)]
struct ToolBatchBuffer {
    order: Vec<String>,
    items: HashMap<String, TrackedTool>,
    last_flush: Option<Instant>,
}

impl ToolBatchBuffer {
    fn upsert_start(&mut self, call_id: String, tool: String, summary: String, status: String) {
        let finished = is_terminal_tool_status(&status);
        let entry = self.items.entry(call_id.clone()).or_insert_with(|| {
            self.order.push(call_id);
            TrackedTool {
                tool: tool.clone(),
                summary: summary.clone(),
                status: status.clone(),
                started_at: Instant::now(),
                duration_ms: None,
                finished: false,
            }
        });
        if !tool.is_empty() {
            entry.tool = tool;
        }
        if !summary.is_empty() {
            entry.summary = summary;
        }
        entry.status = status;
        if finished && !entry.finished {
            entry.finished = true;
            entry.duration_ms = Some(entry.started_at.elapsed().as_millis() as i64);
        }
        if self.last_flush.is_none() {
            self.last_flush = Some(Instant::now());
        }
    }

    fn finished_count(&self) -> usize {
        self.items.values().filter(|t| t.finished).count()
    }

    fn should_flush(&self) -> bool {
        if self.order.is_empty() {
            return false;
        }
        if self.finished_count() >= TOOL_BATCH_MAX_ITEMS {
            return true;
        }
        if let Some(last) = self.last_flush {
            if last.elapsed() >= TOOL_BATCH_FLUSH_INTERVAL {
                return true;
            }
        }
        false
    }

    fn take_payload(&mut self, force_all: bool) -> Option<Value> {
        let mut items_json = Vec::new();
        let mut total_ms: i64 = 0;

        let mut remaining_order = Vec::new();
        for id in self.order.drain(..) {
            let take = self
                .items
                .get(&id)
                .map(|t| force_all || t.finished)
                .unwrap_or(false);
            if take {
                if let Some(t) = self.items.remove(&id) {
                    let dur = t
                        .duration_ms
                        .unwrap_or_else(|| t.started_at.elapsed().as_millis() as i64);
                    total_ms += dur;
                    let norm_status = if is_error_tool_status(&t.status) {
                        "err"
                    } else {
                        "ok"
                    };
                    items_json.push(json!({
                        "tool": t.tool,
                        "summary": t.summary,
                        "status": norm_status,
                        "duration_ms": dur
                    }));
                }
            } else {
                remaining_order.push(id);
            }
        }
        self.order = remaining_order;
        if items_json.is_empty() {
            return None;
        }
        self.last_flush = Some(Instant::now());
        let count = items_json.len();
        let secs = (total_ms as f64 / 1000.0).max(0.1);
        let label = format!("{count:02} TOOLS · {secs:.1}s");
        let summary = build_batch_summary(&items_json);
        Some(json!({
            "count": count,
            "label": label,
            "duration_ms": total_ms,
            "summary": summary,
            "items": items_json
        }))
    }
}

fn is_terminal_tool_status(status: &str) -> bool {
    matches!(
        status,
        "completed" | "failed" | "error" | "cancelled" | "done"
    )
}

fn is_error_tool_status(status: &str) -> bool {
    matches!(status, "failed" | "error")
}

fn build_batch_summary(items: &[Value]) -> String {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for item in items {
        let name = item
            .get("tool")
            .and_then(Value::as_str)
            .unwrap_or("tool")
            .to_string();
        if let Some((_, c)) = counts.iter_mut().find(|(k, _)| k == &name) {
            *c += 1;
        } else {
            counts.push((name, 1));
        }
    }
    counts
        .into_iter()
        .take(4)
        .map(|(k, c)| format!("{k}×{c}"))
        .collect::<Vec<_>>()
        .join(" · ")
}

fn emit_event(store: &EventStore, hub: &EventHub, new_ev: NewEvent) {
    if let Ok((event, task)) = store.append_event(new_ev) {
        let toast = evaluate_toast(&event, task.as_ref());
        hub.publish(HubEnvelope {
            event: event.clone(),
            task: task.clone(),
            toast,
        });
        crate::coordinator::report_task_transition(store, hub, &event, task.as_ref());
    }
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    if input.chars().count() <= max_chars {
        input.to_string()
    } else {
        let mut s: String = input.chars().take(max_chars).collect();
        s.push('…');
        s
    }
}

fn format_bytes_human(bytes: i64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1.0 {
        format!("{mb:.1} MB")
    } else {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    }
}

fn format_permission_context(tool_call: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(title) = tool_call.get("title").and_then(Value::as_str) {
        if !title.is_empty() {
            parts.push(title.to_string());
        }
    }
    if let Some(raw_input) = tool_call.get("rawInput") {
        if let Some(cmd) = raw_input.get("command").and_then(Value::as_str) {
            parts.push(format!("$ {cmd}"));
        } else if let Some(path) = raw_input.get("filePath").and_then(Value::as_str) {
            parts.push(format!("path: {path}"));
        } else if raw_input.is_object() && !raw_input.as_object().unwrap().is_empty() {
            if let Ok(pretty) = serde_json::to_string_pretty(raw_input) {
                parts.push(truncate_chars(&pretty, 320));
            }
        }
    }
    if let Some(locs) = tool_call.get("locations").and_then(Value::as_array) {
        let paths: Vec<&str> = locs
            .iter()
            .filter_map(|l| l.get("path").and_then(Value::as_str))
            .take(3)
            .collect();
        if !paths.is_empty() {
            parts.push(format!("locations: {}", paths.join(", ")));
        }
    }
    parts.join("\n")
}

fn map_permission_actions(options: &[Value]) -> Vec<Value> {
    let mut mapped = Vec::new();
    for (idx, opt) in options.iter().enumerate() {
        let id = opt
            .get("optionId")
            .and_then(Value::as_str)
            .unwrap_or("reject");
        let label = opt.get("name").and_then(Value::as_str).unwrap_or(id);
        let kind = opt.get("kind").and_then(Value::as_str).unwrap_or("");
        let (key, style) = match (kind, id, idx) {
            ("allow_once", _, _) | (_, "once", _) => (Some("Y"), "primary"),
            ("allow_always", _, _) | (_, "always", _) => (Some("E"), ""),
            ("reject_once", _, _) | (_, "reject", _) => (Some("N"), "ghost"),
            (_, _, 0) => (Some("Y"), "primary"),
            (_, _, 1) => (Some("E"), ""),
            _ => (Some("N"), "ghost"),
        };
        mapped.push(json!({
            "id": id,
            "label": label,
            "key": key,
            "style": style
        }));
    }
    if mapped.is_empty() {
        mapped.push(json!({ "id": "once", "label": "允许本次", "key": "Y", "style": "primary" }));
        mapped.push(json!({ "id": "reject", "label": "拒绝", "key": "N", "style": "ghost" }));
    }
    mapped
}

fn capture_and_emit_checkpoint(
    store: &EventStore,
    hub: &EventHub,
    task: &Task,
    cwd: &std::path::Path,
    label: &str,
    only_if_changed: bool,
) {
    if !worktree::is_real_worktree(&cwd.to_string_lossy()) {
        return;
    }
    let existing = store.list_checkpoints(&task.id).unwrap_or_default();
    let prev_oid = existing.last().map(|c| c.git_tree_oid.clone());
    let cp_id = new_id();
    let Ok(snap) =
        worktree::checkpoint::capture_shadow_checkpoint(cwd, &task.id, &cp_id, prev_oid.as_deref())
    else {
        return;
    };
    if only_if_changed && prev_oid.as_deref() == Some(snap.git_tree_oid.as_str()) {
        return;
    }
    let seq_num = (existing.len() + 1) as i64;
    emit_event(
        store,
        hub,
        NewEvent {
            task_id: Some(task.id.clone()),
            project_id: task.project_id.clone(),
            source: EventSource::Harness,
            kind: EventKind::CheckpointCreated,
            payload: json!({
                "checkpoint_id": cp_id,
                "sequence_num": seq_num,
                "label": label,
                "git_tree_oid": snap.git_tree_oid,
                "session_anchor": task.session_id.clone(),
                "changed_files_count": snap.changed_files_count,
                "disk_delta_bytes": snap.disk_delta_bytes
            }),
        },
    );
}

fn emit_quota_breach(store: &EventStore, hub: &EventHub, task: &Task, breach: QuotaBreach) {
    let card_id = new_id();
    match breach {
        QuotaBreach::DiskLimitExceeded {
            delta_bytes,
            limit_bytes,
            top_dirs,
        } => {
            let dirs_text = top_dirs
                .iter()
                .map(|(n, b)| format!("  {n:<22} {}", format_bytes_human(*b)))
                .collect::<Vec<_>>()
                .join("\n");
            let summary = format!(
                "Worktree 磁盘增量已达 {}（超出当前配额上限 {}），Harness 已暂停子进程。",
                format_bytes_human(delta_bytes),
                format_bytes_human(limit_bytes)
            );
            let ctx = if dirs_text.is_empty() {
                "无法读取主要占用目录".to_string()
            } else {
                format!("主要占用来源:\n{dirs_text}")
            };
            emit_event(
                store,
                hub,
                NewEvent {
                    task_id: Some(task.id.clone()),
                    project_id: task.project_id.clone(),
                    source: EventSource::Harness,
                    kind: EventKind::DecisionRequired,
                    payload: json!({
                        "card_id": card_id,
                        "kind": "quota",
                        "summary": summary,
                        "context_preview": ctx,
                        "actions": [
                            { "id": "expand", "label": "批准 +1GB", "key": "Y", "style": "primary" },
                            { "id": "clean", "label": "清理旧缓存并继续", "key": "E", "style": "" },
                            { "id": "reject", "label": "拒绝并换方案", "key": "N", "style": "ghost" }
                        ]
                    }),
                },
            );
        }
        QuotaBreach::CommandTimeout {
            tool,
            elapsed_secs,
            limit_secs,
        } => {
            emit_event(
                store,
                hub,
                NewEvent {
                    task_id: Some(task.id.clone()),
                    project_id: task.project_id.clone(),
                    source: EventSource::Harness,
                    kind: EventKind::DecisionRequired,
                    payload: json!({
                        "card_id": card_id,
                        "kind": "quota",
                        "summary": format!("单命令运行已达 {elapsed_secs}s（超出 {limit_secs}s 超时阈值），已自动中止。"),
                        "context_preview": format!("超时工具/命令: {tool}"),
                        "actions": [
                            { "id": "retry", "label": "继续重试", "key": "Y", "style": "primary" },
                            { "id": "reject", "label": "中止任务", "key": "N", "style": "ghost" }
                        ]
                    }),
                },
            );
        }
        QuotaBreach::ConsecutiveErrors {
            count,
            max_errors,
            summaries,
        } => {
            emit_event(
                store,
                hub,
                NewEvent {
                    task_id: Some(task.id.clone()),
                    project_id: task.project_id.clone(),
                    source: EventSource::Harness,
                    kind: EventKind::DecisionRequired,
                    payload: json!({
                        "card_id": card_id,
                        "kind": "error",
                        "summary": format!("连续 {count}/{max_errors} 次工具调用报错，熔断器已触发并暂停子进程。"),
                        "context_preview": summaries.join("\n"),
                        "actions": [
                            { "id": "retry", "label": "重置计数并继续", "key": "Y", "style": "primary" },
                            { "id": "reject", "label": "中止任务", "key": "N", "style": "ghost" }
                        ]
                    }),
                },
            );
        }
    }
}

pub struct OpencodeAcpAdapter;

#[async_trait::async_trait]
impl crate::adapters::AgentAdapter for OpencodeAcpAdapter {
    fn kind(&self) -> &'static str {
        "opencode"
    }

    fn capabilities(&self) -> crate::adapters::AdapterCapabilities {
        crate::adapters::AdapterCapabilities {
            adapter_kind: "opencode".to_string(),
            supports_acp: true,
            supports_session_resume: true,
            supports_permission_prompts: true,
        }
    }

    fn probe_binary(&self, override_path: Option<&str>) -> Option<PathBuf> {
        resolve_opencode_binary_with_override(override_path)
    }

    fn build_spawn(
        &self,
        binary: PathBuf,
        worktree_path: PathBuf,
        _prompt: &str,
        _session_id: Option<&str>,
        project_id: &str,
        settings: &crate::protocol::GlobalSettings,
    ) -> AcpSpawnConfig {
        let mut cfg = AcpSpawnConfig::for_opencode(binary.clone(), worktree_path.clone());
        cfg.env = crate::security::sandbox::build_spawn_env(
            &binary,
            &worktree_path,
            project_id,
            settings.share_package_caches,
            &settings.cargo_target_strategy,
        );
        let (prog, args) = crate::security::sandbox::wrap_with_macos_sandbox(
            cfg.program,
            cfg.args,
            &worktree_path,
            settings.macos_sandbox_enabled,
        );
        cfg.program = prog;
        cfg.args = args;
        cfg
    }

    async fn run_turn(
        &self,
        ctx: crate::adapters::AdapterRunContext,
    ) -> Result<crate::adapters::TurnOutcome, String> {
        run_acp_turn_with_vault_and_gate(
            ctx.task,
            ctx.prompt,
            ctx.spawn,
            ctx.store,
            ctx.hub,
            ctx.pending_decisions,
            ctx.vault_approvals,
            ctx.cancel_rx,
            ctx.verify_rework_remaining,
            ctx.verify_rework_round,
        )
        .await
    }
}

pub async fn run_acp_turn(
    task: Task,
    prompt: String,
    spawn: AcpSpawnConfig,
    store: Arc<EventStore>,
    hub: Arc<EventHub>,
    pending_decisions: Arc<Mutex<HashMap<String, oneshot::Sender<Option<String>>>>>,
    cancel_rx: mpsc::Receiver<()>,
) -> Result<(), String> {
    run_acp_turn_with_vault(
        task,
        prompt,
        spawn,
        store,
        hub,
        pending_decisions,
        Arc::new(crate::security::vault_guard::VaultApprovals::default()),
        cancel_rx,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn run_acp_turn_with_vault(
    task: Task,
    prompt: String,
    spawn: AcpSpawnConfig,
    store: Arc<EventStore>,
    hub: Arc<EventHub>,
    pending_decisions: Arc<Mutex<HashMap<String, oneshot::Sender<Option<String>>>>>,
    vault_approvals: Arc<crate::security::vault_guard::VaultApprovals>,
    cancel_rx: mpsc::Receiver<()>,
) -> Result<(), String> {
    run_acp_turn_with_vault_and_gate(
        task,
        prompt,
        spawn,
        store,
        hub,
        pending_decisions,
        vault_approvals,
        cancel_rx,
        0,
        0,
    )
    .await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn run_acp_turn_with_vault_and_gate(
    task: Task,
    prompt: String,
    spawn: AcpSpawnConfig,
    store: Arc<EventStore>,
    hub: Arc<EventHub>,
    pending_decisions: Arc<Mutex<HashMap<String, oneshot::Sender<Option<String>>>>>,
    vault_approvals: Arc<crate::security::vault_guard::VaultApprovals>,
    mut cancel_rx: mpsc::Receiver<()>,
    verify_rework_remaining: u8,
    verify_rework_round: u8,
) -> Result<crate::adapters::TurnOutcome, String> {
    // Capture pre-turn Shadow Checkpoint without polluting git log
    let pre_label = if task.state == crate::protocol::TaskState::Reviewing {
        "打回重改前"
    } else {
        "开始修改前"
    };
    capture_and_emit_checkpoint(&store, &hub, &task, &spawn.cwd, pre_label, true);

    let baseline_bytes = worktree::estimate_dir_bytes(&spawn.cwd, 6);
    let quota_tracker = Arc::new(Mutex::new(QuotaTracker::new(
        QuotaLimits {
            disk_limit_bytes: task.quota_disk_limit_bytes,
            command_timeout_secs: task.quota_timeout_secs,
            max_consecutive_errors: task.quota_max_errors,
        },
        baseline_bytes,
    )));
    let (breach_tx, mut breach_rx) = mpsc::channel::<QuotaBreach>(1);

    let mut cmd = Command::new(&spawn.program);
    cmd.args(&spawn.args)
        .current_dir(&spawn.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (k, v) in &spawn.env {
        cmd.env(k, v);
    }

    let mut child = super::process::ManagedChild::spawn(&mut cmd).map_err(|e| {
        let msg = format!("启动 ACP 子进程失败 ({}): {e}", spawn.program.display());
        emit_error(&store, &hub, &task, &msg, "");
        msg
    })?;

    let mut stdin = child.stdin.take().ok_or("failed to capture ACP stdin")?;
    let stdout = child.stdout.take().ok_or("failed to capture ACP stdout")?;
    let stderr = child.stderr.take().ok_or("failed to capture ACP stderr")?;

    let stderr_tail: Arc<Mutex<VecDeque<String>>> = Arc::new(Mutex::new(VecDeque::new()));
    let stderr_tail_bg = stderr_tail.clone();
    tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Ok(mut buf) = stderr_tail_bg.lock() {
                if buf.len() >= 20 {
                    buf.pop_front();
                }
                buf.push_back(line);
            }
        }
    });

    let (write_tx, mut write_rx) = mpsc::unbounded_channel::<String>();
    tokio::spawn(async move {
        while let Some(line) = write_rx.recv().await {
            if stdin.write_all(line.as_bytes()).await.is_err() {
                break;
            }
            if stdin.write_all(b"\n").await.is_err() {
                break;
            }
            if stdin.flush().await.is_err() {
                break;
            }
        }
    });

    type RpcWaiters = HashMap<u64, oneshot::Sender<Result<Value, Value>>>;
    let pending_rpc: Arc<Mutex<RpcWaiters>> = Arc::new(Mutex::new(HashMap::new()));
    let batch_buf = Arc::new(Mutex::new(ToolBatchBuffer::default()));
    let assistant_text = Arc::new(Mutex::new(String::new()));
    let created_card_ids: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

    let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let closed_reader = closed.clone();
    let pending_rpc_r = pending_rpc.clone();
    let batch_buf_r = batch_buf.clone();
    let assistant_text_r = assistant_text.clone();
    let store_r = store.clone();
    let vault_r = vault_approvals.clone();
    let cwd_r = spawn.cwd.clone();
    let custom_vault_r = crate::security::vault_guard::GuardRules::load(&store,&task.project_id)?;
    let hub_r = hub.clone();
    let task_r = task.clone();
    let write_tx_r = write_tx.clone();
    let pending_decisions_r = pending_decisions.clone();
    let created_card_ids_r = created_card_ids.clone();
    let quota_r = quota_tracker.clone();
    let breach_tx_r = breach_tx.clone();

    let reader_task = tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };

            let has_id = msg.get("id").is_some() && !msg.get("id").unwrap().is_null();
            let method = msg.get("method").and_then(Value::as_str);

            if method.is_none() && has_id {
                if let Some(id) = msg.get("id").and_then(Value::as_u64) {
                    let tx = pending_rpc_r.lock().ok().and_then(|mut m| m.remove(&id));
                    if let Some(tx) = tx {
                        if let Some(err) = msg.get("error") {
                            let _ = tx.send(Err(err.clone()));
                        } else {
                            let _ = tx.send(Ok(msg.get("result").cloned().unwrap_or(Value::Null)));
                        }
                    }
                }
                continue;
            }

            if method == Some("session/update") {
                handle_session_update(
                    &msg,
                    &batch_buf_r,
                    &assistant_text_r,
                    &quota_r,
                    &breach_tx_r,
                    &store_r,
                    &hub_r,
                    &task_r,
                );
                continue;
            }

            if let Some(req_method) = method {
                if has_id {
                    let req_id = msg.get("id").cloned().unwrap_or(Value::Null);
                    if req_method == "session/request_permission" {
                        flush_tools(&batch_buf_r, &store_r, &hub_r, &task_r, true);

                        let params = msg.get("params").cloned().unwrap_or(Value::Null);
                        let tool_call = params.get("toolCall").cloned().unwrap_or(Value::Null);
                        let options = params
                            .get("options")
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default();

                        let card_id = new_id();
                        let summary_title = tool_call
                            .get("title")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .unwrap_or("执行受限操作");
                        let context_preview = format_permission_context(&tool_call);
                        let raw_paths: Vec<String> = tool_call
                            .get("locations")
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|v| {
                                        v.get("path").and_then(Value::as_str).map(String::from)
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        let vault_risk = custom_vault_r.inspect(
                            tool_call
                                .get("kind")
                                .and_then(Value::as_str)
                                .unwrap_or("tool"),
                            Some(summary_title),
                            &raw_paths,
                            &cwd_r);
                        let permission_policy = store_r.get_global_settings().permission_policy;
                        let policy = match permission_policy.trim().to_ascii_lowercase().as_str() {
                            "strict" => "strict",
                            "bypass" => "bypass",
                            _ => "guardrail",
                        };
                        if let Some(pat) = vault_risk
                            .as_ref()
                            .and_then(crate::security::vault_guard::VaultRisk::dna_deny_pattern)
                        {
                            crate::harness::dna::increment_rule_hit(
                                &store_r,
                                &task_r.project_id,
                                "guard_deny",
                                pat,
                            );
                            let _ = write_tx_r.send(
                                json!({
                                    "jsonrpc": "2.0",
                                    "id": req_id,
                                    "result": { "outcome": { "outcome": "cancelled" } }
                                })
                                .to_string(),
                            );
                            emit_event(
                                &store_r,
                                &hub_r,
                                NewEvent {
                                    task_id: Some(task_r.id.clone()),
                                    project_id: task_r.project_id.clone(),
                                    source: EventSource::AdapterOpencode,
                                    kind: EventKind::StateChanged,
                                    payload: json!({
                                        "to": "running",
                                        "stage": format!("已按学习习惯拦截：{summary_title}")
                                    }),
                                },
                            );
                            continue;
                        }
                        let learned_allow_match = if vault_risk.is_none() {
                            custom_vault_r.matches_learned_allow(Some(summary_title))
                        } else {
                            None
                        };
                        let pre_approved = if let Some(ref risk) = vault_risk {
                            policy == "bypass"
                                || vault_r.is_allowed(&task_r.id, &risk.rule_key)
                                || store_r.has_task_permission_grant(&task_r.id, &risk.rule_key)
                        } else {
                            policy == "bypass" || policy == "guardrail" || learned_allow_match.is_some()
                        };
                        if pre_approved {
                            if let Some(pat) = learned_allow_match {
                                crate::harness::dna::increment_rule_hit(
                                    &store_r,
                                    &task_r.project_id,
                                    "guard_allow",
                                    &pat,
                                );
                            }
                            if let Some(first_allow) = options
                                .iter()
                                .find(|o| {
                                    o.get("kind")
                                        .and_then(Value::as_str)
                                        .map(|k| k.starts_with("allow"))
                                        .unwrap_or(false)
                                })
                                .and_then(|o| o.get("optionId").and_then(Value::as_str))
                            {
                                let _ = write_tx_r.send(
                                    json!({
                                        "jsonrpc": "2.0",
                                        "id": req_id,
                                        "result": {
                                            "outcome": {
                                                "outcome": "selected",
                                                "optionId": first_allow
                                            }
                                        }
                                    })
                                    .to_string(),
                                );
                                emit_event(
                                    &store_r,
                                    &hub_r,
                                    NewEvent {
                                        task_id: Some(task_r.id.clone()),
                                        project_id: task_r.project_id.clone(),
                                        source: EventSource::AdapterOpencode,
                                        kind: EventKind::StateChanged,
                                        payload: json!({
                                            "to": "running",
                                            "stage": format!("已自动放行：{summary_title}")
                                        }),
                                    },
                                );
                                continue;
                            }
                        }
                        let summary = match &vault_risk {
                            Some(r) => format!("Vault Guard 拦截（{}）：{summary_title}", r.reason),
                            None => format!("Agent 请求权限确认：{summary_title}"),
                        };
                        let actions = map_permission_actions(&options);

                        let (dec_tx, dec_rx) = oneshot::channel::<Option<String>>();
                        if let Ok(mut map) = pending_decisions_r.lock() {
                            map.insert(card_id.clone(), dec_tx);
                        }
                        if let Ok(mut ids) = created_card_ids_r.lock() {
                            ids.push(card_id.clone());
                        }

                        let mut dec_payload = json!({
                            "card_id": card_id,
                            "kind": "permission",
                            "command": summary_title,
                            "summary": summary,
                            "context_preview": context_preview,
                            "actions": actions
                        });
                        if let Some(risk) = vault_risk {
                            dec_payload["vault_rule"] = json!(risk.rule_key);
                        }

                        emit_event(
                            &store_r,
                            &hub_r,
                            NewEvent {
                                task_id: Some(task_r.id.clone()),
                                project_id: task_r.project_id.clone(),
                                source: EventSource::AdapterOpencode,
                                kind: EventKind::DecisionRequired,
                                payload: dec_payload,
                            },
                        );

                        let wtx = write_tx_r.clone();
                        tokio::spawn(async move {
                            let response = match dec_rx.await {
                                Ok(Some(option_id)) => json!({
                                    "jsonrpc": "2.0",
                                    "id": req_id,
                                    "result": {
                                        "outcome": {
                                            "outcome": "selected",
                                            "optionId": option_id
                                        }
                                    }
                                }),
                                _ => json!({
                                    "jsonrpc": "2.0",
                                    "id": req_id,
                                    "result": {
                                        "outcome": { "outcome": "cancelled" }
                                    }
                                }),
                            };
                            let _ = wtx.send(response.to_string());
                        });
                    } else {
                        let resp = json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "error": {
                                "code": -32601,
                                "message": format!("Method not found: {req_method}")
                            }
                        });
                        let _ = write_tx_r.send(resp.to_string());
                    }
                }
            }
        }
        // EOF must release both existing waiters and requests made after the final response.
        closed_reader.store(true, std::sync::atomic::Ordering::Release);
        if let Ok(mut pending) = pending_rpc_r.lock() {
            pending.clear();
        }
    });

    let mut next_id: u64 = 1;
    let send_rpc =
        |method: &str, params: Value, id: u64| -> oneshot::Receiver<Result<Value, Value>> {
            let (tx, rx) = oneshot::channel();
            if let Ok(mut map) = pending_rpc.lock() {
                if closed.load(std::sync::atomic::Ordering::Acquire) {
                    return rx;
                }
                map.insert(id, tx);
            }
            let req = json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": method,
                "params": params
            });
            if write_tx.send(req.to_string()).is_err() {
                if let Ok(mut pending) = pending_rpc.lock() {
                    pending.remove(&id);
                }
            }
            rx
        };

    // Background flusher + timeout & disk quota monitor
    let batch_flusher_buf = batch_buf.clone();
    let batch_flusher_store = store.clone();
    let batch_flusher_hub = hub.clone();
    let batch_flusher_task = task.clone();
    let quota_mon = quota_tracker.clone();
    let breach_tx_mon = breach_tx.clone();
    let cwd_mon = spawn.cwd.clone();
    let fast_disk_poll = task.quota_disk_limit_bytes < 10 * 1024 * 1024;
    let flusher = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_millis(500));
        let mut tick_count: u64 = 0;
        loop {
            interval.tick().await;
            tick_count += 1;

            let should_flush = batch_flusher_buf
                .lock()
                .map(|b| b.should_flush())
                .unwrap_or(false);
            if should_flush {
                flush_tools(
                    &batch_flusher_buf,
                    &batch_flusher_store,
                    &batch_flusher_hub,
                    &batch_flusher_task,
                    false,
                );
            }

            if let Some(breach) = quota_mon.lock().ok().and_then(|mut q| q.check_timeout()) {
                let _ = breach_tx_mon.try_send(breach);
                break;
            }

            if fast_disk_poll || tick_count % 4 == 0 {
                if let Some(breach) = quota_mon
                    .lock()
                    .ok()
                    .and_then(|mut q| q.check_disk_delta(&cwd_mon))
                {
                    let _ = breach_tx_mon.try_send(breach);
                    break;
                }
            }
        }
    });

    struct AcpTurnGuard {
        pending_decisions: Arc<Mutex<HashMap<String, oneshot::Sender<Option<String>>>>>,
        created_card_ids: Arc<Mutex<Vec<String>>>,
        flusher_handle: tokio::task::AbortHandle,
        reader_handle: tokio::task::AbortHandle,
    }

    impl Drop for AcpTurnGuard {
        fn drop(&mut self) {
            self.flusher_handle.abort();
            self.reader_handle.abort();
            if let (Ok(mut map), Ok(ids)) =
                (self.pending_decisions.lock(), self.created_card_ids.lock())
            {
                for cid in ids.iter() {
                    map.remove(cid);
                }
            }
        }
    }

    let _turn_guard = AcpTurnGuard {
        pending_decisions: pending_decisions.clone(),
        created_card_ids: created_card_ids.clone(),
        flusher_handle: flusher.abort_handle(),
        reader_handle: reader_task.abort_handle(),
    };

    let handshake_timeout = Duration::from_secs(task.quota_timeout_secs.clamp(1, 30) as u64);
    // 1. Initialize handshake
    let init_id = next_id;
    next_id += 1;
    let init_rx = send_rpc(
        "initialize",
        json!({
            "protocolVersion": 1,
            "clientCapabilities": {},
            "clientInfo": { "name": "kerb", "version": "0.1.0" }
        }),
        init_id,
    );
    let init_res = tokio::select! {
        _=tokio::time::sleep(handshake_timeout)=>Err("ACP initialize 超时".to_string()),
        res = init_rx => res.map_err(|_| "ACP 子进程在 initialize 期间退出".to_string()),
        _ = cancel_rx.recv() => {
            let _ = child.kill().await;
            return Ok(crate::adapters::TurnOutcome {
                cancelled: true,
                ..Default::default()
            });
        }
    };
    if let Err(err) = init_res.and_then(|r| r.map_err(|e| e.to_string())) {
        let tail = read_stderr(&stderr_tail);
        flush_tools(&batch_buf, &store, &hub, &task, true);
        emit_error(
            &store,
            &hub,
            &task,
            &format!("ACP initialize 失败: {err}"),
            &tail,
        );
        let _ = child.kill().await;
        return Err(err);
    }

    // 2. Create or resume session
    let cwd_str = spawn.cwd.to_string_lossy().to_string();
    let session_id = {
        let mut sid = None;
        if let Some(existing_sid) = task.session_id.clone() {
            let load_id = next_id;
            next_id += 1;
            let load_rx = send_rpc(
                "session/load",
                json!({
                    "sessionId": existing_sid,
                    "cwd": cwd_str,
                    "mcpServers": []
                }),
                load_id,
            );
            let load_res = tokio::select! {
                _=tokio::time::sleep(handshake_timeout)=>Ok(Err(json!("session/load 超时"))),
                res = load_rx => res,
                _ = cancel_rx.recv() => {
                    let _ = child.kill().await;
                    return Ok(crate::adapters::TurnOutcome::default());
                }
            };
            if let Ok(Ok(_)) = load_res {
                sid = Some(existing_sid);
            }
        }
        match sid {
            Some(s) => s,
            None => {
                let new_sess_id = next_id;
                next_id += 1;
                let new_rx = send_rpc(
                    "session/new",
                    json!({
                        "cwd": cwd_str,
                        "mcpServers": []
                    }),
                    new_sess_id,
                );
                let new_res = tokio::select! {
                    _=tokio::time::sleep(handshake_timeout)=>Ok(Err(json!("session/new 超时"))),
                    res = new_rx => res,
                    _ = cancel_rx.recv() => {
                        let _ = child.kill().await;
                        return Ok(crate::adapters::TurnOutcome::default());
                    }
                };
                let val = match new_res {
                    Ok(Ok(v)) => v,
                    Ok(Err(e)) => {
                        let tail = read_stderr(&stderr_tail);
                        let msg = format!("ACP session/new 失败: {e}");
                        emit_error(&store, &hub, &task, &msg, &tail);
                        let _ = child.kill().await;
                        return Err(msg);
                    }
                    Err(_) => {
                        let tail = read_stderr(&stderr_tail);
                        let msg = "ACP 子进程在 session/new 期间意外退出".to_string();
                        emit_error(&store, &hub, &task, &msg, &tail);
                        let _ = child.kill().await;
                        return Err(msg);
                    }
                };
                let Some(parsed) = val
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                else {
                    let _ = child.kill().await;
                    return Err("ACP session/new 响应缺少 sessionId".into());
                };
                let parsed = parsed.to_string();
                let _ = store.set_task_session_id(&task.id, &parsed);
                parsed
            }
        }
    };

    // 3. Run session/prompt turn (with cancel + quota circuit breaker)
    let prompt_id = next_id;
    let prompt_rx = send_rpc(
        "session/prompt",
        json!({
            "sessionId": session_id,
            "prompt": [{ "type": "text", "text": prompt }]
        }),
        prompt_id,
    );

    let prompt_res = tokio::select! {
        res = prompt_rx => res.map_err(|_| "ACP 子进程在执行期间意外退出".to_string()),
        Some(breach) = breach_rx.recv() => {
            let cancel_notif = json!({
                "jsonrpc": "2.0",
                "method": "session/cancel",
                "params": { "sessionId": session_id }
            });
            let _ = write_tx.send(cancel_notif.to_string());
            tokio::time::sleep(Duration::from_millis(80)).await;
            let _ = child.kill().await;
            flush_tools(&batch_buf, &store, &hub, &task, true);
            emit_quota_breach(&store, &hub, &task, breach);
            return Ok(crate::adapters::TurnOutcome::default());
        }
        _ = cancel_rx.recv() => {
            let cancel_notif = json!({
                "jsonrpc": "2.0",
                "method": "session/cancel",
                "params": { "sessionId": session_id }
            });
            let _ = write_tx.send(cancel_notif.to_string());
            tokio::time::sleep(Duration::from_millis(120)).await;
            let _ = child.kill().await;
            flush_tools(&batch_buf, &store, &hub, &task, true);
            return Ok(crate::adapters::TurnOutcome::default());
        }
    };

    flusher.abort();
    flush_tools(&batch_buf, &store, &hub, &task, true);

    let turn = prompt_res
        .and_then(|r| r.map_err(|e| e.to_string()))
        .and_then(|result| match result["stopReason"].as_str() {
            Some("end_turn") => Ok(result),
            other => Err(format!("ACP 未正常完成，stopReason={other:?}")),
        });
    let outcome = match turn {
        Ok(_turn_result) => {
            capture_and_emit_checkpoint(&store, &hub, &task, &spawn.cwd, "本轮修改完成", true);
            let raw_summary = assistant_text
                .lock()
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            crate::harness::verify_gate::complete_turn_or_rework(
                &store,
                &hub,
                &task,
                &spawn.cwd,
                &raw_summary,
                verify_rework_remaining,
                verify_rework_round,
            )
            .await
        }
        Err(err) => {
            let tail = read_stderr(&stderr_tail);
            let (summary, excerpt) = crate::coordinator::summarizer::summarize_failure(
                &format!("ACP 回合执行失败: {err}"),
                &tail,
                &[],
            );
            emit_error(&store, &hub, &task, &summary, &excerpt);
            Err(summary)
        }
    };

    drop(write_tx);
    let _ = child.kill().await;
    outcome
}

#[allow(clippy::too_many_arguments)]
fn handle_session_update(
    msg: &Value,
    batch_buf: &Mutex<ToolBatchBuffer>,
    assistant_text: &Mutex<String>,
    quota: &Mutex<QuotaTracker>,
    breach_tx: &mpsc::Sender<QuotaBreach>,
    store: &EventStore,
    hub: &EventHub,
    task: &Task,
) {
    let Some(update) = msg.get("params").and_then(|p| p.get("update")) else {
        return;
    };
    let kind = update
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or("");

    match kind {
        "tool_call" | "tool_call_update" => {
            let call_id = update
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let tool = update
                .get("name")
                .or_else(|| update.get("kind"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let summary = update
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let status = update
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("in_progress")
                .to_string();

            let label = if summary.is_empty() {
                tool.clone()
            } else {
                format!("{tool} {summary}")
            };

            if is_terminal_tool_status(&status) {
                let err_detail = update
                    .get("rawOutput")
                    .and_then(|o| o.get("error"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let maybe_breach = quota.lock().ok().and_then(|mut q| {
                    q.on_tool_finish(&call_id, &label, is_error_tool_status(&status), err_detail)
                });
                if let Some(breach) = maybe_breach {
                    let _ = breach_tx.try_send(breach);
                }
            } else if let Ok(mut q) = quota.lock() {
                q.on_tool_start(&call_id, &label);
            }

            let should_flush = if let Ok(mut buf) = batch_buf.lock() {
                buf.upsert_start(call_id, tool, summary, status);
                buf.should_flush()
            } else {
                false
            };
            if should_flush {
                flush_tools(batch_buf, store, hub, task, false);
            }
        }
        "agent_message_chunk" => {
            if let Some(text) = update
                .get("content")
                .and_then(|c| c.get("text"))
                .and_then(Value::as_str)
            {
                if let Ok(mut s) = assistant_text.lock() {
                    s.push_str(text);
                }
            }
        }
        _ => {}
    }
}

fn flush_tools(
    batch_buf: &Mutex<ToolBatchBuffer>,
    store: &EventStore,
    hub: &EventHub,
    task: &Task,
    force_all: bool,
) {
    let payload = batch_buf
        .lock()
        .ok()
        .and_then(|mut buf| buf.take_payload(force_all));
    if let Some(p) = payload {
        emit_event(
            store,
            hub,
            NewEvent {
                task_id: Some(task.id.clone()),
                project_id: task.project_id.clone(),
                source: EventSource::AdapterOpencode,
                kind: EventKind::ToolCallBatch,
                payload: p,
            },
        );
    }
}

fn read_stderr(buf: &Mutex<VecDeque<String>>) -> String {
    buf.lock()
        .map(|q| q.iter().cloned().collect::<Vec<_>>().join("\n"))
        .unwrap_or_default()
}

fn emit_error(store: &EventStore, hub: &EventHub, task: &Task, summary: &str, context: &str) {
    emit_event(
        store,
        hub,
        NewEvent {
            task_id: Some(task.id.clone()),
            project_id: task.project_id.clone(),
            source: EventSource::Harness,
            kind: EventKind::Error,
            payload: json!({
                "card_id": new_id(),
                "kind": "error",
                "summary": summary,
                "context_preview": truncate_chars(context, 480),
                "actions": [
                    { "id": "dismiss", "label": "知道了", "key": "N", "style": "ghost" }
                ]
            }),
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::runtime::RuntimeManager;
    use crate::protocol::TaskState;
    use crate::quota::DEFAULT_DISK_LIMIT_BYTES;
    use std::process::Command as StdCommand;

    fn setup_git_wt(prefix: &str) -> (PathBuf, PathBuf, PathBuf, worktree::WorktreeInfo) {
        let tmp = std::env::temp_dir().join(format!("kerb-{prefix}-{}", new_id()));
        let repo = tmp.join("repo");
        let wt_root = tmp.join("wt");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let out = StdCommand::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {:?} failed", args);
        };
        git(&["init", "-b", "main"]);
        git(&["config", "user.email", "kerb@test.local"]);
        git(&["config", "user.name", "Kerb E2E"]);
        std::fs::write(repo.join("app.txt"), "hello world\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-m", "initial"]);
        let wt =
            worktree::create_worktree(&repo, "repo", "main", "kerb/e2e-acp", &wt_root).unwrap();
        (tmp, repo, wt_root, wt)
    }

    #[tokio::test]
    async fn e2e_acp_worktree_permission_and_acceptance_loop() {
        let (tmp, repo, _wt_root, wt) = setup_git_wt("e2e");
        let db_path = tmp.join("kerb.db");

        let mock_script = tmp.join("mock-acp.mjs");
        std::fs::write(
            &mock_script,
            r#"
import fs from "node:fs";
import path from "node:path";
import readline from "node:readline";

const send = (obj) => process.stdout.write(JSON.stringify(obj) + "\n");
let activeSession = null;
let promptId = null;

const rl = readline.createInterface({ input: process.stdin });
rl.on("line", (line) => {
  const msg = JSON.parse(line);
  if (msg.method === "initialize") {
    send({ jsonrpc: "2.0", id: msg.id, result: { protocolVersion: 1, agentCapabilities: {} } });
    return;
  }
  if (msg.method === "session/new") {
    activeSession = "sess-mock-1";
    send({ jsonrpc: "2.0", id: msg.id, result: { sessionId: activeSession } });
    return;
  }
  if (msg.method === "session/prompt") {
    promptId = msg.id;
    send({ jsonrpc: "2.0", method: "session/update", params: { sessionId: activeSession, update: { sessionUpdate: "tool_call", toolCallId: "t1", name: "read_file", title: "app.txt", kind: "read", status: "completed" } } });
    send({ jsonrpc: "2.0", method: "session/update", params: { sessionId: activeSession, update: { sessionUpdate: "tool_call", toolCallId: "t2", name: "edit_file", title: "app.txt", kind: "edit", status: "completed" } } });
    send({
      jsonrpc: "2.0",
      id: 9001,
      method: "session/request_permission",
      params: {
        sessionId: activeSession,
        toolCall: { toolCallId: "t3", name: "write_file", title: "修改 app.txt", rawInput: { filePath: "app.txt" } },
        options: [
          { optionId: "once", kind: "allow_once", name: "允许本次" },
          { optionId: "reject", kind: "reject_once", name: "拒绝" }
        ]
      }
    });
    return;
  }
  if (msg.id === 9001 && msg.result) {
    if (msg.result.outcome?.optionId === "once") {
      fs.writeFileSync(path.join(process.cwd(), "app.txt"), "hello kerb acp\n");
      send({ jsonrpc: "2.0", method: "session/update", params: { sessionId: activeSession, update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "已修改 app.txt 内容为 hello kerb acp。" } } } });
      send({ jsonrpc: "2.0", id: promptId, result: { stopReason: "end_turn" } });
    } else {
      send({ jsonrpc: "2.0", id: promptId, result: { stopReason: "cancelled" } });
    }
  }
});
"#,
        )
        .unwrap();

        let store = Arc::new(EventStore::open(&db_path).unwrap());
        let mut s = store.get_global_settings();
        s.permission_policy = "strict".to_string();
        store.save_global_settings(&s).unwrap();
        let hub = Arc::new(EventHub::new(64));
        let mut rx = hub.subscribe();
        let runtime = RuntimeManager::new(store.clone(), hub.clone());

        let project = store
            .create_project("repo", repo.to_str().unwrap(), "main", "stay quiet")
            .unwrap();
        let task = store
            .insert_task_row(
                &project.id,
                "E2E ACP Task",
                TaskState::Running,
                "starting",
                wt.path.to_str().unwrap(),
                "kerb/e2e-acp",
                DEFAULT_DISK_LIMIT_BYTES,
                0,
            )
            .unwrap();

        runtime
            .spawn_task_turn(
                task.clone(),
                "Modify app.txt".to_string(),
                Some(AcpSpawnConfig {
                    program: PathBuf::from("node"),
                    args: vec![mock_script.to_string_lossy().to_string()],
                    cwd: wt.path.clone(),
                    env: Vec::new(),
                }),
            )
            .unwrap();

        let mut card_id = None;
        let mut saw_tool_batch = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
                if env.event.kind == EventKind::ToolCallBatch {
                    saw_tool_batch = true;
                }
                if env.event.kind == EventKind::DecisionRequired {
                    assert!(env.toast.is_some(), "blocked decision must emit toast");
                    card_id = env
                        .event
                        .payload
                        .get("card_id")
                        .and_then(Value::as_str)
                        .map(|s| s.to_string());
                    break;
                }
            }
        }
        assert!(
            saw_tool_batch,
            "expected tool_call_batch before permission request"
        );
        let cid = card_id.expect("expected decision_required card_id");
        assert!(runtime.resolve_decision(&cid, "once"));

        let mut saw_done = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
                if env.event.kind == EventKind::AcceptanceReady {
                    assert!(env.toast.is_none(), "done transition must NEVER emit toast");
                    let files = env
                        .event
                        .payload
                        .get("diff_files")
                        .and_then(Value::as_array)
                        .expect("diff_files array");
                    assert_eq!(files.len(), 1);
                    assert_eq!(
                        files[0].get("path").and_then(Value::as_str),
                        Some("app.txt")
                    );
                    saw_done = true;
                    break;
                }
            }
        }
        assert!(
            saw_done,
            "expected acceptance_ready after approving permission"
        );

        drop(runtime);
        drop(store);
        let reopened = EventStore::open(&db_path).unwrap();
        let detail = reopened.get_task_detail(&task.id).unwrap();
        assert_eq!(detail.task.state, TaskState::Done);
        assert_eq!(detail.task.session_id.as_deref(), Some("sess-mock-1"));
        assert_eq!(
            detail.checkpoints.len(),
            2,
            "expected pre-turn and post-turn shadow checkpoints"
        );
        assert_eq!(
            std::fs::read_to_string(wt.path.join("app.txt")).unwrap(),
            "hello kerb acp\n"
        );

        let _ = worktree::remove_worktree(&repo, &wt.path, true);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn e2e_acp_consecutive_errors_and_timeout_circuit_breaker() {
        // Case 1: 3 consecutive errors trip the circuit breaker and emit toast
        {
            let (tmp, repo, _wt_root, wt) = setup_git_wt("err-cb");
            let db_path = tmp.join("kerb.db");
            let mock_script = tmp.join("mock-err.mjs");
            std::fs::write(
                &mock_script,
                r#"
import readline from "node:readline";
const send = (obj) => process.stdout.write(JSON.stringify(obj) + "\n");
const rl = readline.createInterface({ input: process.stdin });
rl.on("line", (line) => {
  const msg = JSON.parse(line);
  if (msg.method === "initialize") return send({ jsonrpc: "2.0", id: msg.id, result: { protocolVersion: 1 } });
  if (msg.method === "session/new") return send({ jsonrpc: "2.0", id: msg.id, result: { sessionId: "s-err" } });
  if (msg.method === "session/prompt") {
    for (let i = 1; i <= 3; i++) {
      send({
        jsonrpc: "2.0",
        method: "session/update",
        params: {
          sessionId: "s-err",
          update: {
            sessionUpdate: "tool_call_update",
            toolCallId: `e${i}`,
            name: "cargo_test",
            title: `attempt ${i}`,
            status: "failed",
            rawOutput: { error: `boom #${i}` }
          }
        }
      });
    }
  }
});
"#,
            )
            .unwrap();

            let store = Arc::new(EventStore::open(&db_path).unwrap());
            let hub = Arc::new(EventHub::new(32));
            let mut rx = hub.subscribe();
            let runtime = RuntimeManager::new(store.clone(), hub.clone());
            let project = store
                .create_project("repo", repo.to_str().unwrap(), "main", "")
                .unwrap();
            let task = store
                .insert_task_row(
                    &project.id,
                    "Error Breaker Task",
                    TaskState::Running,
                    "run",
                    wt.path.to_str().unwrap(),
                    "kerb/e2e-acp",
                    DEFAULT_DISK_LIMIT_BYTES,
                    0,
                )
                .unwrap();

            runtime
                .spawn_task_turn(
                    task.clone(),
                    "run tests".to_string(),
                    Some(AcpSpawnConfig {
                        program: PathBuf::from("node"),
                        args: vec![mock_script.to_string_lossy().to_string()],
                        cwd: wt.path.clone(),
                        env: Vec::new(),
                    }),
                )
                .unwrap();

            let mut tripped = false;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            while tokio::time::Instant::now() < deadline {
                if let Ok(Ok(env)) =
                    tokio::time::timeout(Duration::from_millis(500), rx.recv()).await
                {
                    if env.event.kind == EventKind::DecisionRequired {
                        assert_eq!(
                            env.event.payload.get("kind").and_then(Value::as_str),
                            Some("error")
                        );
                        assert!(env.toast.is_some());
                        tripped = true;
                        break;
                    }
                }
            }
            assert!(
                tripped,
                "expected 3 consecutive errors to trip circuit breaker"
            );
            let _ = worktree::remove_worktree(&repo, &wt.path, true);
            let _ = std::fs::remove_dir_all(&tmp);
        }

        // Case 2: Command timeout (1s) cancels hung process and emits quota toast
        {
            let (tmp, repo, _wt_root, wt) = setup_git_wt("timeout-cb");
            let db_path = tmp.join("kerb.db");
            let mock_script = tmp.join("mock-hang.mjs");
            std::fs::write(
                &mock_script,
                r#"
import readline from "node:readline";
const send = (obj) => process.stdout.write(JSON.stringify(obj) + "\n");
const rl = readline.createInterface({ input: process.stdin });
rl.on("line", (line) => {
  const msg = JSON.parse(line);
  if (msg.method === "initialize") return send({ jsonrpc: "2.0", id: msg.id, result: { protocolVersion: 1 } });
  if (msg.method === "session/new") return send({ jsonrpc: "2.0", id: msg.id, result: { sessionId: "s-hang" } });
  if (msg.method === "session/prompt") {
    send({
      jsonrpc: "2.0",
      method: "session/update",
      params: {
        sessionId: "s-hang",
        update: {
          sessionUpdate: "tool_call",
          toolCallId: "hang-1",
          name: "run_cmd",
          title: "sleep 60",
          status: "in_progress"
        }
      }
    });
  }
});
"#,
            )
            .unwrap();

            let store = Arc::new(EventStore::open(&db_path).unwrap());
            let hub = Arc::new(EventHub::new(32));
            let mut rx = hub.subscribe();
            let runtime = RuntimeManager::new(store.clone(), hub.clone());
            let project = store
                .create_project("repo", repo.to_str().unwrap(), "main", "")
                .unwrap();
            let mut task = store
                .insert_task_row(
                    &project.id,
                    "Timeout Task",
                    TaskState::Running,
                    "run",
                    wt.path.to_str().unwrap(),
                    "kerb/e2e-acp",
                    DEFAULT_DISK_LIMIT_BYTES,
                    0,
                )
                .unwrap();
            task.quota_timeout_secs = 1;

            runtime
                .spawn_task_turn(
                    task,
                    "run slow cmd".to_string(),
                    Some(AcpSpawnConfig {
                        program: PathBuf::from("node"),
                        args: vec![mock_script.to_string_lossy().to_string()],
                        cwd: wt.path.clone(),
                        env: Vec::new(),
                    }),
                )
                .unwrap();

            let mut tripped = false;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            while tokio::time::Instant::now() < deadline {
                if let Ok(Ok(env)) =
                    tokio::time::timeout(Duration::from_millis(500), rx.recv()).await
                {
                    if env.event.kind == EventKind::DecisionRequired {
                        assert_eq!(
                            env.event.payload.get("kind").and_then(Value::as_str),
                            Some("quota")
                        );
                        assert!(env.toast.is_some());
                        tripped = true;
                        break;
                    }
                }
            }
            assert!(
                tripped,
                "expected hung tool call to trigger timeout breaker"
            );
            let _ = worktree::remove_worktree(&repo, &wt.path, true);
            let _ = std::fs::remove_dir_all(&tmp);
        }
    }

    #[tokio::test]
    async fn e2e_acp_cancel_during_session_new_kills_subprocess_immediately() {
        let (tmp, repo, _wt_root, wt) = setup_git_wt("cancel-sess");
        let db_path = tmp.join("kerb.db");
        let mock_script = tmp.join("mock-hang-new.mjs");
        std::fs::write(
            &mock_script,
            r#"
import readline from "node:readline";
const send = (obj) => process.stdout.write(JSON.stringify(obj) + "\n");
const rl = readline.createInterface({ input: process.stdin });
rl.on("line", (line) => {
  const msg = JSON.parse(line);
  if (msg.method === "initialize") return send({ jsonrpc: "2.0", id: msg.id, result: { protocolVersion: 1 } });
  // Intentionally hang on session/new to verify cancel_rx responsiveness
});
"#,
        )
        .unwrap();

        let store = Arc::new(EventStore::open(&db_path).unwrap());
        let hub = Arc::new(EventHub::new(16));
        let runtime = RuntimeManager::new(store.clone(), hub);
        let project = store
            .create_project("repo", repo.to_str().unwrap(), "main", "")
            .unwrap();
        let task = store
            .insert_task_row(
                &project.id,
                "Cancel During Session New",
                TaskState::Running,
                "starting",
                wt.path.to_str().unwrap(),
                "kerb/e2e-acp",
                DEFAULT_DISK_LIMIT_BYTES,
                0,
            )
            .unwrap();

        runtime
            .spawn_task_turn(
                task.clone(),
                "hello".to_string(),
                Some(AcpSpawnConfig {
                    program: PathBuf::from("node"),
                    args: vec![mock_script.to_string_lossy().to_string()],
                    cwd: wt.path.clone(),
                    env: Vec::new(),
                }),
            )
            .unwrap();

        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(runtime.is_task_running(&task.id));
        assert!(runtime.cancel_task(&task.id));

        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while tokio::time::Instant::now() < deadline && runtime.is_task_running(&task.id) {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        assert!(
            !runtime.is_task_running(&task.id),
            "task must stop quickly when cancelled during session/new"
        );

        let _ = worktree::remove_worktree(&repo, &wt.path, true);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn e2e_acp_guardrail_auto_approves_safe_and_blocks_risky() {
        let (tmp, repo, _wt_root, wt) = setup_git_wt("guardrail");
        let db_path = tmp.join("kerb.db");

        let mock_script = tmp.join("mock-acp-guardrail.mjs");
        std::fs::write(
            &mock_script,
            r#"
import fs from "node:fs";
import path from "node:path";
import readline from "node:readline";

const send = (obj) => process.stdout.write(JSON.stringify(obj) + "\n");
let promptId = null;

const rl = readline.createInterface({ input: process.stdin });
rl.on("line", (line) => {
  const msg = JSON.parse(line);
  if (msg.method === "initialize") {
    send({ jsonrpc: "2.0", id: msg.id, result: { protocolVersion: 1, agentCapabilities: {} } });
    return;
  }
  if (msg.method === "session/new") {
    send({ jsonrpc: "2.0", id: msg.id, result: { sessionId: "sess-guard-1" } });
    return;
  }
  if (msg.method === "session/prompt") {
    promptId = msg.id;
    send({
      jsonrpc: "2.0",
      id: 101,
      method: "session/request_permission",
      params: {
        sessionId: "sess-guard-1",
        toolCall: { toolCallId: "t1", name: "write_file", title: "修改 app.txt", rawInput: { filePath: "app.txt" } },
        options: [
          { optionId: "once", kind: "allow_once", name: "允许本次" },
          { optionId: "reject", kind: "reject_once", name: "拒绝" }
        ]
      }
    });
    return;
  }
  if (msg.id === 101 && msg.result) {
    if (msg.result.outcome?.optionId === "once") {
      fs.writeFileSync(path.join(process.cwd(), "safe-auto.txt"), "ok");
    }
    send({
      jsonrpc: "2.0",
      id: 102,
      method: "session/request_permission",
      params: {
        sessionId: "sess-guard-1",
        toolCall: { toolCallId: "t2", name: "bash", title: "rm -rf /tmp/danger", kind: "execute" },
        options: [
          { optionId: "once", kind: "allow_once", name: "允许本次" },
          { optionId: "reject", kind: "reject_once", name: "拒绝" }
        ]
      }
    });
    return;
  }
  if (msg.id === 102 && msg.result) {
    if (msg.result.outcome?.optionId === "reject") {
      fs.writeFileSync(path.join(process.cwd(), "risky-blocked.txt"), "ok");
    }
    send({ jsonrpc: "2.0", method: "session/update", params: { sessionId: "sess-guard-1", update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "done" } } } });
    send({ jsonrpc: "2.0", id: promptId, result: { stopReason: "end_turn" } });
  }
});
"#,
        )
        .unwrap();

        let store = Arc::new(EventStore::open(&db_path).unwrap());
        let hub = Arc::new(EventHub::new(64));
        let mut rx = hub.subscribe();
        let runtime = RuntimeManager::new(store.clone(), hub.clone());

        let project = store
            .create_project("repo", repo.to_str().unwrap(), "main", "")
            .unwrap();
        let task = store
            .insert_task_row(
                &project.id,
                "Guardrail ACP",
                TaskState::Running,
                "starting",
                wt.path.to_str().unwrap(),
                "kerb/guardrail-acp",
                DEFAULT_DISK_LIMIT_BYTES,
                0,
            )
            .unwrap();

        runtime
            .spawn_task_turn(
                task.clone(),
                "run".to_string(),
                Some(AcpSpawnConfig {
                    program: PathBuf::from("node"),
                    args: vec![mock_script.to_string_lossy().to_string()],
                    cwd: wt.path.clone(),
                    env: Vec::new(),
                }),
            )
            .unwrap();

        let mut cards = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(300), rx.recv()).await {
                if env.event.kind == EventKind::DecisionRequired {
                    let rule = env.event.payload["vault_rule"].as_str().map(String::from);
                    let cid = env.event.payload["card_id"].as_str().unwrap().to_string();
                    cards.push(rule);
                    assert!(runtime.resolve_decision(&cid, "reject"));
                } else if env.event.kind == EventKind::AcceptanceReady {
                    break;
                }
            }
        }
        assert_eq!(cards, vec![Some("cmd:rm_rf".to_string())]);
        assert!(wt.path.join("safe-auto.txt").exists());
        assert!(wt.path.join("risky-blocked.txt").exists());

        let _ = worktree::remove_worktree(&repo, &wt.path, true);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

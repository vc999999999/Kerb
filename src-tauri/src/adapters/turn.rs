//! Common turn mechanics. Each adapter owns its protocol and exit semantics.
use super::{
    emit_event, emit_quota_breach_card,
    opencode_acp::AcpSpawnConfig,
    process::{self, ManagedChild, StderrTail},
    runtime::Sampling,
    TurnOutcome,
};
use crate::{
    coordinator::summarizer::summarize_failure,
    event_hub::EventHub,
    harness::dna,
    protocol::{new_id, truncate_chars, EventKind, EventSource, NewEvent, Task},
    quota::{self, QuotaBreach, QuotaLimits, QuotaTracker},
    security::{squad, vault_guard},
    store::EventStore,
    worktree,
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::Path,
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    sync::mpsc,
};

pub(super) enum SessionAnchor {
    Current,
    // Codex can assign its thread ID during this turn.
    Latest,
}

pub(super) fn capture_checkpoint(
    store: &EventStore,
    hub: &EventHub,
    task: &Task,
    cwd: &Path,
    label: &str,
    anchor: SessionAnchor,
) {
    if squad::read_only(task.squad_role.as_deref())
        || !worktree::is_real_worktree(&cwd.to_string_lossy())
    {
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
    if prev_oid.as_deref() == Some(snap.git_tree_oid.as_str()) {
        return;
    }
    let seq_num = (existing.len() + 1) as i64;
    let session = match anchor {
        SessionAnchor::Current => task.session_id.clone(),
        SessionAnchor::Latest => store
            .get_task(&task.id)
            .ok()
            .and_then(|row| row.session_id)
            .or_else(|| task.session_id.clone()),
    };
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
                "session_anchor": session,
                "changed_files_count": snap.changed_files_count,
                "disk_delta_bytes": snap.disk_delta_bytes
            }),
        },
    );
}

pub(super) fn quota_tracker(task: &Task, cwd: &Path) -> QuotaTracker {
    let baseline = worktree::estimate_dir_bytes(cwd, worktree::DISK_SCAN_MAX_DEPTH);
    QuotaTracker::new(
        QuotaLimits {
            disk_limit_bytes: task.quota_disk_limit_bytes,
            command_timeout_secs: task.quota_timeout_secs,
            max_consecutive_errors: task.quota_max_errors,
        },
        baseline,
    )
}

pub(super) fn record_turn_failure_dna(store: &EventStore, task: &Task, reason: &str) {
    let scope = dna::classify_scope(&task.title, &[]);
    let fp = dna::normalize_command_fingerprint(reason)
        .unwrap_or_else(|| reason.chars().take(60).collect());
    dna::record_friction(
        store,
        &task.project_id,
        Some(&task.id),
        "error_hit",
        &task.adapter_kind,
        &scope,
        &fp,
        reason,
    );
    dna::record_task_outcome(store, task, "failed", &[]);
}

pub(super) fn spawn_cli(
    store: &EventStore,
    hub: &EventHub,
    task: &Task,
    spawn: &AcpSpawnConfig,
    stdin: Stdio,
    failure_title: &str,
) -> Result<ManagedChild, String> {
    let mut cmd = process::adapter_command(spawn, stdin);
    if squad::read_only(task.squad_role.as_deref()) {
        cmd.env("GIT_OPTIONAL_LOCKS", "0").env("GIT_PAGER", "cat");
    }
    ManagedChild::spawn(&mut cmd).map_err(|err| {
        let msg = format!("{failure_title} ({}): {err}", spawn.program.display());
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
                    "summary": msg,
                    "context_preview": "",
                    "actions": [{ "id": "dismiss", "label": "知道了", "key": "N", "style": "ghost" }]
                }),
            },
        );
        record_turn_failure_dna(store, task, &msg);
        msg
    })
}

pub(super) enum ToolBatch {
    Claude,
    Codex,
    Cursor,
    Pi,
}

/// Threshold at which finished tool entries are emitted as one `ToolCallBatch` event.
const TOOL_BATCH_FLUSH_AT: usize = 3;

impl ToolBatch {
    pub(super) fn flush(
        &self,
        store: &EventStore,
        hub: &EventHub,
        task: &Task,
        items: &mut Vec<Value>,
    ) {
        if items.is_empty() {
            return;
        }
        let count = items.len();
        let (source, label, summary) = match self {
            Self::Claude => ("adapter:claude_code", "claude", "claude tool_use"),
            Self::Codex => ("adapter:codex", "codex", "codex exec"),
            Self::Cursor => ("adapter:cursor", "cursor", "cursor"),
            Self::Pi => ("adapter:pi", "pi", "pi"),
        };
        let duration_ms: i64 = items
            .iter()
            .filter_map(|item| item.get("duration_ms").and_then(Value::as_i64))
            .sum();
        emit_event(
            store,
            hub,
            NewEvent {
                task_id: Some(task.id.clone()),
                project_id: task.project_id.clone(),
                source: EventSource::Other(source.to_string()),
                kind: EventKind::ToolCallBatch,
                payload: json!({
                    "count": count,
                    "label": format!("{count:02} TOOLS · {label}"),
                    "duration_ms": duration_ms,
                    "summary": format!("{summary}×{count}"),
                    "items": std::mem::take(items)
                }),
            },
        );
    }

    /// Emits finished entries once enough have accumulated. Tools still in flight keep
    /// their entry until they finish, so a flush never orphans a running tool's stats.
    pub(super) fn flush_if_full(
        &self,
        store: &EventStore,
        hub: &EventHub,
        task: &Task,
        finished: &mut Vec<Value>,
    ) {
        if finished.len() >= TOOL_BATCH_FLUSH_AT {
            self.flush(store, hub, task, finished);
        }
    }
}

/// One tool call in progress: when it started, and the entry it will contribute to the
/// batch once it finishes (absent for tools the UI does not list individually).
struct InFlightTool {
    started: Instant,
    entry: Option<Value>,
}

/// Turns still-running tools into batch entries when a turn is cancelled, halted or timed out.
/// Without this the UI would lose the tool that was actually executing at abort time.
fn abort_in_flight(in_flight: &mut HashMap<String, InFlightTool>, finished: &mut Vec<Value>) {
    for (_, tool) in in_flight.drain() {
        if let Some(mut entry) = tool.entry {
            entry["duration_ms"] = json!(tool.started.elapsed().as_millis() as i64);
            entry["status"] = json!("aborted");
            finished.push(entry);
        }
    }
}

pub(super) fn emit_guard_card(
    store: &EventStore,
    hub: &EventHub,
    task: &Task,
    risk: &vault_guard::VaultRisk,
) {
    let summary = format!(
        "已尝试中止，操作可能已经执行，请先核对结果。{}",
        risk.reason
    );
    let actions = if risk.category == "data_guard" {
        json!([
            { "id": "sample_rewrite", "label": "已核对，改分区抽样", "key": "Y", "style": "primary" },
            { "id": "abort", "label": "停止", "key": "N", "style": "ghost" }
        ])
    } else {
        json!([
            { "id": "reject", "label": "拒绝并换方案", "key": "Y", "style": "primary" },
            { "id": "abort", "label": "停止", "key": "N", "style": "ghost" }
        ])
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
                "card_id": new_id(),
                "kind": "permission",
                "vault_rule": risk.rule_key,
                "summary": summary,
                "context_preview": risk.detail,
                "actions": actions
            }),
        },
    );
}

pub(super) fn report_failure(
    store: &EventStore,
    hub: &EventHub,
    task: &Task,
    headline: &str,
    tail: &StderrTail,
    assistant_text: &str,
) -> String {
    let mut context = process::read_stderr(tail);
    if !assistant_text.trim().is_empty() {
        if !context.is_empty() {
            context.push('\n');
        }
        context.push_str(assistant_text.trim());
    }
    let (summary, excerpt) = summarize_failure(headline, &context, &[]);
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
                "context_preview": excerpt,
                "actions": [
                    { "id": "retry", "label": "重试", "key": "Y", "style": "primary" },
                    { "id": "dismiss", "label": "暂缓", "key": "N", "style": "ghost" }
                ]
            }),
        },
    );
    record_turn_failure_dna(store, task, &summary);
    summary
}

pub(super) enum LivePermissionVerdict {
    AutoDeny,
    AutoAllow,
    PromptUser,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn evaluate_live_permission(
    store: &EventStore,
    hub: &EventHub,
    task: &Task,
    source: EventSource,
    custom_vault: &vault_guard::GuardRules,
    vault_approvals: &vault_guard::VaultApprovals,
    permission_policy: &str,
    risk: Option<&vault_guard::VaultRisk>,
    command_text: Option<&str>,
    label: &str,
    wants_escalation: bool,
    can_accept: bool,
) -> LivePermissionVerdict {
    if risk.is_some_and(vault_guard::VaultRisk::is_squad_denial) {
        return LivePermissionVerdict::AutoDeny;
    }
    if let Some(pat) = risk.and_then(vault_guard::VaultRisk::dna_deny_pattern) {
        dna::increment_rule_hit(store, &task.project_id, "guard_deny", pat);
        emit_event(
            store,
            hub,
            NewEvent {
                task_id: Some(task.id.clone()),
                project_id: task.project_id.clone(),
                source,
                kind: EventKind::StateChanged,
                payload: json!({
                    "to": "running",
                    "stage": format!("已按学习习惯拦截：{}", truncate_chars(label, 40))
                }),
            },
        );
        return LivePermissionVerdict::AutoDeny;
    }

    let policy = match permission_policy.trim().to_ascii_lowercase().as_str() {
        "strict" => "strict",
        "bypass" => "bypass",
        _ => "guardrail",
    };
    let learned_allow_match = if risk.is_none() && !wants_escalation {
        custom_vault.matches_learned_allow(command_text)
    } else {
        None
    };
    let task_granted = risk.is_some_and(|r| {
        vault_approvals.is_allowed(&task.id, &r.rule_key)
            || store.has_task_permission_grant(&task.id, &r.rule_key)
    });
    let auto_approve = can_accept
        && (policy == "bypass"
            || (policy == "guardrail" && risk.is_none() && !wants_escalation)
            || learned_allow_match.is_some()
            || (task_granted && !wants_escalation));

    if auto_approve {
        if let Some(pat) = learned_allow_match {
            dna::increment_rule_hit(store, &task.project_id, "guard_allow", &pat);
        }
        emit_event(
            store,
            hub,
            NewEvent {
                task_id: Some(task.id.clone()),
                project_id: task.project_id.clone(),
                source,
                kind: EventKind::StateChanged,
                payload: json!({
                    "to": "running",
                    "stage": format!("已自动放行：{}", truncate_chars(label, 40))
                }),
            },
        );
        LivePermissionVerdict::AutoAllow
    } else {
        LivePermissionVerdict::PromptUser
    }
}

pub(super) struct StreamToolStart {
    pub name: String,
    pub call_id: String,
    pub command: Option<String>,
    pub paths: Vec<String>,
    pub record_batch: bool,
}

pub(super) struct StreamToolFinish {
    pub call_id: String,
    pub tool_label: &'static str,
    pub is_error: bool,
    pub detail: String,
}

pub(super) struct StreamRunSpec {
    pub name: &'static str,
    pub batch: ToolBatch,
    pub spawn_error: &'static str,
    pub exit_error: &'static str,
    pub result_error: &'static str,
    pub source: &'static str,
    pub sigint_on_cancel: bool,
    pub slow_query_warnings: bool,
    pub require_result_event: bool,
    pub return_err_on_failure: bool,
}

#[derive(Default)]
pub(super) struct StreamState {
    pub assistant_text: String,
    pub last_emitted_text: String,
    pub batch_index: usize,
    pub saw_result: bool,
    pub result_is_error: bool,
    pub executed_any_tool: bool,
}

pub(super) struct StreamActions<'a> {
    pub store: &'a EventStore,
    pub hub: &'a EventHub,
    pub task: &'a Task,
    pub cwd: &'a Path,
    pub custom_vault: &'a vault_guard::GuardRules,
    pub vault_approvals: &'a vault_guard::VaultApprovals,
    pub sampling: &'a Sampling,
    pub quota: &'a mut QuotaTracker,
    /// Entries of tools that have finished and are waiting to be emitted.
    finished_tools: &'a mut Vec<Value>,
    in_flight: &'a mut HashMap<String, InFlightTool>,
    pub state: &'a mut StreamState,
    pub bypass_guard: bool,
    pub batch: &'a ToolBatch,
    pub source: &'static str,
}

impl StreamActions<'_> {
    pub fn persist_session_id(&self, sid: &str) {
        if !sid.trim().is_empty() {
            let _ = self.store.set_task_session_id(&self.task.id, sid);
        }
    }

    pub fn emit_assistant_message(&mut self, text: &str) {
        let trimmed = text.trim();
        if trimmed.is_empty() || trimmed == self.state.last_emitted_text {
            return;
        }
        self.batch
            .flush(self.store, self.hub, self.task, self.finished_tools);
        self.state.batch_index += 1;
        self.state.last_emitted_text = trimmed.to_string();
        self.state.assistant_text = trimmed.to_string();
        emit_event(
            self.store,
            self.hub,
            NewEvent {
                task_id: Some(self.task.id.clone()),
                project_id: self.task.project_id.clone(),
                source: EventSource::Other(self.source.to_string()),
                kind: EventKind::Message,
                payload: json!({
                    "role": "bot",
                    "text": trimmed,
                    "progressive": true,
                    "batch_index": self.state.batch_index
                }),
            },
        );
    }

    /// Returns `Some(risk)` when execution must be aborted by Vault Guard.
    pub fn handle_tool_start(&mut self, start: StreamToolStart) -> Option<vault_guard::VaultRisk> {
        if let Some(denial) = vault_guard::inspect_squad(
            self.task,
            &start.name,
            start.command.as_deref(),
            &start.paths,
            self.cwd,
        ) {
            return Some(denial);
        }
        if !self.bypass_guard {
            if let Some(risk) = self.custom_vault.inspect(
                &start.name,
                start.command.as_deref(),
                &start.paths,
                self.cwd,
            ) {
                let approved = self
                    .vault_approvals
                    .is_allowed(&self.task.id, &risk.rule_key)
                    || self
                        .store
                        .has_task_permission_grant(&self.task.id, &risk.rule_key);
                if !approved {
                    return Some(risk);
                }
            }
        }
        self.state.executed_any_tool = true;
        self.quota.on_command_start(
            &start.call_id,
            start.command.as_deref().unwrap_or(&start.name),
        );
        let entry = start.record_batch.then(|| {
            json!({
                "tool": start.name,
                "summary": start
                    .command
                    .as_deref()
                    .or_else(|| start.paths.first().map(String::as_str))
                    .unwrap_or(&start.name),
                "status": "ok",
                "duration_ms": 0
            })
        });
        self.in_flight.insert(
            start.call_id,
            InFlightTool {
                started: Instant::now(),
                entry,
            },
        );
        None
    }

    pub fn handle_tool_finish(&mut self, fin: StreamToolFinish) -> Option<QuotaBreach> {
        if let Some(token) = self.sampling.finish(&fin.call_id) {
            emit_event(
                self.store,
                self.hub,
                NewEvent {
                    task_id: Some(self.task.id.clone()),
                    project_id: self.task.project_id.clone(),
                    source: EventSource::Harness,
                    kind: EventKind::StateChanged,
                    payload: json!({ "sampling_finished": token }),
                },
            );
        }
        if let Some(tool) = self.in_flight.remove(&fin.call_id) {
            if let Some(mut entry) = tool.entry {
                entry["duration_ms"] = json!(tool.started.elapsed().as_millis() as i64);
                if fin.is_error {
                    entry["status"] = json!("error");
                }
                self.finished_tools.push(entry);
            }
        }
        self.quota
            .on_tool_finish(&fin.call_id, fin.tool_label, fin.is_error, &fin.detail)
    }
}

pub(super) enum StreamLineResult {
    Continue,
    HaltedByGuard(vault_guard::VaultRisk),
    QuotaBreached(QuotaBreach),
}

pub(super) fn run_tool_paths(val: &Value, keys: &[&str]) -> Vec<String> {
    let mut paths = Vec::new();
    for key in keys {
        if let Some(p) = val.get(*key).and_then(Value::as_str) {
            paths.push(p.to_string());
        }
    }
    paths
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run_stream_turn<F>(
    spec: StreamRunSpec,
    task: Task,
    mut spawn: AcpSpawnConfig,
    store: Arc<EventStore>,
    hub: Arc<EventHub>,
    vault_approvals: Arc<vault_guard::VaultApprovals>,
    sampling: Sampling,
    mut cancel_rx: mpsc::Receiver<()>,
    verify_rework_remaining: u8,
    verify_rework_round: u8,
    mut on_message: F,
) -> Result<TurnOutcome, String>
where
    F: FnMut(&Value, &mut StreamActions<'_>) -> StreamLineResult,
{
    let mut control = if task.squad_role.is_some() {
        if !matches!(spec.batch, ToolBatch::Claude) {
            return Err("此适配器无法强制执行小队权限".into());
        }
        Some(super::claude_code::SquadControl::prepare(
            &mut spawn, &task,
        )?)
    } else {
        None
    };
    capture_checkpoint(
        &store,
        &hub,
        &task,
        &spawn.cwd,
        "开始修改前",
        SessionAnchor::Current,
    );

    let mut quota = quota_tracker(&task, &spawn.cwd);
    let stdin = if control.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    };
    if cancel_rx.try_recv().is_ok() {
        return Ok(TurnOutcome::default());
    }
    let mut child = spawn_cli(&store, &hub, &task, &spawn, stdin, spec.spawn_error)?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| format!("failed to capture {} stdout", spec.name))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| format!("failed to capture {} stderr", spec.name))?;
    let stderr_tail = process::capture_stderr(stderr);

    let mut lines = BufReader::new(stdout).lines();
    let custom_vault = vault_guard::GuardRules::load(&store, &task.project_id)?;
    let policy = store.get_global_settings().permission_policy;
    let bypass_guard = policy.eq_ignore_ascii_case("bypass");
    if let Some(control) = &control {
        control
            .initialize(child.stdin.as_mut().ok_or("Claude 缺少 stdin")?)
            .await?;
    }
    let mut finished_tools: Vec<Value> = Vec::new();
    let mut in_flight: HashMap<String, InFlightTool> = HashMap::new();
    let mut state = StreamState::default();
    let mut halted_by_guard = false;
    let mut error_breach: Option<QuotaBreach> = None;

    let fast_disk_poll = task.quota_disk_limit_bytes < 10 * 1024 * 1024;
    let soft_slow_secs = if spec.slow_query_warnings {
        quota::soft_slow_limit_secs(task.task_template.as_deref(), task.quota_timeout_secs)
    } else {
        0
    };
    let mut monitor_tick = tokio::time::interval(Duration::from_millis(500));
    monitor_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    monitor_tick.tick().await;
    let mut tick_count: u64 = 0;

    loop {
        let next = tokio::select! {
            biased;
            _ = cancel_rx.recv() => {
                if spec.sigint_on_cancel {
                    #[cfg(unix)]
                    child.terminate(libc::SIGINT).await;
                    #[cfg(not(unix))]
                    let _ = child.kill().await;
                } else {
                    let _ = child.kill().await;
                }
                abort_in_flight(&mut in_flight, &mut finished_tools);
                spec.batch.flush(&store, &hub, &task, &mut finished_tools);
                return Ok(TurnOutcome::default());
            }
            _ = monitor_tick.tick() => {
                tick_count += 1;
                if tick_count >= 30 && control.as_ref().is_some_and(|c| c.initializing()) {
                    let _ = child.kill().await;
                    return Err("Claude 未在 15 秒内确认小队权限通道".into());
                }
                if let Some(b) = quota.check_timeout() {
                    error_breach = Some(b);
                    let _ = child.kill().await;
                    break;
                }
                if soft_slow_secs > 0 {
                    if let Some((call_id, tool_label, elapsed_secs)) =
                        quota.check_slow_command(soft_slow_secs)
                    {
                        emit_event(
                            &store,
                            &hub,
                            NewEvent {
                                task_id: Some(task.id.clone()),
                                project_id: task.project_id.clone(),
                                source: EventSource::Harness,
                                kind: EventKind::QuotaWarning,
                                payload: json!({
                                    "kind": "slow_query",
                                    "sampling_token": sampling.arm(&call_id),
                                    "call_id": call_id,
                                    "tool": tool_label,
                                    "elapsed_secs": elapsed_secs,
                                    "soft_limit_secs": soft_slow_secs,
                                    "summary": format!(
                                        "当前查询已耗时 {elapsed_secs}s 尚未返回（{tool_label}），可能正在扫全表。可继续等待，或一键改抽样重跑。"
                                    )
                                }),
                            },
                        );
                        emit_event(
                            &store,
                            &hub,
                            NewEvent {
                                task_id: Some(task.id.clone()),
                                project_id: task.project_id.clone(),
                                source: EventSource::Harness,
                                kind: EventKind::StateChanged,
                                payload: json!({
                                    "to": "running",
                                    "stage": format!("慢查询预警 ({elapsed_secs}s) · 可改抽样")
                                }),
                            },
                        );
                    }
                }
                if fast_disk_poll || tick_count % 4 == 0 {
                    if let Some(b) = quota.check_disk_delta(&spawn.cwd) {
                        error_breach = Some(b);
                        let _ = child.kill().await;
                        break;
                    }
                }
                continue;
            }
            line = lines.next_line() => line,
        };

        let Some(raw) = next.map_err(|e| format!("读取 {} 输出失败: {e}", spec.name))? else {
            break;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if let Some(control) = control.as_mut() {
            control
                .handle(
                    &msg,
                    &mut child.stdin,
                    &task,
                    &custom_vault,
                    &spawn.cwd,
                    &policy,
                )
                .await?;
        }

        let mut actions = StreamActions {
            store: &store,
            hub: &hub,
            task: &task,
            cwd: &spawn.cwd,
            custom_vault: &custom_vault,
            vault_approvals: &vault_approvals,
            sampling: &sampling,
            quota: &mut quota,
            finished_tools: &mut finished_tools,
            in_flight: &mut in_flight,
            state: &mut state,
            bypass_guard,
            batch: &spec.batch,
            source: spec.source,
        };
        match on_message(&msg, &mut actions) {
            StreamLineResult::Continue => {
                spec.batch
                    .flush_if_full(&store, &hub, &task, &mut finished_tools)
            }
            StreamLineResult::HaltedByGuard(risk) => {
                abort_in_flight(&mut in_flight, &mut finished_tools);
                spec.batch.flush(&store, &hub, &task, &mut finished_tools);
                let _ = child.kill().await;
                emit_guard_card(&store, &hub, &task, &risk);
                halted_by_guard = true;
                break;
            }
            StreamLineResult::QuotaBreached(breach) => {
                error_breach = Some(breach);
                let _ = child.kill().await;
                break;
            }
        }
    }

    abort_in_flight(&mut in_flight, &mut finished_tools);
    spec.batch.flush(&store, &hub, &task, &mut finished_tools);

    if halted_by_guard {
        return Ok(TurnOutcome::default());
    }
    if let Some(breach) = error_breach {
        emit_quota_breach_card(&store, &hub, &task, breach);
        return Ok(TurnOutcome::default());
    }

    let Some(status) = child.finish_after_eof(&mut cancel_rx).await? else {
        return Ok(TurnOutcome::default());
    };
    let ok = status.success() && !state.result_is_error;
    if ok && spec.require_result_event && !state.saw_result {
        let msg = format!("{} 输出提前结束，未收到明确完成结果", spec.name);
        return Err(msg);
    }
    if ok
        && !spec.require_result_event
        && state.assistant_text.trim().is_empty()
        && !state.executed_any_tool
    {
        let summary = report_failure(
            &store,
            &hub,
            &task,
            &format!("{} 提前结束，未产生任何输出或工具调用。", spec.name),
            &stderr_tail,
            &state.assistant_text,
        );
        return if spec.return_err_on_failure {
            Err(summary)
        } else {
            Ok(TurnOutcome::default())
        };
    }
    if ok {
        capture_checkpoint(
            &store,
            &hub,
            &task,
            &spawn.cwd,
            "本轮修改完成",
            SessionAnchor::Current,
        );
        crate::harness::verify_gate::complete_turn_or_rework(
            &store,
            &hub,
            &task,
            &spawn.cwd,
            &state.assistant_text,
            verify_rework_remaining,
            verify_rework_round,
            Some(&mut cancel_rx),
        )
        .await
    } else {
        let headline = if state.result_is_error {
            spec.result_error
        } else {
            spec.exit_error
        };
        let summary = report_failure(
            &store,
            &hub,
            &task,
            headline,
            &stderr_tail,
            &state.assistant_text,
        );
        if spec.return_err_on_failure {
            Err(summary)
        } else {
            Ok(TurnOutcome::default())
        }
    }
}

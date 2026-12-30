//! Pi coding assistant CLI headless adapter (`pi -p --mode json`).
//! Maps Pi JSON stream events onto Kerb's unified HarnessEvent bus with
//! Shadow Checkpoints, QuotaTracker, and Vault Guard interception.

use crate::adapters::opencode_acp::AcpSpawnConfig;
use crate::adapters::{
    emit_quota_breach_card, resolve_named_binary, AdapterCapabilities, AdapterRunContext,
    AgentAdapter, TurnOutcome,
};
use crate::attention::evaluate_toast;
use crate::coordinator;
use crate::event_hub::EventHub;
use crate::protocol::{new_id, EventKind, EventSource, GlobalSettings, HubEnvelope, NewEvent, Task};
use crate::quota::{QuotaBreach, QuotaLimits, QuotaTracker};
use crate::security::{sandbox, vault_guard};
use crate::store::EventStore;
use crate::worktree;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

pub struct PiAdapter;

#[async_trait::async_trait]
impl AgentAdapter for PiAdapter {
    fn kind(&self) -> &'static str {
        "pi"
    }

    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities {
            adapter_kind: "pi".to_string(),
            supports_acp: false,
            supports_session_resume: true,
            supports_permission_prompts: false,
        }
    }

    fn probe_binary(&self, override_path: Option<&str>) -> Option<PathBuf> {
        resolve_pi_binary(override_path)
    }

    fn build_spawn(
        &self,
        binary: PathBuf,
        worktree_path: PathBuf,
        prompt: &str,
        session_id: Option<&str>,
        project_id: &str,
        settings: &GlobalSettings,
    ) -> AcpSpawnConfig {
        let mut cfg = build_pi_spawn(
            binary.clone(),
            worktree_path.clone(),
            prompt,
            session_id,
            &settings.permission_policy,
            false,
            settings.macos_sandbox_enabled,
        );
        cfg.env = sandbox::build_spawn_env(
            &binary,
            &worktree_path,
            project_id,
            settings.share_package_caches,
            &settings.cargo_target_strategy,
        );
        cfg
    }

    async fn run_turn(&self, ctx: AdapterRunContext) -> Result<TurnOutcome, String> {
        run_pi_turn(
            ctx.task,
            ctx.spawn,
            ctx.store,
            ctx.hub,
            ctx.vault_approvals,
            ctx.cancel_rx,
        )
        .await?;
        Ok(TurnOutcome::default())
    }
}

pub fn resolve_pi_binary(override_bin: Option<&str>) -> Option<PathBuf> {
    resolve_named_binary(override_bin, "KERB_PI_BIN", &["pi"])
}

pub fn build_pi_spawn(
    program: PathBuf,
    worktree_path: PathBuf,
    prompt: &str,
    session_id: Option<&str>,
    permission_policy: &str,
    share_caches: bool,
    macos_sandbox: bool,
) -> AcpSpawnConfig {
    let mut args = vec![
        "-p".to_string(),
        "--mode".to_string(),
        "json".to_string(),
        if permission_policy.trim().eq_ignore_ascii_case("strict") {
            "--no-approve".to_string()
        } else {
            "--approve".to_string()
        },
    ];
    if let Some(sid) = session_id {
        if !sid.trim().is_empty() {
            args.push("--session-id".to_string());
            args.push(sid.to_string());
        }
    }
    args.push("--".to_string());
    args.push(prompt.to_string());

    let env = sandbox::build_cache_env(&worktree_path, share_caches);
    let (wrapped_prog, wrapped_args) =
        sandbox::wrap_with_macos_sandbox(program, args, &worktree_path, macos_sandbox);

    AcpSpawnConfig {
        program: wrapped_prog,
        args: wrapped_args,
        cwd: worktree_path,
        env,
    }
}

fn emit_event(store: &EventStore, hub: &EventHub, new_ev: NewEvent) {
    if let Ok((event, task)) = store.append_event(new_ev) {
        let toast = evaluate_toast(&event, task.as_ref());
        hub.publish(HubEnvelope {
            event: event.clone(),
            task: task.clone(),
            toast,
        });
        coordinator::report_task_transition(store, hub, &event, task.as_ref());
    }
}

fn emit_guard_card(store: &EventStore, hub: &EventHub, task: &Task, risk: &vault_guard::VaultRisk) {
    let summary = format!(
        "已尝试中止，操作可能已经执行，请先核对结果。{}",
        risk.reason
    );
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
                "actions": [
                    { "id": "reject", "label": "拒绝并换方案", "key": "Y", "style": "primary" },
                    { "id": "abort", "label": "停止", "key": "N", "style": "ghost" }
                ]
            }),
        },
    );
}

async fn run_pi_turn(
    task: Task,
    spawn: AcpSpawnConfig,
    store: Arc<EventStore>,
    hub: Arc<EventHub>,
    vault_approvals: Arc<vault_guard::VaultApprovals>,
    mut cancel_rx: mpsc::Receiver<()>,
) -> Result<(), String> {
    if worktree::is_real_worktree(&spawn.cwd.to_string_lossy()) {
        let existing = store.list_checkpoints(&task.id).unwrap_or_default();
        let prev_oid = existing.last().map(|c| c.git_tree_oid.clone());
        let cp_id = new_id();
        if let Ok(snap) = worktree::checkpoint::capture_shadow_checkpoint(
            &spawn.cwd,
            &task.id,
            &cp_id,
            prev_oid.as_deref(),
        ) {
            if prev_oid.as_deref() != Some(snap.git_tree_oid.as_str()) {
                emit_event(
                    &store,
                    &hub,
                    NewEvent {
                        task_id: Some(task.id.clone()),
                        project_id: task.project_id.clone(),
                        source: EventSource::Harness,
                        kind: EventKind::CheckpointCreated,
                        payload: json!({
                            "checkpoint_id": cp_id,
                            "sequence_num": (existing.len() + 1) as i64,
                            "label": "开始修改前",
                            "git_tree_oid": snap.git_tree_oid,
                            "session_anchor": task.session_id.clone(),
                            "changed_files_count": snap.changed_files_count,
                            "disk_delta_bytes": snap.disk_delta_bytes
                        }),
                    },
                );
            }
        }
    }

    let baseline = worktree::estimate_dir_bytes(&spawn.cwd, 6);
    let mut quota = QuotaTracker::new(
        QuotaLimits {
            disk_limit_bytes: task.quota_disk_limit_bytes,
            command_timeout_secs: task.quota_timeout_secs,
            max_consecutive_errors: task.quota_max_errors,
        },
        baseline,
    );

    let mut cmd = Command::new(&spawn.program);
    cmd.args(&spawn.args)
        .current_dir(&spawn.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (k, v) in &spawn.env {
        cmd.env(k, v);
    }

    let mut child = super::process::ManagedChild::spawn(&mut cmd).map_err(|e| {
        let msg = format!("启动 Pi CLI 失败 ({}): {e}", spawn.program.display());
        emit_event(
            &store,
            &hub,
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
        msg
    })?;

    let stdout = child.stdout.take().ok_or("failed to capture pi stdout")?;
    let stderr = child.stderr.take().ok_or("failed to capture pi stderr")?;
    let stderr_tail: Arc<Mutex<VecDeque<String>>> = Arc::new(Mutex::new(VecDeque::new()));
    let stderr_bg = stderr_tail.clone();
    tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Ok(mut q) = stderr_bg.lock() {
                if q.len() >= 20 {
                    q.pop_front();
                }
                q.push_back(line);
            }
        }
    });

    let mut lines = BufReader::new(stdout).lines();
    let custom_vault = vault_guard::GuardRules::load(&store, &task.project_id)?;
    let mut tool_items: Vec<Value> = Vec::new();
    let mut assistant_text = String::new();
    let mut halted_by_guard = false;
    let mut error_breach: Option<QuotaBreach> = None;
    let mut last_disk_check = Instant::now();
    let mut ticker = tokio::time::interval(std::time::Duration::from_millis(500));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let flush_batch = |items: &mut Vec<Value>| {
        if items.is_empty() {
            return;
        }
        let count = items.len();
        let taken = std::mem::take(items);
        emit_event(
            &store,
            &hub,
            NewEvent {
                task_id: Some(task.id.clone()),
                project_id: task.project_id.clone(),
                source: EventSource::Other("adapter:pi".to_string()),
                kind: EventKind::ToolCallBatch,
                payload: json!({
                    "count": count,
                    "label": format!("{count:02} TOOLS · pi"),
                    "duration_ms": 0,
                    "summary": format!("pi×{count}"),
                    "items": taken
                }),
            },
        );
    };

    loop {
        let line_opt = tokio::select! {
            biased;
            _ = cancel_rx.recv() => {
                let _ = child.kill().await;
                return Ok(());
            }
            _ = ticker.tick() => {
                if let Some(b) = quota.check_timeout() {
                    let _ = child.kill().await;
                    flush_batch(&mut tool_items);
                    emit_quota_breach_card(&store, &hub, &task, b);
                    return Ok(());
                }
                if last_disk_check.elapsed() >= std::time::Duration::from_secs(2) {
                    last_disk_check = Instant::now();
                    if let Some(b) = quota.check_disk_delta(&spawn.cwd) {
                        let _ = child.kill().await;
                        flush_batch(&mut tool_items);
                        emit_quota_breach_card(&store, &hub, &task, b);
                        return Ok(());
                    }
                }
                continue;
            }
            next = lines.next_line() => next.map_err(|e| format!("Pi stdout read error: {e}"))?,
        };

        let Some(raw) = line_opt else { break };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };

        if let Some(sid) = msg
            .get("sessionId")
            .or_else(|| msg.get("session_id"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            let _ = store.set_task_session_id(&task.id, sid);
        }

        let ev_type = msg.get("type").and_then(Value::as_str).unwrap_or("");
        match ev_type {
            "tool_execution_start" => {
                let name = msg
                    .get("toolName")
                    .or_else(|| msg.get("tool"))
                    .and_then(Value::as_str)
                    .unwrap_or("tool");
                let call_id = msg
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or(name);
                let args = msg.get("args").unwrap_or(&Value::Null);
                let cmd_text = args.get("command").and_then(Value::as_str);
                let mut paths = Vec::new();
                for key in ["path", "file_path", "filePath"] {
                    if let Some(p) = args.get(key).and_then(Value::as_str) {
                        paths.push(p.to_string());
                    }
                }
                let bypass_guard = store
                    .get_global_settings()
                    .permission_policy
                    .eq_ignore_ascii_case("bypass");
                if !bypass_guard {
                    if let Some(risk) = custom_vault.inspect(name, cmd_text, &paths, &spawn.cwd) {
                        let approved = vault_approvals.is_allowed(&task.id, &risk.rule_key)
                            || store.has_task_permission_grant(&task.id, &risk.rule_key);
                        if !approved {
                            flush_batch(&mut tool_items);
                            let _ = child.kill().await;
                            emit_guard_card(&store, &hub, &task, &risk);
                            halted_by_guard = true;
                            break;
                        }
                    }
                }
                quota.on_command_start(call_id, cmd_text.unwrap_or(name));
                tool_items.push(json!({
                    "tool": name,
                    "summary": cmd_text.or_else(|| paths.first().map(|s| s.as_str())).unwrap_or(name),
                    "status": "ok"
                }));
                if tool_items.len() >= 3 {
                    flush_batch(&mut tool_items);
                }
            }
            "tool_execution_end" => {
                let call_id = msg
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or("tool");
                let is_err = msg.get("isError").and_then(Value::as_bool).unwrap_or(false);
                if let Some(b) = quota.on_tool_finish(call_id, "pi_tool", is_err, "") {
                    error_breach = Some(b);
                    let _ = child.kill().await;
                    break;
                }
            }
            "message_end" | "assistant" => {
                let content = msg
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(Value::as_array);
                if let Some(blocks) = content {
                    for b in blocks {
                        if b.get("type").and_then(Value::as_str) == Some("text") {
                            if let Some(t) = b.get("text").and_then(Value::as_str) {
                                if !t.trim().is_empty() {
                                    assistant_text = t.to_string();
                                }
                            }
                        }
                    }
                } else if let Some(t) = msg.get("text").and_then(Value::as_str) {
                    if !t.trim().is_empty() {
                        assistant_text = t.to_string();
                    }
                }
            }
            _ => {}
        }
    }

    flush_batch(&mut tool_items);

    if halted_by_guard {
        return Ok(());
    }
    if let Some(breach) = error_breach {
        emit_quota_breach_card(&store, &hub, &task, breach);
        return Ok(());
    }

    let Some(status) = child.finish_after_eof(&mut cancel_rx).await? else {
        return Ok(());
    };
    if status.success() {
        if worktree::is_real_worktree(&spawn.cwd.to_string_lossy()) {
            let existing = store.list_checkpoints(&task.id).unwrap_or_default();
            let prev_oid = existing.last().map(|c| c.git_tree_oid.clone());
            let cp_id = new_id();
            if let Ok(snap) = worktree::checkpoint::capture_shadow_checkpoint(
                &spawn.cwd,
                &task.id,
                &cp_id,
                prev_oid.as_deref(),
            ) {
                if prev_oid.as_deref() != Some(snap.git_tree_oid.as_str()) {
                    emit_event(
                        &store,
                        &hub,
                        NewEvent {
                            task_id: Some(task.id.clone()),
                            project_id: task.project_id.clone(),
                            source: EventSource::Harness,
                            kind: EventKind::CheckpointCreated,
                            payload: json!({
                                "checkpoint_id": cp_id,
                                "sequence_num": (existing.len() + 1) as i64,
                                "label": "本轮修改完成",
                                "git_tree_oid": snap.git_tree_oid,
                                "session_anchor": task.session_id.clone(),
                                "changed_files_count": snap.changed_files_count,
                                "disk_delta_bytes": snap.disk_delta_bytes
                            }),
                        },
                    );
                }
            }
        }
        let diff =
            worktree::collect_worktree_diff(&spawn.cwd).unwrap_or(worktree::WorktreeDiffSummary {
                changed_files: Vec::new(),
                diff_files: Vec::new(),
                disk_usage_bytes: task.disk_usage_bytes,
            });
        let payload = coordinator::finalize_acceptance_payload(
            &store,
            &task,
            &diff,
            &assistant_text,
            "unknown",
        )
        .await;
        emit_event(
            &store,
            &hub,
            NewEvent {
                task_id: Some(task.id.clone()),
                project_id: task.project_id.clone(),
                source: EventSource::Coordinator,
                kind: EventKind::AcceptanceReady,
                payload,
            },
        );
        Ok(())
    } else {
        let stderr_str = stderr_tail
            .lock()
            .map(|q| q.iter().cloned().collect::<Vec<_>>().join("\n"))
            .unwrap_or_default();
        let (summary, excerpt) =
            coordinator::summarizer::summarize_failure("Pi CLI 异常退出。", &stderr_str, &[]);
        emit_event(
            &store,
            &hub,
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
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pi_spawn_respects_strict_and_guardrail_policies() {
        let cfg_guard = build_pi_spawn(
            PathBuf::from("/opt/homebrew/bin/pi"),
            PathBuf::from("/tmp/wt"),
            "add tests",
            Some("pi-sess-1"),
            "guardrail",
            false,
            false,
        );
        assert!(cfg_guard.args.contains(&"--approve".to_string()));
        assert!(cfg_guard.args.contains(&"--session-id".to_string()));
        assert!(cfg_guard.args.contains(&"pi-sess-1".to_string()));

        let cfg_strict = build_pi_spawn(
            PathBuf::from("/opt/homebrew/bin/pi"),
            PathBuf::from("/tmp/wt"),
            "add tests",
            None,
            "strict",
            false,
            false,
        );
        assert!(cfg_strict.args.contains(&"--no-approve".to_string()));
        assert!(!cfg_strict.args.contains(&"--approve".to_string()));
    }
}

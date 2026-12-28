//! Codex CLI headless adapter (`codex exec --json`).
//! Maps Codex JSONL events onto Kerb's unified HarnessEvent bus with
//! Shadow Checkpoints, QuotaTracker, Vault Guard, and 3-sentence summaries.

use crate::adapters::opencode_acp::AcpSpawnConfig;
use crate::adapters::{
    emit_quota_breach_card, resolve_named_binary, AdapterCapabilities, AdapterRunContext,
    AgentAdapter, TurnOutcome,
};
use crate::attention::evaluate_toast;
use crate::coordinator;
use crate::event_hub::EventHub;
use crate::protocol::{
    new_id, EventKind, EventSource, GlobalSettings, HubEnvelope, NewEvent, Task,
};
use crate::quota::{QuotaBreach, QuotaLimits, QuotaTracker};
use crate::security::{sandbox, vault_guard};
use crate::store::EventStore;
use crate::worktree;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

pub struct CodexAdapter;

#[async_trait::async_trait]
impl AgentAdapter for CodexAdapter {
    fn kind(&self) -> &'static str {
        "codex"
    }

    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities {
            adapter_kind: "codex".to_string(),
            supports_acp: false,
            supports_session_resume: true,
            supports_permission_prompts: true,
        }
    }

    fn probe_binary(&self, override_path: Option<&str>) -> Option<PathBuf> {
        resolve_codex_binary(override_path)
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
        let mut cfg = build_codex_spawn(
            binary,
            worktree_path.clone(),
            prompt,
            session_id,
            false,
            settings.macos_sandbox_enabled,
        );
        cfg.env = sandbox::build_cache_env_for_project(
            &worktree_path,
            project_id,
            settings.share_package_caches,
            &settings.cargo_target_strategy,
        );
        cfg
    }

    async fn run_turn(&self, ctx: AdapterRunContext) -> Result<TurnOutcome, String> {
        run_codex_turn(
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

pub fn resolve_codex_binary(override_bin: Option<&str>) -> Option<PathBuf> {
    resolve_named_binary(override_bin, "KERB_CODEX_BIN", &["codex"])
}

pub fn build_codex_spawn(
    program: PathBuf,
    worktree_path: PathBuf,
    prompt: &str,
    session_id: Option<&str>,
    share_caches: bool,
    macos_sandbox: bool,
) -> AcpSpawnConfig {
    let args = match session_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(sid) => vec![
            "exec".to_string(),
            "resume".to_string(),
            "--json".to_string(),
            "--".into(),
            sid.to_string(),
            prompt.to_string(),
        ],
        None => vec![
            "exec".to_string(),
            "--json".to_string(),
            "-s".to_string(),
            "workspace-write".to_string(),
            "--".into(),
            prompt.to_string(),
        ],
    };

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

pub async fn run_codex_turn(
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
        let msg = format!("启动 Codex 子进程失败 ({}): {e}", spawn.program.display());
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

    let stdout = child
        .stdout
        .take()
        .ok_or("failed to capture codex stdout")?;
    let stderr = child
        .stderr
        .take()
        .ok_or("failed to capture codex stderr")?;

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
    let mut saw_output = false;
    let custom_vault = store.get_global_settings().custom_vault_patterns;
    let baseline = worktree::estimate_dir_bytes(&spawn.cwd, 6);
    let mut quota = QuotaTracker::new(
        QuotaLimits {
            disk_limit_bytes: task.quota_disk_limit_bytes,
            command_timeout_secs: task.quota_timeout_secs,
            max_consecutive_errors: task.quota_max_errors,
        },
        baseline,
    );
    quota.on_tool_start("__codex_turn__", "codex_exec");
    let fast_disk_poll = task.quota_disk_limit_bytes < 10 * 1024 * 1024;
    let mut monitor_tick = tokio::time::interval(std::time::Duration::from_millis(500));
    monitor_tick.tick().await;
    let mut tick_count: u64 = 0;
    let mut error_breach: Option<QuotaBreach> = None;
    let mut tool_items: Vec<Value> = Vec::new();
    let mut assistant_text = String::new();
    let mut halted_by_guard = false;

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
                source: EventSource::Other("adapter:codex".to_string()),
                kind: EventKind::ToolCallBatch,
                payload: json!({
                    "count": count,
                    "label": format!("{count:02} TOOLS · codex"),
                    "duration_ms": 0,
                    "summary": format!("codex exec×{count}"),
                    "items": taken
                }),
            },
        );
    };

    loop {
        let next = tokio::select! {
            line = lines.next_line() => line,
            _ = monitor_tick.tick() => {
                tick_count += 1;
                if let Some(b) = quota.check_timeout() {
                    error_breach = Some(b);
                    let _ = child.kill().await;
                    break;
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
            _ = cancel_rx.recv() => {
                #[cfg(unix)]
                child.terminate(libc::SIGTERM).await;
                #[cfg(not(unix))]
                let _ = child.kill().await;
                flush_batch(&mut tool_items);
                return Ok(());
            }
        };
        let Some(raw) = next.map_err(|e| format!("读取 CLI 输出失败: {e}"))? else {
            break;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };

        if matches!(msg["type"].as_str(), Some("turn.failed" | "error")) {
            let _ = child.kill().await;
            return Err(format!(
                "Codex 执行失败: {}",
                msg["error"]["message"]
                    .as_str()
                    .or_else(|| msg["message"].as_str())
                    .unwrap_or("unknown")
            ));
        }
        saw_output |= msg["item"]["type"] == "agent_message"
            || matches!(
                msg["type"].as_str(),
                Some("item.completed" | "turn.completed")
            );
        if let Some(tid) = msg
            .get("thread_id")
            .or_else(|| msg.get("session_id"))
            .and_then(Value::as_str)
        {
            let _ = store.set_task_session_id(&task.id, tid);
        }

        if let Some(item) = msg.get("item") {
            let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
            match item_type {
                "agent_message" => {
                    if let Some(t) = item.get("text").and_then(Value::as_str) {
                        assistant_text = t.to_string();
                    }
                }
                "command_execution" => {
                    let cmd_text = item.get("command").and_then(Value::as_str).unwrap_or("");
                    if let Some(risk) = vault_guard::inspect_tool_call_ext(
                        "bash",
                        Some(cmd_text),
                        &[],
                        &spawn.cwd,
                        &custom_vault,
                    ) {
                        let approved = vault_approvals.is_allowed(&task.id, &risk.rule_key)
                            || store.consume_or_check_permission_grant(&task.id, &risk.rule_key);
                        if !approved {
                            flush_batch(&mut tool_items);
                            let _ = child.kill().await;
                            emit_event(
                                &store,
                                &hub,
                                NewEvent {
                                    task_id: Some(task.id.clone()),
                                    project_id: task.project_id.clone(),
                                    source: EventSource::Harness,
                                    kind: EventKind::DecisionRequired,
                                    payload: json!({
                                        "card_id": new_id(),
                                        "kind": "permission",
                                        "vault_rule": risk.rule_key,
                                        "summary": format!("Vault Guard 拦截：{}", risk.reason),
                                        "context_preview": risk.detail,
                                        "actions": [
                                            { "id": "allow_once", "label": "仅本次允许", "key": "Y", "style": "primary" },
                                            { "id": "allow_task", "label": "本任务允许同类", "key": "E", "style": "" },
                                            { "id": "reject", "label": "拒绝并换方案", "key": "N", "style": "ghost" }
                                        ]
                                    }),
                                },
                            );
                            halted_by_guard = true;
                            break;
                        }
                    }
                    let exit = item.get("exit_code").and_then(Value::as_i64).unwrap_or(0);
                    let call_id = item.get("id").and_then(Value::as_str).unwrap_or(cmd_text);
                    quota.on_tool_start(call_id, "codex_exec");
                    if let Some(b) =
                        quota.on_tool_finish(call_id, "codex_exec", exit != 0, cmd_text)
                    {
                        error_breach = Some(b);
                        tool_items.push(json!({
                            "tool": "exec",
                            "summary": cmd_text,
                            "status": "err"
                        }));
                        flush_batch(&mut tool_items);
                        let _ = child.kill().await;
                        break;
                    }
                    tool_items.push(json!({
                        "tool": "exec",
                        "summary": cmd_text,
                        "status": if exit == 0 { "ok" } else { "err" }
                    }));
                    if tool_items.len() >= 6 {
                        flush_batch(&mut tool_items);
                    }
                    // Reset turn timer for the next command in this turn
                    quota.on_tool_start("__codex_turn__", "codex_exec");
                }
                "file_change" => {
                    let mut paths: Vec<String> = Vec::new();
                    if let Some(p) = item.get("path").and_then(Value::as_str) {
                        paths.push(p.to_string());
                    }
                    if let Some(arr) = item.get("changes").and_then(Value::as_array) {
                        for c in arr {
                            if let Some(p) = c.get("path").and_then(Value::as_str) {
                                paths.push(p.to_string());
                            }
                        }
                    }
                    if let Some(risk) = vault_guard::inspect_tool_call_ext(
                        "write_file",
                        None,
                        &paths,
                        &spawn.cwd,
                        &custom_vault,
                    ) {
                        let approved = vault_approvals.is_allowed(&task.id, &risk.rule_key)
                            || store.consume_or_check_permission_grant(&task.id, &risk.rule_key);
                        if !approved {
                            flush_batch(&mut tool_items);
                            let _ = child.kill().await;
                            emit_event(
                                &store,
                                &hub,
                                NewEvent {
                                    task_id: Some(task.id.clone()),
                                    project_id: task.project_id.clone(),
                                    source: EventSource::Harness,
                                    kind: EventKind::DecisionRequired,
                                    payload: json!({
                                        "card_id": new_id(),
                                        "kind": "permission",
                                        "vault_rule": risk.rule_key,
                                        "summary": format!("Vault Guard 拦截：{}", risk.reason),
                                        "context_preview": risk.detail,
                                        "actions": [
                                            { "id": "allow_once", "label": "仅本次允许", "key": "Y", "style": "primary" },
                                            { "id": "allow_task", "label": "本任务允许同类", "key": "E", "style": "" },
                                            { "id": "reject", "label": "拒绝并换方案", "key": "N", "style": "ghost" }
                                        ]
                                    }),
                                },
                            );
                            halted_by_guard = true;
                            break;
                        }
                    }
                    tool_items.push(json!({
                        "tool": "file_change",
                        "summary": if paths.is_empty() { "modified files".to_string() } else { paths.join(", ") },
                        "status": "ok"
                    }));
                    if tool_items.len() >= 6 {
                        flush_batch(&mut tool_items);
                    }
                }
                _ => {}
            }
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
    let ok = status.success();
    if ok && !saw_output {
        return Err("CLI 未返回可识别的执行结果".into());
    }
    if ok {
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
                    let latest_sid = store
                        .get_task(&task.id)
                        .ok()
                        .and_then(|t| t.session_id)
                        .or_else(|| task.session_id.clone());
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
                                "session_anchor": latest_sid,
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
        let summary =
            coordinator::summarizer::summarize_acceptance(&diff, &assistant_text, "unknown");
        emit_event(
            &store,
            &hub,
            NewEvent {
                task_id: Some(task.id.clone()),
                project_id: task.project_id.clone(),
                source: EventSource::Coordinator,
                kind: EventKind::AcceptanceReady,
                payload: json!({
                    "summary": summary,
                    "changed_files": diff.changed_files,
                    "disk_usage_bytes": diff.disk_usage_bytes,
                    "test_status": "unknown",
                    "test_label": "PENDING",
                    "diff_files": diff.diff_files
                }),
            },
        );
        Ok(())
    } else {
        let stderr_str = stderr_tail
            .lock()
            .map(|q| q.iter().cloned().collect::<Vec<_>>().join("\n"))
            .unwrap_or_default();
        let (summary, excerpt) =
            coordinator::summarizer::summarize_failure("Codex 异常退出。", &stderr_str, &[]);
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
        Err(summary)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::runtime::RuntimeManager;
    use crate::protocol::TaskState;
    use crate::quota::DEFAULT_DISK_LIMIT_BYTES;
    use std::process::Command as StdCommand;
    use std::time::Duration;

    #[tokio::test]
    async fn e2e_codex_jsonl_turn_and_acceptance() {
        let tmp = std::env::temp_dir().join(format!("kerb-codex-{}", new_id()));
        let repo = tmp.join("repo");
        let wt_root = tmp.join("wt");
        let db_path = tmp.join("kerb.db");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let out = StdCommand::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
        };
        git(&["init", "-b", "main"]);
        git(&["config", "user.email", "k@l"]);
        git(&["config", "user.name", "K"]);
        std::fs::write(repo.join("b.txt"), "old\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-m", "init"]);
        let wt =
            worktree::create_worktree(&repo, "repo", "main", "kerb/codex-e2e", &wt_root).unwrap();

        let mock = tmp.join("mock-codex.mjs");
        std::fs::write(
            &mock,
            r#"
import fs from "node:fs";
import path from "node:path";
const send = (o) => process.stdout.write(JSON.stringify(o) + "\n");
send({ type: "thread.started", thread_id: "codex-t1" });
send({ type: "item.completed", item: { type: "command_execution", command: "echo hi", exit_code: 0 } });
fs.writeFileSync(path.join(process.cwd(), "b.txt"), "new-codex\n");
send({ type: "item.completed", item: { type: "agent_message", text: "已通过 Codex 更新 b.txt。" } });
"#,
        )
        .unwrap();

        let store = Arc::new(EventStore::open(&db_path).unwrap());
        let hub = Arc::new(EventHub::new(32));
        let mut rx = hub.subscribe();
        let runtime = RuntimeManager::new(store.clone(), hub.clone());
        let proj = store
            .create_project("repo", repo.to_str().unwrap(), "main", "")
            .unwrap();
        let task = store
            .insert_task_row_full(
                &proj.id,
                "Codex Task",
                TaskState::Running,
                "run",
                wt.path.to_str().unwrap(),
                "kerb/codex-e2e",
                "codex",
                None,
                DEFAULT_DISK_LIMIT_BYTES,
                600,
                3,
                0,
            )
            .unwrap();

        runtime
            .spawn_task_turn(
                task.clone(),
                "update b.txt".to_string(),
                Some(AcpSpawnConfig {
                    program: PathBuf::from("node"),
                    args: vec![mock.to_string_lossy().to_string()],
                    cwd: wt.path.clone(),
                    env: Vec::new(),
                }),
            )
            .unwrap();

        let mut done = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(400), rx.recv()).await {
                if env.event.kind == EventKind::AcceptanceReady {
                    assert!(env.toast.is_none());
                    done = true;
                    break;
                }
            }
        }
        assert!(done, "expected acceptance_ready from Codex adapter");
        assert_eq!(
            store.get_task(&task.id).unwrap().session_id.as_deref(),
            Some("codex-t1")
        );
        assert_eq!(
            std::fs::read_to_string(wt.path.join("b.txt")).unwrap(),
            "new-codex\n"
        );

        let _ = worktree::remove_worktree(&repo, &wt.path, true);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

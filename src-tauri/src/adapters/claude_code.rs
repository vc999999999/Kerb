//! Claude Code headless CLI adapter (`claude -p --output-format stream-json --verbose`).
//! Maps tool_use/tool_result/result stream events onto Kerb's unified HarnessEvent bus
//! with Shadow Checkpoints, QuotaTracker circuit breakers, and Vault Guard risk interception.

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

pub struct ClaudeCodeAdapter;

#[async_trait::async_trait]
impl AgentAdapter for ClaudeCodeAdapter {
    fn kind(&self) -> &'static str {
        "claude_code"
    }

    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities {
            adapter_kind: "claude_code".to_string(),
            supports_acp: false,
            supports_session_resume: true,
            supports_permission_prompts: true,
        }
    }

    fn probe_binary(&self, override_path: Option<&str>) -> Option<PathBuf> {
        resolve_claude_binary(override_path)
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
        let mut cfg = build_claude_spawn(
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
        run_claude_turn(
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

pub fn resolve_claude_binary(override_bin: Option<&str>) -> Option<PathBuf> {
    resolve_named_binary(override_bin, "KERB_CLAUDE_BIN", &["claude"])
}

pub fn build_claude_spawn(
    program: PathBuf,
    worktree_path: PathBuf,
    prompt: &str,
    session_id: Option<&str>,
    share_caches: bool,
    macos_sandbox: bool,
) -> AcpSpawnConfig {
    let mut args = vec![
        "-p".to_string(),
        "--output-format".to_string(),
        "stream-json".to_string(),
        "--verbose".to_string(),
    ];
    if let Some(sid) = session_id {
        if !sid.trim().is_empty() {
            args.push("--resume".to_string());
            args.push(sid.to_string());
        }
    }
    args.push("--".into());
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

pub async fn run_claude_turn(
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
        let msg = format!("启动 Claude Code 子进程失败 ({}): {e}", spawn.program.display());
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
        .ok_or("failed to capture claude stdout")?;
    let stderr = child
        .stderr
        .take()
        .ok_or("failed to capture claude stderr")?;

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
    let mut tool_items: Vec<Value> = Vec::new();
    let mut assistant_text = String::new();
    let mut halted_by_guard = false;
    let mut result_is_error = false;
    let mut error_breach: Option<QuotaBreach> = None;
    let fast_disk_poll = task.quota_disk_limit_bytes < 10 * 1024 * 1024;
    let mut monitor_tick = tokio::time::interval(std::time::Duration::from_millis(500));
    monitor_tick.tick().await;
    let mut tick_count: u64 = 0;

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
                source: EventSource::Other("adapter:claude_code".to_string()),
                kind: EventKind::ToolCallBatch,
                payload: json!({
                    "count": count,
                    "label": format!("{count:02} TOOLS · claude"),
                    "duration_ms": 0,
                    "summary": format!("claude tool_use×{count}"),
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
                child.terminate(libc::SIGINT).await;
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

        saw_output |= matches!(msg["type"].as_str(), Some("assistant" | "result"));
        if let Some(sid) = msg.get("session_id").and_then(Value::as_str) {
            let _ = store.set_task_session_id(&task.id, sid);
        }

        match msg.get("type").and_then(Value::as_str).unwrap_or("") {
            "assistant" => {
                if let Some(contents) = msg
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(Value::as_array)
                {
                    for block in contents {
                        match block.get("type").and_then(Value::as_str).unwrap_or("") {
                            "text" => {
                                if let Some(t) = block.get("text").and_then(Value::as_str) {
                                    assistant_text.push_str(t);
                                }
                            }
                            "tool_use" => {
                                let name =
                                    block.get("name").and_then(Value::as_str).unwrap_or("tool");
                                let input = block.get("input").cloned().unwrap_or(Value::Null);
                                let call_id =
                                    block.get("id").and_then(Value::as_str).unwrap_or(name);
                                let cmd_text = input.get("command").and_then(Value::as_str);
                                let mut paths = Vec::new();
                                for key in ["file_path", "path", "filePath"] {
                                    if let Some(p) = input.get(key).and_then(Value::as_str) {
                                        paths.push(p.to_string());
                                    }
                                }

                                // Vault Guard check before allowing risky tool calls
                                if let Some(risk) = vault_guard::inspect_tool_call_ext(
                                    name,
                                    cmd_text,
                                    &paths,
                                    &spawn.cwd,
                                    &custom_vault,
                                ) {
                                    let approved = vault_approvals
                                        .is_allowed(&task.id, &risk.rule_key)
                                        || store.consume_or_check_permission_grant(
                                            &task.id,
                                            &risk.rule_key,
                                        );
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

                                quota.on_tool_start(call_id, name);
                                tool_items.push(json!({
                                    "tool": name,
                                    "summary": cmd_text.or_else(|| paths.first().map(|s| s.as_str())).unwrap_or(name),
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
                if halted_by_guard {
                    break;
                }
            }
            "user" => {
                if let Some(contents) = msg
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(Value::as_array)
                {
                    for block in contents {
                        if block.get("type").and_then(Value::as_str) == Some("tool_result") {
                            let is_err = block
                                .get("is_error")
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            let call_id = block
                                .get("tool_use_id")
                                .and_then(Value::as_str)
                                .unwrap_or("tool");
                            let detail = block.get("content").and_then(Value::as_str).unwrap_or("");
                            if let Some(b) =
                                quota.on_tool_finish(call_id, "claude_tool", is_err, detail)
                            {
                                error_breach = Some(b);
                                break;
                            }
                        }
                    }
                }
                if error_breach.is_some() {
                    let _ = child.kill().await;
                    break;
                }
            }
            "result" => {
                let is_err_flag = msg
                    .get("is_error")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let err_subtype = msg
                    .get("subtype")
                    .and_then(Value::as_str)
                    .map(|s| s.starts_with("error"))
                    .unwrap_or(false);
                if is_err_flag || err_subtype {
                    result_is_error = true;
                }
                if let Some(res_text) = msg.get("result").and_then(Value::as_str) {
                    if !res_text.trim().is_empty() {
                        assistant_text = res_text.to_string();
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
    let ok = status.success() && !result_is_error;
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
        let mut stderr_str = stderr_tail
            .lock()
            .map(|q| q.iter().cloned().collect::<Vec<_>>().join("\n"))
            .unwrap_or_default();
        if !assistant_text.trim().is_empty() {
            if !stderr_str.is_empty() {
                stderr_str.push('\n');
            }
            stderr_str.push_str(assistant_text.trim());
        }
        let headline = if result_is_error {
            "Claude Code 执行返回错误。"
        } else {
            "Claude Code 异常退出。"
        };
        let (summary, excerpt) =
            coordinator::summarizer::summarize_failure(headline, &stderr_str, &[]);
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
    async fn e2e_claude_stream_json_turn_and_vault_block() {
        let tmp = std::env::temp_dir().join(format!("kerb-claude-{}", new_id()));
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
        std::fs::write(repo.join("a.txt"), "1\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-m", "init"]);
        let wt =
            worktree::create_worktree(&repo, "repo", "main", "kerb/claude-e2e", &wt_root).unwrap();

        let mock = tmp.join("mock-claude.mjs");
        std::fs::write(
            &mock,
            r#"
const send = (o) => process.stdout.write(JSON.stringify(o) + "\n");
send({ type: "system", subtype: "init", session_id: "claude-s1" });
send({
  type: "assistant",
  session_id: "claude-s1",
  message: {
    content: [
      { type: "tool_use", id: "u1", name: "Bash", input: { command: "rm -rf /tmp/danger" } }
    ]
  }
});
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
                "Claude Guard Task",
                TaskState::Running,
                "run",
                wt.path.to_str().unwrap(),
                "kerb/claude-e2e",
                "claude_code",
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
                "clean up".to_string(),
                Some(AcpSpawnConfig {
                    program: PathBuf::from("node"),
                    args: vec![mock.to_string_lossy().to_string()],
                    cwd: wt.path.clone(),
                    env: Vec::new(),
                }),
            )
            .unwrap();

        let mut blocked = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(400), rx.recv()).await {
                if env.event.kind == EventKind::DecisionRequired {
                    assert_eq!(
                        env.event.payload.get("vault_rule").and_then(Value::as_str),
                        Some("cmd:rm_rf")
                    );
                    blocked = true;
                    break;
                }
            }
        }
        assert!(
            blocked,
            "Vault Guard must block rm -rf from Claude stream-json"
        );

        let _ = worktree::remove_worktree(&repo, &wt.path, true);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

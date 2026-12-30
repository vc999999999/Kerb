//! Pi coding assistant CLI headless adapter (`pi -p --mode json`).
//! Maps Pi JSON stream events onto Kerb's unified HarnessEvent bus with
//! Shadow Checkpoints, QuotaTracker, and Vault Guard interception.

use super::{
    process,
    turn::{self, SessionAnchor},
};
use crate::adapters::opencode_acp::AcpSpawnConfig;
use crate::adapters::{
    emit_quota_breach_card, resolve_named_binary, AdapterCapabilities, AdapterRunContext,
    AgentAdapter, TurnOutcome,
};
use crate::event_hub::EventHub;
use crate::protocol::{GlobalSettings, Task};
use crate::quota::QuotaBreach;
use crate::security::{sandbox, vault_guard};
use crate::store::EventStore;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Instant;
use tokio::io::{AsyncBufReadExt, BufReader};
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
            ctx.verify_rework_remaining,
            ctx.verify_rework_round,
        )
        .await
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

#[allow(clippy::too_many_arguments)]
async fn run_pi_turn(
    task: Task,
    spawn: AcpSpawnConfig,
    store: Arc<EventStore>,
    hub: Arc<EventHub>,
    vault_approvals: Arc<vault_guard::VaultApprovals>,
    mut cancel_rx: mpsc::Receiver<()>,
    verify_rework_remaining: u8,
    verify_rework_round: u8,
) -> Result<TurnOutcome, String> {
    turn::capture_checkpoint(
        &store,
        &hub,
        &task,
        &spawn.cwd,
        "开始修改前",
        SessionAnchor::Current,
    );

    let mut quota = turn::quota_tracker(&task, &spawn.cwd);

    let mut child = turn::spawn_cli(
        &store,
        &hub,
        &task,
        &spawn,
        Stdio::null(),
        "启动 Pi CLI 失败",
    )?;
    let stdout = child.stdout.take().ok_or("failed to capture pi stdout")?;
    let stderr = child.stderr.take().ok_or("failed to capture pi stderr")?;
    let stderr_tail = process::capture_stderr(stderr);

    let mut lines = BufReader::new(stdout).lines();
    let custom_vault = vault_guard::GuardRules::load(&store, &task.project_id)?;
    let mut tool_items: Vec<Value> = Vec::new();
    let mut assistant_text = String::new();
    let mut halted_by_guard = false;
    let mut error_breach: Option<QuotaBreach> = None;
    let mut last_disk_check = Instant::now();
    let mut ticker = tokio::time::interval(std::time::Duration::from_millis(500));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let flush_batch =
        |items: &mut Vec<Value>| turn::ToolBatch::Pi.flush(&store, &hub, &task, items);

    loop {
        let line_opt = tokio::select! {
            biased;
            _ = cancel_rx.recv() => {
                let _ = child.kill().await;
                return Ok(TurnOutcome::default());
            }
            _ = ticker.tick() => {
                if let Some(b) = quota.check_timeout() {
                    let _ = child.kill().await;
                    flush_batch(&mut tool_items);
                    emit_quota_breach_card(&store, &hub, &task, b);
                    return Ok(TurnOutcome::default());
                }
                if last_disk_check.elapsed() >= std::time::Duration::from_secs(2) {
                    last_disk_check = Instant::now();
                    if let Some(b) = quota.check_disk_delta(&spawn.cwd) {
                        let _ = child.kill().await;
                        flush_batch(&mut tool_items);
                        emit_quota_breach_card(&store, &hub, &task, b);
                        return Ok(TurnOutcome::default());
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
                            turn::emit_guard_card(&store, &hub, &task, &risk);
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
        return Ok(TurnOutcome::default());
    }
    if let Some(breach) = error_breach {
        emit_quota_breach_card(&store, &hub, &task, breach);
        return Ok(TurnOutcome::default());
    }

    let Some(status) = child.finish_after_eof(&mut cancel_rx).await? else {
        return Ok(TurnOutcome::default());
    };
    if status.success() {
        turn::capture_checkpoint(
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
            &assistant_text,
            verify_rework_remaining,
            verify_rework_round,
        )
        .await
    } else {
        let headline = "Pi CLI 异常退出。";
        turn::report_failure(&store, &hub, &task, headline, &stderr_tail, "");
        Ok(TurnOutcome::default())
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

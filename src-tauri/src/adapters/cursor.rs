//! Cursor Agent CLI headless adapter (`cursor-agent -p --output-format stream-json`).
//! Maps Cursor NDJSON stream events onto Kerb's unified HarnessEvent bus with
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
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Instant;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::mpsc;

pub struct CursorAdapter;

#[async_trait::async_trait]
impl AgentAdapter for CursorAdapter {
    fn kind(&self) -> &'static str {
        "cursor"
    }

    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities {
            adapter_kind: "cursor".to_string(),
            supports_acp: false,
            supports_session_resume: true,
            supports_permission_prompts: false,
        }
    }

    fn probe_binary(&self, override_path: Option<&str>) -> Option<PathBuf> {
        resolve_cursor_binary(override_path)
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
        let mut cfg = build_cursor_spawn(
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
        run_cursor_turn(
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

pub fn resolve_cursor_binary(override_bin: Option<&str>) -> Option<PathBuf> {
    resolve_named_binary(override_bin, "KERB_CURSOR_BIN", &["cursor-agent", "agent"])
}

pub fn build_cursor_spawn(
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
        "--output-format".to_string(),
        "stream-json".to_string(),
        "--trust".to_string(),
        "--workspace".to_string(),
        worktree_path.to_string_lossy().to_string(),
    ];
    if !permission_policy.trim().eq_ignore_ascii_case("strict") {
        args.push("--force".to_string());
    }
    if let Some(sid) = session_id {
        if !sid.trim().is_empty() {
            args.push("--resume".to_string());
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
async fn run_cursor_turn(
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
        "启动 Cursor Agent 失败",
    )?;
    let stdout = child
        .stdout
        .take()
        .ok_or("failed to capture cursor stdout")?;
    let stderr = child
        .stderr
        .take()
        .ok_or("failed to capture cursor stderr")?;
    let stderr_tail = process::capture_stderr(stderr);

    let mut lines = BufReader::new(stdout).lines();
    let custom_vault = vault_guard::GuardRules::load(&store, &task.project_id)?;
    let mut tool_items: Vec<Value> = Vec::new();
    let mut assistant_text = String::new();
    let mut started_cmds: HashMap<String, Instant> = HashMap::new();
    let mut halted_by_guard = false;
    let mut result_is_error = false;
    let mut error_breach: Option<QuotaBreach> = None;
    let mut last_disk_check = Instant::now();
    let mut ticker = tokio::time::interval(std::time::Duration::from_millis(500));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let flush_batch =
        |items: &mut Vec<Value>| turn::ToolBatch::Cursor.flush(&store, &hub, &task, items);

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
            next = lines.next_line() => next.map_err(|e| format!("Cursor stdout read error: {e}"))?,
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
            .get("session_id")
            .or_else(|| msg.get("chat_id"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            let _ = store.set_task_session_id(&task.id, sid);
        }

        let ev_type = msg.get("type").and_then(Value::as_str).unwrap_or("");
        match ev_type {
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
                                    if !t.trim().is_empty() {
                                        assistant_text = t.to_string();
                                    }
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
                                let bypass_guard = store
                                    .get_global_settings()
                                    .permission_policy
                                    .eq_ignore_ascii_case("bypass");
                                if !bypass_guard {
                                    if let Some(risk) =
                                        custom_vault.inspect(name, cmd_text, &paths, &spawn.cwd)
                                    {
                                        let approved = vault_approvals
                                            .is_allowed(&task.id, &risk.rule_key)
                                            || store.has_task_permission_grant(
                                                &task.id,
                                                &risk.rule_key,
                                            );
                                        if !approved {
                                            flush_batch(&mut tool_items);
                                            let _ = child.kill().await;
                                            turn::emit_guard_card(&store, &hub, &task, &risk);
                                            halted_by_guard = true;
                                            break;
                                        }
                                    }
                                }
                                started_cmds.insert(call_id.to_string(), Instant::now());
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
                            _ => {}
                        }
                    }
                }
                if halted_by_guard {
                    break;
                }
            }
            "tool_call" => {
                let call_id = msg.get("call_id").and_then(Value::as_str).unwrap_or("tool");
                let subtype = msg.get("subtype").and_then(Value::as_str).unwrap_or("");
                if subtype == "started" {
                    let tool_obj = msg.get("tool_call").unwrap_or(&Value::Null);
                    let cmd_text = tool_obj
                        .get("shellToolCall")
                        .and_then(|s| s.get("args"))
                        .and_then(|a| a.get("command"))
                        .and_then(Value::as_str);
                    let file_path = tool_obj
                        .get("writeToolCall")
                        .or_else(|| tool_obj.get("editToolCall"))
                        .and_then(|s| s.get("args"))
                        .and_then(|a| a.get("path"))
                        .and_then(Value::as_str);
                    let paths: Vec<String> =
                        file_path.map(|p| vec![p.to_string()]).unwrap_or_default();
                    let bypass_guard = store
                        .get_global_settings()
                        .permission_policy
                        .eq_ignore_ascii_case("bypass");
                    if !bypass_guard {
                        if let Some(risk) =
                            custom_vault.inspect("cursor_tool", cmd_text, &paths, &spawn.cwd)
                        {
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
                    started_cmds.insert(call_id.to_string(), Instant::now());
                    quota.on_command_start(call_id, cmd_text.or(file_path).unwrap_or("tool"));
                } else if subtype == "completed" {
                    started_cmds.remove(call_id);
                    let is_err = msg
                        .get("tool_call")
                        .and_then(|t| t.get("error"))
                        .is_some_and(|e| !e.is_null());
                    if let Some(b) = quota.on_tool_finish(call_id, "cursor_tool", is_err, "") {
                        error_breach = Some(b);
                        let _ = child.kill().await;
                        break;
                    }
                }
            }
            "result" => {
                if msg
                    .get("is_error")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                    || msg
                        .get("subtype")
                        .and_then(Value::as_str)
                        .is_some_and(|s| s.starts_with("error"))
                {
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
        return Ok(TurnOutcome::default());
    }
    if let Some(breach) = error_breach {
        emit_quota_breach_card(&store, &hub, &task, breach);
        return Ok(TurnOutcome::default());
    }

    let Some(status) = child.finish_after_eof(&mut cancel_rx).await? else {
        return Ok(TurnOutcome::default());
    };
    if status.success() && !result_is_error {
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
        let headline = if result_is_error {
            "Cursor Agent 执行返回错误。"
        } else {
            "Cursor Agent 异常退出。"
        };
        turn::report_failure(&store, &hub, &task, headline, &stderr_tail, &assistant_text);
        Ok(TurnOutcome::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_spawn_respects_strict_and_guardrail_policies() {
        let cfg_guardrail = build_cursor_spawn(
            PathBuf::from("/usr/local/bin/cursor-agent"),
            PathBuf::from("/tmp/wt"),
            "fix bug",
            Some("sess-1"),
            "guardrail",
            false,
            false,
        );
        assert!(cfg_guardrail.args.contains(&"--force".to_string()));
        assert!(cfg_guardrail.args.contains(&"--resume".to_string()));
        assert!(cfg_guardrail.args.contains(&"sess-1".to_string()));

        let cfg_strict = build_cursor_spawn(
            PathBuf::from("/usr/local/bin/cursor-agent"),
            PathBuf::from("/tmp/wt"),
            "fix bug",
            None,
            "strict",
            false,
            false,
        );
        assert!(!cfg_strict.args.contains(&"--force".to_string()));
        assert!(!cfg_strict.args.contains(&"--resume".to_string()));
    }
}

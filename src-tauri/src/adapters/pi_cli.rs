//! Pi coding assistant CLI headless adapter (`pi -p --mode json`).
//! Maps Pi JSON stream events onto Kerb's unified HarnessEvent bus with
//! Shadow Checkpoints, QuotaTracker, and Vault Guard interception.

use super::turn::{
    self, run_tool_paths, StreamLineResult, StreamRunSpec, StreamToolFinish, StreamToolStart,
    ToolBatch,
};
use crate::adapters::opencode_acp::AcpSpawnConfig;
use crate::adapters::{resolve_named_binary, AdapterRunContext, AgentAdapter, TurnOutcome};
use crate::event_hub::EventHub;
use crate::protocol::{GlobalSettings, Task};
use crate::security::{sandbox, vault_guard};
use crate::store::EventStore;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc;

pub struct PiAdapter;

#[async_trait::async_trait]
impl AgentAdapter for PiAdapter {
    fn kind(&self) -> &'static str {
        "pi"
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
    cancel_rx: mpsc::Receiver<()>,
    verify_rework_remaining: u8,
    verify_rework_round: u8,
) -> Result<TurnOutcome, String> {
    // `--no-approve` only decides whether Pi trusts the project folder: Pi never asks
    // before each tool call, so Kerb's strict policy cannot be honoured here. Refuse the
    // combination instead of pretending the capability exists.
    if spawn.args.iter().any(|arg| arg == "--no-approve") {
        return Err(
            "Pi CLI 不支持逐操作人工审批，strict 策略无法兑现；请改用其他适配器或非 strict 策略"
                .to_string(),
        );
    }

    let spec = StreamRunSpec {
        name: "Pi CLI",
        batch: ToolBatch::Pi,
        spawn_error: "启动 Pi CLI 失败",
        exit_error: "Pi CLI 异常退出。",
        result_error: "Pi CLI 执行返回错误。",
        source: "adapter:pi",
        sigint_on_cancel: false,
        slow_query_warnings: false,
        require_result_event: false,
        return_err_on_failure: false,
    };

    turn::run_stream_turn(
        spec,
        task,
        spawn,
        store,
        hub,
        vault_approvals,
        super::runtime::Sampling::default(),
        cancel_rx,
        verify_rework_remaining,
        verify_rework_round,
        |msg, actions| {
            if let Some(sid) = msg
                .get("sessionId")
                .or_else(|| msg.get("session_id"))
                .and_then(Value::as_str)
            {
                actions.persist_session_id(sid);
            }
            // Pi reports the turn outcome in `stopReason`; a zero exit code alone does not
            // mean the turn succeeded, so a non-success terminal reason must block acceptance.
            if let Some(reason) = msg
                .get("stopReason")
                .or_else(|| msg.get("stop_reason"))
                .and_then(Value::as_str)
            {
                if matches!(reason, "error" | "aborted" | "length") {
                    actions.state.result_is_error = true;
                }
            }
            match msg.get("type").and_then(Value::as_str).unwrap_or("") {
                "session" => {
                    if let Some(id) = msg.get("id").and_then(Value::as_str) {
                        actions.persist_session_id(id);
                    }
                }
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
                    let command = args
                        .get("command")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let paths = run_tool_paths(args, &["path", "file_path", "filePath"]);
                    if let Some(risk) = actions.handle_tool_start(StreamToolStart {
                        name: name.to_string(),
                        call_id: call_id.to_string(),
                        command,
                        paths,
                        record_batch: true,
                    }) {
                        return StreamLineResult::HaltedByGuard(risk);
                    }
                }
                "tool_execution_end" => {
                    let call_id = msg
                        .get("toolCallId")
                        .and_then(Value::as_str)
                        .unwrap_or("tool");
                    let is_error = msg.get("isError").and_then(Value::as_bool).unwrap_or(false);
                    if let Some(breach) = actions.handle_tool_finish(StreamToolFinish {
                        call_id: call_id.to_string(),
                        tool_label: "pi_tool",
                        is_error,
                        detail: String::new(),
                    }) {
                        return StreamLineResult::QuotaBreached(breach);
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
                                        actions.state.assistant_text = t.to_string();
                                    }
                                }
                            }
                        }
                    } else if let Some(t) = msg.get("text").and_then(Value::as_str) {
                        if !t.trim().is_empty() {
                            actions.state.assistant_text = t.to_string();
                        }
                    }
                }
                _ => {}
            }
            StreamLineResult::Continue
        },
    )
    .await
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

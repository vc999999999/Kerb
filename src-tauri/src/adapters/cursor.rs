//! Cursor Agent CLI headless adapter (`cursor-agent -p --output-format stream-json`).
//! Maps Cursor NDJSON stream events onto Kerb's unified HarnessEvent bus with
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

pub struct CursorAdapter;

#[async_trait::async_trait]
impl AgentAdapter for CursorAdapter {
    fn kind(&self) -> &'static str {
        "cursor"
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
    cancel_rx: mpsc::Receiver<()>,
    verify_rework_remaining: u8,
    verify_rework_round: u8,
) -> Result<TurnOutcome, String> {
    let spec = StreamRunSpec {
        name: "Cursor Agent",
        batch: ToolBatch::Cursor,
        spawn_error: "启动 Cursor Agent 失败",
        exit_error: "Cursor Agent 异常退出。",
        result_error: "Cursor Agent 执行返回错误。",
        source: "adapter:cursor",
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
                .get("session_id")
                .or_else(|| msg.get("chat_id"))
                .and_then(Value::as_str)
            {
                actions.persist_session_id(sid);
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
                                        if !t.trim().is_empty() {
                                            actions.state.assistant_text = t.to_string();
                                        }
                                    }
                                }
                                "tool_use" => {
                                    let name = block
                                        .get("name")
                                        .and_then(Value::as_str)
                                        .unwrap_or("tool");
                                    let input =
                                        block.get("input").cloned().unwrap_or(Value::Null);
                                    let call_id = block
                                        .get("id")
                                        .and_then(Value::as_str)
                                        .unwrap_or(name);
                                    let command = input
                                        .get("command")
                                        .and_then(Value::as_str)
                                        .map(str::to_string);
                                    let paths =
                                        run_tool_paths(&input, &["file_path", "path", "filePath"]);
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
                                _ => {}
                            }
                        }
                    }
                }
                "tool_call" => {
                    let call_id = msg.get("call_id").and_then(Value::as_str).unwrap_or("tool");
                    let subtype = msg.get("subtype").and_then(Value::as_str).unwrap_or("");
                    if subtype == "started" {
                        let tool_obj = msg.get("tool_call").unwrap_or(&Value::Null);
                        let command = tool_obj
                            .get("shellToolCall")
                            .and_then(|s| s.get("args"))
                            .and_then(|a| a.get("command"))
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        let file_path = tool_obj
                            .get("writeToolCall")
                            .or_else(|| tool_obj.get("editToolCall"))
                            .and_then(|s| s.get("args"))
                            .and_then(|a| a.get("path"))
                            .and_then(Value::as_str);
                        let paths = file_path.map(|p| vec![p.to_string()]).unwrap_or_default();
                        if let Some(risk) = actions.handle_tool_start(StreamToolStart {
                            name: "cursor_tool".to_string(),
                            call_id: call_id.to_string(),
                            command,
                            paths,
                            record_batch: false,
                        }) {
                            return StreamLineResult::HaltedByGuard(risk);
                        }
                    } else if subtype == "completed" {
                        let is_error = msg
                            .get("tool_call")
                            .and_then(|t| t.get("error"))
                            .is_some_and(|e| !e.is_null());
                        if let Some(breach) = actions.handle_tool_finish(StreamToolFinish {
                            call_id: call_id.to_string(),
                            tool_label: "cursor_tool",
                            is_error,
                            detail: String::new(),
                        }) {
                            return StreamLineResult::QuotaBreached(breach);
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
                        actions.state.result_is_error = true;
                    }
                    if let Some(res_text) = msg.get("result").and_then(Value::as_str) {
                        if !res_text.trim().is_empty() {
                            actions.state.assistant_text = res_text.to_string();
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

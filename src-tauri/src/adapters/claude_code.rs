//! Claude Code headless CLI adapter (`claude -p --output-format stream-json --verbose`).
//! Maps tool_use/tool_result/result stream events onto Kerb's unified HarnessEvent bus
//! with Shadow Checkpoints, QuotaTracker circuit breakers, and Vault Guard risk interception.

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

pub struct ClaudeCodeAdapter;

#[async_trait::async_trait]
impl AgentAdapter for ClaudeCodeAdapter {
    fn kind(&self) -> &'static str {
        "claude_code"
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
            binary.clone(),
            worktree_path.clone(),
            prompt,
            session_id,
            false,
            settings.macos_sandbox_enabled,
        );
        match settings
            .permission_policy
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "strict" => {}
            "bypass" => {
                if let Some(pos) = cfg.args.iter().position(|a| a == "--") {
                    cfg.args.insert(pos, "bypassPermissions".to_string());
                    cfg.args.insert(pos, "--permission-mode".to_string());
                }
            }
            _ => {
                if let Some(pos) = cfg.args.iter().position(|a| a == "--") {
                    cfg.args.insert(pos, "acceptEdits".to_string());
                    cfg.args.insert(pos, "--permission-mode".to_string());
                }
            }
        }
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
        run_claude_turn_with_gate(
            ctx.task,
            ctx.spawn,
            ctx.store,
            ctx.hub,
            ctx.vault_approvals,
            ctx.sampling,
            ctx.cancel_rx,
            ctx.verify_rework_remaining,
            ctx.verify_rework_round,
        )
        .await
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

#[allow(clippy::too_many_arguments)]
pub async fn run_claude_turn_with_gate(
    task: Task,
    spawn: AcpSpawnConfig,
    store: Arc<EventStore>,
    hub: Arc<EventHub>,
    vault_approvals: Arc<vault_guard::VaultApprovals>,
    sampling: super::runtime::Sampling,
    cancel_rx: mpsc::Receiver<()>,
    verify_rework_remaining: u8,
    verify_rework_round: u8,
) -> Result<TurnOutcome, String> {
    let spec = StreamRunSpec {
        name: "Claude Code",
        batch: ToolBatch::Claude,
        spawn_error: "启动 Claude Code 子进程失败",
        exit_error: "Claude Code 异常退出。",
        result_error: "Claude Code 执行返回错误。",
        source: "adapter:claude_code",
        sigint_on_cancel: true,
        slow_query_warnings: true,
        require_result_event: true,
        return_err_on_failure: true,
    };

    turn::run_stream_turn(
        spec,
        task,
        spawn,
        store,
        hub,
        vault_approvals,
        sampling,
        cancel_rx,
        verify_rework_remaining,
        verify_rework_round,
        |msg, actions| {
            if let Some(sid) = msg.get("session_id").and_then(Value::as_str) {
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
                                    if let Some(text) = block.get("text").and_then(Value::as_str) {
                                        actions.emit_assistant_message(text);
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
                "user" => {
                    if let Some(contents) = msg
                        .get("message")
                        .and_then(|m| m.get("content"))
                        .and_then(Value::as_array)
                    {
                        for block in contents {
                            if block.get("type").and_then(Value::as_str) == Some("tool_result") {
                                let is_error = block
                                    .get("is_error")
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false);
                                let call_id = block
                                    .get("tool_use_id")
                                    .and_then(Value::as_str)
                                    .unwrap_or("tool");
                                let detail =
                                    block.get("content").and_then(Value::as_str).unwrap_or("");
                                if let Some(breach) = actions.handle_tool_finish(StreamToolFinish {
                                    call_id: call_id.to_string(),
                                    tool_label: "claude_tool",
                                    is_error,
                                    detail: detail.to_string(),
                                }) {
                                    return StreamLineResult::QuotaBreached(breach);
                                }
                            }
                        }
                    }
                }
                "result" => {
                    actions.state.saw_result = true;
                    let is_err_flag = msg
                        .get("is_error")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let err_subtype = msg
                        .get("subtype")
                        .and_then(Value::as_str)
                        .is_some_and(|s| s.starts_with("error"));
                    if is_err_flag || err_subtype {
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
    use crate::adapters::runtime::RuntimeManager;
    use crate::protocol::{new_id, EventKind, TaskState};
    use crate::quota::DEFAULT_DISK_LIMIT_BYTES;
    use crate::worktree;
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

    #[tokio::test]
    async fn e2e_claude_assistant_only_eof_without_result_fails() {
        let tmp = std::env::temp_dir().join(format!("kerb-claude-eof-{}", new_id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let mock = tmp.join("mock-claude-eof.mjs");
        std::fs::write(
            &mock,
            r#"
const send = (o) => process.stdout.write(JSON.stringify(o) + "\n");
send({ type: "system", subtype: "init", session_id: "claude-eof" });
send({
  type: "assistant",
  session_id: "claude-eof",
  message: { content: [{ type: "text", text: "中间进展消息，尚未结束" }] }
});
process.exit(0);
"#,
        )
        .unwrap();

        let store = Arc::new(EventStore::open(&tmp.join("kerb.db")).unwrap());
        let hub = Arc::new(EventHub::new(32));
        let runtime = RuntimeManager::new(store.clone(), hub.clone());
        let proj = store
            .create_project("repo", tmp.to_str().unwrap(), "main", "")
            .unwrap();
        let task = store
            .insert_task_row_full(
                &proj.id,
                "Claude Truncated",
                TaskState::Running,
                "run",
                tmp.to_str().unwrap(),
                "main",
                "claude_code",
                None,
                DEFAULT_DISK_LIMIT_BYTES,
                10,
                3,
                0,
            )
            .unwrap();
        runtime
            .spawn_task_turn(
                task.clone(),
                "check".to_string(),
                Some(AcpSpawnConfig {
                    program: PathBuf::from("node"),
                    args: vec![mock.to_string_lossy().to_string()],
                    cwd: tmp.clone(),
                    env: Vec::new(),
                }),
            )
            .unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while runtime.is_task_running(&task.id) && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert!(!runtime.is_task_running(&task.id));
        let detail = store.get_task_detail(&task.id).unwrap();
        assert_eq!(detail.task.state, TaskState::Failed);
        assert!(!detail
            .events
            .iter()
            .any(|e| e.kind == EventKind::AcceptanceReady));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}

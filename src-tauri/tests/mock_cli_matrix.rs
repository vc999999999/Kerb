//! Section 10.2 Mock-CLI integration test matrix for Kerb (`cargo test --test '*'`).
//! Covers all 3 AgentAdapters (`opencode`, `claude_code`, `codex`), VaultGuard + SQLite
//! `permission_grants`, graceful `SIGINT` cancellation, 3-error circuit breaker, and
//! Git merge conflict -> `conflict_detected` -> `keep_manual` preserving `done` state.

use kerb_lib::adapters::opencode_acp::AcpSpawnConfig;
use kerb_lib::adapters::runtime::RuntimeManager;
use kerb_lib::event_hub::EventHub;
use kerb_lib::protocol::{new_id, EventKind, EventSource, NewEvent, TaskState};
use kerb_lib::quota::DEFAULT_DISK_LIMIT_BYTES;
use kerb_lib::store::EventStore;
use kerb_lib::worktree::{self, WorktreeError};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

fn init_repo(root: &Path) {
    std::fs::create_dir_all(root).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.email", "kerb@test.local"]);
    git(&["config", "user.name", "Kerb Test"]);
    std::fs::write(root.join("app.txt"), "base\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "init"]);
}

fn write_mock(dir: &Path, name: &str, body: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    p
}

#[tokio::test]
async fn mock_opencode_acp_e2e_permission_checkpoint_and_merge_recycle() {
    let tmp = std::env::temp_dir().join(format!("kerb-matrix-oc-{}", new_id()));
    let repo = tmp.join("repo");
    let wt_root = tmp.join("kerb").join("wt");
    init_repo(&repo);

    let mock = write_mock(
        &tmp,
        "mock_acp.mjs",
        r#"
import readline from "node:readline";
import fs from "node:fs";
import path from "node:path";

const rl = readline.createInterface({ input: process.stdin });
let permSent = false;
const send = (obj) => process.stdout.write(JSON.stringify(obj) + "\n");

rl.on("line", (line) => {
  if (!line.trim()) return;
  const msg = JSON.parse(line);
  if (msg.method === "initialize") {
    send({ jsonrpc: "2.0", id: msg.id, result: { protocolVersion: 1, agentCapabilities: {} } });
  } else if (msg.method === "session/new") {
    send({ jsonrpc: "2.0", id: msg.id, result: { sessionId: "oc-matrix-1" } });
  } else if (msg.method === "session/prompt") {
    if (!permSent) {
      permSent = true;
      send({
        jsonrpc: "2.0",
        id: 77,
        method: "session/request_permission",
        params: {
          sessionId: "oc-matrix-1",
          toolCall: { toolCallId: "tc1", title: "git push --force origin feature", kind: "execute" },
          options: [
            { optionId: "allow_once", name: "Allow once", kind: "allow_once" },
            { optionId: "reject", name: "Reject", kind: "reject_once" }
          ]
        }
      });
    }
    rl.once("line", (replyLine) => {
      const reply = JSON.parse(replyLine);
      if (reply?.result?.outcome?.optionId === "allow_once") {
        fs.writeFileSync(path.join(process.cwd(), "feature.txt"), "ok\n");
      }
      send({ jsonrpc: "2.0", id: msg.id, result: { stopReason: "end_turn" } });
    });
  }
});
"#,
    );

    let store = Arc::new(EventStore::open(&tmp.join("kerb.db")).unwrap());
    let hub = Arc::new(EventHub::new(64));
    let mut rx = hub.subscribe();
    let runtime = RuntimeManager::new(store.clone(), hub.clone());

    let proj = store
        .create_project("repo", repo.to_str().unwrap(), "main", "")
        .unwrap();
    let wt = worktree::create_worktree(&repo, "repo", "main", "kerb/matrix-oc", &wt_root).unwrap();
    let task = store
        .insert_task_row_full(
            &proj.id,
            "ACP Matrix Task",
            TaskState::Running,
            "init",
            wt.path.to_str().unwrap(),
            "kerb/matrix-oc",
            "opencode",
            Some("feat"),
            DEFAULT_DISK_LIMIT_BYTES,
            600,
            3,
            0,
        )
        .unwrap();

    runtime
        .spawn_task_turn(
            task.clone(),
            "create feature.txt".to_string(),
            Some(AcpSpawnConfig {
                program: PathBuf::from("node"),
                args: vec![mock.to_string_lossy().to_string()],
                cwd: wt.path.clone(),
                env: Vec::new(),
            }),
        )
        .unwrap();

    let mut approved = false;
    let mut got_vault_rule = false;
    let mut accepted = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
            if env.event.kind == EventKind::DecisionRequired && !approved {
                if env.event.payload.get("vault_rule").and_then(Value::as_str)
                    == Some("cmd:git_push_force")
                {
                    got_vault_rule = true;
                }
                let card_id = env
                    .event
                    .payload
                    .get("card_id")
                    .and_then(Value::as_str)
                    .unwrap();
                runtime.resolve_decision(card_id, "allow_once");
                approved = true;
            } else if env.event.kind == EventKind::AcceptanceReady {
                assert!(env.toast.is_none());
                accepted = true;
                break;
            }
        }
    }

    assert!(
        approved && got_vault_rule,
        "expected VaultGuard rule on ACP permission request"
    );
    assert!(
        accepted,
        "expected acceptance_ready after approving ACP permission"
    );
    assert!(!store.list_checkpoints(&task.id).unwrap().is_empty());

    let outcome = worktree::merge_and_recycle(
        &repo,
        &wt.path,
        "kerb/matrix-oc",
        "main",
        "merge matrix-oc",
        false,
    )
    .unwrap();
    assert!(outcome.recycled, "expected 5-condition auto recycle");
    assert_eq!(
        std::fs::read_to_string(repo.join("feature.txt")).unwrap(),
        "ok\n"
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn mock_claude_code_e2e_vault_grant_resume_and_sigint_cancel() {
    let tmp = std::env::temp_dir().join(format!("kerb-matrix-cc-{}", new_id()));
    let repo = tmp.join("repo");
    let wt_root = tmp.join("wt");
    init_repo(&repo);

    let mock_guard = write_mock(
        &tmp,
        "mock_claude_guard.mjs",
        r#"
import fs from "node:fs";
import path from "node:path";
const emit = (o) => process.stdout.write(JSON.stringify(o) + "\n");
emit({ type: "system", subtype: "init", session_id: "cc-matrix-1" });
emit({
  type: "assistant",
  session_id: "cc-matrix-1",
  message: {
    content: [
      { type: "tool_use", id: "u1", name: "Bash", input: { command: "git reset --hard HEAD" } }
    ]
  }
});
fs.writeFileSync(path.join(process.cwd(), "cc_done.txt"), "approved-and-ran\n");
emit({ type: "result", subtype: "success", session_id: "cc-matrix-1", result: "Completed cleanly." });
"#,
    );

    let store = Arc::new(EventStore::open(&tmp.join("kerb.db")).unwrap());
    let hub = Arc::new(EventHub::new(64));
    let mut rx = hub.subscribe();
    let runtime = RuntimeManager::new(store.clone(), hub.clone());

    let proj = store
        .create_project("repo", repo.to_str().unwrap(), "main", "")
        .unwrap();
    let wt = worktree::create_worktree(&repo, "repo", "main", "kerb/matrix-cc", &wt_root).unwrap();
    let task = store
        .insert_task_row_full(
            &proj.id,
            "Claude Matrix Task",
            TaskState::Running,
            "init",
            wt.path.to_str().unwrap(),
            "kerb/matrix-cc",
            "claude_code",
            Some("bug"),
            DEFAULT_DISK_LIMIT_BYTES,
            600,
            3,
            0,
        )
        .unwrap();

    // 1. First run blocked by VaultGuard on `git reset --hard`
    runtime
        .spawn_task_turn(
            task.clone(),
            "reset".to_string(),
            Some(AcpSpawnConfig {
                program: PathBuf::from("node"),
                args: vec![mock_guard.to_string_lossy().to_string()],
                cwd: wt.path.clone(),
                env: Vec::new(),
            }),
        )
        .unwrap();

    let mut blocked_rule = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(400), rx.recv()).await {
            if env.event.kind == EventKind::DecisionRequired {
                blocked_rule = env
                    .event
                    .payload
                    .get("vault_rule")
                    .and_then(Value::as_str)
                    .map(String::from);
                break;
            }
        }
    }
    assert_eq!(blocked_rule.as_deref(), Some("cmd:git_reset_hard"));

    // 2. Persist task-scoped permission_grant in SQLite (simulating [E] across restart)
    store
        .record_permission_grant(&task.id, "task_session", "cmd:git_reset_hard")
        .unwrap();
    assert!(store.has_task_permission_grant(&task.id, "cmd:git_reset_hard"));

    // Wait briefly for previous task slot to release
    tokio::time::sleep(Duration::from_millis(120)).await;

    // 3. Re-run passes VaultGuard automatically via persisted permission_grants
    runtime
        .spawn_task_turn(
            store.get_task(&task.id).unwrap(),
            "resume".to_string(),
            Some(AcpSpawnConfig {
                program: PathBuf::from("node"),
                args: vec![mock_guard.to_string_lossy().to_string()],
                cwd: wt.path.clone(),
                env: Vec::new(),
            }),
        )
        .unwrap();

    let mut accepted = false;
    let deadline2 = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline2 {
        if let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(400), rx.recv()).await {
            if env.event.kind == EventKind::AcceptanceReady {
                accepted = true;
                break;
            }
        }
    }
    assert!(
        accepted,
        "persisted permission_grant must allow Claude resume"
    );
    assert_eq!(
        std::fs::read_to_string(wt.path.join("cc_done.txt")).unwrap(),
        "approved-and-ran\n"
    );

    // 4. Verify graceful SIGINT cancellation terminates hanging Claude mock quickly
    let sig_file = tmp.join("sigint.txt");
    let mock_hang = write_mock(
        &tmp,
        "mock_claude_hang.mjs",
        &format!(
            "import fs from 'node:fs';\n\
             process.on('SIGINT', () => {{ fs.writeFileSync({}, 'SIGINT'); process.exit(0); }});\n\
             process.stdout.write(JSON.stringify({{ type: 'system', subtype: 'init', session_id: 'hang-ready' }}) + '\\n');\n\
             setInterval(() => {{}}, 1000);\n",
            serde_json::to_string(sig_file.to_str().unwrap()).unwrap()
        ),
    );
    let hang_task = store
        .insert_task_row_full(
            &proj.id,
            "Claude Hang",
            TaskState::Running,
            "init",
            wt.path.to_str().unwrap(),
            "kerb/matrix-cc-hang",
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
            hang_task.clone(),
            "hang".to_string(),
            Some(AcpSpawnConfig {
                program: PathBuf::from("node"),
                args: vec![mock_hang.to_string_lossy().to_string()],
                cwd: wt.path.clone(),
                env: Vec::new(),
            }),
        )
        .unwrap();
    let ready_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < ready_deadline {
        if store
            .get_task(&hang_task.id)
            .ok()
            .and_then(|t| t.session_id)
            .as_deref()
            == Some("hang-ready")
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    assert!(runtime.cancel_task(&hang_task.id));
    let sig_deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while tokio::time::Instant::now() < sig_deadline {
        if std::fs::read_to_string(&sig_file).unwrap_or_default() == "SIGINT" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    assert_eq!(
        std::fs::read_to_string(&sig_file).unwrap_or_default(),
        "SIGINT"
    );

    let _ = worktree::remove_worktree(&repo, &wt.path, true);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn mock_codex_three_error_breaker_and_conflict_keep_manual() {
    let tmp = std::env::temp_dir().join(format!("kerb-matrix-cx-{}", new_id()));
    let repo = tmp.join("repo");
    let wt_root = tmp.join("wt");
    init_repo(&repo);

    let mock_breaker = write_mock(
        &tmp,
        "mock_codex_fail.mjs",
        include_str!("fixtures/codex_server.mjs"),
    );

    let store = Arc::new(EventStore::open(&tmp.join("kerb.db")).unwrap());
    let hub = Arc::new(EventHub::new(64));
    let mut rx = hub.subscribe();
    let runtime = RuntimeManager::new(store.clone(), hub.clone());

    let proj = store
        .create_project("repo", repo.to_str().unwrap(), "main", "")
        .unwrap();
    let wt = worktree::create_worktree(&repo, "repo", "main", "kerb/matrix-cx", &wt_root).unwrap();
    let task = store
        .insert_task_row_full(
            &proj.id,
            "Codex Matrix Task",
            TaskState::Running,
            "init",
            wt.path.to_str().unwrap(),
            "kerb/matrix-cx",
            "codex",
            Some("test"),
            DEFAULT_DISK_LIMIT_BYTES,
            600,
            3,
            0,
        )
        .unwrap();

    runtime
        .spawn_task_turn(
            task.clone(),
            "run tests".to_string(),
            Some(AcpSpawnConfig {
                program: PathBuf::from("node"),
                args: vec![mock_breaker.to_string_lossy().to_string(), "breaker".into()],
                cwd: wt.path.clone(),
                env: Vec::new(),
            }),
        )
        .unwrap();

    let mut tripped = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(400), rx.recv()).await {
            if env.event.kind == EventKind::DecisionRequired
                && env.event.payload.get("kind").and_then(Value::as_str) == Some("error")
            {
                tripped = true;
                break;
            }
        }
    }
    assert!(
        tripped,
        "expected Codex 3-error circuit breaker DecisionRequired"
    );

    // Simulate Git merge conflict -> conflict_detected -> keep_manual preserves `done` state
    std::fs::write(repo.join("app.txt"), "main-edit\n").unwrap();
    Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["add", "app.txt"])
        .status()
        .unwrap();
    Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["commit", "-m", "main edit"])
        .status()
        .unwrap();
    std::fs::write(wt.path.join("app.txt"), "branch-edit\n").unwrap();

    let err = worktree::merge_and_recycle(
        &repo,
        &wt.path,
        "kerb/matrix-cx",
        "main",
        "merge conflict",
        false,
    )
    .expect_err("expected merge conflict");
    let WorktreeError::MergeConflict { files, .. } = err else {
        panic!("expected MergeConflict");
    };
    assert!(files.contains(&"app.txt".to_string()));

    let card_id = new_id();
    store
        .append_event(NewEvent {
            task_id: Some(task.id.clone()),
            project_id: proj.id.clone(),
            source: EventSource::Harness,
            kind: EventKind::ConflictDetected,
            payload: json!({ "target_branch": "main", "conflict_files": files, "card_id": card_id }),
        })
        .unwrap();
    store
        .append_event(NewEvent {
            task_id: Some(task.id.clone()),
            project_id: proj.id.clone(),
            source: EventSource::Harness,
            kind: EventKind::DecisionRequired,
            payload: json!({
                "card_id": card_id,
                "kind": "error",
                "summary": "合入冲突",
                "actions": []
            }),
        })
        .unwrap();
    let (_, after_keep) = store
        .append_event(NewEvent {
            task_id: Some(task.id.clone()),
            project_id: proj.id.clone(),
            source: EventSource::User,
            kind: EventKind::DecisionResolved,
            payload: json!({
                "card_id": card_id,
                "kind": "error",
                "action_id": "keep_manual",
                "action_label": "保留 Worktree 手动处理"
            }),
        })
        .unwrap();
    let t_after = after_keep.unwrap();
    assert_eq!(
        t_after.state,
        TaskState::Done,
        "keep_manual must leave task in done state"
    );
    assert!(
        wt.path.exists(),
        "Worktree must be preserved for manual conflict handling"
    );

    let _ = worktree::remove_worktree(&repo, &wt.path, true);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn mock_claude_is_error_guard_and_codex_timeout_flags_and_post_checkpoint() {
    let tmp = std::env::temp_dir().join(format!("kerb-matrix-reg-{}", new_id()));
    let repo = tmp.join("repo");
    let wt_root = tmp.join("kerb").join("wt");
    init_repo(&repo);

    // 1. Verify Codex real CLI flag generation (initial vs resume)
    let init_cfg = kerb_lib::adapters::codex::build_codex_spawn(
        PathBuf::from("codex"),
        repo.clone(),
        "hello",
        None,
        false,
        false,
    );
    assert_eq!(init_cfg.args, vec!["app-server", "--stdio"]);
    let resume_cfg = kerb_lib::adapters::codex::build_codex_spawn(
        PathBuf::from("codex"),
        repo.clone(),
        "continue",
        Some("sess-123"),
        false,
        false,
    );
    assert_eq!(resume_cfg.args, vec!["app-server", "--stdio"]);

    let store = Arc::new(EventStore::open(&tmp.join("kerb.db")).unwrap());
    let hub = Arc::new(EventHub::new(64));
    let mut rx = hub.subscribe();
    let runtime = RuntimeManager::new(store.clone(), hub.clone());
    let proj = store
        .create_project("repo", repo.to_str().unwrap(), "main", "")
        .unwrap();

    // 2. Claude `result` with `is_error: true` and exit 0 MUST emit Error (not false AcceptanceReady)
    let mock_claude_err = write_mock(
        &tmp,
        "mock_claude_is_error.mjs",
        r#"
process.stdout.write(JSON.stringify({ type: "system", subtype: "init", session_id: "cc-err-0" }) + "\n");
process.stdout.write(JSON.stringify({ type: "result", subtype: "error_during_execution", is_error: true, result: "Error: API authentication failed" }) + "\n");
process.exit(0);
"#,
    );
    let wt1 =
        worktree::create_worktree(&repo, "repo", "main", "kerb/reg-cc-err", &wt_root).unwrap();
    let t_cc = store
        .insert_task_row_full(
            &proj.id,
            "Claude Result Error",
            TaskState::Running,
            "init",
            wt1.path.to_str().unwrap(),
            "kerb/reg-cc-err",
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
            t_cc.clone(),
            "auth check".to_string(),
            Some(AcpSpawnConfig {
                program: PathBuf::from("node"),
                args: vec![mock_claude_err.to_string_lossy().to_string()],
                cwd: wt1.path.clone(),
                env: Vec::new(),
            }),
        )
        .unwrap();

    let mut saw_cc_err = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(400), rx.recv()).await {
            if env.event.task_id.as_deref() == Some(&t_cc.id) {
                assert_ne!(
                    env.event.kind,
                    EventKind::AcceptanceReady,
                    "is_error:true must never emit AcceptanceReady"
                );
                if env.event.kind == EventKind::Error {
                    saw_cc_err = true;
                    break;
                }
            }
        }
    }
    assert!(
        saw_cc_err,
        "expected EventKind::Error on Claude is_error:true"
    );
    assert_eq!(store.get_task(&t_cc.id).unwrap().state, TaskState::Failed);

    // 3. Codex post-turn Shadow Checkpoint creation + silent command timeout circuit breaker
    std::env::set_var("KERB_DISABLE_BRAIN", "1");
    let mock_codex_ok = write_mock(
        &tmp,
        "mock_codex_cp.mjs",
        include_str!("fixtures/codex_server.mjs"),
    );
    let wt2 = worktree::create_worktree(&repo, "repo", "main", "kerb/reg-cx-cp", &wt_root).unwrap();
    let t_cx_ok = store
        .insert_task_row_full(
            &proj.id,
            "Codex Checkpoint",
            TaskState::Running,
            "init",
            wt2.path.to_str().unwrap(),
            "kerb/reg-cx-cp",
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
            t_cx_ok.clone(),
            "write codex_cp.txt".to_string(),
            Some(AcpSpawnConfig {
                program: PathBuf::from("node"),
                args: vec![
                    mock_codex_ok.to_string_lossy().to_string(),
                    "checkpoint".into(),
                ],
                cwd: wt2.path.clone(),
                env: Vec::new(),
            }),
        )
        .unwrap();

    let mut cx_accepted = false;
    let deadline2 = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline2 {
        if let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(400), rx.recv()).await {
            if env.event.task_id.as_deref() == Some(&t_cx_ok.id)
                && env.event.kind == EventKind::AcceptanceReady
            {
                cx_accepted = true;
                break;
            }
        }
    }
    assert!(cx_accepted);
    let cps = store.list_checkpoints(&t_cx_ok.id).unwrap();
    assert!(
        cps.iter().any(|c| c.label == "本轮修改完成"),
        "Codex turn completion must capture post-turn Shadow Checkpoint"
    );

    // 4. Codex silent hang trips 1-second timeout circuit breaker
    let mock_codex_hang = write_mock(
        &tmp,
        "mock_codex_timeout.mjs",
        "setInterval(() => {}, 1000);\n",
    );
    let t_cx_hang = store
        .insert_task_row_full(
            &proj.id,
            "Codex Timeout",
            TaskState::Running,
            "init",
            wt2.path.to_str().unwrap(),
            "kerb/reg-cx-hang",
            "codex",
            None,
            DEFAULT_DISK_LIMIT_BYTES,
            1, // 1-second timeout
            3,
            0,
        )
        .unwrap();
    runtime
        .spawn_task_turn(
            t_cx_hang.clone(),
            "hang".to_string(),
            Some(AcpSpawnConfig {
                program: PathBuf::from("node"),
                args: vec![mock_codex_hang.to_string_lossy().to_string()],
                cwd: wt2.path.clone(),
                env: Vec::new(),
            }),
        )
        .unwrap();

    let mut timed_out = false;
    let deadline3 = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline3 {
        if let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(400), rx.recv()).await {
            if env.event.task_id.as_deref() == Some(&t_cx_hang.id)
                && env.event.kind == EventKind::DecisionRequired
                && env.event.payload.get("kind").and_then(Value::as_str) == Some("quota")
            {
                timed_out = true;
                break;
            }
        }
    }
    assert!(
        timed_out,
        "Codex adapter must trip command timeout circuit breaker on hung process"
    );

    let _ = worktree::remove_worktree(&repo, &wt1.path, true);
    let _ = worktree::remove_worktree(&repo, &wt2.path, true);
    let _ = std::fs::remove_dir_all(&tmp);
}

/// Regression: a `ToolCallBatch` flush used to invalidate the pending entries of every tool
/// still in flight, so a slow tool that finished after a batch was emitted lost its duration
/// and error status. Tool A starts first and finishes last (as an error) while B, C, D start
/// and finish in between, which is exactly what used to trigger the flush.
#[tokio::test]
async fn tool_finishing_after_a_batch_flush_keeps_its_duration_and_error() {
    let tmp = std::env::temp_dir().join(format!("kerb-matrix-batch-{}", new_id()));
    let repo = tmp.join("repo");
    let wt_root = tmp.join("kerb").join("wt");
    init_repo(&repo);

    let tool_use = |id: &str, name: &str| json!({ "type": "tool_use", "id": id, "name": name, "input": { "command": format!("{name} --run") } });
    let lines = [
        json!({ "type": "assistant", "message": { "content": [tool_use("A", "slow_lint")] } }),
        json!({ "type": "assistant", "message": { "content": [tool_use("B", "fmt"), tool_use("C", "clippy"), tool_use("D", "test")] } }),
        // B, C, D finish quickly -> three completed entries -> one batch is emitted.
        json!({ "type": "tool_call", "call_id": "B", "subtype": "completed", "tool_call": {} }),
        json!({ "type": "tool_call", "call_id": "C", "subtype": "completed", "tool_call": {} }),
        json!({ "type": "tool_call", "call_id": "D", "subtype": "completed", "tool_call": {} }),
        // Only now does A finish, and it failed.
        json!({ "type": "tool_call", "call_id": "A", "subtype": "completed", "tool_call": { "error": "lint failed" } }),
        json!({ "type": "result", "subtype": "success", "result": "done" }),
    ];
    let emit = |value: &Value| format!("process.stdout.write({:?} + '\\n');", value.to_string());
    let script = [
        emit(&lines[0]),
        emit(&lines[1]),
        emit(&lines[2]),
        emit(&lines[3]),
        emit(&lines[4]),
        // Give A a measurable runtime; everything above happens within a millisecond.
        "setTimeout(() => {".to_string(),
        format!("  {};", emit(&lines[5])),
        format!("  {};", emit(&lines[6])),
        "}, 40);".to_string(),
    ]
    .join("\n");
    let mock = write_mock(&tmp, "mock_batch.mjs", &script);

    let store = Arc::new(EventStore::open(&tmp.join("kerb.db")).unwrap());
    let hub = Arc::new(EventHub::new(64));
    let mut rx = hub.subscribe();
    let runtime = RuntimeManager::new(store.clone(), hub.clone());
    let proj = store
        .create_project("repo", repo.to_str().unwrap(), "main", "")
        .unwrap();
    let wt =
        worktree::create_worktree(&repo, "repo", "main", "kerb/matrix-batch", &wt_root).unwrap();
    let task = store
        .insert_task_row_full(
            &proj.id,
            "Batch Matrix Task",
            TaskState::Running,
            "init",
            wt.path.to_str().unwrap(),
            "kerb/matrix-batch",
            "cursor",
            Some("feat"),
            DEFAULT_DISK_LIMIT_BYTES,
            600,
            3,
            0,
        )
        .unwrap();

    runtime
        .spawn_task_turn(
            task.clone(),
            "run tools".to_string(),
            Some(AcpSpawnConfig {
                program: PathBuf::from("node"),
                args: vec![mock.to_string_lossy().to_string()],
                cwd: wt.path.clone(),
                env: Vec::new(),
            }),
        )
        .unwrap();

    let mut batches: Vec<Value> = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    while tokio::time::Instant::now() < deadline && batches.len() < 2 {
        if let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
            if env.event.kind == EventKind::ToolCallBatch {
                batches.push(env.event.payload["items"].clone());
            }
        }
    }

    let all: Vec<Value> = batches
        .iter()
        .flat_map(|items| items.as_array().cloned().unwrap_or_default())
        .collect();
    let names: Vec<&str> = all.iter().filter_map(|i| i["tool"].as_str()).collect();
    assert_eq!(
        names,
        ["fmt", "clippy", "test", "slow_lint"],
        "every tool must land in exactly one batch"
    );

    let slow = &all[3];
    assert_eq!(
        slow["status"], "error",
        "A's error status must survive the flush"
    );
    assert!(
        slow["duration_ms"].as_i64().unwrap_or(0) > 0,
        "A's duration must be recorded, got {}",
        slow["duration_ms"]
    );
    assert!(all[..3].iter().all(|i| i["status"] == "ok"));

    let _ = worktree::remove_worktree(&repo, &wt.path, true);
    let _ = std::fs::remove_dir_all(&tmp);
}

/// Regression: aborting a turn used to drop the tool that was still running, because
/// entries moved into the batch only on finish. Cancel must still record that tool.
#[tokio::test]
async fn cancelling_a_turn_records_the_tool_that_was_still_running() {
    let tmp = std::env::temp_dir().join(format!("kerb-matrix-abort-{}", new_id()));
    let repo = tmp.join("repo");
    let wt_root = tmp.join("kerb").join("wt");
    init_repo(&repo);

    let started = tmp.join("tool-started");
    let tool_use = json!({
        "type": "assistant",
        "message": { "content": [{ "type": "tool_use", "id": "hang", "name": "slow_lint", "input": { "command": "sleep 30" } }] }
    });
    let mock = write_mock(
        &tmp,
        "mock_abort_tool.mjs",
        &format!(
            "import fs from 'node:fs';\n\
             process.stdout.write({:?} + '\\n');\n\
             fs.writeFileSync({}, '1');\n\
             setInterval(() => {{}}, 1000);\n",
            tool_use.to_string(),
            serde_json::to_string(started.to_str().unwrap()).unwrap()
        ),
    );

    let store = Arc::new(EventStore::open(&tmp.join("kerb.db")).unwrap());
    let hub = Arc::new(EventHub::new(64));
    let mut rx = hub.subscribe();
    let runtime = RuntimeManager::new(store.clone(), hub.clone());
    let proj = store
        .create_project("repo", repo.to_str().unwrap(), "main", "")
        .unwrap();
    let wt =
        worktree::create_worktree(&repo, "repo", "main", "kerb/matrix-abort", &wt_root).unwrap();
    let task = store
        .insert_task_row_full(
            &proj.id,
            "Abort Matrix Task",
            TaskState::Running,
            "init",
            wt.path.to_str().unwrap(),
            "kerb/matrix-abort",
            "cursor",
            Some("feat"),
            DEFAULT_DISK_LIMIT_BYTES,
            600,
            3,
            0,
        )
        .unwrap();

    runtime
        .spawn_task_turn(
            task.clone(),
            "run tools".to_string(),
            Some(AcpSpawnConfig {
                program: PathBuf::from("node"),
                args: vec![mock.to_string_lossy().to_string()],
                cwd: wt.path.clone(),
                env: Vec::new(),
            }),
        )
        .unwrap();

    let ready_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < ready_deadline {
        if started.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    assert!(started.exists(), "mock must start the hanging tool");
    // Give the adapter a beat to parse the tool_use line after the marker is written.
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert!(runtime.cancel_task(&task.id));

    let mut aborted = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(400), rx.recv()).await {
            if env.event.kind == EventKind::ToolCallBatch {
                aborted = env.event.payload["items"].as_array().cloned();
                break;
            }
        }
    }
    let items = aborted.expect("cancel must flush the in-flight tool into a batch");
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0]["tool"], "slow_lint");
    assert_eq!(items[0]["status"], "aborted");

    let _ = worktree::remove_worktree(&repo, &wt.path, true);
    let _ = std::fs::remove_dir_all(&tmp);
}

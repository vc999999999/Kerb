//! Real subprocess / database failures, with no dependency on installed agent CLIs.
#![cfg(unix)]
use kerb_lib::{
    adapters::{opencode_acp::AcpSpawnConfig, resolve_named_binary, runtime::RuntimeManager},
    event_hub::EventHub,
    protocol::{new_id, EventKind, Task, TaskState},
    store::EventStore,
};
use std::{path::PathBuf, process::Command, sync::Arc, time::Duration};
use tokio::time::{sleep, timeout};

struct Fixture {
    dir: PathBuf,
    store: Arc<EventStore>,
    hub: Arc<EventHub>,
    runtime: RuntimeManager,
    task: Task,
}

impl Fixture {
    fn new(kind: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("kerb-fault-{}", new_id()));
        let store =
            Arc::new(EventStore::open_with_blobs(&dir.join("test.db"), dir.join("blobs")).unwrap());
        let project = store
            .create_project("test", dir.to_str().unwrap(), "main", "")
            .unwrap();
        let task = store
            .insert_task_row_full(
                &project.id,
                "fault",
                TaskState::Running,
                "test",
                dir.to_str().unwrap(),
                "main",
                kind,
                None,
                1 << 30,
                10,
                3,
                0,
            )
            .unwrap();
        let hub = Arc::new(EventHub::new(64));
        let runtime = RuntimeManager::new(store.clone(), hub.clone());
        Self {
            dir,
            store,
            hub,
            runtime,
            task,
        }
    }

    fn run(&self, body: &str) -> Result<(), String> {
        self.runtime.spawn_task_turn(
            self.task.clone(),
            "test".into(),
            Some(AcpSpawnConfig {
                cwd: self.dir.clone(),
                program: "node".into(),
                args: vec!["-e".into(), body.into()],
                env: Vec::new(),
            }),
        )
    }

    async fn wait_idle(&self) {
        timeout(Duration::from_secs(6), async {
            while self.runtime.is_task_running(&self.task.id) {
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("task still active after bounded cleanup");
    }

    fn single_failure(&self) -> String {
        let detail = self.store.get_task_detail(&self.task.id).unwrap();
        assert_eq!(detail.task.state, TaskState::Failed);
        assert_eq!(
            detail
                .events
                .iter()
                .filter(|e| e.kind == EventKind::Error)
                .count(),
            1
        );
        assert!(!detail
            .events
            .iter()
            .any(|e| e.kind == EventKind::AcceptanceReady));
        detail.task.last_error_summary.unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[tokio::test]
async fn acp_bad_session_result_reaches_store_and_hub_once() {
    let f = Fixture::new("opencode");
    let mut rx = f.hub.subscribe();
    f.run(
        r#"require("readline").createInterface({input:process.stdin}).on("line", line => {
        console.log(JSON.stringify({jsonrpc:"2.0",id:JSON.parse(line).id,result:{}}));
    });"#,
    )
    .unwrap();
    f.wait_idle().await;
    assert!(f.single_failure().contains("sessionId"));
    let errors: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok())
        .filter(|e| e.event.kind == EventKind::Error)
        .collect();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].toast.is_some());
}

#[tokio::test]
async fn crash_before_handshake_closes_pending_rpc_without_duplicate_error() {
    let f = Fixture::new("opencode");
    f.run("process.exit(23)").unwrap();
    f.wait_idle().await;
    assert!(f.single_failure().contains("initialize"));
}

#[tokio::test]
async fn zero_exit_with_error_or_no_output_cannot_pass_acceptance() {
    for (kind, body) in [
        (
            "codex",
            r#"console.log(JSON.stringify({type:"turn.failed",error:{message:"fault"}}))"#,
        ),
        ("claude_code", "process.exit(0)"),
    ] {
        let f = Fixture::new(kind);
        f.run(body).unwrap();
        f.wait_idle().await;
        f.single_failure();
    }
}

#[tokio::test]
async fn duplicate_start_and_retry_during_cancellation_are_rejected() {
    let f = Fixture::new("claude_code");
    f.run("setInterval(()=>{},1000)").unwrap();
    assert!(f.run("process.exit(0)").is_err());
    assert!(f.runtime.cancel_task(&f.task.id));
    assert!(!f.runtime.cancel_task(&f.task.id));
    assert!(f.run("process.exit(0)").is_err());
    f.wait_idle().await;
    f.run("process.exit(1)").unwrap();
    f.wait_idle().await;
    f.single_failure();
}

#[tokio::test]
async fn orphan_inheriting_stdout_is_reaped_when_leader_crashes() {
    let f = Fixture::new("codex");
    f.run(r#"
        const proc=require("child_process").spawn(process.execPath,["-e","setTimeout(()=>{},15000)"],{stdio:"inherit"});
        require("fs").writeFileSync("descendant",String(proc.pid));
        process.exit(7);
    "#).unwrap();
    f.wait_idle().await;
    f.single_failure();
    let pid: i32 = std::fs::read_to_string(f.dir.join("descendant"))
        .unwrap()
        .parse()
        .unwrap();
    timeout(Duration::from_secs(3), async {
        while unsafe { libc::kill(pid, 0) } == 0 {
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("orphan outlived adapter");
}

#[test]
fn invalid_binary_override_never_falls_back_to_path() {
    let f = Fixture::new("codex");
    let plain = f.dir.join("not-executable");
    std::fs::write(&plain, "data").unwrap();
    for name in [
        "node",
        "./node",
        plain.to_str().unwrap(),
        "/nonexistent/kerb/bin",
    ] {
        assert!(resolve_named_binary(Some(name), "KERB_TEST_BIN", &["node"]).is_none());
    }
}

#[test]
fn abrupt_app_exit_recovers_once_and_preserves_terminal_tasks() {
    const KEY: &str = "KERB_FAULT_TEST_DB";
    if let Ok(path) = std::env::var(KEY) {
        let store = EventStore::open(std::path::Path::new(&path)).unwrap();
        let project = store
            .create_project("test", "/missing", "main", "")
            .unwrap();
        for state in [
            TaskState::Queued,
            TaskState::Running,
            TaskState::Reviewing,
            TaskState::Done,
        ] {
            store
                .insert_task_row(
                    &project.id,
                    "crash",
                    state,
                    "test",
                    "/missing",
                    "main",
                    1 << 30,
                    0,
                )
                .unwrap();
        }
        // Simulate termination with an open WAL and no destructors.
        std::process::exit(42);
    }
    let dir = std::env::temp_dir().join(format!("kerb-wal-{}", new_id()));
    let path = dir.join("test.db");
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "abrupt_app_exit_recovers_once_and_preserves_terminal_tasks",
        ])
        .env(KEY, &path)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(42));
    let store = EventStore::open(&path).unwrap();
    assert_eq!(store.reconcile_interrupted_tasks().unwrap(), 3);
    assert_eq!(store.reconcile_interrupted_tasks().unwrap(), 0);
    let tasks = store.get_bootstrap_state().unwrap().tasks;
    assert_eq!(
        tasks.iter().filter(|t| t.state == TaskState::Done).count(),
        1
    );
    assert_eq!(
        tasks
            .iter()
            .filter(|t| t.state == TaskState::Failed)
            .count(),
        3
    );
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn demo_ignores_local_execution_even_with_an_explicit_spawn_override() {
    let demo = Arc::new(EventStore::demo().unwrap());
    let task = demo.get_bootstrap_state().unwrap().tasks.remove(0);
    let runtime = RuntimeManager::new(demo, Arc::new(EventHub::new(8)));
    let result = runtime.spawn_task_turn(
        task,
        "test".into(),
        Some(AcpSpawnConfig {
            program: "/usr/bin/false".into(),
            args: vec![],
            cwd: std::env::temp_dir(),
            env: vec![],
        }),
    );
    assert!(result.unwrap_err().contains("Demo"));
}

#[tokio::test]
async fn closed_stdout_cannot_hang_a_turn() {
    let f = Fixture::new("codex");
    f.run("require('node:fs').closeSync(1); setTimeout(()=>{},15000)")
        .unwrap();
    f.wait_idle().await;
    assert!(f.single_failure().contains("未退出"));
}

#[tokio::test]
async fn unknown_adapter_cannot_start_an_unrelated_binary() {
    let f = Fixture::new("unsupported");
    assert!(f.run("process.exit(0)").is_err());
    assert!(f.single_failure().contains("适配器"));
    assert!(!f.runtime.is_task_running(&f.task.id));
}

#[tokio::test]
async fn second_task_on_same_cwd_is_rejected_without_disturbing_active_turn() {
    let f = Fixture::new("codex");
    let second = f
        .store
        .insert_task_row_full(
            &f.task.project_id,
            "second",
            TaskState::Running,
            "test",
            f.dir.to_str().unwrap(),
            "main",
            "codex",
            None,
            1 << 30,
            10,
            3,
            0,
        )
        .unwrap();

    f.run("setInterval(()=>{},1000)").unwrap();
    let err = f
        .runtime
        .spawn_task_turn(
            second.clone(),
            "test".into(),
            Some(AcpSpawnConfig {
                cwd: f.dir.clone(),
                program: "node".into(),
                args: vec!["-e".into(), "process.exit(0)".into()],
                env: Vec::new(),
            }),
        )
        .unwrap_err();
    assert!(err.contains("工作目录仍被其他任务占用"));
    assert!(f.runtime.is_task_running(&f.task.id));
    let detail = f.store.get_task_detail(&second.id).unwrap();
    assert_eq!(detail.task.state, TaskState::Failed);
    assert_eq!(
        detail
            .events
            .iter()
            .filter(|e| e.kind == EventKind::Error)
            .count(),
        1
    );

    assert!(f.runtime.cancel_task(&f.task.id));
    f.wait_idle().await;
}

#[tokio::test]
async fn orphan_inheriting_stdout_is_reaped_when_cancelled() {
    let f = Fixture::new("codex");
    f.run(
        r#"
        const proc=require("child_process").spawn(process.execPath,["-e","setTimeout(()=>{},15000)"],{stdio:"inherit"});
        require("fs").writeFileSync("cancel-descendant",String(proc.pid));
        setInterval(()=>{},1000);
    "#,
    )
    .unwrap();
    let pid_file = f.dir.join("cancel-descendant");
    timeout(Duration::from_secs(3), async {
        while !pid_file.exists() {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("grandchild pid file was not written");
    let pid: i32 = std::fs::read_to_string(&pid_file).unwrap().parse().unwrap();
    assert!(f.runtime.cancel_task(&f.task.id));
    f.wait_idle().await;
    timeout(Duration::from_secs(3), async {
        while unsafe { libc::kill(pid, 0) } == 0 {
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("orphan outlived cancelled turn");
}

#[test]
fn merge_fails_safely_on_wrong_branch_or_running_process() {
    let dir = std::env::temp_dir().join(format!("kerb-merge-fault-{}", new_id()));
    let repo = dir.join("repo");
    let wt_root = dir.join("wt");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&repo)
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
    std::fs::write(repo.join("base.txt"), "base\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "init"]);

    let wt =
        kerb_lib::worktree::create_worktree(&repo, "repo", "main", "kerb/fault-branch", &wt_root)
            .unwrap();
    std::fs::write(wt.path.join("pending.txt"), "work\n").unwrap();
    let base_head = String::from_utf8(
        Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();

    // 1. Running process blocks merge without mutating repo or removing worktree
    let err_running =
        kerb_lib::worktree::merge_and_recycle(&repo, &wt.path, &wt.branch, "main", "merge", true)
            .unwrap_err();
    assert!(err_running.to_string().contains("运行中"));
    assert!(wt.path.exists());

    // 2. Main repo checked out to another branch fails cleanly
    git(&["checkout", "-b", "other"]);
    let err_branch =
        kerb_lib::worktree::merge_and_recycle(&repo, &wt.path, &wt.branch, "main", "merge", false)
            .unwrap_err();
    assert!(err_branch.to_string().contains("非目标分支"));
    let after_head = String::from_utf8(
        Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(after_head, base_head);
    assert!(wt.path.exists());
    assert_eq!(
        std::fs::read_to_string(wt.path.join("pending.txt")).unwrap(),
        "work\n"
    );

    let _ = kerb_lib::worktree::remove_worktree(&repo, &wt.path, true);
    let _ = std::fs::remove_dir_all(&dir);
}

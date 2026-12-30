//! Local Unix-domain-socket control bridge (`~/.kerb/control.sock`) enabling a Lead Agent
//! or `kerb-ctl` CLI to dispatch, wait, steer, inspect diffs, query Harness DNA, and submit
//! pending DNA proposals (never auto-adopted, strictly honoring the immutable safety floor).

use crate::adapters::runtime::RuntimeManager;
use crate::event_hub::EventHub;
use crate::store::EventStore;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub struct LeadBridgeHandle {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    sock_path: Option<PathBuf>,
}

impl LeadBridgeHandle {
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        if let Some(path) = self.sock_path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Drop for LeadBridgeHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn resolve_control_sock_path() -> PathBuf {
    if let Ok(custom) = std::env::var("KERB_CONTROL_SOCK") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return crate::worktree::expand_tilde(trimmed);
        }
    }
    crate::worktree::expand_tilde("~/.kerb/control.sock")
}

#[cfg(unix)]
mod imp {
    use super::*;
    use crate::adapters::opencode_acp::AcpSpawnConfig;
    use crate::coordinator;
    use crate::harness::dna;
    use crate::protocol::{
        new_id, EventKind, EventSource, HarnessProposalCreateInput, HubEnvelope, NewEvent,
        PlanTaskItem, Task, TaskState,
    };
    use crate::worktree;
    use serde::{Deserialize, Serialize};
    use serde_json::{json, Value};
    use std::collections::HashSet;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::time::Duration;

    #[derive(Debug, Deserialize)]
    struct LeadRequest {
        cmd: String,
        #[serde(default)]
        project_id: Option<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        prompt: Option<String>,
        #[serde(default)]
        adapter: Option<String>,
        #[serde(default)]
        template: Option<String>,
        #[serde(default)]
        task_id: Option<String>,
        #[serde(default)]
        task_ids: Vec<String>,
        #[serde(default)]
        timeout_secs: Option<u64>,
        #[serde(default)]
        message: Option<String>,
        #[serde(default)]
        kind: Option<String>,
        #[serde(default)]
        pattern: Option<String>,
        #[serde(default)]
        value: Option<String>,
        #[serde(default)]
        rationale: Option<String>,
    }

    #[derive(Debug, Serialize)]
    struct LeadResponse {
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        data: Option<Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    }

    impl LeadResponse {
        fn ok(data: Value) -> Self {
            Self {
                ok: true,
                data: Some(data),
                error: None,
            }
        }
        fn err(msg: impl Into<String>) -> Self {
            Self {
                ok: false,
                data: None,
                error: Some(msg.into()),
            }
        }
        fn from_result(res: Result<Value, String>) -> Self {
            match res {
                Ok(v) => Self::ok(v),
                Err(e) => Self::err(e),
            }
        }
    }

    fn resolve_project_id(store: &EventStore, requested: Option<&str>) -> Result<String, String> {
        if let Some(pid) = requested.map(str::trim).filter(|s| !s.is_empty()) {
            let _ = store.get_project(pid).map_err(|e| e.to_string())?;
            return Ok(pid.to_string());
        }
        store
            .list_projects()
            .map_err(|e| e.to_string())?
            .into_iter()
            .next()
            .map(|p| p.id)
            .ok_or_else(|| "当前没有已绑定的项目工作区".to_string())
    }

    fn is_terminal_for_wait(state: TaskState) -> bool {
        matches!(
            state,
            TaskState::Done
                | TaskState::Failed
                | TaskState::Blocked
                | TaskState::Merged
                | TaskState::Archived
                | TaskState::Deleted
        )
    }

    fn summarize_task(store: &EventStore, task_id: &str) -> Result<Value, String> {
        let detail = store.get_task_detail(task_id).map_err(|e| e.to_string())?;
        let acceptance = detail
            .events
            .iter()
            .rev()
            .find(|e| e.kind == EventKind::AcceptanceReady);
        Ok(json!({
            "id": detail.task.id,
            "project_id": detail.task.project_id,
            "title": detail.task.title,
            "state": detail.task.state.as_str(),
            "adapter_kind": detail.task.adapter_kind,
            "stage": detail.task.stage,
            "branch_name": detail.task.branch_name,
            "last_error_summary": detail.task.last_error_summary,
            "acceptance_summary": acceptance.and_then(|e| e.payload.get("summary")),
            "test_status": acceptance.and_then(|e| e.payload.get("test_status")),
            "updated_at": detail.task.updated_at,
        }))
    }

    fn cmd_status(store: &EventStore, project_id: Option<&str>) -> Result<Value, String> {
        let projects = store.list_projects().map_err(|e| e.to_string())?;
        let filter = project_id.filter(|s| !s.trim().is_empty());
        let tasks: Vec<Value> = projects
            .iter()
            .filter(|p| filter.is_none_or(|fp| fp == p.id))
            .flat_map(|p| store.list_tasks_by_project(&p.id).unwrap_or_default())
            .filter(|t| !t.state.is_hidden_archive())
            .map(|t| {
                json!({
                    "id": t.id,
                    "project_id": t.project_id,
                    "title": t.title,
                    "state": t.state.as_str(),
                    "adapter_kind": t.adapter_kind,
                    "stage": t.stage,
                    "branch_name": t.branch_name,
                    "updated_at": t.updated_at,
                })
            })
            .collect();
        Ok(json!({
            "projects": projects.iter().map(|p| json!({
                "id": p.id,
                "name": p.name,
                "repo_path": p.repo_path,
                "default_branch": p.default_branch,
            })).collect::<Vec<_>>(),
            "tasks": tasks,
        }))
    }

    fn cmd_spawn(
        store: &Arc<EventStore>,
        hub: &Arc<EventHub>,
        runtime: &Arc<RuntimeManager>,
        req: LeadRequest,
    ) -> Result<Value, String> {
        let pid = resolve_project_id(store, req.project_id.as_deref())?;
        let title = req.title.unwrap_or_default();
        let prompt = req.prompt.unwrap_or_default();
        if title.trim().is_empty() || prompt.trim().is_empty() {
            return Err("spawn 需要 title 和 prompt".into());
        }
        let settings = store.get_global_settings();
        let item = PlanTaskItem {
            id: new_id(),
            title,
            prompt,
            template: req.template,
            adapter_kind: None,
            scope_hint: String::new(),
            disk_limit_mb: settings.default_disk_limit_mb,
            timeout_secs: settings.default_timeout_secs,
            max_errors: settings.default_max_errors,
        };
        let mut created = coordinator::dispatch_plan_items_with_adapter::<
            fn(&Task, usize) -> Option<AcpSpawnConfig>,
        >(
            store,
            hub,
            runtime,
            &pid,
            &[item],
            None,
            req.adapter.as_deref(),
        )?;
        let t = created.pop().ok_or("未能创建任务")?;
        Ok(json!({
            "id": t.id,
            "project_id": t.project_id,
            "title": t.title,
            "state": t.state.as_str(),
            "adapter_kind": t.adapter_kind,
            "branch_name": t.branch_name,
            "worktree_path": t.worktree_path,
        }))
    }

    async fn cmd_wait(
        store: &EventStore,
        hub: &EventHub,
        task_ids: &[String],
        timeout_secs: Option<u64>,
    ) -> Result<Value, String> {
        if task_ids.is_empty() {
            return Err("wait 需要至少一个 task_id".into());
        }
        let timeout = Duration::from_secs(timeout_secs.unwrap_or(300).clamp(1, 3600));
        let deadline = tokio::time::Instant::now() + timeout;
        let pending: HashSet<&str> = task_ids.iter().map(String::as_str).collect();
        let mut rx = hub.subscribe();
        loop {
            let all_done = pending.iter().all(|id| {
                store
                    .get_task(id)
                    .map(|t| is_terminal_for_wait(t.state))
                    .unwrap_or(true)
            });
            if all_done || tokio::time::Instant::now() >= deadline {
                break;
            }
            let remain = deadline.saturating_duration_since(tokio::time::Instant::now());
            let _ = tokio::time::timeout(remain.min(Duration::from_secs(2)), rx.recv()).await;
        }
        let mut timed_out = false;
        let tasks: Vec<Value> = task_ids
            .iter()
            .map(|tid| match summarize_task(store, tid) {
                Ok(val) => {
                    let st = val.get("state").and_then(Value::as_str).unwrap_or("queued");
                    if !is_terminal_for_wait(TaskState::from_db(st)) {
                        timed_out = true;
                    }
                    val
                }
                Err(e) => json!({ "id": tid, "error": e }),
            })
            .collect();
        Ok(json!({ "timed_out": timed_out, "tasks": tasks }))
    }

    fn cmd_steer(
        store: &EventStore,
        hub: &EventHub,
        runtime: &RuntimeManager,
        req: LeadRequest,
    ) -> Result<Value, String> {
        let tid = req
            .task_id
            .filter(|s| !s.trim().is_empty())
            .ok_or("steer 需要 task_id")?;
        let body = req.message.unwrap_or_default();
        if body.trim().is_empty() {
            return Err("steer 需要 message".into());
        }
        let task = store.get_task(&tid).map_err(|e| e.to_string())?;
        if task.state.is_hidden_archive() {
            return Err("任务已归档".into());
        }
        if runtime.is_task_running(&tid) {
            let live = runtime.steer_running_task(&tid, body.trim().to_string())?;
            return Ok(json!({ "delivered": if live { "live_steer" } else { "queued" } }));
        }
        let recalled = store.recall_memories_for_prompt(&task.project_id, &body, 3);
        let mem_block = crate::store::memory::format_memories_for_prompt(&recalled);
        let spawn_prompt = if mem_block.is_empty() {
            body.clone()
        } else {
            format!("{mem_block}\n\n{body}")
        };
        let _ = store.append_event(NewEvent {
            task_id: Some(tid.clone()),
            project_id: task.project_id.clone(),
            source: EventSource::Coordinator,
            kind: EventKind::Message,
            payload: json!({ "role": "user", "text": body }),
        });
        let (ev, fresh) = store
            .append_event(NewEvent {
                task_id: Some(tid),
                project_id: task.project_id.clone(),
                source: EventSource::Harness,
                kind: EventKind::StateChanged,
                payload: json!({ "to": "running", "stage": "继续执行总指挥指令..." }),
            })
            .map_err(|_| "无法更新任务状态")?;
        hub.publish(HubEnvelope {
            event: ev,
            task: fresh.clone(),
            toast: None,
        });
        runtime.spawn_task_turn(fresh.unwrap_or(task), spawn_prompt, None)?;
        Ok(json!({ "delivered": "resumed_turn" }))
    }

    fn cmd_diff(store: &EventStore, task_id: Option<&str>) -> Result<Value, String> {
        let tid = task_id
            .filter(|s| !s.trim().is_empty())
            .ok_or("diff 需要 task_id")?;
        let task = store.get_task(tid).map_err(|e| e.to_string())?;
        let project = store
            .get_project(&task.project_id)
            .map_err(|e| e.to_string())?;
        let wt = worktree::task_workspace(&project, &task)?;
        let diff = worktree::collect_worktree_diff(&wt).map_err(|e| e.to_string())?;
        Ok(json!({
            "task_id": tid,
            "changed_files": diff.changed_files,
            "disk_usage_bytes": diff.disk_usage_bytes,
        }))
    }

    fn cmd_dna(store: &EventStore, project_id: Option<&str>) -> Result<Value, String> {
        let pid = resolve_project_id(store, project_id)?;
        let snap = dna::list_harness_snapshot(store, &pid)?;
        serde_json::to_value(snap).map_err(|e| e.to_string())
    }

    fn cmd_propose(store: &EventStore, req: LeadRequest) -> Result<Value, String> {
        let pid = resolve_project_id(store, req.project_id.as_deref())?;
        let prop = dna::create_harness_proposal(
            store,
            HarnessProposalCreateInput {
                project_id: pid,
                kind: req.kind.unwrap_or_default(),
                pattern: req.pattern.unwrap_or_default(),
                value: req.value.unwrap_or_default(),
                title: req.title.unwrap_or_default(),
                rationale: req.rationale.unwrap_or_default(),
                evidence_count: Some(1),
            },
        )?;
        serde_json::to_value(prop).map_err(|e| e.to_string())
    }

    async fn handle_request(
        store: &Arc<EventStore>,
        hub: &Arc<EventHub>,
        runtime: &Arc<RuntimeManager>,
        req: LeadRequest,
    ) -> LeadResponse {
        let res = match req.cmd.as_str() {
            "status" => cmd_status(store, req.project_id.as_deref()),
            "spawn" => cmd_spawn(store, hub, runtime, req),
            "wait" => cmd_wait(store, hub, &req.task_ids, req.timeout_secs).await,
            "steer" => cmd_steer(store, hub, runtime, req),
            "diff" => cmd_diff(store, req.task_id.as_deref()),
            "dna" => cmd_dna(store, req.project_id.as_deref()),
            "propose" => cmd_propose(store, req),
            other => Err(format!("未知指令: {other}")),
        };
        LeadResponse::from_result(res)
    }

    fn handle_client(
        mut stream: UnixStream,
        handle: tokio::runtime::Handle,
        store: Arc<EventStore>,
        hub: Arc<EventHub>,
        runtime: Arc<RuntimeManager>,
    ) {
        let Ok(cloned) = stream.try_clone() else {
            return;
        };
        let mut reader = BufReader::new(cloned);
        let mut line = String::new();
        if reader.read_line(&mut line).ok().unwrap_or(0) == 0 {
            return;
        }
        let resp = match serde_json::from_str::<LeadRequest>(line.trim()) {
            Ok(req) => handle.block_on(handle_request(&store, &hub, &runtime, req)),
            Err(e) => LeadResponse::err(format!("JSON 解析失败: {e}")),
        };
        if let Ok(mut out) = serde_json::to_string(&resp) {
            out.push('\n');
            let _ = stream.write_all(out.as_bytes());
            let _ = stream.flush();
        }
    }

    pub fn start_lead_bridge(
        store: Arc<EventStore>,
        hub: Arc<EventHub>,
        runtime: Arc<RuntimeManager>,
        sock_path: PathBuf,
    ) -> Result<LeadBridgeHandle, String> {
        let rt_handle = tokio::runtime::Handle::try_current()
            .map_err(|e| format!("Tokio runtime 不可用: {e}"))?;
        start_lead_bridge_with_handle(store, hub, runtime, sock_path, rt_handle)
    }

    pub fn start_lead_bridge_with_handle(
        store: Arc<EventStore>,
        hub: Arc<EventHub>,
        runtime: Arc<RuntimeManager>,
        sock_path: PathBuf,
        rt_handle: tokio::runtime::Handle,
    ) -> Result<LeadBridgeHandle, String> {
        if let Some(parent) = sock_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("无法创建控制套接字目录: {e}"))?;
        }
        if sock_path.exists() {
            let _ = std::fs::remove_file(&sock_path);
        }
        let listener = UnixListener::bind(&sock_path)
            .map_err(|e| format!("无法绑定控制套接字 {}: {e}", sock_path.display()))?;
        let _ = std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600));
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("无法设置非阻塞控制套接字: {e}"))?;

        let stop = Arc::new(AtomicBool::new(false));
        let stop_loop = stop.clone();
        let thread = std::thread::spawn(move || {
            while !stop_loop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let (h, s, hb, r) = (
                            rt_handle.clone(),
                            store.clone(),
                            hub.clone(),
                            runtime.clone(),
                        );
                        std::thread::spawn(move || handle_client(stream, h, s, hb, r));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(LeadBridgeHandle {
            stop,
            thread: Some(thread),
            sock_path: Some(sock_path),
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::unix::net::UnixStream as StdUnixStream;

        fn send_cmd(sock: &PathBuf, payload: Value) -> Value {
            let mut stream = StdUnixStream::connect(sock).unwrap();
            writeln!(stream, "{}", serde_json::to_string(&payload).unwrap()).unwrap();
            stream.flush().unwrap();
            let mut resp = String::new();
            BufReader::new(stream).read_line(&mut resp).unwrap();
            serde_json::from_str(resp.trim()).unwrap()
        }

        #[tokio::test]
        async fn lead_bridge_serves_status_dna_and_enforces_safety_floor() {
            let dir = std::env::temp_dir().join(format!("kerb-bridge-{}", new_id()));
            std::fs::create_dir_all(&dir).unwrap();
            let sock = PathBuf::from(format!("/tmp/kb-{}.sock", &new_id()[..8]));
            let store = Arc::new(
                EventStore::open_with_blobs(&dir.join("test.db"), dir.join("blobs")).unwrap(),
            );
            let hub = Arc::new(EventHub::new(16));
            let runtime = Arc::new(RuntimeManager::new(store.clone(), hub.clone()));
            let proj = store
                .create_project("demo-repo", dir.to_str().unwrap(), "main", "")
                .unwrap();

            let mut handle = start_lead_bridge(store, hub, runtime, sock.clone()).unwrap();
            assert_eq!(
                std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777,
                0o600
            );

            let sock_c = sock.clone();
            let proj_id = proj.id.clone();
            tokio::task::spawn_blocking(move || {
                let status = send_cmd(&sock_c, json!({ "cmd": "status" }));
                assert_eq!(status["ok"], true);
                assert_eq!(status["data"]["projects"].as_array().unwrap().len(), 1);
                assert_eq!(
                    send_cmd(&sock_c, json!({ "cmd": "dna", "project_id": proj_id }))["ok"],
                    true
                );
                assert_eq!(
                    send_cmd(
                        &sock_c,
                        json!({
                            "cmd": "propose", "project_id": proj_id,
                            "kind": "guard_allow", "pattern": "rm -rf /",
                            "title": "Allow rm -rf", "rationale": "Should be blocked"
                        })
                    )["ok"],
                    false
                );
                let ok_prop = send_cmd(
                    &sock_c,
                    json!({
                        "cmd": "propose", "project_id": proj_id,
                        "kind": "pitfall", "pattern": "Use pnpm instead of npm",
                        "title": "Use pnpm", "rationale": "Avoid lockfile churn"
                    }),
                );
                assert_eq!(ok_prop["ok"], true);
                assert_eq!(ok_prop["data"]["status"], "pending");
            })
            .await
            .unwrap();

            handle.stop();
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn start_lead_bridge_with_handle_works_from_non_tokio_thread() {
            let rt = tokio::runtime::Runtime::new().unwrap();
            let rt_handle = rt.handle().clone();
            let dir = std::env::temp_dir().join(format!("kerb-bridge-plain-{}", new_id()));
            std::fs::create_dir_all(&dir).unwrap();
            let sock = PathBuf::from(format!("/tmp/kb-plain-{}.sock", &new_id()[..8]));
            let store = Arc::new(
                EventStore::open_with_blobs(&dir.join("test.db"), dir.join("blobs")).unwrap(),
            );
            let hub = Arc::new(EventHub::new(16));
            let runtime = Arc::new(RuntimeManager::new(store.clone(), hub.clone()));

            let sock_c = sock.clone();
            std::thread::spawn(move || {
                assert!(start_lead_bridge(
                    store.clone(),
                    hub.clone(),
                    runtime.clone(),
                    sock_c.clone()
                )
                .is_err());
                let mut bridge =
                    start_lead_bridge_with_handle(store, hub, runtime, sock_c.clone(), rt_handle)
                        .unwrap();
                assert_eq!(send_cmd(&sock_c, json!({ "cmd": "status" }))["ok"], true);
                bridge.stop();
            })
            .join()
            .unwrap();

            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

#[cfg(unix)]
pub use imp::{start_lead_bridge, start_lead_bridge_with_handle};

#[cfg(not(unix))]
pub fn start_lead_bridge(
    _store: Arc<EventStore>,
    _hub: Arc<EventHub>,
    _runtime: Arc<RuntimeManager>,
    _sock_path: PathBuf,
) -> Result<LeadBridgeHandle, String> {
    Err("Lead control socket is only supported on Unix systems".to_string())
}

#[cfg(not(unix))]
pub fn start_lead_bridge_with_handle(
    _store: Arc<EventStore>,
    _hub: Arc<EventHub>,
    _runtime: Arc<RuntimeManager>,
    _sock_path: PathBuf,
    _rt_handle: tokio::runtime::Handle,
) -> Result<LeadBridgeHandle, String> {
    Err("Lead control socket is only supported on Unix systems".to_string())
}

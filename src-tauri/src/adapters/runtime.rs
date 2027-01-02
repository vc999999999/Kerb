//! Manages active headless task turns across registered `AgentAdapter` implementations
//! (`opencode`, `claude_code`, `codex`), plus permission oneshot waiters, Vault Guard
//! task-scoped approvals, and cancellation.

use crate::adapters::{
    claude_code::ClaudeCodeAdapter,
    codex::CodexAdapter,
    cursor::CursorAdapter,
    normalize_adapter_kind,
    opencode_acp::{AcpSpawnConfig, OpencodeAcpAdapter},
    pi_cli::PiAdapter,
    AdapterRunContext, AgentAdapter,
};
use crate::event_hub::EventHub;
use crate::protocol::{new_id, EventKind, EventSource, HubEnvelope, NewEvent, Task, TaskState};
use crate::security::vault_guard;
use crate::store::EventStore;
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot};

type ActiveTasks = Arc<Mutex<HashMap<String, ActiveTurn>>>;

/// A capability scoped to a single in-flight SQL command, never to a task history.
#[derive(Clone, Default)]
pub struct Sampling(Arc<Mutex<Option<(String, String)>>>);

impl Sampling {
    pub fn arm(&self, call_id: &str) -> String {
        let token = new_id();
        *self.0.lock().unwrap() = Some((call_id.to_owned(), token.clone()));
        token
    }

    pub fn finish(&self, call_id: &str) -> Option<String> {
        let mut current = self.0.lock().unwrap();
        if current.as_ref().is_some_and(|(id, _)| id == call_id) {
            return current.take().map(|(_, token)| token);
        }
        None
    }
}

struct ActiveTurn {
    sampling: Sampling,
    cancel: mpsc::Sender<()>,
    steer: Option<mpsc::Sender<String>>,
    cwd: std::path::PathBuf,
    cancelling: bool,
}

struct TurnGuard {
    active: ActiveTasks,
    id: String,
}

impl Drop for TurnGuard {
    fn drop(&mut self) {
        self.active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
    }
}

fn ensure_squad_live(store: &EventStore, task: &Task) -> Result<(), String> {
    let parent = match (task.squad_role.as_deref(), task.parent_task_id.as_deref()) {
        (None, None) => return Ok(()),
        (Some("lead"), None) => task.id.as_str(),
        (Some("engineer" | "reviewer"), Some(id)) => id,
        _ => return Err("小队成员身份无效".into()),
    };
    let lead = store.get_task(parent).map_err(|e| e.to_string())?;
    if lead.squad_role.as_deref() != Some("lead")
        || lead.parent_task_id.is_some()
        || lead.project_id != task.project_id
        || lead.state.is_hidden_archive()
        || matches!(lead.squad_phase.as_deref(), None | Some("stopped"))
    {
        return Err("小队已停止或不可用".into());
    }
    Ok(())
}

fn report_failure(store: &EventStore, hub: &EventHub, task: &Task, reason: &str) {
    // Adapters can have already emitted a richer Error, or the user cancelled this turn.
    if let Ok(current) = store.get_task(&task.id) {
        if current.state == TaskState::Failed || current.state.is_hidden_archive() {
            return;
        }
    }
    let result = store.append_event(NewEvent {
        task_id: Some(task.id.clone()),
        project_id: task.project_id.clone(),
        source: EventSource::Harness,
        kind: EventKind::Error,
        payload: json!({"card_id":new_id(), "kind":"error", "summary":reason,
            "actions":[{"id":"retry","label":"重试","key":"Y","style":"primary"},
                       {"id":"dismiss","label":"暂缓","key":"N","style":"ghost"}]}),
    });
    match result {
        Ok((event, updated)) => {
            super::turn::record_turn_failure_dna(store, task, reason);
            let toast = crate::attention::evaluate_toast(&event, updated.as_ref());
            hub.publish(HubEnvelope {
                event: event.clone(),
                task: updated.clone(),
                toast,
            });
            crate::coordinator::report_task_transition(store, hub, &event, updated.as_ref());
        }
        Err(e) => eprintln!(
            "Cannot persist runtime failure for {}: {reason} ({e})",
            task.id
        ),
    }
}

pub struct RuntimeManager {
    store: Arc<EventStore>,
    hub: Arc<EventHub>,
    adapters: HashMap<&'static str, Arc<dyn AgentAdapter>>,
    active_tasks: ActiveTasks,
    pending_decisions: Arc<Mutex<HashMap<String, oneshot::Sender<Option<String>>>>>,
    vault_approvals: Arc<vault_guard::VaultApprovals>,
}

impl RuntimeManager {
    pub fn new(store: Arc<EventStore>, hub: Arc<EventHub>) -> Self {
        let mut adapters: HashMap<&'static str, Arc<dyn AgentAdapter>> = HashMap::new();
        let opencode: Arc<dyn AgentAdapter> = Arc::new(OpencodeAcpAdapter);
        let claude: Arc<dyn AgentAdapter> = Arc::new(ClaudeCodeAdapter);
        let codex: Arc<dyn AgentAdapter> = Arc::new(CodexAdapter);
        let cursor: Arc<dyn AgentAdapter> = Arc::new(CursorAdapter);
        let pi: Arc<dyn AgentAdapter> = Arc::new(PiAdapter);
        adapters.insert(opencode.kind(), opencode);
        adapters.insert(claude.kind(), claude);
        adapters.insert(codex.kind(), codex);
        adapters.insert(cursor.kind(), cursor);
        adapters.insert(pi.kind(), pi);

        Self {
            store,
            hub,
            adapters,
            active_tasks: Arc::new(Mutex::new(HashMap::new())),
            pending_decisions: Arc::new(Mutex::new(HashMap::new())),
            vault_approvals: Arc::new(vault_guard::VaultApprovals::default()),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_test_adapter(
        store: Arc<EventStore>,
        hub: Arc<EventHub>,
        adapter: Arc<dyn AgentAdapter>,
    ) -> Self {
        let mut manager = Self::new(store, hub);
        manager.adapters.insert(adapter.kind(), adapter);
        manager
    }

    pub fn adapter(&self, kind: &str) -> Option<Arc<dyn AgentAdapter>> {
        match kind.trim().to_ascii_lowercase().as_str() {
            "opencode" | "claude" | "claude_code" | "claude-code" | "codex" | "cursor"
            | "cursor-agent" | "cursor_agent" | "pi" => {
                self.adapters.get(normalize_adapter_kind(kind)).cloned()
            }
            _ => None,
        }
    }

    pub fn is_task_running(&self, task_id: &str) -> bool {
        self.active_tasks
            .lock()
            .map(|m| m.contains_key(task_id))
            .unwrap_or(true)
    }

    pub async fn wait_until_stopped(
        &self,
        task_id: &str,
        timeout: std::time::Duration,
        err_msg: &str,
    ) -> Result<(), String> {
        let deadline = tokio::time::Instant::now() + timeout;
        while self.is_task_running(task_id) {
            if tokio::time::Instant::now() >= deadline {
                return Err(err_msg.to_string());
            }
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
        }
        Ok(())
    }

    pub fn allow_vault_rule_for_task(&self, task_id: &str, rule_key: &str) {
        self.vault_approvals.allow_for_task(task_id, rule_key);
    }

    pub fn spawn_task_turn(
        &self,
        task: Task,
        prompt: String,
        spawn_override: Option<AcpSpawnConfig>,
    ) -> Result<(), String> {
        self.store.require_live()?;
        if task.state.is_hidden_archive() {
            return Err("任务已归档".into());
        }
        let task_id = task.id.clone();
        let wt = crate::worktree::expand_tilde(&task.worktree_path);
        let cwd = wt.canonicalize().unwrap_or_else(|_| wt.clone());
        let (cancel_tx, cancel_rx) = mpsc::channel(1);
        let (steer_tx, steer_rx) = mpsc::channel(8);
        let supports_live_steer = normalize_adapter_kind(&task.adapter_kind) == "codex";
        let sampling = Sampling::default();
        {
            let mut map = self.active_tasks.lock().map_err(|_| "任务注册表不可用")?;
            if map.contains_key(&task_id) {
                return Err("任务已在运行或正在退出".into());
            }
            if map.values().any(|v| v.cwd == cwd) {
                drop(map);
                let err = "工作目录仍被其他任务占用";
                report_failure(&self.store, &self.hub, &task, err);
                return Err(err.into());
            }
            map.insert(
                task_id.clone(),
                ActiveTurn {
                    cancel: cancel_tx,
                    steer: supports_live_steer.then_some(steer_tx),
                    sampling: sampling.clone(),
                    cwd,
                    cancelling: false,
                },
            );
        }
        let guard = TurnGuard {
            active: self.active_tasks.clone(),
            id: task_id,
        };
        // Register first: a racing stop either sees and cancels this turn or
        // has already committed 'stopped'. Drop the guard on every rejection.
        ensure_squad_live(&self.store, &task)?;
        let prepare = || -> Result<_, String> {
            let adapter = self.adapter(&task.adapter_kind).ok_or("不支持的适配器")?;
            if task.squad_role.is_some() && !matches!(adapter.kind(), "claude_code" | "codex") {
                return Err("小队权限目前仅支持 Claude Code 和 Codex".into());
            }
            let handle = tokio::runtime::Handle::try_current().map_err(|e| e.to_string())?;
            if let Some(spawn) = spawn_override {
                return Ok((handle, adapter, spawn));
            }
            let project = self
                .store
                .get_project(&task.project_id)
                .map_err(|e| e.to_string())?;
            let wt = crate::worktree::task_workspace(&project, &task)?;
            let settings = self.store.get_global_settings();
            if settings.macos_sandbox_enabled
                && (!cfg!(target_os = "macos")
                    || !std::path::Path::new("/usr/bin/sandbox-exec").is_file())
            {
                return Err("已启用的 macOS 沙盒不可用".into());
            }
            let bin = adapter
                .probe_binary(settings.adapter_bin(adapter.kind()))
                .ok_or_else(|| format!("未找到可执行的 {} CLI", adapter.kind()))?;
            let spawn = adapter.build_spawn(
                bin,
                wt,
                &prompt,
                task.session_id.as_deref(),
                &task.project_id,
                &settings,
            );
            Ok((handle, adapter, spawn))
        };
        let (handle, adapter, initial_spawn) =
            prepare().inspect_err(|err| report_failure(&self.store, &self.hub, &task, err))?;
        let monitor_task = task.clone();
        let store = self.store.clone();
        let hub = self.hub.clone();
        let active_tasks = self.active_tasks.clone();
        let pending_decisions = self.pending_decisions.clone();
        let vault_approvals = self.vault_approvals.clone();
        let max_rework =
            crate::harness::verify_gate::project_verify_max_rework(&self.store, &task.project_id);
        let initial_cwd = initial_spawn.cwd.clone();
        handle.spawn(async move {
            let _guard = guard;
            let mut cur_task = task;
            let mut cur_prompt = prompt;
            let mut cur_spawn = initial_spawn;
            let mut cur_cancel_rx = cancel_rx;
            let mut cur_steer_rx = steer_rx;
            let mut cur_sampling = sampling;
            let mut rework_remaining = max_rework;
            let mut rework_round: u8 = 0;

            let failure = loop {
                if cur_cancel_rx.try_recv().is_ok() || ensure_squad_live(&store, &cur_task).is_err() {
                    break None;
                }
                let ctx = AdapterRunContext {
                    task: cur_task.clone(),
                    prompt: cur_prompt.clone(),
                    spawn: cur_spawn.clone(),
                    store: store.clone(),
                    hub: hub.clone(),
                    pending_decisions: pending_decisions.clone(),
                    vault_approvals: vault_approvals.clone(),
                    sampling: cur_sampling.clone(),
                    cancel_rx: cur_cancel_rx,
                    steer_rx: cur_steer_rx,
                    verify_rework_remaining: rework_remaining,
                    verify_rework_round: rework_round,
                };
                let adapter_cloned = adapter.clone();
                // Await a separate Tokio task so an adapter panic cannot bypass cleanup.
                let result =
                    super::process::run_reaped(async move { adapter_cloned.run_turn(ctx).await }).await;
                match result {
                    Ok(Ok(outcome)) => {
                        if let Some(next_prompt) = outcome.rework_prompt {
                            if rework_remaining > 0 {
                                rework_remaining -= 1;
                                rework_round = rework_round.saturating_add(1);
                                crate::harness::dna::record_task_outcome(
                                    &store,
                                    &cur_task,
                                    "rework",
                                    &[],
                                );
                                if let Ok(fresh) = store.get_task(&cur_task.id) {
                                    cur_task = fresh;
                                }
                                let (new_cancel_tx, new_cancel_rx) = mpsc::channel(1);
                                let (new_steer_tx, new_steer_rx) = mpsc::channel(8);
                                let new_sampling = Sampling::default();
                                if let Ok(mut map) = active_tasks.lock() {
                                    if let Some(active) = map.get_mut(&cur_task.id) {
                                        if active.cancelling {
                                            break None;
                                        }
                                        active.cancel = new_cancel_tx;
                                        active.steer = supports_live_steer.then_some(new_steer_tx);
                                        active.sampling = new_sampling.clone();
                                    }
                                }
                                cur_cancel_rx = new_cancel_rx;
                                cur_steer_rx = new_steer_rx;
                                cur_sampling = new_sampling;
                                cur_prompt = next_prompt;
                                let settings = store.get_global_settings();
                                if let Some(bin) =
                                    adapter.probe_binary(settings.adapter_bin(adapter.kind()))
                                {
                                    cur_spawn = adapter.build_spawn(
                                        bin,
                                        initial_cwd.clone(),
                                        &cur_prompt,
                                        cur_task.session_id.as_deref(),
                                        &cur_task.project_id,
                                        &settings,
                                    );
                                }
                                if let Ok((ev, updated)) = store.append_event(NewEvent {
                                    task_id: Some(cur_task.id.clone()),
                                    project_id: cur_task.project_id.clone(),
                                    source: EventSource::Harness,
                                    kind: EventKind::StateChanged,
                                    payload: json!({
                                        "to": "running",
                                        "stage": format!(
                                            "Verify Gate 未通过，自动返工 ({rework_round}/{max_rework})..."
                                        )
                                    }),
                                }) {
                                    hub.publish(HubEnvelope {
                                        event: ev,
                                        task: updated,
                                        toast: None,
                                    });
                                }
                                continue;
                            }
                        }
                        break None;
                    }
                    Ok(Err(err)) => break Some(err),
                    Err(err) => break Some(format!("适配器异常终止: {err}")),
                }
            };
            if let Some(err) = failure {
                report_failure(&store, &hub, &monitor_task, &err);
            }
        });
        Ok(())
    }

    pub fn is_waiting_for_decision(&self, card_id: &str) -> bool {
        self.pending_decisions
            .lock()
            .is_ok_and(|pending| pending.contains_key(card_id))
    }

    /// Wakes a waiting ACP `session/request_permission` request with the user's selected option.
    pub fn resolve_decision(&self, card_id: &str, action_id: &str) -> bool {
        let sender = self
            .pending_decisions
            .lock()
            .ok()
            .and_then(|mut map| map.remove(card_id));
        if let Some(tx) = sender {
            let outcome = if action_id == "cancel" {
                None
            } else {
                Some(action_id.to_string())
            };
            tx.send(outcome).is_ok()
        } else {
            false
        }
    }

    pub fn cancel_slow_query(&self, task_id: &str, token: &str) -> Result<(), String> {
        let mut active = self.active_tasks.lock().map_err(|_| "任务注册表不可用")?;
        let turn = active.get_mut(task_id).ok_or("查询已经结束")?;
        let mut current = turn.sampling.0.lock().map_err(|_| "查询状态不可用")?;
        if turn.cancelling || !current.as_ref().is_some_and(|(_, id)| id == token) {
            return Err("慢查询已结束或已切换".into());
        }
        turn.cancel.try_send(()).map_err(|_| "查询已经结束")?;
        turn.cancelling = true;
        *current = None;
        Ok(())
    }

    /// Injects a mid-turn instruction directly into a running adapter that supports live steer.
    /// Returns `Ok(true)` if delivered live, or `Ok(false)` if caller should queue it instead.
    pub fn steer_running_task(&self, task_id: &str, body: String) -> Result<bool, String> {
        let map = self.active_tasks.lock().map_err(|_| "任务注册表不可用")?;
        let Some(turn) = map.get(task_id) else {
            return Ok(false);
        };
        if turn.cancelling {
            return Ok(false);
        }
        let Some(tx) = &turn.steer else {
            return Ok(false);
        };
        match tx.try_send(body) {
            Ok(()) => Ok(true),
            Err(mpsc::error::TrySendError::Full(_)) => Err("当前纠偏队列已满，请稍后再试".into()),
            Err(mpsc::error::TrySendError::Closed(_)) => Ok(false),
        }
    }

    pub fn cancel_task(&self, task_id: &str) -> bool {
        let Ok(mut map) = self.active_tasks.lock() else {
            return false;
        };
        let Some(active) = map.get_mut(task_id) else {
            return false;
        };
        if active.cancelling {
            return false;
        }
        // Between verify/rework turns the old receiver may already be closed.
        // Still latch cancellation so a new receiver cannot replace it.
        active.cancelling = true;
        let _ = active.cancel.try_send(());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::TurnOutcome;
    use crate::protocol::GlobalSettings;
    use std::path::PathBuf;
    use std::time::Duration;

    fn squad_fixture() -> (RuntimeManager, Task, Task, PathBuf) {
        let dir = std::env::temp_dir().join(format!("kerb-rt-squad-{}", new_id()));
        let store =
            Arc::new(EventStore::open_with_blobs(&dir.join("test.db"), dir.join("blobs")).unwrap());
        let mut settings = store.get_global_settings();
        settings.permission_policy = "bypass".into();
        store.save_global_settings(&settings).unwrap();
        let project = store
            .create_project("squad", dir.to_str().unwrap(), "main", "")
            .unwrap();
        let insert = |adapter, parent, role, phase| {
            store
                .insert_task_row_squad(
                    &project.id,
                    role,
                    TaskState::Running,
                    "running",
                    dir.to_str().unwrap(),
                    "main",
                    adapter,
                    None,
                    1 << 30,
                    30,
                    3,
                    0,
                    parent,
                    Some(role),
                    None,
                    phase,
                )
                .unwrap()
        };
        let lead = insert("claude_code", None, "lead", Some("executing"));
        let child = insert("codex", Some(&lead.id), "engineer", None);
        (
            RuntimeManager::new(store, Arc::new(EventHub::new(32))),
            lead,
            child,
            dir,
        )
    }

    #[tokio::test]
    async fn squad_rejection_releases_registration_even_for_stale_turns() {
        let (runtime, lead, child, dir) = squad_fixture();
        let mut unsupported = child.clone();
        unsupported.adapter_kind = "pi".into();
        assert!(runtime
            .spawn_task_turn(unsupported, "run".into(), None)
            .unwrap_err()
            .contains("Claude"));
        assert!(!runtime.is_task_running(&child.id));
        assert!(runtime
            .store
            .set_squad_phase(&lead.id, "executing", "stopped")
            .unwrap());
        for task in [lead, child] {
            let err = runtime
                .spawn_task_turn(task.clone(), "retry".into(), None)
                .unwrap_err();
            assert!(err.contains("停止"));
            assert!(!runtime.is_task_running(&task.id));
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn squad_edits_are_confined_to_engineer_worktree() {
        let (_runtime, lead, engineer, dir) = squad_fixture();
        let edit =
            |task, path: &str| vault_guard::inspect_squad(task, "Edit", None, &[path.into()], &dir);
        assert!(edit(&engineer, "src/main.rs").is_none());
        assert!(edit(&lead, "src/main.rs").unwrap().is_squad_denial());
        assert!(edit(&engineer, ".git/HEAD").unwrap().is_squad_denial());
        assert!(edit(&engineer, "../repo/file").unwrap().is_squad_denial());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn squad_native_denials_precede_bypass_and_wait_reaps_cli() {
        let (runtime, lead, engineer, dir) = squad_fixture();
        let reviewer = runtime
            .store
            .insert_task_row_squad(
                &lead.project_id,
                "review",
                TaskState::Running,
                "running",
                &lead.worktree_path,
                "main",
                "codex",
                None,
                1 << 30,
                30,
                3,
                0,
                Some(&lead.id),
                Some("reviewer"),
                None,
                None,
            )
            .unwrap();
        let mock = dir.join("guard.mjs");
        std::fs::write(&mock, r#"
import assert from 'node:assert/strict';
import fs from 'node:fs';
import readline from 'node:readline';
const send = x => console.log(JSON.stringify(x));
const ready = () => fs.writeFileSync('ready', String(process.pid));
const params = {threadId:'t',turnId:'u',itemId:'i'};
const review = process.env.TEST_ROLE === 'reviewer';
for await (const line of readline.createInterface({input:process.stdin})) {
  const m = JSON.parse(line);
  if (m.method === 'initialize') send({id:1,result:{}});
  if (m.method === 'thread/start') {
    assert.equal(m.params.sandbox, review ? 'read-only' : 'workspace-write');
    send({id:2,result:{thread:{id:'t'},approvalPolicy:'untrusted',approvalsReviewer:'user',sandbox:{type:review ? 'readOnly' : 'workspaceWrite'}}});
  }
  if (m.method === 'turn/start') {
    send({id:3,result:{turn:{id:'u'}}});
    send({id:9,method:'item/commandExecution/requestApproval',params:{...params,command:review ? 'kerb-ctl diff lead' : 'git push'}});
  }
  if (m.id === 9) {
    assert.equal(m.result.decision,review ? 'accept' : 'decline');
    ready();
  }
  if (m.type === 'control_request') {
    assert(!process.argv.includes('bypassPermissions'));
    assert(process.argv.includes('Read,Glob,Grep,Bash'));
    assert(m.request.hooks.PreToolUse.length);
    send({type:'control_response',response:{subtype:'success',request_id:m.request_id}});
  }
  if (m.type === 'user') {
    assert.equal(m.message.content, 'inspect');
    send({type:'control_request',request_id:'hook',request:{subtype:'hook_callback',callback_id:'kerb-guard',
      input:{hook_event_name:'PreToolUse',tool_name:'Bash',tool_input:{command:'touch forbidden'}}}});
  }
  if (m.response?.request_id === 'hook') {
    assert.equal(m.response.response.hookSpecificOutput.permissionDecision,'deny');
    send({type:'control_request',request_id:'read',request:{subtype:'can_use_tool',tool_name:'Bash',input:{command:'kerb-ctl status'}}});
  }
  if (m.response?.request_id === 'read') {
    assert.equal(m.response.response.behavior,'allow');
    ready();
  }
}
"#).unwrap();
        for task in [lead, engineer, reviewer] {
            let mut spawn = AcpSpawnConfig {
                program: "node".into(),
                cwd: dir.clone(),
                args: vec![mock.to_string_lossy().into_owned()],
                env: vec![("TEST_ROLE".into(), task.squad_role.clone().unwrap())],
            };
            if task.adapter_kind == "claude_code" {
                spawn.args.extend(
                    ["--permission-mode", "bypassPermissions", "--", "inspect"].map(str::to_owned),
                );
            }
            runtime.allow_vault_rule_for_task(&task.id, "squad:engineer");
            runtime
                .spawn_task_turn(task.clone(), "inspect".into(), Some(spawn))
                .unwrap();
            let ready = dir.join("ready");
            tokio::time::timeout(Duration::from_secs(5), async {
                while !ready.exists() && runtime.is_task_running(&task.id) {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("{} mock CLI timed out", task.adapter_kind));
            assert!(ready.exists(), "{}", task.adapter_kind);
            assert!(runtime.cancel_task(&task.id));
            runtime
                .wait_until_stopped(&task.id, Duration::from_secs(5), "still active")
                .await
                .unwrap();
            let pid = std::fs::read_to_string(&ready)
                .unwrap()
                .parse::<i32>()
                .unwrap();
            assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
            assert_eq!(
                std::io::Error::last_os_error().raw_os_error(),
                Some(libc::ESRCH)
            );
            std::fs::remove_file(ready).unwrap();
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    struct PanickingAdapter;

    #[async_trait::async_trait]
    impl AgentAdapter for PanickingAdapter {
        fn kind(&self) -> &'static str {
            "codex"
        }

        fn probe_binary(&self, _override_path: Option<&str>) -> Option<PathBuf> {
            None
        }

        fn build_spawn(
            &self,
            binary: PathBuf,
            worktree_path: PathBuf,
            _prompt: &str,
            _session_id: Option<&str>,
            _project_id: &str,
            _settings: &GlobalSettings,
        ) -> AcpSpawnConfig {
            AcpSpawnConfig {
                program: binary,
                args: Vec::new(),
                cwd: worktree_path,
                env: Vec::new(),
            }
        }

        async fn run_turn(&self, _ctx: AdapterRunContext) -> Result<TurnOutcome, String> {
            panic!("boom");
        }
    }

    #[tokio::test]
    async fn adapter_panic_is_reported_once_and_releases_active_slot() {
        let dir = std::env::temp_dir().join(format!("kerb-rt-panic-{}", new_id()));
        let store =
            Arc::new(EventStore::open_with_blobs(&dir.join("test.db"), dir.join("blobs")).unwrap());
        let hub = Arc::new(EventHub::new(32));
        let mut rx = hub.subscribe();
        let runtime = RuntimeManager::with_test_adapter(
            store.clone(),
            hub.clone(),
            Arc::new(PanickingAdapter),
        );
        let project = store
            .create_project("test", dir.to_str().unwrap(), "main", "")
            .unwrap();
        let task = store
            .insert_task_row_full(
                &project.id,
                "Panic Task",
                TaskState::Running,
                "running",
                dir.to_str().unwrap(),
                "main",
                "codex",
                None,
                1 << 30,
                10,
                3,
                0,
            )
            .unwrap();

        runtime
            .spawn_task_turn(
                task.clone(),
                "trigger panic".into(),
                Some(AcpSpawnConfig {
                    program: PathBuf::from("/usr/bin/false"),
                    args: Vec::new(),
                    cwd: dir.clone(),
                    env: Vec::new(),
                }),
            )
            .unwrap();

        tokio::time::timeout(Duration::from_secs(5), async {
            while runtime.is_task_running(&task.id) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("panic guard should release active slot");

        assert!(!runtime.is_task_running(&task.id));
        let detail = store.get_task_detail(&task.id).unwrap();
        assert_eq!(detail.task.state, TaskState::Failed);
        let stored_errors: Vec<_> = detail
            .events
            .iter()
            .filter(|e| e.kind == EventKind::Error)
            .collect();
        assert_eq!(stored_errors.len(), 1);
        assert!(stored_errors[0]
            .payload
            .get("summary")
            .and_then(|v| v.as_str())
            .is_some_and(|s| s.contains("适配器异常终止")));

        let hub_errors: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok())
            .filter(|e| e.event.kind == EventKind::Error)
            .collect();
        assert_eq!(hub_errors.len(), 1);
        assert!(hub_errors[0].toast.is_some());

        drop(runtime);
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn cancel_slow_query_rejects_stale_token_and_idle_task() {
        let dir = std::env::temp_dir().join(format!("kerb-rt-sample-{}", new_id()));
        let store =
            Arc::new(EventStore::open_with_blobs(&dir.join("test.db"), dir.join("blobs")).unwrap());
        let hub = Arc::new(EventHub::new(32));
        let runtime = RuntimeManager::new(store.clone(), hub);
        let project = store
            .create_project("test", dir.to_str().unwrap(), "main", "")
            .unwrap();
        let task = store
            .insert_task_row_full(
                &project.id,
                "Idle Task",
                TaskState::Done,
                "done",
                dir.to_str().unwrap(),
                "main",
                "codex",
                None,
                1 << 30,
                10,
                3,
                0,
            )
            .unwrap();

        assert!(runtime.cancel_slow_query(&task.id, "stale-token").is_err());
        assert_eq!(store.get_task(&task.id).unwrap().state, TaskState::Done);

        let sampling = Sampling::default();
        let tok1 = sampling.arm("c1");
        let tok2 = sampling.arm("c2");
        assert!(sampling.finish("c1").is_none());
        assert_eq!(sampling.finish("c2").as_deref(), Some(tok2.as_str()));
        assert_ne!(tok1, tok2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    struct VerifyReworkAdapter {
        calls: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl AgentAdapter for VerifyReworkAdapter {
        fn kind(&self) -> &'static str {
            "codex"
        }

        fn probe_binary(&self, _override_path: Option<&str>) -> Option<PathBuf> {
            None
        }

        fn build_spawn(
            &self,
            binary: PathBuf,
            worktree_path: PathBuf,
            _prompt: &str,
            _session_id: Option<&str>,
            _project_id: &str,
            _settings: &GlobalSettings,
        ) -> AcpSpawnConfig {
            AcpSpawnConfig {
                program: binary,
                args: Vec::new(),
                cwd: worktree_path,
                env: Vec::new(),
            }
        }

        async fn run_turn(&self, ctx: AdapterRunContext) -> Result<TurnOutcome, String> {
            let n = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if n == 1 {
                assert!(ctx.prompt.contains("Kerb Verify Gate Failed"));
                assert!(ctx.prompt.contains("Auto-Rework 1"));
                std::fs::write(ctx.spawn.cwd.join("ok.txt"), "fixed").unwrap();
            }
            crate::harness::verify_gate::complete_turn_or_rework(
                &ctx.store,
                &ctx.hub,
                &ctx.task,
                &ctx.spawn.cwd,
                "done",
                ctx.verify_rework_remaining,
                ctx.verify_rework_round,
                None,
            )
            .await
        }
    }

    #[tokio::test]
    async fn verify_gate_triggers_bounded_auto_rework_until_pass() {
        let dir = std::env::temp_dir().join(format!("kerb-rt-gate-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store =
            Arc::new(EventStore::open_with_blobs(&dir.join("test.db"), dir.join("blobs")).unwrap());
        let hub = Arc::new(EventHub::new(32));
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let runtime = RuntimeManager::with_test_adapter(
            store.clone(),
            hub,
            Arc::new(VerifyReworkAdapter {
                calls: calls.clone(),
            }),
        );
        let project = store
            .create_project("gate-proj", dir.to_str().unwrap(), "main", "")
            .unwrap();
        crate::harness::dna::create_harness_rule(
            &store,
            crate::protocol::HarnessRuleCreateInput {
                project_id: project.id.clone(),
                kind: "verify_gate".into(),
                pattern: "test -f ok.txt".into(),
                value: "2".into(),
                source: Some("manual".into()),
            },
        )
        .unwrap();
        let task = store
            .insert_task_row_full(
                &project.id,
                "Gate Task",
                TaskState::Running,
                "running",
                dir.to_str().unwrap(),
                "main",
                "codex",
                None,
                1 << 30,
                30,
                3,
                0,
            )
            .unwrap();

        runtime
            .spawn_task_turn(
                task.clone(),
                "initial prompt".into(),
                Some(AcpSpawnConfig {
                    program: PathBuf::from("/usr/bin/false"),
                    args: Vec::new(),
                    cwd: dir.clone(),
                    env: Vec::new(),
                }),
            )
            .unwrap();

        tokio::time::timeout(Duration::from_secs(5), async {
            while runtime.is_task_running(&task.id) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("rework loop should finish");

        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        let detail = store.get_task_detail(&task.id).unwrap();
        let accept_events: Vec<_> = detail
            .events
            .iter()
            .filter(|e| e.kind == EventKind::AcceptanceReady)
            .collect();
        assert_eq!(accept_events.len(), 1);
        assert_eq!(accept_events[0].payload["test_status"], "passed");
        assert_eq!(
            accept_events[0].payload["verify_gate_report"]["passed"],
            true
        );

        drop(runtime);
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

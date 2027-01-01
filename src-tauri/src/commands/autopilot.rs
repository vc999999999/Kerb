//! One execution path for scheduled and manual Autopilots.
use crate::adapters::{opencode_acp::AcpSpawnConfig, runtime::RuntimeManager};
use crate::coordinator;
use crate::event_hub::EventHub;
use crate::protocol::{new_id, Autopilot, PlanTaskItem, Project, Task};
use crate::store::{AutopilotRunClaim, EventStore, StoreError};
use crate::worktree;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutopilotRunResult {
    pub outcome: String,
    #[serde(default)]
    pub task: Option<Task>,
    #[serde(default)]
    pub precheck_output: Option<String>,
}

/// A short synchronous claim protects the whole async run without holding a mutex across await.
/// The scoped guard releases the claim on success, error, cancellation or unwinding.
#[derive(Default)]
struct RunClaims {
    active: Mutex<HashSet<String>>,
}

struct RunClaim<'a> {
    claims: &'a RunClaims,
    id: String,
}

impl RunClaims {
    fn acquire(&self, id: &str) -> Result<Option<RunClaim<'_>>, String> {
        let mut active = self.active.lock().map_err(|_| "Autopilot 运行锁不可用")?;
        if !active.insert(id.to_owned()) {
            return Ok(None);
        }
        Ok(Some(RunClaim {
            claims: self,
            id: id.to_owned(),
        }))
    }
}

impl Drop for RunClaim<'_> {
    fn drop(&mut self) {
        self.claims
            .active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
    }
}

#[derive(Clone)]
struct DispatchReceipt {
    task_id: String,
    precheck_status: Option<&'static str>,
}

pub struct AutopilotRunner {
    store: Arc<EventStore>,
    hub: Arc<EventHub>,
    runtime: Arc<RuntimeManager>,
    claims: RunClaims,
    pending_records: Mutex<HashMap<String, DispatchReceipt>>,
}

impl AutopilotRunner {
    pub fn new(store: Arc<EventStore>, hub: Arc<EventHub>, runtime: Arc<RuntimeManager>) -> Self {
        Self {
            store,
            hub,
            runtime,
            claims: RunClaims::default(),
            pending_records: Mutex::new(HashMap::new()),
        }
    }

    pub async fn run_manual(&self, id: &str) -> Result<AutopilotRunResult, String> {
        self.run(id, None)
            .await?
            .ok_or_else(|| "该 Autopilot 正在执行，请稍后重试".into())
    }

    pub(crate) async fn run_scheduled(
        &self,
        due: &Autopilot,
    ) -> Result<Option<AutopilotRunResult>, String> {
        self.run(&due.id, Some(&due.next_run_at)).await
    }

    /// The due list is only a hint: a manual run or a toggle may have changed it.
    fn current(&self, id: &str, expected_due: Option<&str>) -> Result<Option<Autopilot>, String> {
        let ap = match self.store.get_autopilot(id) {
            Ok(ap) => ap,
            Err(StoreError::NotFound(_)) if expected_due.is_some() => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        if let Some(expected) = expected_due {
            if !ap.enabled || ap.next_run_at != expected {
                return Ok(None);
            }
            let next = chrono::DateTime::parse_from_rfc3339(&ap.next_run_at)
                .map_err(|e| format!("Autopilot 调度时间无效: {e}"))?;
            if next > chrono::Utc::now() {
                return Ok(None);
            }
        }
        if ap
            .last_task_id
            .as_deref()
            .is_some_and(|id| self.runtime.is_task_running(id))
        {
            if expected_due.is_some() {
                return Ok(None);
            }
            return Err("该 Autopilot 上一轮任务仍在运行中".into());
        }
        Ok(Some(ap))
    }

    fn still_current(
        &self,
        ap: &Autopilot,
        project: &Project,
        expected_due: Option<&str>,
    ) -> Result<bool, String> {
        let Some(current) = self.current(&ap.id, expected_due)? else {
            return Ok(false);
        };
        let now_project = self
            .store
            .get_project(&current.project_id)
            .map_err(|e| e.to_string())?;
        if current.project_id != ap.project_id
            || current.prompt != ap.prompt
            || current.name != ap.name
            || current.precheck_command != ap.precheck_command
            || current.adapter_override != ap.adapter_override
            || now_project.repo_path != project.repo_path
            || now_project.default_branch != project.default_branch
        {
            return Err("Autopilot 配置或项目工作目录已变化，请重新运行".into());
        }
        Ok(true)
    }

    /// A successful dispatch and its SQLite receipt are separate actions.
    /// Keep an unrecorded receipt in memory so this process retries bookkeeping,
    /// not the Agent, on the next wake.
    fn remember_dispatch(&self, id: &str, task_id: String, precheck_status: Option<&'static str>) {
        self.pending_records
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                id.to_owned(),
                DispatchReceipt {
                    task_id,
                    precheck_status,
                },
            );
    }

    /// Returns true if a prior dispatch receipt was found, even when it has now
    /// been persisted: that invocation is reserved for reconciliation.
    fn reconcile_pending_record(&self, id: &str) -> Result<bool, String> {
        let Some(receipt) = self
            .pending_records
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .cloned()
        else {
            return Ok(false);
        };
        match self
            .store
            .mark_autopilot_dispatched(id, &receipt.task_id, receipt.precheck_status)
        {
            Ok(()) | Err(StoreError::NotFound(_)) => {
                self.pending_records
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(id);
            }
            Err(error) => {
                return Err(format!(
                    "Autopilot 已派发任务 {}，运行记录尚未保存: {error}",
                    receipt.task_id
                ))
            }
        }
        Ok(true)
    }

    async fn run(
        &self,
        id: &str,
        expected_due: Option<&str>,
    ) -> Result<Option<AutopilotRunResult>, String> {
        self.store.require_live()?;
        let Some(_claim) = self.claims.acquire(id)? else {
            return Ok(None);
        };
        if self.reconcile_pending_record(id)? {
            return if expected_due.is_some() {
                Ok(None)
            } else {
                Err("Autopilot 上一轮已派发，已处理运行记录；如需再次运行，请重试".into())
            };
        }
        let Some(ap) = self.current(id, expected_due)? else {
            return Ok(None);
        };
        // Claim the round durably before anything is dispatched. A crash between dispatch
        // and bookkeeping then leaves a claim to recover from, not an expired schedule that
        // dispatches the same round a second time.
        let run_claim = match expected_due {
            Some(due) => match self
                .store
                .claim_autopilot_run(id, due)
                .map_err(|e| e.to_string())?
            {
                AutopilotRunClaim::Fresh(run_id) => Some(run_id),
                AutopilotRunClaim::Existing {
                    task_id,
                    precheck_status,
                    ..
                } => {
                    if let Some(task_id) = task_id {
                        // The previous process dispatched but died before recording it.
                        let _ = self.store.mark_autopilot_dispatched(
                            id,
                            &task_id,
                            precheck_status.as_deref(),
                        );
                    }
                    return Ok(None);
                }
            },
            None => None,
        };
        let project = self
            .store
            .get_project(&ap.project_id)
            .map_err(|e| e.to_string())?;
        let repo = worktree::validate_workspace(&project.repo_path).map_err(|e| e.to_string())?;
        let mut effective_prompt = ap.prompt.clone();
        let mut precheck_status = None;
        let mut precheck_output = None;

        if let Some(cmd) = ap
            .precheck_command
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let probe = match crate::harness::verify_gate::run_shell_probe(
                &repo.root, cmd, 120, 4000, None,
            )
            .await
            {
                Ok(probe) => probe,
                Err(error) => {
                    // A pre-check we could not evaluate at all must not retry on every tick
                    // and must not block the other due autopilots behind it.
                    let _ = self.store.mark_autopilot_precheck_error(id, &error);
                    return Err(error);
                }
            };
            // A scheduled run disabled/deleted while its local check was running must not wake an agent.
            // A manually requested run of a disabled schedule is still intentional.
            if !self.still_current(&ap, &project, expected_due)? {
                return Ok(None);
            }
            let (ok, code, tail) = (probe.passed, probe.exit_code, probe.output_tail);
            if ok {
                self.store
                    .mark_autopilot_precheck_passed(id)
                    .map_err(|e| e.to_string())?;
                return Ok(Some(AutopilotRunResult {
                    outcome: "precheck_passed".into(),
                    task: None,
                    precheck_output: (!tail.is_empty()).then_some(tail),
                }));
            }
            precheck_status = Some("failed_woke_agent");
            precheck_output = (!tail.is_empty()).then_some(tail.clone());
            effective_prompt = format!(
                "[Autopilot Pre-check Failed]\nCommand: `{cmd}`\nExit code: {code}\nOutput tail:\n```\n{tail}\n```\n\n{}\nFix the root cause cleanly and verify `{cmd}` passes.",
                ap.prompt.trim()
            );
        }

        if !self.still_current(&ap, &project, expected_due)? {
            return Ok(None);
        }
        let settings = self.store.get_global_settings();
        // An explicit stored override takes the existing dispatch override path, not a
        // different routing bypass. A missing CLI is still rejected by the coordinator.
        let adapter_override = ap.adapter_override.as_deref();
        if let Some(adapter) = adapter_override {
            if self.runtime.adapter(adapter).is_none() {
                return Err(format!("不支持的 Autopilot 适配器：{adapter}"));
            }
        }
        let item = PlanTaskItem {
            id: new_id(),
            title: format!("[Auto] {}", ap.name),
            prompt: effective_prompt,
            template: Some("feat".into()),
            adapter_kind: None,
            scope_hint: String::new(),
            disk_limit_mb: settings.default_disk_limit_mb,
            timeout_secs: settings.default_timeout_secs,
            max_errors: settings.default_max_errors,
        };
        let mut created = coordinator::dispatch_plan_items_with_adapter::<
            fn(&Task, usize) -> Option<AcpSpawnConfig>,
        >(
            &self.store,
            &self.hub,
            &self.runtime,
            &project.id,
            &[item],
            None,
            adapter_override,
        )?;
        let task = created
            .pop()
            .ok_or_else(|| "未能创建 Autopilot 任务".to_string())?;
        // A task has already been dispatched at this point. Do not pretend the
        // dispatch failed on a later bookkeeping error and encourage a duplicate.
        self.remember_dispatch(id, task.id.clone(), precheck_status);
        if let Some(run_id) = &run_claim {
            if let Err(error) =
                self.store
                    .attach_autopilot_run_task(run_id, &task.id, precheck_status)
            {
                eprintln!("{error}");
            }
        }
        if let Err(error) = self.reconcile_pending_record(id) {
            eprintln!("{error}");
        }
        Ok(Some(AutopilotRunResult {
            outcome: "task_dispatched".into(),
            task: Some(task),
            precheck_output,
        }))
    }
}

#[cfg(test)]
mod autopilot_precheck_tests {
    use super::*;
    use crate::protocol::AutopilotCreateInput;

    #[test]
    fn run_claim_is_exclusive_per_id_and_releases_on_drop() {
        let claims = RunClaims::default();
        let guard = claims.acquire("one").unwrap().unwrap();
        assert!(claims.acquire("one").unwrap().is_none());
        assert!(claims.acquire("two").unwrap().is_some());
        drop(guard);
        assert!(claims.acquire("one").unwrap().is_some());
        let panicked = std::panic::catch_unwind(|| {
            let _claim = claims.acquire("one").unwrap().unwrap();
            panic!("scope unwind");
        });
        assert!(panicked.is_err());
        assert!(claims.acquire("one").unwrap().is_some());
    }

    #[tokio::test]
    async fn autopilot_precheck_pass_spends_zero_tokens_and_creates_no_task() {
        let dir = std::env::temp_dir().join(format!("kerb-ap-zero-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store =
            Arc::new(EventStore::open_with_blobs(&dir.join("test.db"), dir.join("blobs")).unwrap());
        let hub = Arc::new(EventHub::new(16));
        let runtime = Arc::new(RuntimeManager::new(store.clone(), hub.clone()));
        let mut settings = store.get_global_settings();
        settings.opencode_bin = dir.join("missing-cli").to_string_lossy().to_string();
        settings.claude_bin = dir.join("missing-cli").to_string_lossy().to_string();
        settings.codex_bin = dir.join("missing-cli").to_string_lossy().to_string();
        settings.cursor_bin = dir.join("missing-cli").to_string_lossy().to_string();
        settings.pi_bin = dir.join("missing-cli").to_string_lossy().to_string();
        store.save_global_settings(&settings).unwrap();

        let proj = store
            .create_project("plain", dir.to_str().unwrap(), "local", "")
            .unwrap();
        let ap = store
            .create_autopilot(&AutopilotCreateInput {
                project_id: proj.id,
                name: "Zero-token check".into(),
                prompt: "Fix failures".into(),
                adapter_override: None,
                precheck_command: Some("true".into()),
                interval_minutes: 60,
            })
            .unwrap();

        let runner = AutopilotRunner::new(store.clone(), hub, runtime);
        store
            .conn()
            .execute(
                "UPDATE autopilots SET next_run_at = ?2 WHERE id = ?1",
                rusqlite::params![ap.id, "2000-01-01T00:00:00+00:00"],
            )
            .unwrap();
        let due = store.get_autopilot(&ap.id).unwrap();
        // Both entry points share one claim even before a task exists.
        let held = runner.claims.acquire(&ap.id).unwrap().unwrap();
        assert!(runner.run_manual(&ap.id).await.is_err());
        assert!(runner.run_scheduled(&due).await.unwrap().is_none());
        assert!(store.get_autopilot(&ap.id).unwrap().last_run_at.is_none());
        drop(held);

        let res = runner
            .run_manual(&ap.id)
            .await
            .expect("precheck pass should succeed without requiring any CLI");
        // A manual success has advanced the schedule; an already queued wake must skip.
        assert!(runner.run_scheduled(&due).await.unwrap().is_none());
        // A future schedule is not runnable even if presented as a due hint.
        let future = store.get_autopilot(&ap.id).unwrap();
        assert!(runner.run_scheduled(&future).await.unwrap().is_none());

        assert_eq!(res.outcome, "precheck_passed");
        assert!(res.task.is_none());
        assert!(store.get_bootstrap_state().unwrap().tasks.is_empty());
        assert_eq!(
            store
                .get_autopilot(&ap.id)
                .unwrap()
                .last_precheck_status
                .as_deref(),
            Some("passed_0_token")
        );

        // A receipt write failure must not cause a second dispatch. An isolated
        // trigger makes the bookkeeping failure deterministic without any Agent.
        store
            .conn()
            .execute_batch(
                "CREATE TRIGGER fail_receipt BEFORE UPDATE OF last_task_id ON autopilots
             BEGIN SELECT RAISE(ABORT, 'receipt fixture'); END;",
            )
            .unwrap();
        runner.remember_dispatch(
            &ap.id,
            "receipt-only-fixture".into(),
            Some("failed_woke_agent"),
        );
        assert!(runner
            .run_manual(&ap.id)
            .await
            .unwrap_err()
            .contains("运行记录尚未保存"));
        assert!(runner.pending_records.lock().unwrap().contains_key(&ap.id));
        assert!(runner.run_scheduled(&due).await.is_err());
        store
            .conn()
            .execute_batch("DROP TRIGGER fail_receipt;")
            .unwrap();
        assert!(runner.run_scheduled(&due).await.unwrap().is_none());
        assert!(!runner.pending_records.lock().unwrap().contains_key(&ap.id));
        assert_eq!(
            store.get_autopilot(&ap.id).unwrap().last_task_id.as_deref(),
            Some("receipt-only-fixture")
        );

        // Pausing and deleting an already queued wake must also suppress it.
        store
            .conn()
            .execute(
                "UPDATE autopilots SET next_run_at = ?2 WHERE id = ?1",
                rusqlite::params![ap.id, "2000-01-01T00:00:00+00:00"],
            )
            .unwrap();
        let due = store.get_autopilot(&ap.id).unwrap();
        store.toggle_autopilot(&ap.id, false).unwrap();
        assert!(runner.run_scheduled(&due).await.unwrap().is_none());
        store.delete_autopilot(&ap.id).unwrap();
        assert!(runner.run_scheduled(&due).await.unwrap().is_none());
        assert!(runner.run_manual(&ap.id).await.is_err());
        assert!(store.get_bootstrap_state().unwrap().tasks.is_empty());

        drop(runner);
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn autopilot_precheck_failure_captures_output() {
        let dir = std::env::temp_dir().join(format!("kerb-ap-fail-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let probe = crate::harness::verify_gate::run_shell_probe(
            &dir,
            "echo \"ERR_SENTINEL_99\" >&2; exit 2",
            120,
            4000,
            None,
        )
        .await
        .unwrap();
        assert!(!probe.passed);
        assert_eq!(probe.exit_code, 2);
        assert!(probe.output_tail.contains("ERR_SENTINEL_99"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

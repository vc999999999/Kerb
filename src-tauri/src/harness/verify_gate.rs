//! Deterministic shell probe runner, pre-acceptance Verify Gate, and unified turn finalization.
//! Every adapter calls `complete_turn_or_rework` so gate checks, bounded auto-rework, diff
//! collection, and `AcceptanceReady` emission share a single authoritative path.

use super::{dna, policy, store as dna_store};
use crate::adapters::TurnOutcome;
use crate::coordinator;
use crate::coordinator::squad;
use crate::event_hub::EventHub;
use crate::protocol::{
    EventKind, EventSource, NewEvent, ProbeResult, Task, TaskState, VerifyGateReport,
};
use crate::store::EventStore;
use crate::worktree;
use serde_json::{json, Value};
use std::path::Path;
use tokio::sync::mpsc;

/// Marks a probe error caused by task cancellation rather than by the command itself.
pub(crate) const CANCELLED_MARKER: &str = "[cancelled]";

#[cfg(unix)]
fn kill_probe_group(pgid: Option<i32>) {
    if let Some(pid) = pgid {
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
    }
}

#[cfg(not(unix))]
fn kill_probe_group(_pgid: Option<i32>) {}

fn cancel_requested(cancel: &mut Option<&mut mpsc::Receiver<()>>) -> bool {
    match cancel.as_deref_mut() {
        Some(rx) => rx.try_recv().is_ok(),
        None => false,
    }
}

pub struct VerifyGateEvaluation {
    pub test_status: String,
    pub report: Option<VerifyGateReport>,
    pub rework_prompt: Option<String>,
    /// The gate was interrupted by a task cancel; the turn must not finalize.
    pub cancelled: bool,
}

/// Runs a shell command inside `cwd` with timeout and returns bounded stdout+stderr tail.
pub async fn run_shell_probe(
    cwd: &Path,
    command: &str,
    timeout_secs: u64,
    max_tail_chars: usize,
    cancel: Option<&mut mpsc::Receiver<()>>,
) -> Result<ProbeResult, String> {
    // Legacy `verify_gate` rows written before the create-time floor check must still
    // be refused here: this is the function that actually shells out.
    if policy::is_safety_floor_pattern(command.trim()) {
        return Err(format!(
            "不可变安全底线拒绝执行该校验命令: {}",
            command.trim()
        ));
    }
    let mut cmd = if cfg!(unix) {
        let mut c = tokio::process::Command::new("/bin/sh");
        c.arg("-c").arg(command);
        c
    } else {
        let mut c = tokio::process::Command::new("cmd");
        c.arg("/C").arg(command);
        c
    };
    cmd.current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);

    let child = cmd.spawn().map_err(|e| format!("校验命令启动失败: {e}"))?;
    let pgid = child
        .id()
        .and_then(|id| i32::try_from(id).ok())
        .filter(|&p| p > 1);

    let wait = tokio::time::timeout(
        std::time::Duration::from_secs(timeout_secs.clamp(5, 300)),
        child.wait_with_output(),
    );
    let output = match cancel {
        Some(rx) => {
            tokio::select! {
                res = wait => match res {
                    Ok(res) => res.map_err(|e| format!("校验命令执行失败: {e}"))?,
                    Err(_) => {
                        kill_probe_group(pgid);
                        return Err(format!("校验命令执行超时 ({timeout_secs}s)"));
                    }
                },
                _ = rx.recv() => {
                    kill_probe_group(pgid);
                    return Err(format!("{CANCELLED_MARKER} 校验命令已因任务取消而中止"));
                }
            }
        }
        None => match wait.await {
            Ok(res) => res.map_err(|e| format!("校验命令执行失败: {e}"))?,
            Err(_) => {
                kill_probe_group(pgid);
                return Err(format!("校验命令执行超时 ({timeout_secs}s)"));
            }
        },
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = match (stdout.trim(), stderr.trim()) {
        ("", s) => s.to_string(),
        (o, "") => o.to_string(),
        (o, s) => format!("{o}\n{s}"),
    };
    Ok(ProbeResult {
        passed: output.status.success(),
        exit_code: output.status.code().unwrap_or(-1),
        output_tail: policy::tail_chars(&combined, max_tail_chars),
    })
}

/// Returns the maximum auto-rework rounds across enabled verify gates (clamped 0..=3).
pub fn project_verify_max_rework(store: &EventStore, project_id: &str) -> u8 {
    let gates = dna_store::load_enabled_gates(store, project_id);
    if gates.is_empty() {
        return 0;
    }
    gates
        .into_iter()
        .map(|(_, val)| {
            let trimmed = val.trim();
            if trimmed.is_empty() {
                2
            } else {
                trimmed.parse::<u8>().unwrap_or(2).min(3)
            }
        })
        .max()
        .unwrap_or(2)
}

fn emit_stage(store: &EventStore, hub: &EventHub, task: &Task, stage: &str) {
    let _ = coordinator::append_and_broadcast(
        store,
        hub,
        NewEvent {
            task_id: Some(task.id.clone()),
            project_id: task.project_id.clone(),
            source: EventSource::Harness,
            kind: EventKind::StateChanged,
            payload: json!({ "to": "running", "stage": stage }),
        },
    );
}

pub async fn evaluate_before_acceptance(
    store: &EventStore,
    hub: &EventHub,
    task: &Task,
    cwd: &Path,
    rework_remaining: u8,
    current_round: u8,
    mut cancel: Option<&mut mpsc::Receiver<()>>,
) -> VerifyGateEvaluation {
    if store.is_demo() || !cwd.is_dir() {
        return VerifyGateEvaluation {
            test_status: "unknown".to_string(),
            report: None,
            rework_prompt: None,
            cancelled: false,
        };
    }
    let gates = dna_store::load_enabled_gates(store, &task.project_id);
    if gates.is_empty() {
        return VerifyGateEvaluation {
            test_status: "unknown".to_string(),
            report: None,
            rework_prompt: None,
            cancelled: false,
        };
    }

    emit_stage(store, hub, task, "Verify Gate 校验中...");
    let scope = policy::classify_scope(&task.title, &[]);
    let mut last_report: Option<VerifyGateReport> = None;

    for (cmd, _) in gates {
        let trimmed_cmd = cmd.trim();
        if trimmed_cmd.is_empty() {
            continue;
        }
        dna_store::increment_rule_hit(store, &task.project_id, "verify_gate", &cmd);
        let probe = match run_shell_probe(cwd, trimmed_cmd, 120, 3000, cancel.as_deref_mut()).await
        {
            Ok(probe) => probe,
            Err(err) if err.starts_with(CANCELLED_MARKER) => {
                return VerifyGateEvaluation {
                    test_status: "cancelled".to_string(),
                    report: None,
                    rework_prompt: None,
                    cancelled: true,
                };
            }
            Err(err) => ProbeResult {
                passed: false,
                exit_code: -1,
                output_tail: err,
            },
        };
        let report = VerifyGateReport {
            command: trimmed_cmd.to_string(),
            passed: probe.passed,
            exit_code: probe.exit_code,
            output_tail: probe.output_tail.clone(),
            rework_round: current_round,
        };
        if !probe.passed {
            let fp = policy::normalize_command_fingerprint(trimmed_cmd)
                .unwrap_or_else(|| trimmed_cmd.to_string());
            dna::record_friction(
                store,
                &task.project_id,
                Some(&task.id),
                "verify_failed",
                &task.adapter_kind,
                &scope,
                &fp,
                &format!("{trimmed_cmd} failed: {}", probe.output_tail),
            );
            let rework_prompt = (rework_remaining > 0).then(|| {
                let next_round = current_round.saturating_add(1);
                format!(
                    "[Kerb Verify Gate Failed — Auto-Rework {next_round}]\nCommand: `{trimmed_cmd}`\nExit code: {}\nOutput tail:\n```\n{}\n```\nFix the root cause cleanly in this worktree and re-verify `{trimmed_cmd}` passes.",
                    probe.exit_code, probe.output_tail
                )
            });
            return VerifyGateEvaluation {
                test_status: "failed".to_string(),
                report: Some(report),
                rework_prompt,
                cancelled: false,
            };
        }
        last_report = Some(report);
    }

    dna::record_friction(
        store,
        &task.project_id,
        Some(&task.id),
        "verify_passed",
        &task.adapter_kind,
        &scope,
        "verify_gate",
        "All enabled verify gates passed",
    );
    VerifyGateEvaluation {
        test_status: "passed".to_string(),
        report: last_report,
        rework_prompt: None,
        cancelled: false,
    }
}

/// Shared turn finalizer for all adapters: runs Verify Gate, requests bounded rework on failure,
/// or collects diff and emits `AcceptanceReady`.
// The cancel receiver is the eighth argument; folding these into a request struct would touch
// every adapter call site for no behavioural gain.
#[allow(clippy::too_many_arguments)]
pub async fn complete_turn_or_rework(
    store: &EventStore,
    hub: &EventHub,
    task: &Task,
    cwd: &Path,
    assistant_text: &str,
    rework_remaining: u8,
    rework_round: u8,
    mut cancel: Option<&mut mpsc::Receiver<()>>,
) -> Result<TurnOutcome, String> {
    let role = task.squad_role.as_deref();
    let is_lead = role == Some("lead");
    if is_lead {
        let current = store.get_task(&task.id).map_err(|e| e.to_string())?;
        // A child permission or quota card is already on the Lead. Ending this
        // turn must not replace it with a "continue coordinating" question.
        if current.state == TaskState::Blocked {
            return Ok(TurnOutcome::default());
        }
        match current.squad_phase.as_deref() {
            Some("stopped" | "plan_pending") => return Ok(TurnOutcome::default()),
            Some("reviewing") if reviewed_head(store, &current).is_ok() => {}
            _ => {
                let reason = if current.squad_phase.as_deref() == Some("scouting") {
                    "指挥官未能提交计划"
                } else {
                    "小队尚无通过审查的完整版本"
                };
                coordinator::append_and_broadcast(
                    store,
                    hub,
                    NewEvent {
                        task_id: Some(task.id.clone()),
                        project_id: task.project_id.clone(),
                        source: EventSource::Harness,
                        kind: EventKind::DecisionRequired,
                        payload: json!({"kind":"question","card_id":crate::protocol::new_id(),
                        "summary":format!("{reason}：{}",crate::protocol::truncate_chars(assistant_text,300)),
                        "actions":[{"id":"retry","label":"继续协调","key":"Y","style":"primary"},{"id":"abort","label":"停止小队","key":"N","style":"ghost"}]}),
                    },
                )?;
                return Ok(TurnOutcome::default());
            }
        }
    }
    // A read-only seat must never be asked to repair a failed probe.
    let rework_remaining = if matches!(role, Some("lead" | "reviewer")) {
        0
    } else {
        rework_remaining
    };
    let gate = evaluate_before_acceptance(
        store,
        hub,
        task,
        cwd,
        rework_remaining,
        rework_round,
        cancel.as_deref_mut(),
    )
    .await;
    if gate.cancelled {
        return Ok(TurnOutcome::default());
    }
    if let Some(rework_prompt) = gate.rework_prompt {
        return Ok(TurnOutcome {
            rework_prompt: Some(rework_prompt),
        });
    }
    if gate.test_status == "failed" && task.squad_role.is_some() {
        if let Some(parent) = task.parent_task_id.as_ref() {
            let report = json!({"summary":"Verify Gate 失败，已交回指挥官","child_task_id":task.id,
                "verify_gate_report":gate.report,"role":"squad_failure"});
            coordinator::append_and_broadcast(
                store,
                hub,
                NewEvent {
                    task_id: Some(task.id.clone()),
                    project_id: task.project_id.clone(),
                    source: EventSource::Harness,
                    kind: EventKind::Error,
                    payload: report.clone(),
                },
            )?;
            coordinator::append_and_broadcast(
                store,
                hub,
                NewEvent {
                    task_id: Some(parent.clone()),
                    project_id: task.project_id.clone(),
                    source: EventSource::Harness,
                    kind: EventKind::Message,
                    payload: report,
                },
            )?;
            return Ok(TurnOutcome::default());
        }
        return Err("汇总版本 Verify Gate 未通过，需要指挥官协调返工".into());
    }
    let mut head = None;
    let diff = if role.is_some() {
        let start = squad::initial(store, task.parent_task_id.as_deref().unwrap_or(&task.id))?;
        let (oid, diff) =
            worktree::squad_snapshot(cwd, start["start_oid"].as_str().ok_or("缺少起始版本")?)?;
        if oid != worktree::squad_clean_head(cwd)? {
            return Err("版本在验证期间发生变化".into());
        }
        head = Some(oid);
        diff
    } else {
        worktree::collect_worktree_diff(cwd).unwrap_or(worktree::WorktreeDiffSummary {
            changed_files: Vec::new(),
            diff_files: Vec::new(),
            disk_usage_bytes: task.disk_usage_bytes,
        })
    };
    let mut payload = coordinator::finalize_acceptance_payload(
        store,
        task,
        &diff,
        assistant_text,
        &gate.test_status,
    )
    .await;
    if let Some(report) = gate.report {
        payload["verify_gate_report"] = serde_json::to_value(report).unwrap_or(Value::Null);
    }
    if let Some(oid) = &head {
        payload["head_oid"] = json!(oid);
        if role == Some("reviewer") {
            payload["review_approved"] = json!(
                task.base_ref.as_ref() == Some(oid)
                    && assistant_text
                        .trim()
                        .lines()
                        .last()
                        .is_some_and(|line| line.trim() == format!("APPROVE {oid}"))
            );
            payload["review_feedback"] =
                json!(crate::protocol::truncate_chars(assistant_text, 4000));
        }
    }
    // A cancel that landed while the gate ran, or a manual stop that already moved the task
    // to a terminal state, must not be overwritten by a late acceptance from this turn.
    // A stale permission card can legitimately leave the task `blocked` here, so only a
    // terminal state means this turn no longer owns the task.
    if cancel_requested(&mut cancel) {
        return Ok(TurnOutcome::default());
    }
    if let Ok(current) = store.get_task(&task.id) {
        if matches!(
            current.state,
            TaskState::Failed
                | TaskState::Done
                | TaskState::Merged
                | TaskState::Archived
                | TaskState::Deleted
        ) {
            return Ok(TurnOutcome::default());
        }
    }
    let _guard = if is_lead {
        let guard = squad::lock(&task.id)?;
        if Some(reviewed_head(store, task)?) != head {
            return Err("审查版本已变化，请重新审查".into());
        }
        squad::transition(store, &task.id, "reviewing", "ready")?;
        Some(guard)
    } else {
        None
    };
    coordinator::append_and_broadcast(
        store,
        hub,
        NewEvent {
            task_id: Some(task.id.clone()),
            project_id: task.project_id.clone(),
            source: EventSource::Coordinator,
            kind: EventKind::AcceptanceReady,
            payload,
        },
    )?;
    Ok(TurnOutcome::default())
}

fn reviewed_head(store: &EventStore, lead: &Task) -> Result<String, String> {
    let children = store.list_children(&lead.id).map_err(|e| e.to_string())?;
    let reviewer = children
        .iter()
        .rev()
        .find(|t| t.squad_role.as_deref() == Some("reviewer"))
        .ok_or("缺少审查")?;
    let head = worktree::squad_clean_head(Path::new(&lead.worktree_path))?;
    let review = squad::acceptance(store, reviewer)?;
    if reviewer.state != TaskState::Done
        || review["review_approved"] != true
        || review["head_oid"] != head
    {
        return Err("当前版本没有通过审查".into());
    }
    Ok(head)
}

pub async fn probe_command_for_project(
    store: &EventStore,
    project_id: &str,
    command: &str,
) -> Result<ProbeResult, String> {
    let clean = command.trim();
    if clean.is_empty() {
        return Err("校验命令不能为空".into());
    }
    if store.is_demo() {
        return Ok(ProbeResult {
            passed: true,
            exit_code: 0,
            output_tail: format!("Demo mode: simulated `{clean}` → ok"),
        });
    }
    // The probe runs this text through a shell inside the user's main checkout, so it must
    // never become a way to execute what the Vault Guard safety floor would block.
    if policy::is_safety_floor_pattern(clean) {
        return Err(format!("不可变安全底线拒绝执行该校验命令: {clean}"));
    }
    let project = store.get_project(project_id).map_err(|e| e.to_string())?;
    let repo = worktree::validate_workspace(&project.repo_path).map_err(|e| e.to_string())?;
    run_shell_probe(&repo.root, clean, 120, 3000, None).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::new_id;

    #[tokio::test]
    async fn a_cancel_during_the_probe_aborts_instead_of_reporting_a_failed_gate() {
        let dir = std::env::temp_dir().join(format!("kerb-vg-cancel-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, mut rx) = mpsc::channel::<()>(1);
        tx.send(()).await.unwrap();

        let err = run_shell_probe(&dir, "sleep 30", 120, 200, Some(&mut rx))
            .await
            .unwrap_err();
        assert!(err.starts_with(CANCELLED_MARKER), "{err}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

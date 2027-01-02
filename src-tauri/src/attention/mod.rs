use crate::protocol::{new_id, BlockedKind, EventKind, HarnessEvent, Task, ToastAlert};

/// Strictly enforces PRD Section 5 attention discipline:
/// ONLY `blocked` (`decision_required`) and `failed` (`error`) transitions
/// may emit a Toast alert. `done`, `running`, tool batches, and checkpoints stay silent.
pub fn evaluate_toast(event: &HarnessEvent, task: Option<&Task>) -> Option<ToastAlert> {
    let task = task?;
    if task.muted || task.parent_task_id.is_some() {
        return None;
    }

    match event.kind {
        EventKind::DecisionRequired => {
            let kind = event
                .payload
                .get("kind")
                .and_then(|v| v.as_str())
                .and_then(BlockedKind::from_db)
                .unwrap_or(BlockedKind::Question);
            let summary = event
                .payload
                .get("summary")
                .and_then(|v| v.as_str())
                .unwrap_or("需要你拍板确认")
                .to_string();
            let tag = format!("BLOCKED // {}", kind.as_str().to_uppercase());
            Some(ToastAlert {
                id: new_id(),
                task_id: task.id.clone(),
                tag,
                title: task.title.clone(),
                summary,
                kind,
            })
        }
        EventKind::Error => {
            let summary = event
                .payload
                .get("summary")
                .or_else(|| event.payload.get("message"))
                .and_then(|v| v.as_str())
                .unwrap_or("任务执行异常中止")
                .to_string();
            Some(ToastAlert {
                id: new_id(),
                task_id: task.id.clone(),
                tag: "FAILED // ERROR".to_string(),
                title: task.title.clone(),
                summary,
                kind: BlockedKind::Error,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{now_rfc3339, EventSource, TaskState};
    use serde_json::json;

    fn sample_task(muted: bool) -> Task {
        let now = now_rfc3339();
        Task {
            id: new_id(),
            project_id: new_id(),
            title: "Sample Task".to_string(),
            state: TaskState::Running,
            blocked_kind: None,
            stage: "running".to_string(),
            worktree_path: "/tmp/wt".to_string(),
            branch_name: "kerb/sample".to_string(),
            adapter_kind: "opencode".to_string(),
            task_template: None,
            parent_task_id: None,
            squad_role: None,
            base_ref: None,
            squad_phase: None,
            session_id: None,
            last_error_summary: None,
            quota_disk_limit_bytes: 1024 * 1024 * 1024,
            quota_timeout_secs: 600,
            quota_max_errors: 3,
            disk_usage_bytes: 1024,
            unread_alert: false,
            muted,
            created_at: now.clone(),
            updated_at: now,
        }
    }

    fn sample_event(task_id: &str, kind: EventKind, payload: serde_json::Value) -> HarnessEvent {
        HarnessEvent {
            event_id: new_id(),
            seq: 1,
            task_id: Some(task_id.to_string()),
            project_id: new_id(),
            timestamp: now_rfc3339(),
            source: EventSource::Harness,
            kind,
            payload,
        }
    }

    #[test]
    fn squad_children_stay_silent_even_when_unmuted() {
        let mut child = sample_task(false);
        child.parent_task_id = Some(new_id());
        for kind in [EventKind::DecisionRequired, EventKind::Error] {
            let event = sample_event(&child.id, kind, json!({}));
            assert!(evaluate_toast(&event, Some(&child)).is_none());
        }
    }

    #[test]
    fn attention_filter_discipline() {
        let unmuted = sample_task(false);
        let muted = sample_task(true);

        // Decision required triggers toast when unmuted
        let dec = sample_event(
            &unmuted.id,
            EventKind::DecisionRequired,
            json!({ "kind": "quota", "summary": "超出 1GB 上限" }),
        );
        let toast = evaluate_toast(&dec, Some(&unmuted)).expect("decision should trigger toast");
        assert_eq!(toast.tag, "BLOCKED // QUOTA");
        assert_eq!(toast.kind, BlockedKind::Quota);
        assert!(
            evaluate_toast(&dec, Some(&muted)).is_none(),
            "muted task must stay silent"
        );

        // Error triggers toast when unmuted
        let err = sample_event(
            &unmuted.id,
            EventKind::Error,
            json!({ "summary": "连续 3 次失败熔断" }),
        );
        let err_toast = evaluate_toast(&err, Some(&unmuted)).expect("error should trigger toast");
        assert_eq!(err_toast.tag, "FAILED // ERROR");
        assert_eq!(err_toast.kind, BlockedKind::Error);
        assert!(evaluate_toast(&err, Some(&muted)).is_none());

        // Done / ToolCallBatch / Checkpoint MUST NEVER trigger toast
        let done = sample_event(
            &unmuted.id,
            EventKind::AcceptanceReady,
            json!({ "summary": "全部完成" }),
        );
        let batch = sample_event(
            &unmuted.id,
            EventKind::ToolCallBatch,
            json!({ "count": 5, "label": "05 TOOLS" }),
        );
        let cp = sample_event(
            &unmuted.id,
            EventKind::CheckpointCreated,
            json!({ "label": "CP 1" }),
        );
        assert!(evaluate_toast(&done, Some(&unmuted)).is_none());
        assert!(evaluate_toast(&batch, Some(&unmuted)).is_none());
        assert!(evaluate_toast(&cp, Some(&unmuted)).is_none());

        // All new v2 protocol EventKinds must remain silent in toast/OS notification routing
        for silent_kind in [
            EventKind::CrashRecovered,
            EventKind::PlanProposed,
            EventKind::PlanConfirmed,
            EventKind::ConflictDetected,
            EventKind::BlobOffloaded,
        ] {
            let ev = sample_event(&unmuted.id, silent_kind, json!({}));
            assert!(evaluate_toast(&ev, Some(&unmuted)).is_none());
        }
    }
}

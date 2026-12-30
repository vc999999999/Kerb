//! Common turn mechanics. Each adapter owns its protocol and exit semantics.
use super::{
    emit_event,
    opencode_acp::AcpSpawnConfig,
    process::{self, ManagedChild, StderrTail},
};
use crate::{
    coordinator::summarizer::summarize_failure,
    event_hub::EventHub,
    protocol::{new_id, EventKind, EventSource, NewEvent, Task},
    quota::{QuotaLimits, QuotaTracker},
    security::vault_guard,
    store::EventStore,
    worktree,
};
use serde_json::{json, Value};
use std::{path::Path, process::Stdio};

pub(super) enum SessionAnchor {
    Current,
    // Codex can assign its thread ID during this turn.
    Latest,
}

pub(super) fn capture_checkpoint(
    store: &EventStore,
    hub: &EventHub,
    task: &Task,
    cwd: &Path,
    label: &str,
    anchor: SessionAnchor,
) {
    if !worktree::is_real_worktree(&cwd.to_string_lossy()) {
        return;
    }
    let existing = store.list_checkpoints(&task.id).unwrap_or_default();
    let prev_oid = existing.last().map(|c| c.git_tree_oid.clone());
    let cp_id = new_id();
    let Ok(snap) =
        worktree::checkpoint::capture_shadow_checkpoint(cwd, &task.id, &cp_id, prev_oid.as_deref())
    else {
        return;
    };
    if prev_oid.as_deref() == Some(snap.git_tree_oid.as_str()) {
        return;
    }
    let seq_num = (existing.len() + 1) as i64;
    let session = match anchor {
        SessionAnchor::Current => task.session_id.clone(),
        SessionAnchor::Latest => store
            .get_task(&task.id)
            .ok()
            .and_then(|row| row.session_id)
            .or_else(|| task.session_id.clone()),
    };
    emit_event(
        store,
        hub,
        NewEvent {
            task_id: Some(task.id.clone()),
            project_id: task.project_id.clone(),
            source: EventSource::Harness,
            kind: EventKind::CheckpointCreated,
            payload: json!({
                "checkpoint_id": cp_id,
                "sequence_num": seq_num,
                "label": label,
                "git_tree_oid": snap.git_tree_oid,
                "session_anchor": session,
                "changed_files_count": snap.changed_files_count,
                "disk_delta_bytes": snap.disk_delta_bytes
            }),
        },
    );
}

pub(super) fn quota_tracker(task: &Task, cwd: &Path) -> QuotaTracker {
    let baseline = worktree::estimate_dir_bytes(cwd, 6);
    QuotaTracker::new(
        QuotaLimits {
            disk_limit_bytes: task.quota_disk_limit_bytes,
            command_timeout_secs: task.quota_timeout_secs,
            max_consecutive_errors: task.quota_max_errors,
        },
        baseline,
    )
}

pub(super) fn spawn_cli(
    store: &EventStore,
    hub: &EventHub,
    task: &Task,
    spawn: &AcpSpawnConfig,
    stdin: Stdio,
    failure_title: &str,
) -> Result<ManagedChild, String> {
    let mut cmd = process::adapter_command(spawn, stdin);
    ManagedChild::spawn(&mut cmd).map_err(|err| {
        let msg = format!("{failure_title} ({}): {err}", spawn.program.display());
        emit_event(store, hub, NewEvent {
            task_id: Some(task.id.clone()),
            project_id: task.project_id.clone(),
            source: EventSource::Harness,
            kind: EventKind::Error,
            payload: json!({
                "card_id": new_id(),
                "kind": "error",
                "summary": msg,
                "context_preview": "",
                "actions": [{ "id": "dismiss", "label": "知道了", "key": "N", "style": "ghost" }]
            }),
        });
        msg
    })
}

pub(super) enum ToolBatch {
    Claude,
    Codex,
    Cursor,
    Pi,
}

impl ToolBatch {
    pub(super) fn flush(
        &self,
        store: &EventStore,
        hub: &EventHub,
        task: &Task,
        items: &mut Vec<Value>,
    ) {
        if items.is_empty() {
            return;
        }
        let count = items.len();
        let (source, label, summary) = match self {
            Self::Claude => ("adapter:claude_code", "claude", "claude tool_use"),
            Self::Codex => ("adapter:codex", "codex", "codex exec"),
            Self::Cursor => ("adapter:cursor", "cursor", "cursor"),
            Self::Pi => ("adapter:pi", "pi", "pi"),
        };
        let duration_ms: i64 = match self {
            Self::Claude | Self::Codex => items
                .iter()
                .filter_map(|item| item.get("duration_ms").and_then(Value::as_i64))
                .sum(),
            Self::Cursor | Self::Pi => 0,
        };
        emit_event(
            store,
            hub,
            NewEvent {
                task_id: Some(task.id.clone()),
                project_id: task.project_id.clone(),
                source: EventSource::Other(source.to_string()),
                kind: EventKind::ToolCallBatch,
                payload: json!({
                    "count": count,
                    "label": format!("{count:02} TOOLS · {label}"),
                    "duration_ms": duration_ms,
                    "summary": format!("{summary}×{count}"),
                    "items": std::mem::take(items)
                }),
            },
        );
    }
}

pub(super) fn emit_guard_card(
    store: &EventStore,
    hub: &EventHub,
    task: &Task,
    risk: &vault_guard::VaultRisk,
) {
    let summary = format!(
        "已尝试中止，操作可能已经执行，请先核对结果。{}",
        risk.reason
    );
    emit_event(
        store,
        hub,
        NewEvent {
            task_id: Some(task.id.clone()),
            project_id: task.project_id.clone(),
            source: EventSource::Harness,
            kind: EventKind::DecisionRequired,
            payload: json!({
                "card_id": new_id(),
                "kind": "permission",
                "vault_rule": risk.rule_key,
                "summary": summary,
                "context_preview": risk.detail,
                "actions": [
                    { "id": "reject", "label": "拒绝并换方案", "key": "Y", "style": "primary" },
                    { "id": "abort", "label": "停止", "key": "N", "style": "ghost" }
                ]
            }),
        },
    );
}

pub(super) fn report_failure(
    store: &EventStore,
    hub: &EventHub,
    task: &Task,
    headline: &str,
    tail: &StderrTail,
    assistant_text: &str,
) -> String {
    let mut context = process::read_stderr(tail);
    if !assistant_text.trim().is_empty() {
        if !context.is_empty() {
            context.push('\n');
        }
        context.push_str(assistant_text.trim());
    }
    let (summary, excerpt) = summarize_failure(headline, &context, &[]);
    emit_event(
        store,
        hub,
        NewEvent {
            task_id: Some(task.id.clone()),
            project_id: task.project_id.clone(),
            source: EventSource::Harness,
            kind: EventKind::Error,
            payload: json!({
                "card_id": new_id(),
                "kind": "error",
                "summary": summary,
                "context_preview": excerpt,
                "actions": [
                    { "id": "retry", "label": "重试", "key": "Y", "style": "primary" },
                    { "id": "dismiss", "label": "暂缓", "key": "N", "style": "ghost" }
                ]
            }),
        },
    );
    summary
}

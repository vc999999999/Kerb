//! Task state projection applied atomically when an event is appended.
use super::StoreError;
use crate::protocol::{new_id, EventKind};
use crate::quota::DEFAULT_DISK_LIMIT_BYTES;
use rusqlite::{params, OptionalExtension};
use serde_json::Value;

/// Check the lead in the same transaction as the append, not against a worker's
/// snapshot. A purged lead must not make a stopped child runnable again.
pub(super) fn guard_squad_transition(
    tx: &rusqlite::Transaction<'_>,
    task_id: &str,
    kind: EventKind,
    payload: &Value,
) -> Result<(), StoreError> {
    if !matches!(
        kind,
        EventKind::StateChanged
            | EventKind::DecisionRequired
            | EventKind::DecisionResolved
            | EventKind::Error
            | EventKind::AcceptanceReady
            | EventKind::ReviewCommentsSent
            | EventKind::CrashRecovered
    ) {
        return Ok(());
    }
    let stopped_state: Option<String> = tx
        .query_row(
            "SELECT t.state FROM tasks t LEFT JOIN tasks lead ON lead.id = t.parent_task_id
             WHERE t.id = ?1 AND (t.squad_phase = 'stopped' OR lead.squad_phase = 'stopped'
                 OR (t.parent_task_id IS NOT NULL AND lead.id IS NULL))",
            [task_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(state) = stopped_state else {
        return Ok(());
    };

    // Cancellation projects to `failed`. A delayed cancel must not undo cleanup.
    let can_cancel = !matches!(state.as_str(), "archived" | "deleted" | "merged");
    let cleanup = match kind {
        EventKind::StateChanged => match payload.get("to").and_then(Value::as_str) {
            Some("failed") => can_cancel,
            Some("archived") => state != "deleted",
            Some("deleted") => true,
            _ => false,
        },
        EventKind::DecisionResolved => match payload.get("action_id").and_then(Value::as_str) {
            Some("dismiss") => true,
            Some("keep_manual") => false,
            Some("abort") => can_cancel,
            _ => can_cancel && payload.get("stop_task").and_then(Value::as_bool) == Some(true),
        },
        _ => false,
    };
    if !cleanup {
        return Err(StoreError::SquadStopped);
    }
    Ok(())
}

pub(super) fn apply_projection(
    tx: &rusqlite::Transaction<'_>,
    task_id: &str,
    kind: EventKind,
    payload: &Value,
    ts: &str,
    is_demo: bool,
) -> Result<(), StoreError> {
    match kind {
        EventKind::StateChanged => {
            if let Some(to) = payload.get("to").and_then(Value::as_str) {
                let stage = payload.get("stage").and_then(Value::as_str).unwrap_or(to);
                let disk = payload.get("disk_usage_bytes").and_then(Value::as_i64);
                let clear_blocked = to != "blocked" && to != "failed";
                tx.execute(
                    "UPDATE tasks SET state = ?2, stage = ?3,
                     disk_usage_bytes = COALESCE(?4, disk_usage_bytes),
                     blocked_kind = CASE WHEN ?5 OR (?2 = 'failed' AND
                         (parent_task_id IS NOT NULL OR squad_phase = 'stopped'))
                         THEN NULL ELSE blocked_kind END,
                     unread_alert = CASE WHEN ?5 THEN 0 ELSE unread_alert END,
                     updated_at = ?6 WHERE id = ?1",
                    params![task_id, to, stage, disk, clear_blocked, ts],
                )?;
            }
        }
        EventKind::CrashRecovered => {
            let reason = payload
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("应用重启中断 · 待恢复");
            tx.execute(
                "UPDATE tasks SET state = 'failed', stage = ?2, last_error_summary = ?2, updated_at = ?3 WHERE id = ?1",
                params![task_id, reason, ts],
            )?;
        }
        EventKind::DecisionRequired => {
            let bkind = payload
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("question");
            let stage = match bkind {
                "quota" => "等待扩容拍板",
                "permission" => "等待执行确认",
                "error" => "等待报错处理",
                _ => "等待拍板",
            };
            let err_summary = (bkind == "error")
                .then(|| payload.get("summary").and_then(Value::as_str))
                .flatten();
            tx.execute(
                "UPDATE tasks SET state = 'blocked', blocked_kind = ?2, stage = ?3,
                 unread_alert = (parent_task_id IS NULL),
                 last_error_summary = COALESCE(?4, last_error_summary),
                 updated_at = ?5 WHERE id = ?1",
                params![task_id, bkind, stage, err_summary, ts],
            )?;
        }
        EventKind::DecisionResolved => {
            let action_id = payload
                .get("action_id")
                .and_then(Value::as_str)
                .unwrap_or("");
            if action_id == "keep_manual" {
                tx.execute(
                    "UPDATE tasks SET state = 'done', blocked_kind = NULL,
                     stage = '待手动处理冲突 · Worktree 已保留',
                     unread_alert = 0, updated_at = ?2 WHERE id = ?1",
                    params![task_id, ts],
                )?;
                return Ok(());
            }
            if action_id == "dismiss" {
                tx.execute(
                    "UPDATE tasks SET unread_alert = 0, updated_at = ?2 WHERE id = ?1",
                    params![task_id, ts],
                )?;
                return Ok(());
            }
            let stop_task = payload
                .get("stop_task")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if stop_task || action_id == "abort" {
                tx.execute(
                    "UPDATE tasks SET state = 'failed', blocked_kind = NULL,
                     stage = '已拒绝并中止', unread_alert = 0, updated_at = ?2 WHERE id = ?1",
                    params![task_id, ts],
                )?;
                return Ok(());
            }
            let quota_delta = payload
                .get("quota_delta_bytes")
                .and_then(Value::as_i64)
                .unwrap_or(if action_id == "expand" {
                    DEFAULT_DISK_LIMIT_BYTES
                } else {
                    0
                });
            let new_disk = payload
                .get("disk_usage_bytes")
                .and_then(Value::as_i64)
                .or((is_demo && action_id == "clean").then_some(240 * 1024 * 1024));
            tx.execute(
                "UPDATE tasks SET state = 'running', blocked_kind = NULL, stage = '已恢复执行...',
                 unread_alert = 0, quota_disk_limit_bytes = quota_disk_limit_bytes + ?2,
                 disk_usage_bytes = COALESCE(?3, disk_usage_bytes), updated_at = ?4 WHERE id = ?1",
                params![task_id, quota_delta, new_disk, ts],
            )?;
        }
        EventKind::Error => {
            let err_summary = payload
                .get("summary")
                .or_else(|| payload.get("message"))
                .and_then(Value::as_str);
            tx.execute(
                "UPDATE tasks SET state = 'failed', blocked_kind = 'error', stage = '执行报错熔断',
                 unread_alert = (parent_task_id IS NULL),
                 last_error_summary = COALESCE(?2, last_error_summary),
                 updated_at = ?3 WHERE id = ?1",
                params![task_id, err_summary, ts],
            )?;
        }
        EventKind::AcceptanceReady => {
            let disk = payload.get("disk_usage_bytes").and_then(Value::as_i64);
            tx.execute(
                "UPDATE tasks SET state = 'done', blocked_kind = NULL, stage = '待验收',
                 unread_alert = 0, disk_usage_bytes = COALESCE(?2, disk_usage_bytes),
                 updated_at = ?3 WHERE id = ?1",
                params![task_id, disk, ts],
            )?;
        }
        EventKind::CheckpointCreated => {
            let cp_id = payload
                .get("checkpoint_id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(new_id);
            let label = payload
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or("Checkpoint");
            let oid = payload
                .get("git_tree_oid")
                .and_then(Value::as_str)
                .unwrap_or("tree:000000");
            let anchor = payload.get("session_anchor").and_then(Value::as_str);
            let files_count = payload
                .get("changed_files_count")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let disk_delta = payload
                .get("disk_delta_bytes")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            tx.execute(
                "INSERT OR IGNORE INTO checkpoints
                 (id, task_id, label, git_tree_oid, session_anchor, changed_files_count, disk_delta_bytes, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![cp_id, task_id, label, oid, anchor, files_count, disk_delta, ts],
            )?;
            tx.execute(
                "UPDATE tasks SET updated_at = ?2 WHERE id = ?1",
                params![task_id, ts],
            )?;
        }
        EventKind::ReviewCommentsSent => {
            // Only the comments this event carries were delivered. Marking every draft
            // also marked comments saved after the read but before this transaction,
            // which then never reached the agent.
            let carried = payload
                .get("comments")
                .and_then(Value::as_array)
                .map(|list| {
                    list.iter()
                        .filter_map(|c| c.get("id").and_then(Value::as_str).map(str::to_string))
                        .collect::<Vec<String>>()
                });
            match carried {
                Some(ids) => {
                    for id in &ids {
                        tx.execute(
                            "UPDATE review_comments SET status = 'sent'
                             WHERE id = ?1 AND task_id = ?2 AND status = 'draft'",
                            params![id, task_id],
                        )?;
                    }
                }
                // An event written before this projection carried no list: keep the
                // old behaviour rather than silently delivering nothing.
                None => {
                    tx.execute(
                        "UPDATE review_comments SET status = 'sent'
                         WHERE task_id = ?1 AND status = 'draft'",
                        params![task_id],
                    )?;
                }
            }
            tx.execute(
                "UPDATE tasks SET state = 'reviewing', blocked_kind = NULL, stage = '根据批注修改中...',
                 unread_alert = 0, updated_at = ?2 WHERE id = ?1",
                params![task_id, ts],
            )?;
        }
        _ => {
            tx.execute(
                "UPDATE tasks SET updated_at = ?2 WHERE id = ?1",
                params![task_id, ts],
            )?;
        }
    }
    Ok(())
}

pub mod blobs;
pub mod memory;
pub mod migrations;
mod seed;

use crate::protocol::{
    new_id, now_rfc3339, AppMode, Autopilot, AutopilotCreateInput, BlockedKind, BootstrapState,
    Checkpoint, CompactionReport, EventKind, EventSource, GlobalSettings, HarnessEvent, NewEvent,
    PermissionGrant, Project, ReviewComment, ReviewCommentEntry, Task, TaskDetail, TaskState,
};
use crate::quota::{
    DEFAULT_COMMAND_TIMEOUT_SECS, DEFAULT_DISK_LIMIT_BYTES, DEFAULT_MAX_CONSECUTIVE_ERRORS,
};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use thiserror::Error;

const GLOBAL_SETTINGS_KEY: &str = "global_settings_v1";

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("{0}")]
    Mode(&'static str),
    #[error("SQLite error: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Not found: {0}")]
    NotFound(String),
    #[error("Lock poisoned")]
    LockPoisoned,
}

type DispatchedTask = (Task, Vec<(HarnessEvent, Option<Task>)>);

pub struct EventStore {
    mode: AppMode,
    conn: Mutex<Connection>,
    blobs_dir: PathBuf,
}

impl EventStore {
    pub fn demo() -> Result<Self, StoreError> {
        let mut conn = Connection::open_in_memory()?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        migrations::run_migrations(&mut conn)?;
        let store = Self {
            conn: Mutex::new(conn),
            mode: AppMode::Demo,
            blobs_dir: PathBuf::new(),
        };
        store.seed_demo_if_first_run()?;
        Ok(store)
    }

    pub fn is_demo(&self) -> bool {
        matches!(self.mode, AppMode::Demo)
    }

    pub fn require_live(&self) -> Result<(), String> {
        if self.is_demo() {
            Err("Demo 模式禁止操作本地仓库和进程".into())
        } else {
            Ok(())
        }
    }

    pub fn open(path: &Path) -> Result<Self, StoreError> {
        Self::open_with_blobs(path, blobs::default_blobs_dir())
    }

    pub fn open_with_blobs(path: &Path, blobs_dir: PathBuf) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let mut conn = Connection::open(path)?;
        if migrations::table_exists(&conn, "meta")?
            && conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM meta WHERE key='seeded_v1')",
                [],
                |row| row.get::<_, bool>(0),
            )?
        {
            return Err(StoreError::Mode(
                "旧数据库包含演示数据，请保留备份并使用新的 Live 数据库",
            ));
        }
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )?;
        migrations::run_migrations_with_backup(&mut conn, Some(path))?;
        Ok(Self {
            conn: Mutex::new(conn),
            blobs_dir,
            mode: AppMode::Live,
        })
    }

    pub fn blobs_dir(&self) -> &Path {
        &self.blobs_dir
    }

    pub fn schema_version(&self) -> Result<i64, StoreError> {
        let conn = self.conn();
        let v: i64 = conn.query_row("PRAGMA user_version;", [], |row| row.get(0))?;
        Ok(v)
    }

    pub(crate) fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().expect("EventStore mutex poisoned")
    }

    pub fn journal_mode(&self) -> Result<String, StoreError> {
        let conn = self.conn();
        let mode: String = conn.query_row("PRAGMA journal_mode;", [], |row| row.get(0))?;
        Ok(mode)
    }

    pub fn create_project(
        &self,
        name: &str,
        repo_path: &str,
        default_branch: &str,
        coordinator_instructions: &str,
    ) -> Result<Project, StoreError> {
        let project = Project {
            id: new_id(),
            name: name.to_string(),
            repo_path: repo_path.to_string(),
            default_branch: default_branch.to_string(),
            coordinator_instructions: coordinator_instructions.to_string(),
            adapter_override: None,
            created_at: now_rfc3339(),
        };
        let conn = self.conn();
        conn.execute(
            "INSERT INTO projects (id, name, repo_path, default_branch, coordinator_instructions, adapter_override, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6)",
            params![
                project.id,
                project.name,
                project.repo_path,
                project.default_branch,
                project.coordinator_instructions,
                project.created_at
            ],
        )?;
        Ok(project)
    }

    pub fn update_project_adapter(
        &self,
        project_id: &str,
        adapter_override: Option<&str>,
    ) -> Result<Project, StoreError> {
        let val = adapter_override.map(str::trim).filter(|s| !s.is_empty());
        let conn = self.conn();
        conn.execute(
            "UPDATE projects SET adapter_override = ?2 WHERE id = ?1",
            params![project_id, val],
        )?;
        drop(conn);
        self.get_project(project_id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_task_row(
        &self,
        project_id: &str,
        title: &str,
        state: TaskState,
        stage: &str,
        worktree_path: &str,
        branch_name: &str,
        quota_disk_limit_bytes: i64,
        disk_usage_bytes: i64,
    ) -> Result<Task, StoreError> {
        self.insert_task_row_with_limits(
            project_id,
            title,
            state,
            stage,
            worktree_path,
            branch_name,
            quota_disk_limit_bytes,
            DEFAULT_COMMAND_TIMEOUT_SECS,
            DEFAULT_MAX_CONSECUTIVE_ERRORS,
            disk_usage_bytes,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_task_row_with_limits(
        &self,
        project_id: &str,
        title: &str,
        state: TaskState,
        stage: &str,
        worktree_path: &str,
        branch_name: &str,
        quota_disk_limit_bytes: i64,
        quota_timeout_secs: i64,
        quota_max_errors: i64,
        disk_usage_bytes: i64,
    ) -> Result<Task, StoreError> {
        self.insert_task_row_full(
            project_id,
            title,
            state,
            stage,
            worktree_path,
            branch_name,
            "opencode",
            None,
            quota_disk_limit_bytes,
            quota_timeout_secs,
            quota_max_errors,
            disk_usage_bytes,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_task_row_full(
        &self,
        project_id: &str,
        title: &str,
        state: TaskState,
        stage: &str,
        worktree_path: &str,
        branch_name: &str,
        adapter_kind: &str,
        task_template: Option<&str>,
        quota_disk_limit_bytes: i64,
        quota_timeout_secs: i64,
        quota_max_errors: i64,
        disk_usage_bytes: i64,
    ) -> Result<Task, StoreError> {
        let now = now_rfc3339();
        let id = new_id();
        let tpl_kind = task_template.unwrap_or("feat");
        let conn = self.conn();
        conn.execute(
            "INSERT INTO tasks (
                id, project_id, title, state, blocked_kind, stage,
                worktree_path, branch_name, adapter_kind, task_template, template_kind, session_id,
                quota_disk_limit_bytes, quota_timeout_secs, quota_max_errors,
                disk_usage_bytes, unread_alert, muted, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, ?7, ?8, ?9, ?10, NULL, ?11, ?12, ?13, ?14, 0, 0, ?15, ?15)",
            params![
                id,
                project_id,
                title,
                state.as_str(),
                stage,
                worktree_path,
                branch_name,
                adapter_kind,
                task_template,
                tpl_kind,
                quota_disk_limit_bytes,
                quota_timeout_secs,
                quota_max_errors,
                disk_usage_bytes,
                now
            ],
        )?;
        Self::get_task_with_conn(&conn, &id)
    }

    /// Atomically appends an event to the append-only `events` table and updates
    /// the materialized `tasks` / `checkpoints` / `review_comments` projections.
    /// Automatically spills payloads larger than 64 KB to `~/.kerb/blobs/<event_id>.log`.
    pub fn append_event(
        &self,
        input: NewEvent,
    ) -> Result<(HarnessEvent, Option<Task>), StoreError> {
        let event_id = new_id();
        let ts = now_rfc3339();
        let (stored_payload, spill_meta) =
            if self.is_demo() || input.kind == EventKind::BlobOffloaded {
                (input.payload.clone(), None)
            } else {
                blobs::maybe_spill_payload_with_meta(&event_id, &input.payload, &self.blobs_dir)
            };
        let payload_json = serde_json::to_string(&stored_payload)?;

        let mut conn = self.conn.lock().map_err(|_| StoreError::LockPoisoned)?;
        let tx = conn.transaction()?;

        tx.execute(
            "INSERT INTO events (event_id, task_id, project_id, source, kind, payload_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                event_id,
                input.task_id,
                input.project_id,
                input.source.as_str(),
                input.kind.as_str(),
                payload_json,
                ts
            ],
        )?;
        let seq = tx.last_insert_rowid();

        if let Some(meta) = spill_meta {
            let offload_id = new_id();
            let offload_payload = json!({
                "original_event_id": event_id,
                "blob_path": meta.blob_path,
                "byte_size": meta.byte_size,
                "preview": meta.preview
            });
            let offload_json = serde_json::to_string(&offload_payload)?;
            tx.execute(
                "INSERT INTO events (event_id, task_id, project_id, source, kind, payload_json, created_at)
                 VALUES (?1, ?2, ?3, 'harness', 'blob_offloaded', ?4, ?5)",
                params![offload_id, input.task_id, input.project_id, offload_json, ts],
            )?;
        }

        let updated_task = if let Some(task_id) = input.task_id.as_deref() {
            apply_projection(
                &tx,
                task_id,
                input.kind,
                &stored_payload,
                &ts,
                self.is_demo(),
            )?;
            Some(Self::get_task_with_conn(&tx, task_id)?)
        } else {
            None
        };

        tx.commit()?;

        let event = HarnessEvent {
            event_id,
            seq,
            task_id: input.task_id,
            project_id: input.project_id,
            timestamp: ts,
            source: input.source,
            kind: input.kind,
            payload: stored_payload,
        };
        Ok((event, updated_task))
    }

    /// Scans tasks left in `running`/`reviewing`/`queued` after an app restart or crash
    /// and emits `crash_recovered` events transitioning them to `failed` ("应用重启中断 · 待恢复").
    pub fn reconcile_interrupted_tasks(&self) -> Result<usize, StoreError> {
        if self.is_demo() {
            return Ok(0);
        }
        let interrupted: Vec<(String, String, String, Option<String>, String)> = {
            let conn = self.conn();
            let mut stmt = conn.prepare(
                "SELECT id, project_id, state, session_id, worktree_path
                 FROM tasks WHERE state IN ('running', 'reviewing', 'queued')",
            )?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            rows
        };

        let count = interrupted.len();
        for (task_id, project_id, from_state, session_id, wt_path) in interrupted {
            let resumable = session_id.is_some() || crate::worktree::is_real_worktree(&wt_path);
            self.append_event(NewEvent {
                task_id: Some(task_id),
                project_id,
                source: EventSource::Harness,
                kind: EventKind::CrashRecovered,
                payload: json!({
                    "previous_state": from_state,
                    "reason": "应用重启中断 · 待恢复",
                    "resumable": resumable,
                    "session_id": session_id
                }),
            })?;
        }
        Ok(count)
    }

    pub fn record_permission_grant(
        &self,
        task_id: &str,
        scope: &str,
        rule_pattern: &str,
    ) -> Result<PermissionGrant, StoreError> {
        if scope!="task_session" {return Err(StoreError::Mode("单次审批必须直接回复原始请求"));}
        let grant = PermissionGrant {
            id: new_id(),
            task_id: task_id.to_string(),
            scope: scope.to_string(),
            rule_pattern: rule_pattern.to_string(),
            granted_at: now_rfc3339(),
            expires_at: None,
        };
        let conn = self.conn();
        conn.execute(
            "INSERT INTO permission_grants (id, task_id, scope, rule_pattern, granted_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                grant.id,
                grant.task_id,
                grant.scope,
                grant.rule_pattern,
                grant.granted_at,
                grant.expires_at
            ],
        )?;
        Ok(grant)
    }

    pub fn has_task_permission_grant(&self, task_id: &str, rule_pattern: &str) -> bool {
        let conn = self.conn();
        conn.query_row(
            "SELECT COUNT(*) FROM permission_grants
             WHERE task_id = ?1 AND rule_pattern = ?2 AND scope = 'task_session'",
            params![task_id, rule_pattern],
            |row| row.get::<_, i64>(0),
        )
        .map(|c| c > 0)
        .unwrap_or(false)
    }

    /// Trims verbose `tool_call_batch.items` arrays on merged/archived tasks older than
    /// `retention_days`, while strictly preserving state changes, decisions, acceptances, and checkpoints.
    pub fn compact_cold_events(&self, retention_days: i64) -> Result<CompactionReport, StoreError> {
        let cutoff = (chrono::Utc::now() - chrono::Duration::days(retention_days.clamp(0, 36500)))
            .to_rfc3339();
        let mut conn = self.conn.lock().map_err(|_| StoreError::LockPoisoned)?;

        let candidates: Vec<(i64, String)> = {
            let mut stmt = conn.prepare(
                "SELECT e.seq, e.payload_json
                 FROM events e
                 INNER JOIN tasks t ON t.id = e.task_id
                 WHERE t.state IN ('merged', 'archived')
                   AND t.updated_at <= ?1
                   AND e.kind = 'tool_call_batch'",
            )?;
            let rows = stmt
                .query_map(params![cutoff], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            rows
        };

        let tx = conn.transaction()?;
        let mut compacted_events = 0usize;
        let mut saved_bytes = 0usize;

        for (seq, raw) in candidates {
            let Ok(mut val) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let already = val
                .get("compacted")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if already {
                continue;
            }
            if let Some(obj) = val.as_object_mut() {
                let had_items = obj
                    .get("items")
                    .and_then(Value::as_array)
                    .map(|a| !a.is_empty())
                    .unwrap_or(false);
                if !had_items {
                    continue;
                }
                obj.insert("items".to_string(), json!([]));
                obj.insert("compacted".to_string(), json!(true));
                let next_json = serde_json::to_string(&val)?;
                if next_json.len() < raw.len() {
                    saved_bytes += raw.len() - next_json.len();
                }
                tx.execute(
                    "UPDATE events SET payload_json = ?2 WHERE seq = ?1",
                    params![seq, next_json],
                )?;
                compacted_events += 1;
            }
        }
        tx.commit()?;

        Ok(CompactionReport {
            compacted_events,
            saved_bytes,
            retention_days,
        })
    }

    pub fn get_bootstrap_state(&self) -> Result<BootstrapState, StoreError> {
        let conn = self.conn();
        let mut proj_stmt = conn.prepare(
            "SELECT id, name, repo_path, default_branch, coordinator_instructions, adapter_override, created_at
             FROM projects ORDER BY created_at ASC",
        )?;
        let projects = proj_stmt
            .query_map([], row_to_project)?
            .collect::<Result<Vec<_>, _>>()?;

        let mut task_stmt = conn.prepare(
            "SELECT id, project_id, title, state, blocked_kind, stage,
                    worktree_path, branch_name, adapter_kind, task_template, session_id, last_error_summary,
                    quota_disk_limit_bytes, quota_timeout_secs, quota_max_errors,
                    disk_usage_bytes, unread_alert, muted, created_at, updated_at
             FROM tasks WHERE state != 'deleted' ORDER BY updated_at DESC, created_at ASC",
        )?;
        let tasks = task_stmt
            .query_map([], row_to_task)?
            .collect::<Result<Vec<_>, _>>()?;

        let mut ev_stmt = conn.prepare(
            "SELECT seq, event_id, task_id, project_id, source, kind, payload_json, created_at
             FROM events WHERE task_id IS NULL ORDER BY seq ASC",
        )?;
        let coordinator_events = ev_stmt
            .query_map([], row_to_event)?
            .collect::<Result<Vec<_>, _>>()?;

        let global_settings = self.get_global_settings_with_conn(&conn);

        Ok(BootstrapState {
            mode: self.mode.clone(),
            projects,
            tasks,
            coordinator_events,
            global_settings,
        })
    }

    pub fn list_projects(&self) -> Result<Vec<Project>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, name, repo_path, default_branch, coordinator_instructions, adapter_override, created_at
             FROM projects ORDER BY created_at ASC",
        )?;
        let projects = stmt
            .query_map([], row_to_project)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(projects)
    }

    pub fn delete_project(&self, project_id: &str) -> Result<(), StoreError> {
        let mut conn = self.conn.lock().map_err(|_| StoreError::LockPoisoned)?;
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM projects", [], |r| r.get(0))?;
        if count <= 1 {
            return Err(StoreError::NotFound(
                "至少需要保留一个项目，无法移除最后一个项目".to_string(),
            ));
        }
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM permission_grants WHERE task_id IN (SELECT id FROM tasks WHERE project_id = ?1)",
            params![project_id],
        )?;
        tx.execute(
            "DELETE FROM review_comments WHERE task_id IN (SELECT id FROM tasks WHERE project_id = ?1)",
            params![project_id],
        )?;
        tx.execute(
            "DELETE FROM checkpoints WHERE task_id IN (SELECT id FROM tasks WHERE project_id = ?1)",
            params![project_id],
        )?;
        tx.execute(
            "DELETE FROM events WHERE project_id = ?1",
            params![project_id],
        )?;
        tx.execute(
            "DELETE FROM tasks WHERE project_id = ?1",
            params![project_id],
        )?;
        let affected = tx.execute("DELETE FROM projects WHERE id = ?1", params![project_id])?;
        if affected == 0 {
            return Err(StoreError::NotFound(format!("project {project_id}")));
        }
        tx.commit()?;
        Ok(())
    }

    pub fn get_global_settings(&self) -> GlobalSettings {
        let conn = self.conn();
        self.get_global_settings_with_conn(&conn)
    }

    fn get_global_settings_with_conn(&self, conn: &Connection) -> GlobalSettings {
        conn.query_row(
            "SELECT value FROM meta WHERE key = ?1",
            params![GLOBAL_SETTINGS_KEY],
            |row| row.get::<_, String>(0),
        )
        .ok()
        .and_then(|json_str| serde_json::from_str::<GlobalSettings>(&json_str).ok())
        .unwrap_or_default()
    }

    pub fn save_global_settings(
        &self,
        settings: &GlobalSettings,
    ) -> Result<GlobalSettings, StoreError> {
        let normalized = GlobalSettings {
            model_label: if settings.model_label.trim().is_empty() {
                GlobalSettings::default().model_label
            } else {
                settings.model_label.trim().to_string()
            },
            opencode_bin: settings.opencode_bin.trim().to_string(),
            default_disk_limit_mb: settings.default_disk_limit_mb.max(64),
            default_timeout_secs: settings.default_timeout_secs.max(10),
            default_max_errors: settings.default_max_errors.max(1),
            default_adapter: match settings.default_adapter.trim() {
                "claude_code" => "claude_code".to_string(),
                "codex" => "codex".to_string(),
                "cursor" => "cursor".to_string(),
                "pi" => "pi".to_string(),
                _ => "opencode".to_string(),
            },
            claude_bin: settings.claude_bin.trim().to_string(),
            codex_bin: settings.codex_bin.trim().to_string(),
            cursor_bin: settings.cursor_bin.trim().to_string(),
            pi_bin: settings.pi_bin.trim().to_string(),
            share_package_caches: settings.share_package_caches,
            cargo_target_strategy: if settings.cargo_target_strategy.trim() == "isolated" {
                "isolated".to_string()
            } else {
                "shared".to_string()
            },
            macos_sandbox_enabled: settings.macos_sandbox_enabled,
            custom_vault_patterns: settings
                .custom_vault_patterns
                .iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            default_workspace_mode: if settings.default_workspace_mode.trim() == "direct" {
                "direct".to_string()
            } else {
                "worktree".to_string()
            },
            worktree_setup_command: settings.worktree_setup_command.trim().to_string(),
            permission_policy: match settings.permission_policy.trim().to_ascii_lowercase().as_str() {
                "strict" => "strict".to_string(),
                "bypass" => "bypass".to_string(),
                _ => "guardrail".to_string(),
            },
        };
        let payload = serde_json::to_string(&normalized)?;
        let conn = self.conn();
        conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![GLOBAL_SETTINGS_KEY, payload],
        )?;
        Ok(normalized)
    }

    pub fn update_coordinator_instructions(
        &self,
        project_id: &str,
        instructions: &str,
    ) -> Result<Project, StoreError> {
        let conn = self.conn();
        conn.execute(
            "UPDATE projects SET coordinator_instructions = ?2 WHERE id = ?1",
            params![project_id, instructions.trim()],
        )?;
        drop(conn);
        self.get_project(project_id)
    }

    pub fn list_tasks_by_project(&self, project_id: &str) -> Result<Vec<Task>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, project_id, title, state, blocked_kind, stage,
                    worktree_path, branch_name, adapter_kind, task_template, session_id, last_error_summary,
                    quota_disk_limit_bytes, quota_timeout_secs, quota_max_errors,
                    disk_usage_bytes, unread_alert, muted, created_at, updated_at
             FROM tasks WHERE project_id = ?1 AND state != 'deleted' ORDER BY updated_at DESC, created_at ASC",
        )?;
        let tasks = stmt
            .query_map(params![project_id], row_to_task)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(tasks)
    }

    pub fn recent_lesson_events(&self, task_id: &str) -> Result<Vec<HarnessEvent>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare_cached(
            "SELECT seq, event_id, task_id, project_id, source, kind, payload_json, created_at
             FROM events
             WHERE task_id = ?1
               AND seq > COALESCE(
                   (SELECT MAX(seq) FROM events WHERE task_id = ?1 AND kind = 'acceptance_ready'),
                   0
               )
               AND (
                   kind IN ('decision_required', 'decision_resolved', 'quota_warning', 'error', 'review_comments_sent')
                   OR (kind = 'message' AND source = 'user')
               )
             ORDER BY seq ASC",
        )?;
        let rows = stmt.query_map([task_id], row_to_event)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn get_task_detail(&self, task_id: &str) -> Result<TaskDetail, StoreError> {
        let conn = self.conn();
        let task = Self::get_task_with_conn(&conn, task_id)?;

        let mut ev_stmt = conn.prepare(
            "SELECT seq, event_id, task_id, project_id, source, kind, payload_json, created_at
             FROM events WHERE task_id = ?1 ORDER BY seq ASC",
        )?;
        let events = ev_stmt
            .query_map(params![task_id], row_to_event)?
            .collect::<Result<Vec<_>, _>>()?;

        let mut cp_stmt = conn.prepare(
            "SELECT id, task_id, label, git_tree_oid, session_anchor, changed_files_count, disk_delta_bytes, created_at
             FROM checkpoints WHERE task_id = ?1 ORDER BY created_at ASC",
        )?;
        let checkpoints = cp_stmt
            .query_map(params![task_id], row_to_checkpoint)?
            .collect::<Result<Vec<_>, _>>()?;

        let mut rc_stmt = conn.prepare(
            "SELECT id, task_id, file_path, line_number, side, body, status, created_at
             FROM review_comments WHERE task_id = ?1 ORDER BY created_at ASC",
        )?;
        let review_comments = rc_stmt
            .query_map(params![task_id], row_to_review_comment)?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(TaskDetail {
            task,
            events,
            checkpoints,
            review_comments,
        })
    }

    pub fn get_project(&self, project_id: &str) -> Result<Project, StoreError> {
        let conn = self.conn();
        conn.query_row(
            "SELECT id, name, repo_path, default_branch, coordinator_instructions, adapter_override, created_at
             FROM projects WHERE id = ?1",
            params![project_id],
            row_to_project,
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound(format!("project {project_id}")))
    }

    pub fn update_project_repo(
        &self,
        project_id: &str,
        name: &str,
        repo_path: &str,
        default_branch: &str,
    ) -> Result<Project, StoreError> {
        let conn = self.conn();
        conn.execute(
            "UPDATE projects SET name = ?2, repo_path = ?3, default_branch = ?4 WHERE id = ?1",
            params![project_id, name, repo_path, default_branch],
        )?;
        drop(conn);
        self.get_project(project_id)
    }

    pub fn set_task_session_id(&self, task_id: &str, session_id: &str) -> Result<(), StoreError> {
        let conn = self.conn();
        conn.execute(
            "UPDATE tasks SET session_id = ?2, updated_at = ?3 WHERE id = ?1",
            params![task_id, session_id, now_rfc3339()],
        )?;
        Ok(())
    }

    pub fn update_task_disk_usage(
        &self,
        task_id: &str,
        disk_bytes: i64,
    ) -> Result<Task, StoreError> {
        let conn = self.conn();
        conn.execute(
            "UPDATE tasks SET disk_usage_bytes = ?2, updated_at = ?3 WHERE id = ?1",
            params![task_id, disk_bytes, now_rfc3339()],
        )?;
        Self::get_task_with_conn(&conn, task_id)
    }

    pub fn get_checkpoint(&self, checkpoint_id: &str) -> Result<Checkpoint, StoreError> {
        let conn = self.conn();
        conn.query_row(
            "SELECT id, task_id, label, git_tree_oid, session_anchor, changed_files_count, disk_delta_bytes, created_at
             FROM checkpoints WHERE id = ?1",
            params![checkpoint_id],
            row_to_checkpoint,
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound(format!("checkpoint {checkpoint_id}")))
    }

    pub fn list_checkpoints(&self, task_id: &str) -> Result<Vec<Checkpoint>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, task_id, label, git_tree_oid, session_anchor, changed_files_count, disk_delta_bytes, created_at
             FROM checkpoints WHERE task_id = ?1 ORDER BY created_at ASC",
        )?;
        let rows = stmt
            .query_map(params![task_id], row_to_checkpoint)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn get_task(&self, task_id: &str) -> Result<Task, StoreError> {
        let conn = self.conn();
        Self::get_task_with_conn(&conn, task_id)
    }

    pub fn ack_task_alert(&self, task_id: &str) -> Result<Task, StoreError> {
        let conn = self.conn();
        conn.execute(
            "UPDATE tasks SET unread_alert = 0, updated_at = ?2 WHERE id = ?1",
            params![task_id, now_rfc3339()],
        )?;
        Self::get_task_with_conn(&conn, task_id)
    }

    pub fn toggle_task_mute(&self, task_id: &str) -> Result<Task, StoreError> {
        let conn = self.conn();
        conn.execute(
            "UPDATE tasks SET muted = CASE WHEN muted = 1 THEN 0 ELSE 1 END, updated_at = ?2 WHERE id = ?1",
            params![task_id, now_rfc3339()],
        )?;
        Self::get_task_with_conn(&conn, task_id)
    }

    pub fn create_task_with_dispatch(
        &self,
        project_id: &str,
        title: &str,
        prompt: &str,
        real_worktree: Option<(&str, &str)>,
    ) -> Result<DispatchedTask, StoreError> {
        let is_live = !self.is_demo();
        if real_worktree.is_some() != is_live {
            return Err(StoreError::Mode("任务工作区与运行模式不匹配"));
        }
        let (worktree, branch) = match real_worktree {
            Some((wt, br)) => (wt.to_string(), br.to_string()),
            None => {
                let short_slug = slugify_short(title);
                (
                    format!("demo://{}", short_slug),
                    format!("kerb/{}", short_slug),
                )
            }
        };
        let settings = self.get_global_settings();
        let adapter_kind = self
            .get_project(project_id)
            .ok()
            .and_then(|p| p.adapter_override)
            .filter(|s| !s.trim().is_empty())
            .map(|ov| crate::adapters::normalize_adapter_kind(&ov))
            .unwrap_or_else(|| crate::adapters::normalize_adapter_kind(&settings.default_adapter));
        let initial_stage = if is_live {
            format!("{adapter_kind} 启动中...")
        } else {
            "已派发 · 演示模式".to_string()
        };
        let disk_limit_bytes = settings.default_disk_limit_mb.max(64) * 1024 * 1024;
        let task = self.insert_task_row_full(
            project_id,
            title,
            TaskState::Running,
            &initial_stage,
            &worktree,
            &branch,
            adapter_kind,
            None,
            disk_limit_bytes,
            settings.default_timeout_secs.max(10),
            settings.default_max_errors.max(1),
            if is_live { 0 } else { 42 * 1024 * 1024 },
        )?;

        let mut emitted = Vec::new();
        // Coordinator user message + bot confirmation
        emitted.push(self.append_event(NewEvent {
            task_id: None,
            project_id: project_id.to_string(),
            source: EventSource::User,
            kind: EventKind::Message,
            payload: json!({ "role": "user", "text": prompt }),
        })?);
        let bot_text = if is_live {
            format!(
                "已为「{}」准备工作区（{}），正在启动 {}。平时静默，仅在 Blocked / Failed / Done 时汇报。",
                title, branch, adapter_kind
            )
        } else {
            format!(
                "已为「{}」创建演示任务（{}）。仅模拟 {} 执行，不访问本地仓库。",
                title, branch, adapter_kind
            )
        };
        emitted.push(self.append_event(NewEvent {
            task_id: None,
            project_id: project_id.to_string(),
            source: EventSource::Coordinator,
            kind: EventKind::Message,
            payload: json!({
                "role": "bot",
                "text": bot_text,
                "dispatched_task_id": task.id
            }),
        })?);
        emitted.push(self.append_event(NewEvent {
            task_id: Some(task.id.clone()),
            project_id: project_id.to_string(),
            source: EventSource::Harness,
            kind: EventKind::StateChanged,
            payload: json!({"to":"running", "stage":initial_stage}),
        })?);

        let fresh_task = self.get_task(&task.id)?;
        Ok((fresh_task, emitted))
    }

    pub fn save_review_comment(
        &self,
        task_id: &str,
        file_path: &str,
        line_number: i64,
        side: &str,
        body: &str,
    ) -> Result<ReviewComment, StoreError> {
        let comment = ReviewComment {
            id: new_id(),
            task_id: task_id.to_string(),
            file_path: file_path.to_string(),
            line_number,
            side: side.to_string(),
            body: body.to_string(),
            status: "draft".to_string(),
            created_at: now_rfc3339(),
        };
        let conn = self.conn();
        conn.execute(
            "INSERT INTO review_comments (id, task_id, file_path, line_number, side, body, status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'draft', ?7)",
            params![
                comment.id,
                comment.task_id,
                comment.file_path,
                comment.line_number,
                comment.side,
                comment.body,
                comment.created_at
            ],
        )?;
        Ok(comment)
    }

    pub fn delete_review_comment(&self, comment_id: &str) -> Result<(), StoreError> {
        let conn = self.conn();
        conn.execute(
            "DELETE FROM review_comments WHERE id = ?1",
            params![comment_id],
        )?;
        Ok(())
    }

    pub fn submit_review_comments(
        &self,
        task_id: &str,
    ) -> Result<(HarnessEvent, Option<Task>), StoreError> {
        let task = self.get_task(task_id)?;
        let drafts: Vec<ReviewCommentEntry> = {
            let conn = self.conn();
            let mut stmt = conn.prepare(
                "SELECT id, file_path, line_number, side, body
                 FROM review_comments WHERE task_id = ?1 AND status = 'draft' ORDER BY created_at ASC",
            )?;
            let rows = stmt
                .query_map(params![task_id], |row| {
                    Ok(ReviewCommentEntry {
                        id: row.get(0)?,
                        path: row.get(1)?,
                        line: row.get(2)?,
                        side: row.get(3)?,
                        body: row.get(4)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            rows
        };

        if drafts.is_empty() {
            return Err(StoreError::NotFound("no draft review comments".to_string()));
        }

        self.append_event(NewEvent {
            task_id: Some(task.id),
            project_id: task.project_id,
            source: EventSource::User,
            kind: EventKind::ReviewCommentsSent,
            payload: json!({ "comments": drafts }),
        })
    }

    pub fn merge_task(
        &self,
        task_id: &str,
    ) -> Result<Vec<(HarnessEvent, Option<Task>)>, StoreError> {
        let task = self.get_task(task_id)?;
        let project = self.get_project(&task.project_id)?;
        let (stage, summary) = if self.is_demo() {
            (
                "模拟合并完成",
                format!("已模拟合并「{}」，未修改本地文件。", task.title),
            )
        } else if project.repo_path == task.worktree_path {
            (
                "已标记合入",
                format!("主目录任务「{}」已标记为合入。", task.title),
            )
        } else {
            (
                "已合入并安全回收",
                format!(
                    "已将「{}」合入 {} 并回收 Worktree。",
                    task.title, project.default_branch
                ),
            )
        };
        let mut emitted = Vec::new();

        emitted.push(self.append_event(NewEvent {
            task_id: Some(task.id.clone()),
            project_id: task.project_id.clone(),
            source: EventSource::Harness,
            kind: EventKind::StateChanged,
            payload: json!({
                "from": task.state.as_str(),
                "to": "merged",
                "stage": stage,
                "disk_usage_bytes": 0,
                "released_bytes": task.disk_usage_bytes
            }),
        })?);
        emitted.push(self.append_event(NewEvent {
            task_id: None,
            project_id: task.project_id,
            source: EventSource::Coordinator,
            kind: EventKind::Message,
            payload: json!({
                "role": "bot",
                "text": summary
            }),
        })?);
        Ok(emitted)
    }

    pub fn archive_task(
        &self,
        task_id: &str,
    ) -> Result<Vec<(HarnessEvent, Option<Task>)>, StoreError> {
        let task = self.get_task(task_id)?;
        let mut emitted = Vec::new();
        emitted.push(self.append_event(NewEvent {
            task_id: Some(task.id.clone()),
            project_id: task.project_id.clone(),
            source: EventSource::User,
            kind: EventKind::StateChanged,
            payload: json!({
                "from": task.state.as_str(),
                "to": "archived",
                "stage": "已归档",
                "disk_usage_bytes": 0,
                "released_bytes": task.disk_usage_bytes
            }),
        })?);
        emitted.push(self.append_event(NewEvent {
            task_id: None,
            project_id: task.project_id,
            source: EventSource::Coordinator,
            kind: EventKind::Message,
            payload: json!({
                "role": "bot",
                "text": format!("已归档任务「{}」，事件流已保留供回溯。", task.title)
            }),
        })?);
        Ok(emitted)
    }

    pub fn soft_delete_task(
        &self,
        task_id: &str,
    ) -> Result<(HarnessEvent, Option<Task>), StoreError> {
        let task = self.get_task(task_id)?;
        self.append_event(NewEvent {
            task_id: Some(task.id.clone()),
            project_id: task.project_id,
            source: EventSource::User,
            kind: EventKind::StateChanged,
            payload: json!({
                "from": task.state.as_str(),
                "to": "deleted",
                "stage": "已删除（24小时后自动清除）",
                "disk_usage_bytes": 0,
                "released_bytes": task.disk_usage_bytes
            }),
        })
    }

    pub fn list_autopilots(&self) -> Result<Vec<Autopilot>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, project_id, name, prompt, adapter_override, precheck_command,
                    last_precheck_status, interval_minutes, enabled, last_run_at,
                    next_run_at, last_task_id, created_at
             FROM autopilots ORDER BY created_at DESC",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(Autopilot {
                    id: row.get(0)?,
                    project_id: row.get(1)?,
                    name: row.get(2)?,
                    prompt: row.get(3)?,
                    adapter_override: row.get(4)?,
                    precheck_command: row.get(5)?,
                    last_precheck_status: row.get(6)?,
                    interval_minutes: row.get(7)?,
                    enabled: row.get::<_, i64>(8)? != 0,
                    last_run_at: row.get(9)?,
                    next_run_at: row.get(10)?,
                    last_task_id: row.get(11)?,
                    created_at: row.get(12)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn get_autopilot(&self, id: &str) -> Result<Autopilot, StoreError> {
        let conn = self.conn();
        conn.query_row(
            "SELECT id, project_id, name, prompt, adapter_override, precheck_command,
                    last_precheck_status, interval_minutes, enabled, last_run_at,
                    next_run_at, last_task_id, created_at
             FROM autopilots WHERE id = ?1",
            params![id],
            |row| {
                Ok(Autopilot {
                    id: row.get(0)?,
                    project_id: row.get(1)?,
                    name: row.get(2)?,
                    prompt: row.get(3)?,
                    adapter_override: row.get(4)?,
                    precheck_command: row.get(5)?,
                    last_precheck_status: row.get(6)?,
                    interval_minutes: row.get(7)?,
                    enabled: row.get::<_, i64>(8)? != 0,
                    last_run_at: row.get(9)?,
                    next_run_at: row.get(10)?,
                    last_task_id: row.get(11)?,
                    created_at: row.get(12)?,
                })
            },
        )
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => StoreError::NotFound(format!("autopilot {id}")),
            other => StoreError::Sql(other),
        })
    }

    pub fn create_autopilot(&self, input: &AutopilotCreateInput) -> Result<Autopilot, StoreError> {
        let interval = input.interval_minutes.clamp(5, 10_080);
        let now = chrono::Utc::now();
        let next = (now + chrono::Duration::minutes(interval)).to_rfc3339();
        let created_at = now.to_rfc3339();
        let ap = Autopilot {
            id: new_id(),
            project_id: input.project_id.clone(),
            name: input.name.trim().to_string(),
            prompt: input.prompt.trim().to_string(),
            adapter_override: input
                .adapter_override
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            precheck_command: input
                .precheck_command
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            last_precheck_status: None,
            interval_minutes: interval,
            enabled: true,
            last_run_at: None,
            next_run_at: next,
            last_task_id: None,
            created_at,
        };
        let conn = self.conn();
        conn.execute(
            "INSERT INTO autopilots (id, project_id, name, prompt, adapter_override, precheck_command, last_precheck_status, interval_minutes, enabled, last_run_at, next_run_at, last_task_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7, 1, NULL, ?8, NULL, ?9)",
            params![
                ap.id,
                ap.project_id,
                ap.name,
                ap.prompt,
                ap.adapter_override,
                ap.precheck_command,
                ap.interval_minutes,
                ap.next_run_at,
                ap.created_at
            ],
        )?;
        Ok(ap)
    }

    pub fn toggle_autopilot(&self, id: &str, enabled: bool) -> Result<Autopilot, StoreError> {
        {
            let conn = self.conn();
            let now = chrono::Utc::now();
            if enabled {
                let interval: i64 = conn
                    .query_row(
                        "SELECT interval_minutes FROM autopilots WHERE id = ?1",
                        params![id],
                        |r| r.get(0),
                    )
                    .map_err(|_| StoreError::NotFound(format!("autopilot {id}")))?;
                let next = (now + chrono::Duration::minutes(interval.max(5))).to_rfc3339();
                conn.execute(
                    "UPDATE autopilots SET enabled = 1, next_run_at = ?2 WHERE id = ?1",
                    params![id, next],
                )?;
            } else {
                conn.execute(
                    "UPDATE autopilots SET enabled = 0 WHERE id = ?1",
                    params![id],
                )?;
            }
        }
        self.get_autopilot(id)
    }

    pub fn delete_autopilot(&self, id: &str) -> Result<(), StoreError> {
        let conn = self.conn();
        conn.execute("DELETE FROM autopilots WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn list_due_autopilots(&self) -> Result<Vec<Autopilot>, StoreError> {
        let now = now_rfc3339();
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, project_id, name, prompt, adapter_override, precheck_command,
                    last_precheck_status, interval_minutes, enabled, last_run_at,
                    next_run_at, last_task_id, created_at
             FROM autopilots
             WHERE enabled = 1 AND next_run_at <= ?1
             ORDER BY next_run_at ASC",
        )?;
        let rows = stmt
            .query_map(params![now], |row| {
                Ok(Autopilot {
                    id: row.get(0)?,
                    project_id: row.get(1)?,
                    name: row.get(2)?,
                    prompt: row.get(3)?,
                    adapter_override: row.get(4)?,
                    precheck_command: row.get(5)?,
                    last_precheck_status: row.get(6)?,
                    interval_minutes: row.get(7)?,
                    enabled: row.get::<_, i64>(8)? != 0,
                    last_run_at: row.get(9)?,
                    next_run_at: row.get(10)?,
                    last_task_id: row.get(11)?,
                    created_at: row.get(12)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn mark_autopilot_dispatched(
        &self,
        id: &str,
        task_id: &str,
        precheck_status: Option<&str>,
    ) -> Result<(), StoreError> {
        let conn = self.conn();
        let interval: i64 = conn
            .query_row(
                "SELECT interval_minutes FROM autopilots WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .map_err(|_| StoreError::NotFound(format!("autopilot {id}")))?;
        let now = chrono::Utc::now();
        let next = (now + chrono::Duration::minutes(interval.max(5))).to_rfc3339();
        conn.execute(
            "UPDATE autopilots SET last_run_at = ?2, next_run_at = ?3, last_task_id = ?4, last_precheck_status = ?5 WHERE id = ?1",
            params![id, now.to_rfc3339(), next, task_id, precheck_status],
        )?;
        Ok(())
    }

    pub fn mark_autopilot_precheck_passed(&self, id: &str) -> Result<(), StoreError> {
        let conn = self.conn();
        let interval: i64 = conn
            .query_row(
                "SELECT interval_minutes FROM autopilots WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .map_err(|_| StoreError::NotFound(format!("autopilot {id}")))?;
        let now = chrono::Utc::now();
        let next = (now + chrono::Duration::minutes(interval.max(5))).to_rfc3339();
        conn.execute(
            "UPDATE autopilots SET last_run_at = ?2, next_run_at = ?3, last_precheck_status = 'passed_0_token' WHERE id = ?1",
            params![id, now.to_rfc3339(), next],
        )?;
        Ok(())
    }

    pub fn purge_expired_deleted_tasks(&self, retention_hours: i64) -> Result<usize, StoreError> {
        let cutoff = chrono::Utc::now() - chrono::Duration::hours(retention_hours.max(0));
        let mut conn = self.conn.lock().map_err(|_| StoreError::LockPoisoned)?;
        let expired_ids: Vec<String> = {
            let mut stmt =
                conn.prepare("SELECT id, updated_at FROM tasks WHERE state = 'deleted'")?;
            let rows = stmt.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            let mut ids = Vec::new();
            for row in rows {
                let (id, updated_at) = row?;
                if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(&updated_at) {
                    if dt.with_timezone(&chrono::Utc) <= cutoff {
                        ids.push(id);
                    }
                }
            }
            ids
        };
        if expired_ids.is_empty() {
            return Ok(0);
        }
        let tx = conn.transaction()?;
        for tid in &expired_ids {
            tx.execute(
                "DELETE FROM permission_grants WHERE task_id = ?1",
                params![tid],
            )?;
            tx.execute(
                "DELETE FROM review_comments WHERE task_id = ?1",
                params![tid],
            )?;
            tx.execute("DELETE FROM checkpoints WHERE task_id = ?1", params![tid])?;
            tx.execute("DELETE FROM events WHERE task_id = ?1", params![tid])?;
            tx.execute("DELETE FROM tasks WHERE id = ?1", params![tid])?;
        }
        tx.commit()?;
        Ok(expired_ids.len())
    }

    pub fn simulate_event(
        &self,
        kind: &str,
        task_id: Option<&str>,
    ) -> Result<(HarnessEvent, Option<Task>), StoreError> {
        if !self.is_demo() {
            return Err(StoreError::Mode("Live 模式禁止模拟事件"));
        }
        let boot = self.get_bootstrap_state()?;
        let target_task = if let Some(tid) = task_id {
            boot.tasks.into_iter().find(|t| t.id == tid)
        } else {
            boot.tasks
                .iter()
                .find(|t| t.state == TaskState::Blocked)
                .or_else(|| boot.tasks.iter().find(|t| t.state == TaskState::Running))
                .or_else(|| boot.tasks.first())
                .cloned()
        }
        .ok_or_else(|| StoreError::NotFound("no task available for simulation".to_string()))?;

        match kind {
            "blocked_quota" | "blocked" => self.append_event(NewEvent {
                task_id: Some(target_task.id.clone()),
                project_id: target_task.project_id,
                source: EventSource::Harness,
                kind: EventKind::DecisionRequired,
                payload: json!({
                    "card_id": new_id(),
                    "kind": "quota",
                    "summary": format!("模拟告警：任务「{}」磁盘增量逼近上限，请拍板扩容或清理缓存。", target_task.title),
                    "context_preview": "主要占用来源:\n  target/debug/deps/   940 MB\n  node_modules/.cache/ 112 MB",
                    "actions": [
                        { "id": "expand", "label": "批准 +1GB", "key": "Y", "style": "primary" },
                        { "id": "clean", "label": "清理旧缓存并继续", "key": "E", "style": "" },
                        { "id": "reject", "label": "拒绝并换方案", "key": "N", "style": "ghost" }
                    ]
                }),
            }),
            "error" | "failed" => self.append_event(NewEvent {
                task_id: Some(target_task.id.clone()),
                project_id: target_task.project_id,
                source: EventSource::Harness,
                kind: EventKind::Error,
                payload: json!({
                    "card_id": new_id(),
                    "kind": "error",
                    "summary": format!("模拟熔断：任务「{}」连续 3 次执行失败，已自动暂停。", target_task.title),
                    "context_preview": "error[E0308]: mismatched types\n  --> src/webhook/queue.rs:84:12\nretry_count = 3/3 (circuit breaker tripped)",
                    "actions": [
                        { "id": "retry", "label": "重置计数并重试", "key": "Y", "style": "primary" },
                        { "id": "reject", "label": "暂缓处理", "key": "N", "style": "ghost" }
                    ]
                }),
            }),
            "done" | "acceptance_ready" => self.append_event(NewEvent {
                task_id: Some(target_task.id.clone()),
                project_id: target_task.project_id,
                source: EventSource::Coordinator,
                kind: EventKind::AcceptanceReady,
                payload: json!({
                    "summary": "模拟完成：全部目标改动已应用并通过本地测试，等待你的静默验收（不会弹 Toast 打扰）。",
                    "changed_files": [
                        { "path": "src/simulated/patch.ts", "added": 24, "deleted": 6 }
                    ],
                    "disk_usage_bytes": target_task.disk_usage_bytes,
                    "test_status": "passed",
                    "test_label": "PASSED (12/12)",
                    "diff_files": []
                }),
            }),
            "checkpoint" => self.append_event(NewEvent {
                task_id: Some(target_task.id.clone()),
                project_id: target_task.project_id,
                source: EventSource::Harness,
                kind: EventKind::CheckpointCreated,
                payload: json!({
                    "checkpoint_id": new_id(),
                    "label": "模拟快照锚点",
                    "git_tree_oid": format!("tree:{}", &new_id()[24..30]),
                    "session_anchor": "sess:opencode/sim",
                    "changed_files_count": 2,
                    "disk_delta_bytes": 12 * 1024 * 1024
                }),
            }),
            _ => self.append_event(NewEvent {
                task_id: Some(target_task.id.clone()),
                project_id: target_task.project_id,
                source: EventSource::AdapterOpencode,
                kind: EventKind::ToolCallBatch,
                payload: json!({
                    "count": 4,
                    "label": "04 TOOLS · 3.2s",
                    "duration_ms": 3200,
                    "summary": "read_file×2 · cargo check×2",
                    "items": [
                        { "tool": "read_file", "summary": "src/lib.rs", "status": "ok", "duration_ms": 8 },
                        { "tool": "cargo check", "summary": "checked workspace", "status": "ok", "duration_ms": 3180 }
                    ]
                }),
            }),
        }
    }

    fn get_task_with_conn(conn: &Connection, task_id: &str) -> Result<Task, StoreError> {
        conn.query_row(
            "SELECT id, project_id, title, state, blocked_kind, stage,
                    worktree_path, branch_name, adapter_kind, task_template, session_id, last_error_summary,
                    quota_disk_limit_bytes, quota_timeout_secs, quota_max_errors,
                    disk_usage_bytes, unread_alert, muted, created_at, updated_at
             FROM tasks WHERE id = ?1",
            params![task_id],
            row_to_task,
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound(format!("task {task_id}")))
    }
}

fn apply_projection(
    tx: &rusqlite::Transaction<'_>,
    task_id: &str,
    kind: EventKind,
    payload: &Value,
    ts: &str,
    is_demo: bool,
) -> Result<(), StoreError> {
    match kind {
        EventKind::StateChanged => {
            if let Some(to) = payload.get("to").and_then(|v| v.as_str()) {
                let stage = payload.get("stage").and_then(|v| v.as_str()).unwrap_or(to);
                let disk = payload.get("disk_usage_bytes").and_then(|v| v.as_i64());
                let clear_blocked = to != "blocked" && to != "failed";
                if let Some(disk_bytes) = disk {
                    tx.execute(
                        "UPDATE tasks SET state = ?2, stage = ?3, disk_usage_bytes = ?4,
                         blocked_kind = CASE WHEN ?5 THEN NULL ELSE blocked_kind END,
                         unread_alert = CASE WHEN ?5 THEN 0 ELSE unread_alert END,
                         updated_at = ?6 WHERE id = ?1",
                        params![task_id, to, stage, disk_bytes, clear_blocked, ts],
                    )?;
                } else {
                    tx.execute(
                        "UPDATE tasks SET state = ?2, stage = ?3,
                         blocked_kind = CASE WHEN ?4 THEN NULL ELSE blocked_kind END,
                         unread_alert = CASE WHEN ?4 THEN 0 ELSE unread_alert END,
                         updated_at = ?5 WHERE id = ?1",
                        params![task_id, to, stage, clear_blocked, ts],
                    )?;
                }
            }
        }
        EventKind::CrashRecovered => {
            let reason = payload
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("应用重启中断 · 待恢复");
            tx.execute(
                "UPDATE tasks SET state = 'failed', stage = ?2, last_error_summary = ?2, updated_at = ?3 WHERE id = ?1",
                params![task_id, reason, ts],
            )?;
        }
        EventKind::DecisionRequired => {
            let bkind = payload
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or("question");
            let stage = match bkind {
                "quota" => "等待扩容拍板",
                "permission" => "等待执行确认",
                "error" => "等待报错处理",
                _ => "等待拍板",
            };
            let err_summary = if bkind == "error" {
                payload.get("summary").and_then(|v| v.as_str())
            } else {
                None
            };
            tx.execute(
                "UPDATE tasks SET state = 'blocked', blocked_kind = ?2, stage = ?3,
                 unread_alert = 1, last_error_summary = COALESCE(?4, last_error_summary),
                 updated_at = ?5 WHERE id = ?1",
                params![task_id, bkind, stage, err_summary, ts],
            )?;
        }
        EventKind::DecisionResolved => {
            let action_id = payload
                .get("action_id")
                .and_then(|v| v.as_str())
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
                .and_then(|v| v.as_bool())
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
                .and_then(|v| v.as_i64())
                .unwrap_or(if action_id == "expand" {
                    DEFAULT_DISK_LIMIT_BYTES
                } else {
                    0
                });
            let new_disk: Option<i64> = payload
                .get("disk_usage_bytes")
                .and_then(|v| v.as_i64())
                .or(if is_demo && action_id == "clean" {
                    Some(240 * 1024 * 1024)
                } else {
                    None
                });
            if let Some(disk_bytes) = new_disk {
                tx.execute(
                    "UPDATE tasks SET state = 'running', blocked_kind = NULL, stage = '已恢复执行...',
                     unread_alert = 0, quota_disk_limit_bytes = quota_disk_limit_bytes + ?2,
                     disk_usage_bytes = ?3, updated_at = ?4 WHERE id = ?1",
                    params![task_id, quota_delta, disk_bytes, ts],
                )?;
            } else {
                tx.execute(
                    "UPDATE tasks SET state = 'running', blocked_kind = NULL, stage = '已恢复执行...',
                     unread_alert = 0, quota_disk_limit_bytes = quota_disk_limit_bytes + ?2,
                     updated_at = ?3 WHERE id = ?1",
                    params![task_id, quota_delta, ts],
                )?;
            }
        }
        EventKind::Error => {
            let err_summary = payload
                .get("summary")
                .or_else(|| payload.get("message"))
                .and_then(|v| v.as_str());
            tx.execute(
                "UPDATE tasks SET state = 'failed', blocked_kind = 'error', stage = '执行报错熔断',
                 unread_alert = 1, last_error_summary = COALESCE(?2, last_error_summary),
                 updated_at = ?3 WHERE id = ?1",
                params![task_id, err_summary, ts],
            )?;
        }
        EventKind::AcceptanceReady => {
            let disk = payload.get("disk_usage_bytes").and_then(|v| v.as_i64());
            if let Some(disk_bytes) = disk {
                tx.execute(
                    "UPDATE tasks SET state = 'done', blocked_kind = NULL, stage = '待验收',
                     unread_alert = 0, disk_usage_bytes = ?2, updated_at = ?3 WHERE id = ?1",
                    params![task_id, disk_bytes, ts],
                )?;
            } else {
                tx.execute(
                    "UPDATE tasks SET state = 'done', blocked_kind = NULL, stage = '待验收',
                     unread_alert = 0, updated_at = ?2 WHERE id = ?1",
                    params![task_id, ts],
                )?;
            }
        }
        EventKind::CheckpointCreated => {
            let cp_id = payload
                .get("checkpoint_id")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(new_id);
            let label = payload
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or("Checkpoint");
            let oid = payload
                .get("git_tree_oid")
                .and_then(|v| v.as_str())
                .unwrap_or("tree:000000");
            let anchor = payload.get("session_anchor").and_then(|v| v.as_str());
            let files_count = payload
                .get("changed_files_count")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let disk_delta = payload
                .get("disk_delta_bytes")
                .and_then(|v| v.as_i64())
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
            tx.execute(
                "UPDATE review_comments SET status = 'sent' WHERE task_id = ?1 AND status = 'draft'",
                params![task_id],
            )?;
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

pub fn slugify_short(title: &str) -> String {
    let mut out = String::new();
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if (ch == ' ' || ch == '-' || ch == '_') && !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 18 {
            break;
        }
    }
    let suffix = &new_id()[28..36];
    if out.is_empty() {
        format!("task-{}", suffix)
    } else {
        format!("{}-{}", out.trim_end_matches('-'), suffix)
    }
}

fn row_to_project(row: &Row<'_>) -> rusqlite::Result<Project> {
    Ok(Project {
        id: row.get(0)?,
        name: row.get(1)?,
        repo_path: row.get(2)?,
        default_branch: row.get(3)?,
        coordinator_instructions: row.get(4)?,
        adapter_override: row.get(5)?,
        created_at: row.get(6)?,
    })
}

fn row_to_task(row: &Row<'_>) -> rusqlite::Result<Task> {
    let state_str: String = row.get(3)?;
    let blocked_str: Option<String> = row.get(4)?;
    let unread_i: i64 = row.get(16)?;
    let muted_i: i64 = row.get(17)?;
    Ok(Task {
        id: row.get(0)?,
        project_id: row.get(1)?,
        title: row.get(2)?,
        state: TaskState::from_db(&state_str),
        blocked_kind: blocked_str.as_deref().and_then(BlockedKind::from_db),
        stage: row.get(5)?,
        worktree_path: row.get(6)?,
        branch_name: row.get(7)?,
        adapter_kind: row.get(8)?,
        task_template: row.get(9)?,
        session_id: row.get(10)?,
        last_error_summary: row.get(11)?,
        quota_disk_limit_bytes: row.get(12)?,
        quota_timeout_secs: row.get(13)?,
        quota_max_errors: row.get(14)?,
        disk_usage_bytes: row.get(15)?,
        unread_alert: unread_i != 0,
        muted: muted_i != 0,
        created_at: row.get(18)?,
        updated_at: row.get(19)?,
    })
}

fn row_to_event(row: &Row<'_>) -> rusqlite::Result<HarnessEvent> {
    let source_str: String = row.get(4)?;
    let kind_str: String = row.get(5)?;
    let payload_json: String = row.get(6)?;
    let payload: Value = serde_json::from_str(&payload_json).unwrap_or(Value::Null);
    Ok(HarnessEvent {
        seq: row.get(0)?,
        event_id: row.get(1)?,
        task_id: row.get(2)?,
        project_id: row.get(3)?,
        source: EventSource::from_db(&source_str),
        kind: EventKind::from_db(&kind_str),
        payload,
        timestamp: row.get(7)?,
    })
}

fn row_to_checkpoint(row: &Row<'_>) -> rusqlite::Result<Checkpoint> {
    Ok(Checkpoint {
        id: row.get(0)?,
        task_id: row.get(1)?,
        label: row.get(2)?,
        git_tree_oid: row.get(3)?,
        session_anchor: row.get(4)?,
        changed_files_count: row.get(5)?,
        disk_delta_bytes: row.get(6)?,
        created_at: row.get(7)?,
    })
}

fn row_to_review_comment(row: &Row<'_>) -> rusqlite::Result<ReviewComment> {
    Ok(ReviewComment {
        id: row.get(0)?,
        task_id: row.get(1)?,
        file_path: row.get(2)?,
        line_number: row.get(3)?,
        side: row.get(4)?,
        body: row.get(5)?,
        status: row.get(6)?,
        created_at: row.get(7)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db_path(label: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("kerb-test-{}-{}.db", label, new_id()))
    }

    #[test]
    fn wal_mode_and_schema_initialized() {
        let path = temp_db_path("wal");
        let store = EventStore::open(&path).expect("open db");
        assert_eq!(store.journal_mode().unwrap().to_lowercase(), "wal");

        let tables: Vec<String> = {
            let conn = store.conn();
            let mut stmt = conn
                .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
                .unwrap();
            stmt.query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        for expected in [
            "projects",
            "tasks",
            "events",
            "checkpoints",
            "review_comments",
        ] {
            assert!(
                tables.contains(&expected.to_string()),
                "missing table {expected}"
            );
        }

        drop(store);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn append_only_events_and_restart_persistence() {
        let path = temp_db_path("persist");
        let task_id: String;
        let first_event_id: String;

        {
            let store = EventStore::open(&path).expect("open db first time");
            let project = store
                .create_project("test-proj", "/tmp/repo", "main", "stay silent")
                .unwrap();
            let task = store
                .insert_task_row(
                    &project.id,
                    "Test Task",
                    TaskState::Running,
                    "init",
                    "/tmp/wt",
                    "kerb/test",
                    DEFAULT_DISK_LIMIT_BYTES,
                    100 * 1024 * 1024,
                )
                .unwrap();
            task_id = task.id.clone();

            let (ev1, _) = store
                .append_event(NewEvent {
                    task_id: Some(task_id.clone()),
                    project_id: project.id.clone(),
                    source: EventSource::AdapterOpencode,
                    kind: EventKind::ToolCallBatch,
                    payload: json!({ "count": 3, "label": "03 TOOLS", "duration_ms": 900, "items": [] }),
                })
                .unwrap();
            first_event_id = ev1.event_id.clone();
            assert_eq!(
                uuid::Uuid::parse_str(&first_event_id)
                    .unwrap()
                    .get_version_num(),
                7
            );

            let (ev2, _) = store
                .append_event(NewEvent {
                    task_id: Some(task_id.clone()),
                    project_id: project.id.clone(),
                    source: EventSource::Harness,
                    kind: EventKind::CheckpointCreated,
                    payload: json!({
                        "checkpoint_id": new_id(),
                        "label": "cp1",
                        "git_tree_oid": "tree:abc123",
                        "changed_files_count": 1,
                        "disk_delta_bytes": 1024
                    }),
                })
                .unwrap();
            assert!(ev2.seq > ev1.seq);

            let (_, blocked_task) = store
                .append_event(NewEvent {
                    task_id: Some(task_id.clone()),
                    project_id: project.id.clone(),
                    source: EventSource::Harness,
                    kind: EventKind::DecisionRequired,
                    payload: json!({
                        "card_id": "card-1",
                        "kind": "quota",
                        "summary": "over limit",
                        "actions": []
                    }),
                })
                .unwrap();
            let bt = blocked_task.unwrap();
            assert_eq!(bt.state, TaskState::Blocked);
            assert_eq!(bt.blocked_kind, Some(BlockedKind::Quota));
            assert!(bt.unread_alert);

            // Auto-ack check
            let acked = store.ack_task_alert(&task_id).unwrap();
            assert!(!acked.unread_alert);

            // Resolve with expand (+1GB quota)
            let (_, resumed) = store
                .append_event(NewEvent {
                    task_id: Some(task_id.clone()),
                    project_id: project.id.clone(),
                    source: EventSource::User,
                    kind: EventKind::DecisionResolved,
                    payload: json!({
                        "card_id": "card-1",
                        "kind": "quota",
                        "action_id": "expand",
                        "action_label": "批准 +1GB"
                    }),
                })
                .unwrap();
            let rt = resumed.unwrap();
            assert_eq!(rt.state, TaskState::Running);
            assert_eq!(rt.quota_disk_limit_bytes, DEFAULT_DISK_LIMIT_BYTES * 2);

            // Acceptance ready
            let (_, done_task) = store
                .append_event(NewEvent {
                    task_id: Some(task_id.clone()),
                    project_id: project.id.clone(),
                    source: EventSource::Coordinator,
                    kind: EventKind::AcceptanceReady,
                    payload: json!({ "summary": "done", "changed_files": [], "disk_usage_bytes": 200, "test_status": "passed" }),
                })
                .unwrap();
            assert_eq!(done_task.unwrap().state, TaskState::Done);

            // Save & submit review comment
            let comment = store
                .save_review_comment(&task_id, "src/a.rs", 10, "new", "判空")
                .unwrap();
            assert_eq!(comment.status, "draft");
            let (_, rev_task) = store.submit_review_comments(&task_id).unwrap();
            assert_eq!(rev_task.unwrap().state, TaskState::Reviewing);

            // Simulate app restart by dropping store
        }

        let reopened = EventStore::open(&path).expect("reopen db after restart");
        let detail = reopened.get_task_detail(&task_id).unwrap();
        assert_eq!(detail.task.state, TaskState::Reviewing);
        assert_eq!(
            detail.task.quota_disk_limit_bytes,
            DEFAULT_DISK_LIMIT_BYTES * 2
        );
        assert_eq!(detail.events.len(), 6);
        assert_eq!(detail.events[0].event_id, first_event_id);
        for w in detail.events.windows(2) {
            assert!(w[1].seq > w[0].seq, "event seq must be strictly increasing");
        }
        assert_eq!(detail.checkpoints.len(), 1);
        assert_eq!(detail.checkpoints[0].git_tree_oid, "tree:abc123");
        assert_eq!(detail.review_comments.len(), 1);
        assert_eq!(detail.review_comments[0].status, "sent");
        assert_eq!(detail.review_comments[0].body, "判空");

        drop(reopened);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn seed_demo_runs_once_only() {
        let store = EventStore::demo().unwrap();
        assert!(!store.seed_demo_if_first_run().unwrap());
        let boot = store.get_bootstrap_state().unwrap();
        assert_eq!(boot.tasks.len(), 4);

        assert_eq!(store.reconcile_interrupted_tasks().unwrap(), 0);
        assert_eq!(store.journal_mode().unwrap(), "memory");
    }

    #[test]
    fn live_does_not_seed_or_open_legacy_mixed_data() {
        let path = temp_db_path("legacy");
        let live = EventStore::open(&path).unwrap();
        assert!(live.get_bootstrap_state().unwrap().projects.is_empty());
        assert!(live.seed_demo_if_first_run().is_err());
        assert!(live.simulate_event("done", None).is_err());
        live.conn()
            .execute("INSERT INTO meta(key,value) VALUES('seeded_v1','old')", [])
            .unwrap();
        drop(live);
        assert!(matches!(EventStore::open(&path), Err(StoreError::Mode(_))));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn global_settings_and_archive_persistence() {
        let path = temp_db_path("settings");
        let task_id: String;
        let project_id: String;

        {
            let store = EventStore::open(&path).unwrap();
            let project = store
                .create_project("acme", "/tmp/acme", "main", "默认指令")
                .unwrap();
            project_id = project.id.clone();

            let updated_proj = store
                .update_coordinator_instructions(&project_id, "先拆分再并行，汇报限 3 句")
                .unwrap();
            assert_eq!(
                updated_proj.coordinator_instructions,
                "先拆分再并行，汇报限 3 句"
            );

            let custom = GlobalSettings {
                model_label: "claude-sonnet-4".to_string(),
                opencode_bin: "/opt/homebrew/bin/opencode".to_string(),
                default_disk_limit_mb: 2048,
                default_timeout_secs: 300,
                default_max_errors: 5,
                default_adapter: "claude_code".to_string(),
                claude_bin: "/usr/local/bin/claude".to_string(),
                codex_bin: String::new(),
                cursor_bin: String::new(),
                pi_bin: String::new(),
                share_package_caches: false,
                cargo_target_strategy: "isolated".to_string(),
                macos_sandbox_enabled: true,
                custom_vault_patterns: vec!["kubectl delete".to_string()],
                default_workspace_mode: "direct".to_string(),
                worktree_setup_command: "cp \"$KERB_ROOT_PATH/.env\" . 2>/dev/null || true"
                    .to_string(),
                permission_policy: "guardrail".to_string(),
            };
            store.save_global_settings(&custom).unwrap();

            let (task, _) = store
                .create_task_with_dispatch(
                    &project_id,
                    "Archive Me",
                    "do something",
                    Some(("/tmp/test", "main")),
                )
                .unwrap();
            task_id = task.id.clone();
            assert_eq!(task.quota_disk_limit_bytes, 2048 * 1024 * 1024);
            assert_eq!(task.quota_timeout_secs, 300);
            assert_eq!(task.quota_max_errors, 5);

            store.archive_task(&task_id).unwrap();
        }

        let reopened = EventStore::open(&path).unwrap();
        let boot = reopened.get_bootstrap_state().unwrap();
        assert_eq!(
            boot.projects[0].coordinator_instructions,
            "先拆分再并行，汇报限 3 句"
        );
        assert_eq!(boot.global_settings.model_label, "claude-sonnet-4");
        assert_eq!(boot.global_settings.default_disk_limit_mb, 2048);
        assert_eq!(boot.global_settings.default_timeout_secs, 300);
        assert_eq!(boot.global_settings.default_max_errors, 5);

        let archived = reopened.get_task(&task_id).unwrap();
        assert_eq!(archived.state, TaskState::Archived);
        assert_eq!(archived.disk_usage_bytes, 0);

        drop(reopened);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn slugify_short_avoids_collisions_for_identical_chinese_titles() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..64 {
            let slug = slugify_short("修复登录态刷新竞态");
            assert!(slug.starts_with("task-"), "unexpected slug: {slug}");
            assert_eq!(
                slug.len(),
                "task-".len() + 8,
                "expected 8-char random hex suffix: {slug}"
            );
            assert!(seen.insert(slug), "collision detected in slugify_short");
        }
    }

    #[test]
    fn multi_project_bootstrap_and_delete() {
        let path = temp_db_path("multiproj");
        let store = EventStore::open(&path).unwrap();
        let p1 = store
            .create_project("kerb", "/tmp/kerb", "main", "stay silent")
            .unwrap();
        let p2 = store
            .create_project("api-server", "/tmp/api", "main", "check tests")
            .unwrap();

        store
            .create_task_with_dispatch(&p1.id, "Task A", "do A", Some(("/tmp/test", "main")))
            .unwrap();
        store
            .create_task_with_dispatch(&p2.id, "Task B", "do B", Some(("/tmp/test", "main")))
            .unwrap();

        let boot = store.get_bootstrap_state().unwrap();
        assert_eq!(boot.projects.len(), 2);
        assert_eq!(boot.tasks.len(), 2);
        assert_eq!(boot.coordinator_events.len(), 4);

        store.delete_project(&p2.id).unwrap();
        let after = store.get_bootstrap_state().unwrap();
        assert_eq!(after.projects.len(), 1);
        assert_eq!(after.projects[0].id, p1.id);
        assert_eq!(after.tasks.len(), 1);

        assert!(
            store.delete_project(&p1.id).is_err(),
            "cannot delete last project"
        );

        drop(store);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn migration_upgrades_legacy_v0_db_preserving_all_data() {
        let path = temp_db_path("migrate-v0");
        {
            let legacy = Connection::open(&path).unwrap();
            legacy.execute_batch(include_str!("schema.sql")).unwrap();
            legacy
                .execute(
                    "INSERT INTO projects (id, name, repo_path, default_branch, coordinator_instructions, created_at)
                     VALUES ('p-old', 'legacy-repo', '/tmp/legacy', 'main', 'keep me', '2026-01-01T00:00:00Z')",
                    [],
                )
                .unwrap();
        }
        let upgraded = EventStore::open(&path).unwrap();
        assert_eq!(
            upgraded.schema_version().unwrap(),
            migrations::LATEST_SCHEMA_VERSION
        );
        let backup_path = path.parent().unwrap().join(format!(
            "{}.bak-v0",
            path.file_name().unwrap().to_string_lossy()
        ));
        assert!(
            backup_path.is_file(),
            "migration must create .bak-v0 backup before upgrading"
        );
        let proj = upgraded.get_project("p-old").unwrap();
        assert_eq!(proj.name, "legacy-repo");
        assert!(proj.adapter_override.is_none());

        drop(upgraded);
        let _ = std::fs::remove_file(&backup_path);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn large_payload_spills_to_blob_and_reads_back() {
        let path = temp_db_path("blob");
        let blobs_dir = std::env::temp_dir().join(format!("kerb-blobs-{}", new_id()));
        let store = EventStore::open_with_blobs(&path, blobs_dir.clone()).unwrap();
        let proj = store.create_project("b", "/tmp/b", "main", "").unwrap();
        let big = "x".repeat(80 * 1024);
        let (ev, _) = store
            .append_event(NewEvent {
                task_id: None,
                project_id: proj.id,
                source: EventSource::Harness,
                kind: EventKind::Message,
                payload: json!({ "role": "bot", "context_preview": big }),
            })
            .unwrap();
        assert_eq!(
            ev.payload.get("spilled_to_blob").and_then(Value::as_bool),
            Some(true)
        );
        let raw_ref = ev.payload.get("raw_ref").and_then(Value::as_str).unwrap();
        let full = blobs::read_blob_confined(raw_ref, &blobs_dir).unwrap();
        assert!(full.len() > 80 * 1024);
        assert!(blobs::read_blob_confined("../escape.txt", &blobs_dir).is_err());
        assert!(blobs::read_blob_confined("not-a-log.txt", &blobs_dir).is_err());
        #[cfg(unix)]
        {
            let outside = std::env::temp_dir().join(format!("kerb-secret-{}.log", new_id()));
            std::fs::write(&outside, "secret").unwrap();
            let link = blobs_dir.join("evil.log");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert!(blobs::read_blob_confined("evil.log", &blobs_dir).is_err());
            let _ = std::fs::remove_file(&link);
            let _ = std::fs::remove_file(&outside);
        }

        // Companion blob_offloaded event must be persisted
        let offloaded_count: i64 = {
            let conn = store.conn();
            conn.query_row(
                "SELECT COUNT(*) FROM events WHERE kind = 'blob_offloaded'",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(offloaded_count, 1);

        drop(store);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
        let _ = std::fs::remove_dir_all(&blobs_dir);
    }

    #[test]
    fn cold_compaction_trims_old_archived_tool_batches_only() {
        let path = temp_db_path("compact");
        let store = EventStore::open(&path).unwrap();
        let proj = store.create_project("c", "/tmp/c", "main", "").unwrap();
        let old_task = store
            .insert_task_row(
                &proj.id,
                "Old Archived",
                TaskState::Archived,
                "archived",
                "/tmp/o",
                "kerb/o",
                DEFAULT_DISK_LIMIT_BYTES,
                0,
            )
            .unwrap();
        let active_task = store
            .insert_task_row(
                &proj.id,
                "Active",
                TaskState::Running,
                "run",
                "/tmp/a",
                "kerb/a",
                DEFAULT_DISK_LIMIT_BYTES,
                0,
            )
            .unwrap();

        let items = json!([
            { "tool": "read_file", "summary": "a very long summary string to save bytes".repeat(4), "status": "ok" }
        ]);
        store
            .append_event(NewEvent {
                task_id: Some(old_task.id.clone()),
                project_id: proj.id.clone(),
                source: EventSource::AdapterOpencode,
                kind: EventKind::ToolCallBatch,
                payload: json!({ "count": 1, "label": "01 TOOLS", "duration_ms": 100, "items": items }),
            })
            .unwrap();
        store
            .append_event(NewEvent {
                task_id: Some(active_task.id.clone()),
                project_id: proj.id.clone(),
                source: EventSource::AdapterOpencode,
                kind: EventKind::ToolCallBatch,
                payload: json!({ "count": 1, "label": "01 TOOLS", "duration_ms": 100, "items": items }),
            })
            .unwrap();
        {
            let conn = store.conn();
            conn.execute(
                "UPDATE tasks SET updated_at = '2020-01-01T00:00:00Z' WHERE id = ?1",
                params![old_task.id],
            )
            .unwrap();
        }

        let report = store.compact_cold_events(30).unwrap();
        assert_eq!(report.compacted_events, 1);
        assert!(report.saved_bytes > 0);

        let old_detail = store.get_task_detail(&old_task.id).unwrap();
        assert_eq!(
            old_detail.events[0]
                .payload
                .get("compacted")
                .and_then(Value::as_bool),
            Some(true)
        );
        let active_detail = store.get_task_detail(&active_task.id).unwrap();
        assert!(active_detail.events[0].payload.get("compacted").is_none());

        drop(store);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn reconcile_interrupted_tasks_marks_running_failed_on_restart() {
        let path = temp_db_path("reconcile");
        let store = EventStore::open(&path).unwrap();
        let proj = store.create_project("r", "/tmp/r", "main", "").unwrap();
        let t_run = store
            .insert_task_row(
                &proj.id,
                "Running Task",
                TaskState::Running,
                "run",
                "/tmp/r1",
                "kerb/r1",
                DEFAULT_DISK_LIMIT_BYTES,
                0,
            )
            .unwrap();
        let t_done = store
            .insert_task_row(
                &proj.id,
                "Done Task",
                TaskState::Done,
                "done",
                "/tmp/r2",
                "kerb/r2",
                DEFAULT_DISK_LIMIT_BYTES,
                0,
            )
            .unwrap();

        let count = store.reconcile_interrupted_tasks().unwrap();
        assert_eq!(count, 1);
        let after_run = store.get_task(&t_run.id).unwrap();
        assert_eq!(after_run.state, TaskState::Failed);
        assert!(after_run.stage.contains("重启中断"));
        assert_eq!(
            after_run.last_error_summary.as_deref(),
            Some("应用重启中断 · 待恢复")
        );
        let detail = store.get_task_detail(&t_run.id).unwrap();
        assert!(detail
            .events
            .iter()
            .any(|e| e.kind == EventKind::CrashRecovered));
        assert_eq!(store.get_task(&t_done.id).unwrap().state, TaskState::Done);

        drop(store);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn once_permission_grant_cannot_persist_and_stop_task_avoids_zombie_running() {
        let path = temp_db_path("once-grant");
        let store = EventStore::open(&path).unwrap();
        let proj = store.create_project("g", "/tmp/g", "main", "").unwrap();
        store
            .update_project_adapter(&proj.id, Some("codex"))
            .unwrap();

        // create_task_with_dispatch must inherit project effective adapter (`codex`), not hardcode `opencode`
        let (task, _) = store
            .create_task_with_dispatch(&proj.id, "Codex Task", "run", Some(("/tmp/test", "main")))
            .unwrap();
        assert_eq!(task.adapter_kind, "codex");

        // `once` grants must never persist to SQLite
        assert!(store
            .record_permission_grant(&task.id, "once", "cmd:rm_rf")
            .is_err());
        store
            .record_permission_grant(&task.id, "task_session", "cmd:git_push_force")
            .unwrap();
        assert!(store.has_task_permission_grant(&task.id, "cmd:git_push_force"));
        assert!(store.has_task_permission_grant(&task.id, "cmd:git_push_force"));

        // `DecisionResolved` with `stop_task: true` transitions blocked -> failed (never zombie running)
        store
            .append_event(NewEvent {
                task_id: Some(task.id.clone()),
                project_id: proj.id.clone(),
                source: EventSource::Harness,
                kind: EventKind::DecisionRequired,
                payload: json!({
                    "card_id": "c-stop",
                    "kind": "error",
                    "summary": "熔断",
                    "actions": []
                }),
            })
            .unwrap();
        let (_, stopped) = store
            .append_event(NewEvent {
                task_id: Some(task.id.clone()),
                project_id: proj.id.clone(),
                source: EventSource::User,
                kind: EventKind::DecisionResolved,
                payload: json!({
                    "card_id": "c-stop",
                    "kind": "error",
                    "action_id": "reject",
                    "action_label": "中止任务",
                    "stop_task": true
                }),
            })
            .unwrap();
        let stopped_task = stopped.unwrap();
        assert_eq!(stopped_task.state, TaskState::Failed);
        assert_eq!(stopped_task.stage, "已拒绝并中止");

        drop(store);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn soft_delete_hides_task_and_purges_after_24h() {
        let dir = std::env::temp_dir().join(format!("kerb-del-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.db");
        let store = EventStore::open_with_blobs(&path, dir.join("blobs")).unwrap();
        let proj = store.create_project("del-proj", "/tmp/del-proj", "main", "").unwrap();

        let (t_expired, _) = store
            .create_task_with_dispatch(&proj.id, "Expired Delete", "run", Some(("/tmp/a", "main")))
            .unwrap();
        let (t_recent, _) = store
            .create_task_with_dispatch(&proj.id, "Recent Delete", "run", Some(("/tmp/b", "main")))
            .unwrap();
        let (t_archived, _) = store
            .create_task_with_dispatch(&proj.id, "Keep Archived", "run", Some(("/tmp/c", "main")))
            .unwrap();
        let (t_active, _) = store
            .create_task_with_dispatch(&proj.id, "Keep Active", "run", Some(("/tmp/d", "main")))
            .unwrap();

        store
            .record_permission_grant(&t_expired.id, "task_session", "cmd:test")
            .unwrap();
        store
            .save_review_comment(&t_expired.id, "src/lib.rs", 1, "new", "note")
            .unwrap();
        store
            .append_event(NewEvent {
                task_id: Some(t_expired.id.clone()),
                project_id: proj.id.clone(),
                source: EventSource::Harness,
                kind: EventKind::CheckpointCreated,
                payload: json!({
                    "checkpoint_id": "cp-del-1",
                    "label": "cp1",
                    "git_tree_oid": "tree:abc",
                    "changed_files_count": 1,
                    "disk_delta_bytes": 100
                }),
            })
            .unwrap();

        store.archive_task(&t_archived.id).unwrap();
        let coord_before = store.get_bootstrap_state().unwrap().coordinator_events.len();

        let (_, deleted_exp) = store.soft_delete_task(&t_expired.id).unwrap();
        let (_, deleted_rec) = store.soft_delete_task(&t_recent.id).unwrap();
        assert_eq!(deleted_exp.unwrap().state, TaskState::Deleted);
        assert_eq!(deleted_rec.unwrap().state, TaskState::Deleted);

        // Immediately hidden from bootstrap and project listing, without adding coordinator noise
        let boot = store.get_bootstrap_state().unwrap();
        assert_eq!(boot.coordinator_events.len(), coord_before);
        let boot_ids: Vec<&str> = boot.tasks.iter().map(|t| t.id.as_str()).collect();
        assert!(!boot_ids.contains(&t_expired.id.as_str()));
        assert!(!boot_ids.contains(&t_recent.id.as_str()));
        assert!(boot_ids.contains(&t_archived.id.as_str()));
        assert!(boot_ids.contains(&t_active.id.as_str()));

        let proj_ids: Vec<String> = store
            .list_tasks_by_project(&proj.id)
            .unwrap()
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert!(!proj_ids.contains(&t_expired.id));
        assert!(!proj_ids.contains(&t_recent.id));
        assert!(proj_ids.contains(&t_archived.id));
        assert!(proj_ids.contains(&t_active.id));

        // Backdate expired to 25h ago and recent to 1h ago
        let ts_expired = (chrono::Utc::now() - chrono::Duration::hours(25)).to_rfc3339();
        let ts_recent = (chrono::Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
        {
            let conn = store.conn();
            conn.execute(
                "UPDATE tasks SET updated_at = ?2 WHERE id = ?1",
                params![t_expired.id, ts_expired],
            )
            .unwrap();
            conn.execute(
                "UPDATE tasks SET updated_at = ?2 WHERE id = ?1",
                params![t_recent.id, ts_recent],
            )
            .unwrap();
        }

        let purged = store.purge_expired_deleted_tasks(24).unwrap();
        assert_eq!(purged, 1);

        // Expired task and all its child rows must be gone
        assert!(store.get_task(&t_expired.id).is_err());
        {
            let conn = store.conn();
            for table in [
                "permission_grants",
                "review_comments",
                "checkpoints",
                "events",
            ] {
                let count: i64 = conn
                    .query_row(
                        &format!("SELECT COUNT(*) FROM {table} WHERE task_id = ?1"),
                        params![t_expired.id],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(count, 0, "expected 0 rows in {table} for purged task");
            }
        }

        // Recent deleted, archived, and active tasks must remain untouched
        assert_eq!(store.get_task(&t_recent.id).unwrap().state, TaskState::Deleted);
        assert_eq!(store.get_task(&t_archived.id).unwrap().state, TaskState::Archived);
        assert_eq!(store.get_task(&t_active.id).unwrap().state, TaskState::Running);

        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn autopilot_crud_and_due_scheduling() {
        let dir = std::env::temp_dir().join(format!("kerb-ap-test-{}", new_id()));
        let store =
            EventStore::open_with_blobs(&dir.join("test.db"), dir.join("blobs")).unwrap();
        assert_eq!(store.schema_version().unwrap(), migrations::LATEST_SCHEMA_VERSION);
        let proj = store
            .create_project("demo", dir.to_str().unwrap(), "main", "")
            .unwrap();
        let ap = store
            .create_autopilot(&AutopilotCreateInput {
                project_id: proj.id.clone(),
                name: "Nightly audit".into(),
                prompt: "Run checks".into(),
                adapter_override: Some("codex".into()),
                precheck_command: Some("true".into()),
                interval_minutes: 30,
            })
            .unwrap();
        assert!(ap.enabled);
        assert_eq!(ap.precheck_command.as_deref(), Some("true"));
        assert!(store.list_due_autopilots().unwrap().is_empty());

        let past = (chrono::Utc::now() - chrono::Duration::minutes(5)).to_rfc3339();
        {
            let conn = store.conn();
            conn.execute(
                "UPDATE autopilots SET next_run_at = ?2 WHERE id = ?1",
                params![ap.id, past],
            )
            .unwrap();
        }
        let due = store.list_due_autopilots().unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].id, ap.id);

        store.mark_autopilot_precheck_passed(&ap.id).unwrap();
        let passed = store.get_autopilot(&ap.id).unwrap();
        assert_eq!(
            passed.last_precheck_status.as_deref(),
            Some("passed_0_token")
        );
        assert!(passed.last_task_id.is_none());

        store
            .mark_autopilot_dispatched(&ap.id, "task-123", Some("failed_woke_agent"))
            .unwrap();
        let updated = store.get_autopilot(&ap.id).unwrap();
        assert_eq!(updated.last_task_id.as_deref(), Some("task-123"));
        assert_eq!(
            updated.last_precheck_status.as_deref(),
            Some("failed_woke_agent")
        );
        assert!(updated.last_run_at.is_some());
        assert!(store.list_due_autopilots().unwrap().is_empty());

        let disabled = store.toggle_autopilot(&ap.id, false).unwrap();
        assert!(!disabled.enabled);
        store.delete_autopilot(&ap.id).unwrap();
        assert!(store.list_autopilots().unwrap().is_empty());

        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

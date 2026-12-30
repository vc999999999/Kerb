//! Persistence boundary for Autopilot configuration and run outcomes.
use super::{EventStore, StoreError};
use crate::protocol::{new_id, now_rfc3339, Autopilot, AutopilotCreateInput};
use rusqlite::{params, Connection, Row};

fn row_to_autopilot(row: &Row<'_>) -> rusqlite::Result<Autopilot> {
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
}

fn autopilot_interval(conn: &Connection, id: &str) -> Result<i64, StoreError> {
    conn.query_row(
        "SELECT interval_minutes FROM autopilots WHERE id = ?1",
        params![id],
        |row| row.get(0),
    )
    .map_err(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => StoreError::NotFound(format!("autopilot {id}")),
        other => StoreError::Sql(other),
    })
}

impl EventStore {
    pub fn list_autopilots(&self) -> Result<Vec<Autopilot>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, project_id, name, prompt, adapter_override, precheck_command,
                    last_precheck_status, interval_minutes, enabled, last_run_at,
                    next_run_at, last_task_id, created_at
             FROM autopilots ORDER BY created_at DESC",
        )?;
        let rows = stmt
            .query_map([], row_to_autopilot)?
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
            row_to_autopilot,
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
                let interval = autopilot_interval(&conn, id)?;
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
            .query_map(params![now], row_to_autopilot)?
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
        let interval = autopilot_interval(&conn, id)?;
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
        let interval = autopilot_interval(&conn, id)?;
        let now = chrono::Utc::now();
        let next = (now + chrono::Duration::minutes(interval.max(5))).to_rfc3339();
        conn.execute(
            "UPDATE autopilots SET last_run_at = ?2, next_run_at = ?3, last_precheck_status = 'passed_0_token' WHERE id = ?1",
            params![id, now.to_rfc3339(), next],
        )?;
        Ok(())
    }
}

//! Ordered SQLite schema migration runner driven by `PRAGMA user_version`.
//! Enforces atomic transaction upgrades and automatic `kerb.db.bak-v<N>` backup
//! before upgrading any existing database.

use rusqlite::Connection;
use std::path::{Path, PathBuf};

const V001_INIT: &str = include_str!("v001_init.sql");
const V003_COLD_INDEX: &str = include_str!("v003_cold_archive_index.sql");
const V004_GRANTS: &str = include_str!("v004_protocol_v2_grants.sql");
const V005_MEMORIES: &str = include_str!("v005_memories.sql");

pub const LATEST_SCHEMA_VERSION: i64 = 11;

fn column_exists(conn: &Connection, table: &str, column: &str) -> rusqlite::Result<bool> {
    let sql = format!("PRAGMA table_info({table});");
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn ensure_column(
    conn: &Connection,
    table: &str,
    column: &str,
    definition: &str,
) -> rusqlite::Result<()> {
    if !column_exists(conn, table, column)? {
        let sql = format!("ALTER TABLE {table} ADD COLUMN {column} {definition};");
        conn.execute(&sql, [])?;
    }
    Ok(())
}

pub(super) fn table_exists(conn: &Connection, table: &str) -> rusqlite::Result<bool> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
        [table],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

/// Writes a consistent snapshot of the database (WAL contents included) to `<db>.bak-v<N>`.
///
/// `VACUUM INTO` reads a transactionally consistent copy, unlike copying the main file, which
/// can miss everything still sitting in the WAL. Any failure is reported: migrating without
/// the promised backup is how an upgrade turns into unrecoverable data loss.
fn backup_db_file(conn: &Connection, db_path: &Path, current_version: i64) -> rusqlite::Result<()> {
    let non_empty = db_path.metadata().map(|m| m.len() > 0).unwrap_or(false);
    if !non_empty {
        // A brand-new (or empty) database has nothing to lose and needs no backup.
        return Ok(());
    }
    let file_name = db_path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| rusqlite::Error::InvalidPath(db_path.to_path_buf()))?;
    let backup_path = db_path
        .parent()
        .map(|p| p.join(format!("{file_name}.bak-v{current_version}")))
        .unwrap_or_else(|| PathBuf::from(format!("{file_name}.bak-v{current_version}")));
    // A previous attempt may have written the backup and then failed mid-migration.
    // `VACUUM INTO` refuses to overwrite, so reuse a complete snapshot and retry.
    if backup_path.is_file() {
        let existing = backup_path.metadata().map(|m| m.len()).unwrap_or(0);
        if existing > 0 {
            return Ok(());
        }
        let _ = std::fs::remove_file(&backup_path);
    }
    conn.execute(
        "VACUUM INTO ?1",
        [backup_path.to_string_lossy().to_string()],
    )?;
    Ok(())
}

pub fn run_migrations(conn: &mut Connection) -> rusqlite::Result<i64> {
    run_migrations_with_backup(conn, None)
}

pub fn run_migrations_with_backup(
    conn: &mut Connection,
    db_path: Option<&Path>,
) -> rusqlite::Result<i64> {
    let current_version: i64 = conn.query_row("PRAGMA user_version;", [], |row| row.get(0))?;
    if current_version >= LATEST_SCHEMA_VERSION {
        return Ok(current_version);
    }

    let has_tasks_table = table_exists(conn, "tasks")?;
    if current_version > 0 || has_tasks_table {
        if let Some(path) = db_path {
            backup_db_file(conn, path, current_version)?;
        }
    }

    let mut version = current_version;
    let tx = conn.transaction()?;

    if version < 1 {
        tx.execute_batch(V001_INIT)?;
        version = 1;
        tx.execute_batch(&format!("PRAGMA user_version = {version};"))?;
    }

    if version < 2 {
        ensure_column(&tx, "projects", "adapter_override", "TEXT")?;
        ensure_column(&tx, "tasks", "task_template", "TEXT")?;
        version = 2;
        tx.execute_batch(&format!("PRAGMA user_version = {version};"))?;
    }

    if version < 3 {
        tx.execute_batch(V003_COLD_INDEX)?;
        version = 3;
        tx.execute_batch(&format!("PRAGMA user_version = {version};"))?;
    }

    if version < 4 {
        ensure_column(
            &tx,
            "projects",
            "default_adapter",
            "TEXT NOT NULL DEFAULT 'opencode'",
        )?;
        ensure_column(
            &tx,
            "tasks",
            "template_kind",
            "TEXT NOT NULL DEFAULT 'feat'",
        )?;
        ensure_column(&tx, "tasks", "last_error_summary", "TEXT")?;
        tx.execute_batch(V004_GRANTS)?;
        version = 4;
        tx.execute_batch(&format!("PRAGMA user_version = {version};"))?;
    }

    if version < 5 {
        tx.execute_batch(V005_MEMORIES)?;
        version = 5;
        tx.execute_batch(&format!("PRAGMA user_version = {version};"))?;
    }

    if version < 6 {
        tx.execute_batch(include_str!("v006_search.sql"))?;
        super::memory::rebuild_search(&tx)?;
        version = 6;
        tx.pragma_update(None, "user_version", version)?;
    }

    if version < 7 {
        tx.execute_batch(include_str!("v007_autopilots.sql"))?;
        version = 7;
        tx.pragma_update(None, "user_version", version)?;
    }

    if version < 8 {
        ensure_column(&tx, "autopilots", "precheck_command", "TEXT")?;
        ensure_column(&tx, "autopilots", "last_precheck_status", "TEXT")?;
        version = 8;
        tx.pragma_update(None, "user_version", version)?;
    }

    if version < 9 {
        tx.execute_batch(include_str!("v009_harness_dna.sql"))?;
        version = 9;
        tx.pragma_update(None, "user_version", version)?;
    }

    if version < 10 {
        tx.execute_batch(include_str!("v010_dispatch_instances.sql"))?;
        version = 10;
        tx.pragma_update(None, "user_version", version)?;
    }

    if version < 11 {
        ensure_column(&tx, "tasks", "parent_task_id", "TEXT")?;
        ensure_column(
            &tx,
            "tasks",
            "squad_role",
            "TEXT CHECK (squad_role IN ('lead', 'engineer', 'reviewer'))",
        )?;
        ensure_column(&tx, "tasks", "base_ref", "TEXT")?;
        ensure_column(
            &tx,
            "tasks",
            "squad_phase",
            "TEXT CHECK (squad_phase IN ('scouting', 'plan_pending', 'executing',
                                         'reviewing', 'ready', 'stopped'))",
        )?;
        tx.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_tasks_parent_task_id ON tasks(parent_task_id);",
        )?;
        version = 11;
        tx.pragma_update(None, "user_version", version)?;
    }
    tx.commit()?;
    Ok(version)
}

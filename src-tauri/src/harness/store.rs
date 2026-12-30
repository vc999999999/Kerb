//! SQLite persistence layer for Harness DNA tables (`friction_events`, `harness_rules`,
//! `harness_proposals`, `agent_route_stats`).

use super::policy::{is_safety_floor_pattern, truncate_chars, validate_kind};
use crate::adapters::normalize_adapter_kind;
use crate::protocol::{
    new_id, now_rfc3339, AgentRouteStat, HarnessDnaSnapshot, HarnessProposal,
    HarnessProposalCreateInput, HarnessRule, HarnessRuleCreateInput,
};
use crate::store::EventStore;
use crate::worktree;
use rusqlite::{params, OptionalExtension, Row};

const RULE_COLS: &str =
    "id, project_id, kind, pattern, value, enabled, hit_count, last_hit_at, source, created_at";
const PROPOSAL_COLS: &str =
    "id, project_id, kind, pattern, value, title, rationale, evidence_count, status, probe_status, probe_output, created_at, resolved_at";

fn rule_from_row(row: &Row<'_>) -> rusqlite::Result<HarnessRule> {
    Ok(HarnessRule {
        id: row.get(0)?,
        project_id: row.get(1)?,
        kind: row.get(2)?,
        pattern: row.get(3)?,
        value: row.get(4)?,
        enabled: row.get::<_, i64>(5)? != 0,
        hit_count: row.get(6)?,
        last_hit_at: row.get(7)?,
        source: row.get(8)?,
        created_at: row.get(9)?,
    })
}

fn proposal_from_row(row: &Row<'_>) -> rusqlite::Result<HarnessProposal> {
    Ok(HarnessProposal {
        id: row.get(0)?,
        project_id: row.get(1)?,
        kind: row.get(2)?,
        pattern: row.get(3)?,
        value: row.get(4)?,
        title: row.get(5)?,
        rationale: row.get(6)?,
        evidence_count: row.get(7)?,
        status: row.get(8)?,
        probe_status: row.get(9)?,
        probe_output: row.get(10)?,
        created_at: row.get(11)?,
        resolved_at: row.get(12)?,
    })
}

pub(super) struct FrictionSignal<'a> {
    pub project_id: &'a str,
    pub task_id: Option<&'a str>,
    pub kind: &'a str,
    pub adapter_kind: &'a str,
    pub scope_tag: &'a str,
    pub fingerprint: &'a str,
    pub detail: &'a str,
}

pub(super) fn insert_friction_row(store: &EventStore, signal: &FrictionSignal<'_>) {
    let _ = store.conn().execute(
        "INSERT INTO friction_events
         (id, project_id, task_id, kind, adapter_kind, scope_tag, fingerprint, detail, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            new_id(),
            signal.project_id,
            signal.task_id,
            signal.kind,
            signal.adapter_kind,
            signal.scope_tag,
            signal.fingerprint,
            signal.detail,
            now_rfc3339()
        ],
    );
}

pub(super) fn count_friction(
    store: &EventStore,
    project_id: &str,
    kind: &str,
    fingerprint: &str,
) -> i64 {
    store
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM friction_events
             WHERE project_id = ?1 AND kind = ?2 AND fingerprint = ?3",
            params![project_id, kind, fingerprint],
            |r| r.get(0),
        )
        .unwrap_or(0)
}

pub(super) fn has_rule_or_proposal(
    store: &EventStore,
    project_id: &str,
    kind: &str,
    pattern: &str,
) -> bool {
    let conn = store.conn();
    let rule_exists: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM harness_rules WHERE project_id = ?1 AND kind = ?2 AND pattern = ?3",
            params![project_id, kind, pattern],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if rule_exists > 0 {
        return true;
    }
    let prop_exists: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM harness_proposals
             WHERE project_id = ?1 AND kind = ?2 AND pattern = ?3 AND status IN ('pending', 'dismissed')",
            params![project_id, kind, pattern],
            |r| r.get(0),
        )
        .unwrap_or(0);
    prop_exists > 0
}

pub(super) fn task_had_rework_or_failure(store: &EventStore, task_id: &str) -> bool {
    let count: i64 = store
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM friction_events
             WHERE task_id = ?1 AND kind IN ('review_rejected', 'verify_failed')",
            params![task_id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    count > 0
}

pub(super) enum RouteOutcome {
    Merged { first_pass: bool },
    Rework,
    Failed,
}

pub(super) fn upsert_route_stat(
    store: &EventStore,
    project_id: &str,
    scope: &str,
    adapter: &str,
    outcome: RouteOutcome,
) {
    let (merged, first_pass, rework, failed) = match outcome {
        RouteOutcome::Merged { first_pass } => (1, i64::from(first_pass), 0, 0),
        RouteOutcome::Rework => (0, 0, 1, 0),
        RouteOutcome::Failed => (0, 0, 0, 1),
    };
    let _ = store.conn().execute(
        "INSERT INTO agent_route_stats
         (project_id, scope_tag, adapter_kind, merged_count, first_pass_count, rework_count, failed_count, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(project_id, scope_tag, adapter_kind) DO UPDATE SET
           merged_count = merged_count + excluded.merged_count,
           first_pass_count = first_pass_count + excluded.first_pass_count,
           rework_count = rework_count + excluded.rework_count,
           failed_count = failed_count + excluded.failed_count,
           updated_at = excluded.updated_at",
        params![
            project_id,
            scope,
            adapter,
            merged,
            first_pass,
            rework,
            failed,
            now_rfc3339()
        ],
    );
}

pub(super) fn query_route_stat(
    store: &EventStore,
    project_id: &str,
    scope: &str,
    adapter: &str,
) -> Option<(i64, i64)> {
    store
        .conn()
        .query_row(
            "SELECT merged_count, first_pass_count FROM agent_route_stats
             WHERE project_id = ?1 AND scope_tag = ?2 AND adapter_kind = ?3",
            params![project_id, scope, adapter],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()
        .flatten()
}

pub(super) fn query_top_pitfalls(
    store: &EventStore,
    project_id: &str,
    limit: usize,
) -> Vec<String> {
    let conn = store.conn();
    let Ok(mut stmt) = conn.prepare(
        "SELECT pattern FROM harness_rules
         WHERE project_id = ?1 AND kind = 'pitfall' AND enabled = 1
         ORDER BY hit_count DESC, created_at DESC
         LIMIT ?2",
    ) else {
        return Vec::new();
    };
    stmt.query_map(params![project_id, limit as i64], |r| r.get(0))
        .ok()
        .map(|iter| iter.filter_map(Result::ok).collect())
        .unwrap_or_default()
}

pub(super) fn query_route_pref(
    store: &EventStore,
    project_id: &str,
    scope: &str,
) -> Option<String> {
    store
        .conn()
        .query_row(
            "SELECT value FROM harness_rules
             WHERE project_id = ?1 AND kind = 'route_pref' AND pattern = ?2 AND enabled = 1
             LIMIT 1",
            params![project_id, scope],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()
}

pub fn create_harness_proposal(
    store: &EventStore,
    input: HarnessProposalCreateInput,
) -> Result<HarnessProposal, String> {
    let kind = validate_kind(&input.kind)?;
    let pattern = input.pattern.trim();
    if pattern.is_empty() {
        return Err("提案规则模式不能为空".into());
    }
    if kind == "guard_allow" && is_safety_floor_pattern(pattern) {
        return Err(format!("不可变安全底线拒绝自动放行规则: {pattern}"));
    }
    let value = input.value.trim();
    let title = truncate_chars(input.title.trim(), 96);
    let rationale = truncate_chars(input.rationale.trim(), 240);
    let evidence_count = input.evidence_count.unwrap_or(1).max(1);
    let id = new_id();
    let created_at = now_rfc3339();
    store
        .conn()
        .execute(
            "INSERT INTO harness_proposals
             (id, project_id, kind, pattern, value, title, rationale, evidence_count, status, probe_status, probe_output, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'pending', 'none', '', ?9)",
            params![
                id,
                input.project_id,
                kind,
                pattern,
                value,
                title,
                rationale,
                evidence_count,
                created_at
            ],
        )
        .map_err(|e| e.to_string())?;
    Ok(HarnessProposal {
        id,
        project_id: input.project_id,
        kind: kind.to_string(),
        pattern: pattern.to_string(),
        value: value.to_string(),
        title,
        rationale,
        evidence_count,
        status: "pending".to_string(),
        probe_status: "none".to_string(),
        probe_output: String::new(),
        created_at,
        resolved_at: None,
    })
}

pub fn list_harness_rules(
    store: &EventStore,
    project_id: &str,
) -> Result<Vec<HarnessRule>, String> {
    let sql = format!(
        "SELECT {RULE_COLS} FROM harness_rules
         WHERE project_id = ?1
         ORDER BY kind ASC, enabled DESC, hit_count DESC, created_at DESC"
    );
    let conn = store.conn();
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![project_id], rule_from_row)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(rows)
}

pub fn list_pending_proposals(
    store: &EventStore,
    project_id: Option<&str>,
) -> Result<Vec<HarnessProposal>, String> {
    let filtered = project_id.filter(|s| !s.trim().is_empty() && *s != "all");
    let conn = store.conn();
    if let Some(pid) = filtered {
        let sql = format!(
            "SELECT {PROPOSAL_COLS} FROM harness_proposals
             WHERE project_id = ?1 AND status = 'pending'
             ORDER BY evidence_count DESC, created_at DESC"
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![pid], proposal_from_row)
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        Ok(rows)
    } else {
        let sql = format!(
            "SELECT {PROPOSAL_COLS} FROM harness_proposals
             WHERE status = 'pending'
             ORDER BY evidence_count DESC, created_at DESC"
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], proposal_from_row)
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        Ok(rows)
    }
}

pub fn get_proposal(store: &EventStore, proposal_id: &str) -> Result<HarnessProposal, String> {
    let sql = format!("SELECT {PROPOSAL_COLS} FROM harness_proposals WHERE id = ?1");
    store
        .conn()
        .query_row(&sql, params![proposal_id], proposal_from_row)
        .map_err(|e| format!("未找到提案: {e}"))
}

pub fn update_proposal_probe(
    store: &EventStore,
    proposal_id: &str,
    passed: bool,
    output_tail: &str,
) -> Result<HarnessProposal, String> {
    let status = if passed { "passed" } else { "failed" };
    store
        .conn()
        .execute(
            "UPDATE harness_proposals SET probe_status = ?1, probe_output = ?2 WHERE id = ?3",
            params![status, output_tail, proposal_id],
        )
        .map_err(|e| e.to_string())?;
    get_proposal(store, proposal_id)
}

pub fn list_route_stats(
    store: &EventStore,
    project_id: &str,
) -> Result<Vec<AgentRouteStat>, String> {
    let conn = store.conn();
    let mut stmt = conn
        .prepare(
            "SELECT project_id, scope_tag, adapter_kind, merged_count, first_pass_count, rework_count, failed_count, updated_at
             FROM agent_route_stats
             WHERE project_id = ?1
             ORDER BY scope_tag ASC, merged_count DESC, first_pass_count DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![project_id], |row| {
            Ok(AgentRouteStat {
                project_id: row.get(0)?,
                scope_tag: row.get(1)?,
                adapter_kind: row.get(2)?,
                merged_count: row.get(3)?,
                first_pass_count: row.get(4)?,
                rework_count: row.get(5)?,
                failed_count: row.get(6)?,
                updated_at: row.get(7)?,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(rows)
}

pub fn list_harness_snapshot(
    store: &EventStore,
    project_id: &str,
) -> Result<HarnessDnaSnapshot, String> {
    let sock_path = crate::harness::lead_bridge::resolve_control_sock_path();
    let control_sock_active = !store.is_demo() && sock_path.exists();
    Ok(HarnessDnaSnapshot {
        project_id: project_id.to_string(),
        rules: list_harness_rules(store, project_id)?,
        proposals: list_pending_proposals(store, Some(project_id))?,
        route_stats: list_route_stats(store, project_id)?,
        control_sock_path: Some(sock_path.to_string_lossy().to_string()),
        control_sock_active,
    })
}

pub fn create_harness_rule(
    store: &EventStore,
    input: HarnessRuleCreateInput,
) -> Result<HarnessRule, String> {
    let kind = validate_kind(&input.kind)?;
    let pattern = input.pattern.trim();
    if pattern.is_empty() {
        return Err("规则内容不能为空".into());
    }
    if kind == "guard_allow" && is_safety_floor_pattern(pattern) {
        return Err(format!("不可变安全底线拒绝放行规则: {pattern}"));
    }
    let value = if kind == "route_pref" {
        normalize_adapter_kind(&input.value).to_string()
    } else {
        input.value.trim().to_string()
    };
    let source = input
        .source
        .as_deref()
        .filter(|s| matches!(*s, "manual" | "evolved"))
        .unwrap_or("manual");
    store
        .conn()
        .execute(
            "INSERT INTO harness_rules (id, project_id, kind, pattern, value, enabled, hit_count, source, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 1, 0, ?6, ?7)
             ON CONFLICT(project_id, kind, pattern) DO UPDATE SET
               value = excluded.value,
               enabled = 1,
               source = excluded.source",
            params![
                new_id(),
                input.project_id,
                kind,
                pattern,
                value,
                source,
                now_rfc3339()
            ],
        )
        .map_err(|e| e.to_string())?;
    let sql = format!(
        "SELECT {RULE_COLS} FROM harness_rules WHERE project_id = ?1 AND kind = ?2 AND pattern = ?3"
    );
    store
        .conn()
        .query_row(
            &sql,
            params![input.project_id, kind, pattern],
            rule_from_row,
        )
        .map_err(|e| e.to_string())
}

pub fn toggle_harness_rule(
    store: &EventStore,
    rule_id: &str,
    enabled: bool,
) -> Result<HarnessRule, String> {
    store
        .conn()
        .execute(
            "UPDATE harness_rules SET enabled = ?1 WHERE id = ?2",
            params![i64::from(enabled), rule_id],
        )
        .map_err(|e| e.to_string())?;
    let sql = format!("SELECT {RULE_COLS} FROM harness_rules WHERE id = ?1");
    store
        .conn()
        .query_row(&sql, params![rule_id], rule_from_row)
        .map_err(|e| format!("未找到规则: {e}"))
}

pub fn delete_harness_rule(store: &EventStore, rule_id: &str) -> Result<(), String> {
    store
        .conn()
        .execute("DELETE FROM harness_rules WHERE id = ?1", params![rule_id])
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn increment_rule_hit(store: &EventStore, project_id: &str, kind: &str, pattern: &str) {
    let _ = store.conn().execute(
        "UPDATE harness_rules SET hit_count = hit_count + 1, last_hit_at = ?1
         WHERE project_id = ?2 AND kind = ?3 AND pattern = ?4",
        params![now_rfc3339(), project_id, kind, pattern],
    );
}

pub fn resolve_harness_proposal(
    store: &EventStore,
    proposal_id: &str,
    adopt: bool,
) -> Result<HarnessProposal, String> {
    let prop = get_proposal(store, proposal_id)?;
    if adopt {
        if prop.kind == "guard_allow" && is_safety_floor_pattern(&prop.pattern) {
            return Err(format!("不可变安全底线拒绝采纳规则: {}", prop.pattern));
        }
        create_harness_rule(
            store,
            HarnessRuleCreateInput {
                project_id: prop.project_id,
                kind: prop.kind,
                pattern: prop.pattern,
                value: prop.value,
                source: Some("evolved".to_string()),
            },
        )?;
    }
    let next_status = if adopt { "adopted" } else { "dismissed" };
    store
        .conn()
        .execute(
            "UPDATE harness_proposals SET status = ?1, resolved_at = ?2 WHERE id = ?3",
            params![next_status, now_rfc3339(), proposal_id],
        )
        .map_err(|e| e.to_string())?;
    get_proposal(store, proposal_id)
}

pub fn load_learned_guard_rules(
    store: &EventStore,
    project_id: &str,
) -> (Vec<String>, Vec<String>) {
    let conn = store.conn();
    let Ok(mut stmt) = conn.prepare(
        "SELECT kind, pattern FROM harness_rules
         WHERE project_id = ?1 AND enabled = 1 AND kind IN ('guard_allow', 'guard_deny')",
    ) else {
        return (Vec::new(), Vec::new());
    };
    let (mut allow, mut deny) = (Vec::new(), Vec::new());
    if let Ok(rows) = stmt.query_map(params![project_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    }) {
        for (kind, pattern) in rows.flatten() {
            if kind == "guard_allow" {
                if !is_safety_floor_pattern(&pattern) {
                    allow.push(pattern);
                }
            } else {
                deny.push(pattern);
            }
        }
    }
    (allow, deny)
}

pub fn load_enabled_gates(store: &EventStore, project_id: &str) -> Vec<(String, String)> {
    let conn = store.conn();
    let Ok(mut stmt) = conn.prepare(
        "SELECT pattern, value FROM harness_rules
         WHERE project_id = ?1 AND kind = 'verify_gate' AND enabled = 1
         ORDER BY created_at ASC",
    ) else {
        return Vec::new();
    };
    stmt.query_map(params![project_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .ok()
        .map(|iter| iter.filter_map(Result::ok).collect())
        .unwrap_or_default()
}

/// Exports enabled rules and route scorecard to `<repo>/.kerb/harness.json` (returns JSON string in demo mode).
pub fn export_harness_file(store: &EventStore, project_id: &str) -> Result<String, String> {
    let project = store.get_project(project_id).map_err(|e| e.to_string())?;
    let rules: Vec<HarnessRule> = list_harness_rules(store, project_id)?
        .into_iter()
        .filter(|r| r.enabled)
        .collect();
    let payload = serde_json::json!({
        "version": 1,
        "project": project.name,
        "exported_at": now_rfc3339(),
        "rules": rules,
        "route_stats": list_route_stats(store, project_id)?
    });
    let text = serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?;
    if store.is_demo() || project.repo_path.starts_with("demo://") {
        return Ok(text);
    }
    let repo = worktree::validate_workspace(&project.repo_path).map_err(|e| e.to_string())?;
    let dir = repo.root.join(".kerb");
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建 .kerb 目录失败: {e}"))?;
    let path = dir.join("harness.json");
    std::fs::write(&path, format!("{text}\n"))
        .map_err(|e| format!("写入 harness.json 失败: {e}"))?;
    Ok(path.to_string_lossy().to_string())
}

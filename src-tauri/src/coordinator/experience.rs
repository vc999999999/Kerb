//! Lightweight Harness²-inspired Contrastive Experience Loop (Layer-2 recursion).
//! Zero latency on smooth 1-shot runs: only extracts a concise, editable lesson when a task
//! actually hit friction (SQL full-scan guard, slow query, error recovery, or human correction)
//! and later succeeded. Lessons promote directly into Memory or custom Vault/Data Guard rules.

use crate::protocol::{EventKind, ExperienceSuggestion, HarnessEvent};
use crate::store::EventStore;

fn one_line(s: &str, max_chars: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        flat
    } else {
        let mut out: String = flat.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Extracts a primary table identifier following `FROM ` in a SQL command string.
pub fn extract_sql_table(cmd: &str) -> Option<String> {
    let lower = cmd.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut start = 0;
    while let Some(rel) = lower[start..].find("from") {
        let idx = start + rel;
        let prev_ok =
            idx == 0 || !(bytes[idx - 1].is_ascii_alphanumeric() || bytes[idx - 1] == b'_');
        let end = idx + 4;
        let next_ok =
            end == bytes.len() || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_');
        if prev_ok && next_ok {
            let rest = cmd[end..].trim_start();
            let raw_tok: String = rest
                .chars()
                .skip_while(|c| matches!(c, '`' | '"' | '\''))
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
                .collect();
            let cleaned = raw_tok.trim_matches(['.', '-', '_']);
            if cleaned.len() >= 2
                && !matches!(
                    cleaned.to_ascii_lowercase().as_str(),
                    "select" | "where" | "information_schema" | "pg_catalog" | "sqlite_master"
                )
            {
                return Some(cleaned.to_string());
            }
        }
        start = end;
    }
    None
}

/// Pure function operating on a task's event slice (easy to unit test without DB boilerplate).
pub fn extract_contrastive_lesson_from_events(
    events: &[HarnessEvent],
    final_text: &str,
) -> Option<ExperienceSuggestion> {
    let events = &events[events
        .iter()
        .rposition(|e| e.kind == EventKind::AcceptanceReady)
        .map_or(0, |i| i + 1)..];
    if events.is_empty() || final_text.trim().is_empty() {
        return None;
    }
    let what_worked = one_line(final_text, 120);

    // Priority 1: Blocked unbounded SQL full-table scan that later recovered
    if let Some(ev) = events.iter().rev().find(|e| {
        e.kind == EventKind::DecisionRequired
            && events.iter().any(|r| {
                !e.payload["card_id"].is_null()
                    && r.seq > e.seq
                    && r.kind == EventKind::DecisionResolved
                    && r.payload["card_id"] == e.payload["card_id"]
                    && r.payload["action_id"] == "sample_rewrite"
            })
            && e.payload.get("vault_rule").and_then(|v| v.as_str()) == Some("sql:unbounded_scan")
    }) {
        let detail = ev
            .payload
            .get("context_preview")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let table = extract_sql_table(detail);
        let (suggested_memory, guard) = match &table {
            Some(tbl) => (
                format!("{tbl} 曾触发范围确认，聚合前先限定输入分区，结果 LIMIT 不能限制扫描量。"),
                Some(tbl.clone()),
            ),
            None => (
                "查询曾触发范围确认，聚合前先限定输入分区。".to_string(),
                None,
            ),
        };
        return Some(ExperienceSuggestion {
            lesson_id: ev.event_id.clone(),
            trigger_kind: "sql_full_scan".to_string(),
            trigger_label: "防全量复盘".to_string(),
            what_failed: one_line(
                if detail.is_empty() {
                    "触发无界全量 SQL 查询拦截"
                } else {
                    detail
                },
                100,
            ),
            what_worked,
            suggested_memory,
            suggested_category: "schema".to_string(),
            suggested_guard_pattern: guard,
        });
    }

    // Priority 2: Slow-query soft warning
    if let Some(ev) = events.iter().rev().find(|e| {
        e.kind == EventKind::QuotaWarning
            && e.payload.get("kind").and_then(|v| v.as_str()) == Some("slow_query")
    }) {
        let tool = ev
            .payload
            .get("tool")
            .and_then(|v| v.as_str())
            .unwrap_or("SQL 查询");
        let elapsed = ev
            .payload
            .get("elapsed_secs")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let table = extract_sql_table(tool);
        let suggested_memory = match &table {
            Some(tbl) => format!(
                "{tbl} 查询曾耗时 {elapsed}s 未返回，后续优先抽样（LIMIT / 近1天分区）再按需扩量。"
            ),
            None => {
                format!("查询曾触发慢查询预警（{elapsed}s），后续优先先拿样本和核心指标再跑全量。")
            }
        };
        return Some(ExperienceSuggestion {
            lesson_id: ev.event_id.clone(),
            trigger_kind: "slow_query".to_string(),
            trigger_label: "慢查询复盘".to_string(),
            what_failed: format!("{elapsed}s 慢查询：{}", one_line(tool, 80)),
            what_worked,
            suggested_memory,
            suggested_category: "schema".to_string(),
            suggested_guard_pattern: table,
        });
    }

    // Priority 3: Runtime error that was later recovered
    if let Some(ev) = events.iter().rev().find(|e| e.kind == EventKind::Error) {
        let err_sum = ev
            .payload
            .get("summary")
            .or_else(|| ev.payload.get("message"))
            .and_then(|v| v.as_str())
            .unwrap_or("执行报错后已恢复");
        let suggested_memory = format!(
            "曾报错「{}」；有效处理：{}",
            one_line(err_sum, 56),
            one_line(&what_worked, 56)
        );
        return Some(ExperienceSuggestion {
            lesson_id: ev.event_id.clone(),
            trigger_kind: "error_recovery".to_string(),
            trigger_label: "报错复盘".to_string(),
            what_failed: one_line(err_sum, 100),
            what_worked,
            suggested_memory,
            suggested_category: "metric".to_string(),
            suggested_guard_pattern: None,
        });
    }

    // Priority 4: Mid-task human correction (review comments or follow-up user message)
    if let Some(ev) = events
        .iter()
        .rev()
        .find(|e| e.kind == EventKind::ReviewCommentsSent)
    {
        let first_body = ev
            .payload
            .get("comments")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|c| c.get("body"))
            .and_then(|v| v.as_str())
            .unwrap_or("人工批注修正了输出");
        return Some(ExperienceSuggestion {
            lesson_id: ev.event_id.clone(),
            trigger_kind: "user_correction".to_string(),
            trigger_label: "纠偏复盘".to_string(),
            what_failed: format!("人工批注修正：{}", one_line(first_body, 80)),
            what_worked,
            suggested_memory: one_line(first_body, 110),
            suggested_category: "preference".to_string(),
            suggested_guard_pattern: None,
        });
    }

    let user_msgs: Vec<&HarnessEvent> = events
        .iter()
        .filter(|e| {
            e.kind == EventKind::Message
                && e.payload.get("role").and_then(|v| v.as_str()) == Some("user")
        })
        .collect();
    if user_msgs.len() >= 2 {
        let last_text = user_msgs
            .last()
            .and_then(|e| e.payload.get("text").and_then(|v| v.as_str()))
            .unwrap_or("")
            .trim();
        if last_text.chars().count() >= 4 {
            let category = if last_text.contains("表")
                || last_text.contains("分区")
                || last_text.contains("字段")
            {
                "schema"
            } else if last_text.contains("口径")
                || last_text.contains("排除")
                || last_text.contains("剔除")
                || last_text.contains("退款")
            {
                "metric"
            } else {
                "preference"
            };
            return Some(ExperienceSuggestion {
                lesson_id: user_msgs.last()?.event_id.clone(),
                trigger_kind: "user_correction".to_string(),
                trigger_label: "纠偏复盘".to_string(),
                what_failed: format!("中途追问/纠偏：{}", one_line(last_text, 80)),
                what_worked,
                suggested_memory: one_line(last_text, 110),
                suggested_category: category.to_string(),
                suggested_guard_pattern: None,
            });
        }
    }

    None
}

/// Loads task events from EventStore and extracts an optional contrastive Harness² lesson.
pub fn extract_contrastive_lesson(
    store: &EventStore,
    task_id: &str,
    final_text: &str,
) -> Option<ExperienceSuggestion> {
    let events = store.recent_lesson_events(task_id).ok()?;
    extract_contrastive_lesson_from_events(&events, final_text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{new_id, now_rfc3339, EventSource};
    use serde_json::json;

    fn mk_event(kind: EventKind, payload: serde_json::Value) -> HarnessEvent {
        HarnessEvent {
            event_id: new_id(),
            seq: 1,
            task_id: Some("t1".into()),
            project_id: "p1".into(),
            timestamp: now_rfc3339(),
            source: EventSource::Harness,
            kind,
            payload,
        }
    }

    #[test]
    fn smooth_run_emits_no_lesson() {
        let events = vec![
            mk_event(
                EventKind::Message,
                json!({"role":"user","text":"查昨日订单"}),
            ),
            mk_event(
                EventKind::Message,
                json!({"role":"bot","text":"昨日共 1200 单"}),
            ),
        ];
        assert!(extract_contrastive_lesson_from_events(&events, "昨日共 1200 单").is_none());
    }

    #[test]
    fn extracts_table_and_guard_from_sql_full_scan_and_slow_query() {
        assert_eq!(
            extract_sql_table(r#"psql -c "SELECT * FROM dwd_orders WHERE a=1""#).as_deref(),
            Some("dwd_orders")
        );
        assert_eq!(
            extract_sql_table("duckdb -c \"select count(*) from `analytics.events`\"").as_deref(),
            Some("analytics.events")
        );

        let mut full_scan = vec![mk_event(
            EventKind::DecisionRequired,
            json!({
                "vault_rule": "sql:unbounded_scan", "card_id":"approval",
                "context_preview": "psql -c \"SELECT * FROM dwd_order_wide\""
            }),
        )];
        let mut resolved = mk_event(
            EventKind::DecisionResolved,
            json!({"action_id":"sample_rewrite","card_id":"approval"}),
        );
        resolved.seq = 2;
        full_scan.push(resolved);
        let s1 = extract_contrastive_lesson_from_events(&full_scan, "改用 dt 分区后完成").unwrap();
        assert_eq!(s1.trigger_kind, "sql_full_scan");
        assert_eq!(s1.lesson_id, full_scan[0].event_id);
        full_scan.push(mk_event(EventKind::AcceptanceReady, json!({})));
        assert!(extract_contrastive_lesson_from_events(&full_scan, "下一轮").is_none());
        assert_eq!(s1.suggested_category, "schema");
        assert_eq!(
            s1.suggested_guard_pattern.as_deref(),
            Some("dwd_order_wide")
        );
        assert!(s1.suggested_memory.contains("dwd_order_wide"));

        let slow = vec![mk_event(
            EventKind::QuotaWarning,
            json!({
                "kind": "slow_query",
                "tool": "psql -c \"SELECT * FROM dws_sales_log\"",
                "elapsed_secs": 31
            }),
        )];
        let s2 = extract_contrastive_lesson_from_events(&slow, "已切抽样完成").unwrap();
        assert_eq!(s2.trigger_kind, "slow_query");
        assert_eq!(s2.suggested_guard_pattern.as_deref(), Some("dws_sales_log"));
    }

    #[test]
    fn extracts_error_recovery_and_user_correction() {
        let err = vec![mk_event(
            EventKind::Error,
            json!({"summary": "column dt does not exist"}),
        )];
        let s1 =
            extract_contrastive_lesson_from_events(&err, "改用 biz_date 字段查询通过").unwrap();
        assert_eq!(s1.trigger_kind, "error_recovery");
        assert!(s1.suggested_memory.contains("column dt does not exist"));

        let corr = vec![
            mk_event(
                EventKind::Message,
                json!({"role":"user","text":"统计昨日 GMV"}),
            ),
            mk_event(
                EventKind::Message,
                json!({"role":"user","text":"口径要剔除测试账号和退款订单"}),
            ),
        ];
        let s2 = extract_contrastive_lesson_from_events(&corr, "已剔除重算").unwrap();
        assert_eq!(s2.trigger_kind, "user_correction");
        assert_eq!(s2.suggested_category, "metric");
        assert!(s2.suggested_memory.contains("剔除测试账号"));
    }
}

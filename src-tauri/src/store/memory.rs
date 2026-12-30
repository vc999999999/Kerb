//! Alma-inspired local personal memory engine (SQL/data-first, zero external deps).
//! Uses SQLite FTS5 + SQL identifier exact matching + Chinese bigram overlap,
//! with a 30-day recoverable soft-archive recycle bin and Layer-1 Sleep tidy.

use crate::protocol::{
    new_id, now_rfc3339, MemoryArchiveItem, MemoryCreateInput, MemoryItem, MemorySleepReport,
    MemoryUpdateInput,
};
use crate::store::{EventStore, StoreError};
use chrono::{Duration, Utc};
use rusqlite::{params, OptionalExtension, Row, Transaction};
use std::collections::{HashMap, HashSet};

pub const MEMORY_ARCHIVE_RETENTION_DAYS: i64 = 30;

fn normalize_category(raw: Option<&str>) -> String {
    match raw.unwrap_or("metric").trim().to_ascii_lowercase().as_str() {
        "schema" | "table" | "表结构" => "schema".to_string(),
        "preference" | "pref" | "偏好" => "preference".to_string(),
        "temporary" | "temp" | "临时" => "temporary".to_string(),
        _ => "metric".to_string(),
    }
}

fn normalize_durability(category: &str, raw: Option<&str>) -> String {
    if category == "temporary" {
        return "temporary".to_string();
    }
    match raw
        .unwrap_or("permanent")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "temporary" | "temp" => "temporary".to_string(),
        _ => "permanent".to_string(),
    }
}

fn parse_tags_json(raw: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw).unwrap_or_default()
}

fn clean_tags(tags: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for t in tags {
        let trimmed = t.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_lowercase()) {
            out.push(trimmed.to_string());
        }
    }
    out
}

fn row_to_memory(row: &Row<'_>) -> rusqlite::Result<MemoryItem> {
    let tags_raw: String = row.get(5)?;
    Ok(MemoryItem {
        id: row.get(0)?,
        project_id: row.get(1)?,
        category: row.get(2)?,
        durability: row.get(3)?,
        content: row.get(4)?,
        tags: parse_tags_json(&tags_raw),
        source: row.get(6)?,
        importance: row.get(7)?,
        access_count: row.get(8)?,
        source_task_id: row.get(9)?,
        origin_time: row.get(10)?,
        expires_at: row.get(11)?,
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
    })
}

fn row_to_archive(row: &Row<'_>) -> rusqlite::Result<MemoryArchiveItem> {
    let tags_raw: String = row.get(6)?;
    Ok(MemoryArchiveItem {
        id: row.get(0)?,
        original_id: row.get(1)?,
        project_id: row.get(2)?,
        category: row.get(3)?,
        durability: row.get(4)?,
        content: row.get(5)?,
        tags: parse_tags_json(&tags_raw),
        source: row.get(7)?,
        importance: row.get(8)?,
        access_count: row.get(9)?,
        source_task_id: row.get(10)?,
        origin_time: row.get(11)?,
        original_created_at: row.get(12)?,
        original_updated_at: row.get(13)?,
        archived_at: row.get(14)?,
        archived_reason: row.get(15)?,
        merged_into: row.get(16)?,
    })
}

fn format_utc_rfc3339(dt: chrono::DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn parse_rfc3339_utc(raw: &str) -> Option<chrono::DateTime<Utc>> {
    chrono::DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

fn search_terms(content: &str, tags: &[String]) -> String {
    let mut text = format!("{content} {}", tags.join(" "));
    for pair in extract_cjk_bigrams(&text) {
        text.push(' ');
        text.push_str(&pair);
    }
    text
}

fn fts_upsert(tx: &Transaction<'_>, item: &MemoryItem) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT OR REPLACE INTO memories_fts(rowid, terms)
         SELECT search_id, ?2 FROM memories WHERE id = ?1",
        params![item.id, search_terms(&item.content, &item.tags)],
    )?;
    Ok(())
}

pub(super) fn rebuild_search(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    let mut rows = tx.prepare("SELECT search_id, content, tags, expires_at FROM memories")?;
    let mut insert = tx.prepare("INSERT INTO memories_fts(rowid, terms) VALUES(?1, ?2)")?;
    let mut rows = rows.query([])?;
    while let Some(row) = rows.next()? {
        let key: i64 = row.get(0)?;
        insert.execute(params![
            key,
            search_terms(
                row.get_ref(1)?.as_str()?,
                &parse_tags_json(row.get_ref(2)?.as_str()?)
            )
        ])?;
        if let Some(raw) = row.get::<_, Option<String>>(3)? {
            if let Some(dt) = parse_rfc3339_utc(&raw) {
                tx.execute(
                    "UPDATE memories SET expires_at = ?2 WHERE search_id = ?1",
                    params![key, format_utc_rfc3339(dt)],
                )?;
            }
        }
    }
    Ok(())
}

fn archive_row_tx(
    tx: &Transaction<'_>,
    item: &MemoryItem,
    reason: &str,
    merged_into: Option<&str>,
) -> rusqlite::Result<()> {
    let archive_id = new_id();
    let now = now_rfc3339();
    let tags_json = serde_json::to_string(&item.tags).unwrap_or_else(|_| "[]".to_string());
    // Honor Alma PM-508: insert into archive first before removing active row.
    tx.execute(
        "INSERT INTO memory_archive (
            id, original_id, project_id, category, durability, content, tags,
            source, importance, access_count, source_task_id, origin_time,
            original_created_at, original_updated_at, archived_at, archived_reason, merged_into
        ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
        params![
            archive_id,
            item.id,
            item.project_id,
            item.category,
            item.durability,
            item.content,
            tags_json,
            item.source,
            item.importance,
            item.access_count,
            item.source_task_id,
            item.origin_time,
            item.created_at,
            item.updated_at,
            now,
            reason,
            merged_into
        ],
    )?;
    tx.execute("DELETE FROM memories WHERE id = ?1", [&item.id])?;

    Ok(())
}

fn extract_ascii_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut seen = HashSet::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-') {
            cur.push(ch.to_ascii_lowercase());
        } else {
            if cur.len() >= 2 && seen.insert(cur.clone()) {
                tokens.push(cur.clone());
            }
            cur.clear();
        }
    }
    if cur.len() >= 2 && seen.insert(cur.clone()) {
        tokens.push(cur);
    }
    tokens
}

fn extract_cjk_bigrams(text: &str) -> HashSet<String> {
    let mut bigrams = HashSet::new();
    let chars: Vec<char> = text.chars().collect();
    for win in chars.windows(2) {
        let a = win[0];
        let b = win[1];
        if is_cjk(a) && is_cjk(b) {
            let mut s = String::with_capacity(8);
            s.push(a);
            s.push(b);
            bigrams.insert(s);
        }
    }
    bigrams
}

fn is_cjk(ch: char) -> bool {
    matches!(ch as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF)
}

fn has_data_cues(query: &str) -> bool {
    let low = query.to_ascii_lowercase();
    [
        "sql",
        "select",
        "from",
        "where",
        "join",
        "psql",
        "mysql",
        "duckdb",
        "clickhouse",
        "hive",
        "trino",
        "查数",
        "查询",
        "报表",
        "口径",
        "统计",
        "汇总",
        "指标",
        "表",
        "分区",
        "订单",
        "转化",
        "急报",
        "汇报",
        "快数",
        "数据",
    ]
    .iter()
    .any(|kw| low.contains(kw))
}

fn is_expired(item: &MemoryItem, now: chrono::DateTime<Utc>) -> bool {
    item.durability == "temporary"
        && item
            .expires_at
            .as_deref()
            .and_then(parse_rfc3339_utc)
            .is_some_and(|exp| exp <= now)
}

fn score_memory(
    item: &MemoryItem,
    project_id: Option<&str>,
    query_lower: &str,
    ascii_tokens: &[String],
    cjk_bigrams: &HashSet<String>,
    data_query: bool,
) -> f64 {
    let content_lower = item.content.to_lowercase();
    let tags_lower = item.tags.join(" ").to_lowercase();
    let hay = format!("{content_lower} {tags_lower}");

    let mut relevance = 0.0;
    if !query_lower.is_empty() && hay.contains(query_lower) {
        relevance += 4.0;
    }
    for tok in ascii_tokens {
        if hay.contains(tok.as_str()) {
            // Exact SQL/table/column identifier match carries strong weight
            relevance += if tok.contains('_') || tok.contains('.') {
                3.5
            } else {
                2.0
            };
        }
    }
    if !cjk_bigrams.is_empty() {
        let overlap = if cjk_bigrams.len() < 12 {
            cjk_bigrams
                .iter()
                .filter(|p| hay.contains(p.as_str()))
                .count()
        } else {
            cjk_bigrams.intersection(&extract_cjk_bigrams(&hay)).count()
        };
        if overlap > 0 {
            relevance += (overlap as f64) * 1.1;
        }
    }

    if relevance <= 0.0 {
        return 0.0;
    }

    let mut bonus = 0.0;
    if let Some(pid) = project_id {
        if item.project_id.as_deref() == Some(pid) {
            bonus += 0.6;
        }
    }
    if data_query && matches!(item.category.as_str(), "schema" | "metric") {
        bonus += 0.4;
    }
    bonus += item.importance.clamp(0.0, 1.0) * 0.3;
    bonus += (item.access_count.min(20) as f64) * 0.015;
    relevance + bonus
}

const FIELDS: &str = "id,project_id,category,durability,content,tags,source,importance,access_count,source_task_id,origin_time,expires_at,created_at,updated_at";

fn search_expression(tokens: &[String], pairs: &HashSet<String>) -> String {
    let mut terms: Vec<_> = tokens
        .iter()
        .filter(|s| s.chars().any(|c| c.is_ascii_alphanumeric()))
        .map(|s| format!("\"{s}\"*"))
        .collect();
    terms.extend(pairs.iter().map(|s| format!("\"{s}\"")));
    terms.sort();
    terms.truncate(128);
    terms.join(" OR ")
}

fn active_rows(
    conn: &rusqlite::Connection,
    project_id: Option<&str>,
    category: Option<&str>,
    query: &str,
    limit: usize,
    offset: usize,
) -> Result<Vec<MemoryItem>, StoreError> {
    let tokens = extract_ascii_tokens(query);
    let pairs = extract_cjk_bigrams(query);
    let expr = search_expression(&tokens, &pairs);
    let now_utc = format_utc_rfc3339(Utc::now());
    let args = params![
        now_utc,
        project_id,
        category,
        if expr.is_empty() { query } else { &expr },
        limit as i64,
        offset as i64
    ];
    let mut sql = if !query.is_empty() && !expr.is_empty() {
        format!(
            "SELECT {FIELDS} FROM memories_fts CROSS JOIN memories ON search_id = memories_fts.rowid
             WHERE memories_fts MATCH ?4 AND "
        )
    } else {
        format!("SELECT {FIELDS} FROM memories WHERE ")
    };
    sql.push_str("(expires_at IS NULL OR expires_at > ?1) AND (?3 IS NULL OR category = ?3) ");
    if query.is_empty() {
        // Merge two ordered index ranges instead of sorting the complete project.
        sql = format!(
            "{sql} AND project_id = ?2 UNION ALL {sql} AND project_id IS NULL ORDER BY updated_at DESC, id LIMIT ?5 OFFSET ?6"
        );
        let mut stmt = conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(args, row_to_memory)?;
        return Ok(rows.collect::<Result<_, _>>()?);
    }
    sql.push_str(" AND (project_id = ?2 OR project_id IS NULL)");
    if expr.is_empty() {
        sql.push_str(
            " AND (instr(lower(content), lower(?4)) > 0 OR instr(lower(tags), lower(?4)) > 0)",
        );
    }
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt.query_map(&args[..4], row_to_memory)?;
    let mut scores = Vec::new();
    let lower = query.to_lowercase();
    let data = has_data_cues(query);
    for item in rows {
        let item = item?;
        let score = score_memory(&item, project_id, &lower, &tokens, &pairs, data);
        if score > 0.0 {
            scores.push((score, item));
        }
    }
    let cmp = |a: &(f64, MemoryItem), b: &(f64, MemoryItem)| {
        b.0.total_cmp(&a.0)
            .then_with(|| b.1.updated_at.cmp(&a.1.updated_at))
            .then_with(|| a.1.id.cmp(&b.1.id))
    };
    let count = offset.saturating_add(limit);
    if scores.len() > count {
        scores.select_nth_unstable_by(count, cmp);
        scores.truncate(count);
    }
    scores.sort_unstable_by(cmp);
    Ok(scores.into_iter().skip(offset).map(|(_, m)| m).collect())
}

/// Formats recalled memories as a compact, original-language reference block for Codex/Claude.
pub fn format_memories_for_prompt(items: &[MemoryItem]) -> String {
    if items.is_empty() {
        return String::new();
    }
    let mut lines = Vec::with_capacity(items.len() + 2);
    lines.push("[个人记忆 · 仅作背景参考（保存时间≠业务事件时间）]".to_string());
    for item in items {
        let cat = match item.category.as_str() {
            "schema" => "表结构",
            "metric" => "指标口径",
            "preference" => "偏好",
            "temporary" => "临时",
            other => other,
        };
        let scope = if item.project_id.is_some() {
            "本项目"
        } else {
            "全局"
        };
        lines.push(format!("- [{cat}·{scope}] {}", item.content.trim()));
    }
    lines.join("\n")
}

impl EventStore {
    pub fn list_memories(
        &self,
        project_id: Option<&str>,
        category: Option<&str>,
        query: Option<&str>,
        offset: usize,
    ) -> Result<Vec<MemoryItem>, StoreError> {
        active_rows(
            &self.conn(),
            project_id,
            category.filter(|c| !c.is_empty() && *c != "all"),
            query.unwrap_or("").trim(),
            50,
            offset,
        )
    }

    pub fn create_memory(&self, input: MemoryCreateInput) -> Result<MemoryItem, StoreError> {
        let content = input.content.trim().to_string();
        if content.is_empty() {
            return Err(StoreError::NotFound("记忆内容不能为空".to_string()));
        }
        let category = normalize_category(input.category.as_deref());
        let durability = normalize_durability(&category, input.durability.as_deref());
        let tags = clean_tags(&input.tags);
        let source = input
            .source
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("manual")
            .to_string();
        let importance = input.importance.unwrap_or(0.7).clamp(0.0, 1.0);
        let project_id = input.project_id.map(|s| s.trim().to_string());
        if project_id
            .as_deref()
            .is_some_and(|id| id.is_empty() || id == "all")
        {
            return Err(StoreError::Mode("无效的记忆项目范围"));
        }
        let now = now_rfc3339();
        let origin_time = input
            .origin_time
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&now)
            .to_string();
        let expires_at = if durability == "temporary" {
            let expiry = match input
                .expires_at
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw) => {
                    parse_rfc3339_utc(raw).ok_or(StoreError::Mode("无效的记忆到期时间"))?
                }
                None => Utc::now() + Duration::days(MEMORY_ARCHIVE_RETENTION_DAYS),
            };
            Some(format_utc_rfc3339(expiry))
        } else {
            None
        };

        let mut conn = self.conn();
        let tx = conn.transaction()?;

        let existing = tx
            .query_row(
                &format!(
                    "SELECT {FIELDS} FROM memories
                     WHERE project_id IS ?1 AND content = ?2 AND durability = ?3 AND category = ?4
                     LIMIT 1"
                ),
                params![project_id, content, durability, category],
                row_to_memory,
            )
            .optional()?;
        if let Some(mut dup) = existing {
            let mut merged_tags = dup.tags.clone();
            merged_tags.extend(tags);
            dup.tags = clean_tags(&merged_tags);
            dup.category = category;
            dup.durability = durability;
            dup.importance = dup.importance.max(importance);
            dup.expires_at = match (
                dup.expires_at.as_deref().and_then(parse_rfc3339_utc),
                expires_at.as_deref().and_then(parse_rfc3339_utc),
            ) {
                (Some(a), Some(b)) => Some(format_utc_rfc3339(a.max(b))),
                (Some(a), None) => Some(format_utc_rfc3339(a)),
                (None, Some(b)) => Some(format_utc_rfc3339(b)),
                (None, None) => None,
            };
            dup.updated_at = now;
            let tags_json = serde_json::to_string(&dup.tags)?;
            tx.execute(
                "UPDATE memories
                 SET category = ?2, durability = ?3, tags = ?4, importance = ?5,
                     expires_at = ?6, updated_at = ?7
                 WHERE id = ?1",
                params![
                    dup.id,
                    dup.category,
                    dup.durability,
                    tags_json,
                    dup.importance,
                    dup.expires_at,
                    dup.updated_at
                ],
            )?;
            fts_upsert(&tx, &dup)?;
            tx.commit()?;
            return Ok(dup);
        }

        let item = MemoryItem {
            id: new_id(),
            project_id,
            category,
            durability,
            content,
            tags,
            source,
            importance,
            access_count: 0,
            source_task_id: input.source_task_id,
            origin_time,
            expires_at,
            created_at: now.clone(),
            updated_at: now,
        };
        let tags_json = serde_json::to_string(&item.tags)?;
        tx.execute(
            "INSERT INTO memories (
                id, project_id, category, durability, content, tags, source,
                importance, access_count, source_task_id, origin_time, expires_at,
                created_at, updated_at
            ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
            params![
                item.id,
                item.project_id,
                item.category,
                item.durability,
                item.content,
                tags_json,
                item.source,
                item.importance,
                item.access_count,
                item.source_task_id,
                item.origin_time,
                item.expires_at,
                item.created_at,
                item.updated_at
            ],
        )?;
        fts_upsert(&tx, &item)?;
        tx.commit()?;
        Ok(item)
    }

    pub fn update_memory(
        &self,
        id: &str,
        input: MemoryUpdateInput,
    ) -> Result<MemoryItem, StoreError> {
        let content = input.content.trim().to_string();
        if content.is_empty() {
            return Err(StoreError::NotFound("记忆内容不能为空".to_string()));
        }
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let mut item: MemoryItem = tx
            .query_row(
                "SELECT id, project_id, category, durability, content, tags, source,
                        importance, access_count, source_task_id, origin_time, expires_at,
                        created_at, updated_at
                 FROM memories WHERE id = ?1",
                [id],
                row_to_memory,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("memory {id}")))?;

        item.content = content;
        if let Some(cat) = input.category.as_deref() {
            item.category = normalize_category(Some(cat));
        }
        if let Some(dur) = input.durability.as_deref() {
            item.durability = normalize_durability(&item.category, Some(dur));
        } else if item.category == "temporary" {
            item.durability = "temporary".to_string();
        }
        if let Some(tags) = input.tags {
            item.tags = clean_tags(&tags);
        }
        if let Some(imp) = input.importance {
            item.importance = imp.clamp(0.0, 1.0);
        }
        item.expires_at = if item.durability == "temporary" {
            item.expires_at
                .and_then(|raw| parse_rfc3339_utc(&raw).map(format_utc_rfc3339))
                .or_else(|| {
                    Some(format_utc_rfc3339(
                        Utc::now() + Duration::days(MEMORY_ARCHIVE_RETENTION_DAYS),
                    ))
                })
        } else {
            None
        };
        item.updated_at = now_rfc3339();
        let tags_json = serde_json::to_string(&item.tags)?;
        tx.execute(
            "UPDATE memories
             SET category = ?2, durability = ?3, content = ?4, tags = ?5,
                 importance = ?6, expires_at = ?7, updated_at = ?8
             WHERE id = ?1",
            params![
                item.id,
                item.category,
                item.durability,
                item.content,
                tags_json,
                item.importance,
                item.expires_at,
                item.updated_at
            ],
        )?;
        fts_upsert(&tx, &item)?;
        tx.commit()?;
        Ok(item)
    }

    pub fn archive_memory(&self, id: &str, reason: &str) -> Result<(), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let item: MemoryItem = tx
            .query_row(
                "SELECT id, project_id, category, durability, content, tags, source,
                        importance, access_count, source_task_id, origin_time, expires_at,
                        created_at, updated_at
                 FROM memories WHERE id = ?1",
                [id],
                row_to_memory,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("memory {id}")))?;
        archive_row_tx(&tx, &item, reason, None)?;
        tx.commit()?;
        Ok(())
    }

    pub fn list_memory_archive(
        &self,
        project_id: Option<&str>,
        offset: usize,
    ) -> Result<Vec<MemoryArchiveItem>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, original_id, project_id, category, durability, content, tags,
                    source, importance, access_count, source_task_id, origin_time,
                    original_created_at, original_updated_at, archived_at, archived_reason,
                    merged_into
             FROM memory_archive WHERE project_id IS NULL OR project_id = ?1
             ORDER BY archived_at DESC, id LIMIT 50 OFFSET ?2",
        )?;
        let rows = stmt.query_map(params![project_id, offset as i64], row_to_archive)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn restore_memory_from_archive(&self, archive_id: &str) -> Result<MemoryItem, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let arch: MemoryArchiveItem = tx
            .query_row(
                "SELECT id, original_id, project_id, category, durability, content, tags,
                        source, importance, access_count, source_task_id, origin_time,
                        original_created_at, original_updated_at, archived_at, archived_reason,
                        merged_into
                 FROM memory_archive WHERE id = ?1",
                [archive_id],
                row_to_archive,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("memory_archive {archive_id}")))?;

        let now = now_rfc3339();
        let expires_at = if arch.durability == "temporary" {
            Some(format_utc_rfc3339(
                Utc::now() + Duration::days(MEMORY_ARCHIVE_RETENTION_DAYS),
            ))
        } else {
            None
        };
        let item = MemoryItem {
            id: new_id(),
            project_id: arch.project_id,
            category: arch.category,
            durability: arch.durability,
            content: arch.content,
            tags: arch.tags,
            source: arch.source,
            importance: arch.importance,
            access_count: arch.access_count,
            source_task_id: arch.source_task_id,
            origin_time: arch.origin_time,
            expires_at,
            created_at: arch.original_created_at,
            updated_at: now,
        };
        let tags_json = serde_json::to_string(&item.tags)?;
        tx.execute(
            "INSERT INTO memories (
                id, project_id, category, durability, content, tags, source,
                importance, access_count, source_task_id, origin_time, expires_at,
                created_at, updated_at
            ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
            params![
                item.id,
                item.project_id,
                item.category,
                item.durability,
                item.content,
                tags_json,
                item.source,
                item.importance,
                item.access_count,
                item.source_task_id,
                item.origin_time,
                item.expires_at,
                item.created_at,
                item.updated_at
            ],
        )?;
        fts_upsert(&tx, &item)?;
        tx.execute("DELETE FROM memory_archive WHERE id = ?1", [archive_id])?;
        tx.commit()?;
        Ok(item)
    }

    /// Recalls relevant memories using ONLY pure user text (honors Alma PM-723 & PM-694).
    pub fn recall_memories_for_prompt(
        &self,
        project_id: &str,
        pure_user_query: &str,
        limit: usize,
    ) -> Vec<MemoryItem> {
        let q_trim = pure_user_query.trim();
        if q_trim.is_empty() || limit == 0 {
            return Vec::new();
        }
        let conn = self.conn();
        let mut chosen =
            active_rows(&conn, Some(project_id), None, q_trim, limit, 0).unwrap_or_default();
        if chosen.is_empty() && has_data_cues(q_trim) {
            if let Ok(mut stmt) = conn.prepare_cached(&format!(
                "SELECT {FIELDS} FROM memories
                 WHERE project_id = ?1 AND category IN ('schema', 'metric')
                   AND (expires_at IS NULL OR expires_at > ?2)
                 ORDER BY importance DESC, updated_at DESC LIMIT ?3"
            )) {
                let now_utc = format_utc_rfc3339(Utc::now());
                if let Ok(rows) = stmt.query_map(
                    params![project_id, now_utc, limit.min(3) as i64],
                    row_to_memory,
                ) {
                    chosen = rows.flatten().collect();
                }
            }
        }
        for m in &chosen {
            let _ = conn.execute(
                "UPDATE memories SET access_count = access_count + 1 WHERE id = ?1",
                [&m.id],
            );
        }
        chosen
    }

    /// Alma Layer-1 zero-token local consolidation: archives expired temporary memories,
    /// collapses exact duplicates (keeping highest importance/access/recency),
    /// and purges archive entries older than 30 days.
    pub fn run_memory_sleep_tidy(&self) -> Result<MemorySleepReport, StoreError> {
        let now_dt = Utc::now();
        let purge_before =
            format_utc_rfc3339(now_dt - Duration::days(MEMORY_ARCHIVE_RETENTION_DAYS));
        let mut conn = self.conn();
        let tx = conn.transaction()?;

        let all_items: Vec<MemoryItem> = {
            let mut stmt = tx.prepare(
                "SELECT id, project_id, category, durability, content, tags, source,
                        importance, access_count, source_task_id, origin_time, expires_at,
                        created_at, updated_at
                 FROM memories",
            )?;
            let v: Vec<MemoryItem> = stmt.query_map([], row_to_memory)?.flatten().collect();
            v
        };

        let mut archived_expired = 0usize;
        let mut active: Vec<MemoryItem> = Vec::new();
        for item in all_items {
            if is_expired(&item, now_dt) {
                archive_row_tx(&tx, &item, "expired", None)?;
                archived_expired += 1;
            } else {
                active.push(item);
            }
        }

        let mut groups: HashMap<_, Vec<MemoryItem>> = HashMap::new();
        for item in active {
            let scope = item.project_id.clone().unwrap_or_default();
            let key = (
                scope,
                item.content.clone(),
                item.category.clone(),
                item.durability.clone(),
            );
            groups.entry(key).or_default().push(item);
        }

        let mut archived_duplicates = 0usize;
        let mut remaining_active = 0usize;
        for (_, mut group) in groups {
            if group.len() == 1 {
                remaining_active += 1;
                continue;
            }
            group.sort_by(|a, b| {
                b.expires_at
                    .as_deref()
                    .and_then(parse_rfc3339_utc)
                    .cmp(&a.expires_at.as_deref().and_then(parse_rfc3339_utc))
                    .then_with(|| b.importance.total_cmp(&a.importance))
                    .then_with(|| b.access_count.cmp(&a.access_count))
                    .then_with(|| b.updated_at.cmp(&a.updated_at))
            });
            let survivor = group.remove(0);
            remaining_active += 1;
            for dup in group {
                archive_row_tx(&tx, &dup, "duplicate", Some(&survivor.id))?;
                archived_duplicates += 1;
            }
        }

        let purged_archive = tx.execute(
            "DELETE FROM memory_archive WHERE archived_at <= ?1",
            [&purge_before],
        )?;
        tx.commit()?;

        Ok(MemorySleepReport {
            archived_expired,
            archived_duplicates,
            purged_archive,
            remaining_active,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_mem_store() -> EventStore {
        EventStore::open_with_blobs(
            std::path::Path::new(":memory:"),
            std::env::temp_dir().join(format!("kerb-mem-test-{}", new_id())),
        )
        .unwrap()
    }

    #[test]
    fn memory_crud_archive_restore_and_dedup() {
        let store = open_mem_store();
        let created = store
            .create_memory(MemoryCreateInput {
                project_id: Some("p1".into()),
                category: Some("schema".into()),
                durability: None,
                content: "dwd_orders 表分区字段为 dt，格式 YYYY-MM-DD".into(),
                tags: vec!["orders".into(), "dt".into()],
                source: Some("manual".into()),
                importance: Some(0.9),
                source_task_id: None,
                origin_time: None,
                expires_at: None,
            })
            .unwrap();
        assert_eq!(created.category, "schema");
        assert_eq!(created.durability, "permanent");

        // Exact dedup inside same project scope
        let dup = store
            .create_memory(MemoryCreateInput {
                project_id: Some("p1".into()),
                category: Some("schema".into()),
                durability: None,
                content: "dwd_orders 表分区字段为 dt，格式 YYYY-MM-DD".into(),
                tags: vec!["partition".into()],
                source: Some("manual".into()),
                importance: Some(0.5),
                source_task_id: None,
                origin_time: None,
                expires_at: None,
            })
            .unwrap();
        assert_eq!(dup.id, created.id);
        assert!(dup.tags.contains(&"partition".to_string()));
        assert_eq!(
            store
                .list_memories(Some("p1"), None, None, 0)
                .unwrap()
                .len(),
            1
        );

        // Update + archive + restore
        let updated = store
            .update_memory(
                &created.id,
                MemoryUpdateInput {
                    content: "dwd_orders 分区字段为 dt，近 7 天查询优先用 dws_orders_7d".into(),
                    category: None,
                    durability: None,
                    tags: None,
                    importance: None,
                },
            )
            .unwrap();
        assert!(updated.content.contains("dws_orders_7d"));

        store.archive_memory(&created.id, "manual").unwrap();
        assert!(store
            .list_memories(Some("p1"), None, None, 0)
            .unwrap()
            .is_empty());
        let arch = store.list_memory_archive(Some("p1"), 0).unwrap();
        assert_eq!(arch.len(), 1);
        assert_eq!(arch[0].archived_reason, "manual");

        let restored = store.restore_memory_from_archive(&arch[0].id).unwrap();
        assert!(restored.content.contains("dws_orders_7d"));
        assert!(store.list_memory_archive(Some("p1"), 0).unwrap().is_empty());
    }

    #[test]
    fn hybrid_recall_matches_sql_identifiers_and_chinese_bigrams() {
        let store = open_mem_store();
        store
            .create_memory(MemoryCreateInput {
                project_id: Some("p1".into()),
                category: Some("schema".into()),
                durability: None,
                content: "dwd_orders 表必须带 dt 分区过滤，禁止无界全表扫描".into(),
                tags: vec!["dwd_orders".into()],
                source: Some("manual".into()),
                importance: Some(0.9),
                source_task_id: None,
                origin_time: None,
                expires_at: None,
            })
            .unwrap();
        store
            .create_memory(MemoryCreateInput {
                project_id: None,
                category: Some("metric".into()),
                durability: None,
                content: "GMV 订单口径剔除测试账号和全额退款订单".into(),
                tags: vec!["口径".into()],
                source: Some("manual".into()),
                importance: Some(0.8),
                source_task_id: None,
                origin_time: None,
                expires_at: None,
            })
            .unwrap();
        store
            .create_memory(MemoryCreateInput {
                project_id: Some("p2".into()),
                category: Some("metric".into()),
                durability: None,
                content: "其他项目的私有指标定义".into(),
                tags: vec![],
                source: Some("manual".into()),
                importance: Some(0.5),
                source_task_id: None,
                origin_time: None,
                expires_at: None,
            })
            .unwrap();

        let by_sql = store.recall_memories_for_prompt("p1", "查一下 dwd_orders 昨日数据", 5);
        assert!(!by_sql.is_empty());
        assert!(by_sql[0].content.contains("dwd_orders"));
        assert!(!by_sql.iter().any(|m| m.content.contains("其他项目")));

        let by_zh = store.recall_memories_for_prompt("p1", "昨日订单口径怎么算", 5);
        assert!(by_zh.iter().any(|m| m.content.contains("GMV")));

        let block = format_memories_for_prompt(&by_sql);
        assert!(block.contains("个人记忆"));
        assert!(block.contains("dwd_orders"));
    }

    #[test]
    fn sleep_tidy_archives_expired_and_duplicates() {
        let store = open_mem_store();
        let past = (Utc::now() - Duration::days(2)).to_rfc3339();
        store
            .create_memory(MemoryCreateInput {
                project_id: Some("p1".into()),
                category: Some("temporary".into()),
                durability: Some("temporary".into()),
                content: "本周临时回填表 tmp_backfill_1227".into(),
                tags: vec![],
                source: Some("manual".into()),
                importance: Some(0.4),
                source_task_id: None,
                origin_time: None,
                expires_at: Some(past),
            })
            .unwrap();
        // Force a duplicate directly via SQL to test Layer-1 consolidation
        {
            let conn = store.conn();
            let now = now_rfc3339();
            conn.execute(
                "INSERT INTO memories (id, project_id, category, durability, content, tags, source, importance, access_count, source_task_id, origin_time, expires_at, created_at, updated_at)
                 VALUES ('d1', 'p1', 'preference', 'permanent', '汇报先给三行结论', '[]', 'manual', 0.9, 5, NULL, ?1, NULL, ?1, ?1)",
                [&now],
            ).unwrap();
            conn.execute(
                "INSERT INTO memories (id, project_id, category, durability, content, tags, source, importance, access_count, source_task_id, origin_time, expires_at, created_at, updated_at)
                 VALUES ('d2', 'p1', 'preference', 'permanent', '汇报先给三行结论', '[]', 'manual', 0.5, 0, NULL, ?1, NULL, ?1, ?1)",
                [&now],
            ).unwrap();
        }

        let report = store.run_memory_sleep_tidy().unwrap();
        assert_eq!(report.archived_expired, 1);
        assert_eq!(report.archived_duplicates, 1);
        assert_eq!(report.remaining_active, 1);
        let remaining = store.list_memories(Some("p1"), None, None, 0).unwrap();
        assert_eq!(remaining[0].id, "d1");
    }

    #[test]
    fn scope_isolation_timezone_expiry_and_case_sensitive_dedup() {
        let store = open_mem_store();
        assert!(store
            .create_memory(MemoryCreateInput {
                project_id: Some("".into()),
                category: Some("metric".into()),
                durability: None,
                content: "empty scope".into(),
                tags: vec![],
                source: None,
                importance: None,
                source_task_id: None,
                origin_time: None,
                expires_at: None,
            })
            .is_err());
        assert!(store
            .create_memory(MemoryCreateInput {
                project_id: Some("all".into()),
                category: Some("metric".into()),
                durability: None,
                content: "all scope".into(),
                tags: vec![],
                source: None,
                importance: None,
                source_task_id: None,
                origin_time: None,
                expires_at: None,
            })
            .is_err());

        // Invalid RFC3339 rejected
        assert!(store
            .create_memory(MemoryCreateInput {
                project_id: Some("p1".into()),
                category: Some("temporary".into()),
                durability: Some("temporary".into()),
                content: "bad exp".into(),
                tags: vec![],
                source: None,
                importance: None,
                source_task_id: None,
                origin_time: None,
                expires_at: Some("not-a-date".into()),
            })
            .is_err());

        // Two-repo + global isolation across list, recall, archive
        let m1 = store
            .create_memory(MemoryCreateInput {
                project_id: Some("p1".into()),
                category: Some("metric".into()),
                durability: Some("permanent".into()),
                content: "status = 'Paid'".into(),
                tags: vec!["p1".into()],
                source: None,
                importance: None,
                source_task_id: None,
                origin_time: None,
                expires_at: None,
            })
            .unwrap();
        let m1_upper = store
            .create_memory(MemoryCreateInput {
                project_id: Some("p1".into()),
                category: Some("metric".into()),
                durability: Some("permanent".into()),
                content: "status = 'PAID'".into(),
                tags: vec!["p1".into()],
                source: None,
                importance: None,
                source_task_id: None,
                origin_time: None,
                expires_at: None,
            })
            .unwrap();
        assert_ne!(m1.id, m1_upper.id, "SQL literal case must not collide");

        // Temporary memory with same content must not downgrade permanent
        let m1_temp = store
            .create_memory(MemoryCreateInput {
                project_id: Some("p1".into()),
                category: Some("metric".into()),
                durability: Some("temporary".into()),
                content: "status = 'Paid'".into(),
                tags: vec![],
                source: None,
                importance: None,
                source_task_id: None,
                origin_time: None,
                expires_at: None,
            })
            .unwrap();
        assert_ne!(m1_temp.id, m1.id);
        assert_eq!(m1_temp.durability, "temporary");

        let m2 = store
            .create_memory(MemoryCreateInput {
                project_id: Some("p2".into()),
                category: Some("metric".into()),
                durability: Some("permanent".into()),
                content: "repo2_secret_metric".into(),
                tags: vec![],
                source: None,
                importance: None,
                source_task_id: None,
                origin_time: None,
                expires_at: None,
            })
            .unwrap();
        let mg = store
            .create_memory(MemoryCreateInput {
                project_id: None,
                category: Some("preference".into()),
                durability: Some("permanent".into()),
                content: "global_pref_rule".into(),
                tags: vec![],
                source: None,
                importance: None,
                source_task_id: None,
                origin_time: None,
                expires_at: None,
            })
            .unwrap();

        let list_p1 = store.list_memories(Some("p1"), None, None, 0).unwrap();
        assert!(list_p1.iter().any(|m| m.id == mg.id));
        assert!(!list_p1.iter().any(|m| m.id == m2.id));

        store.archive_memory(&m2.id, "manual").unwrap();
        assert!(store.list_memory_archive(Some("p1"), 0).unwrap().is_empty());
        assert_eq!(store.list_memory_archive(Some("p2"), 0).unwrap().len(), 1);

        // Cross-timezone expiry: +08:00 timestamp representing a past UTC instant is expired,
        // -05:00 timestamp representing a future UTC instant is active.
        let past_utc = Utc::now() - Duration::hours(1);
        let past_plus8 = past_utc
            .with_timezone(&chrono::FixedOffset::east_opt(8 * 3600).unwrap())
            .to_rfc3339();
        let future_utc = Utc::now() + Duration::hours(1);
        let future_minus5 = future_utc
            .with_timezone(&chrono::FixedOffset::west_opt(5 * 3600).unwrap())
            .to_rfc3339();
        let exp_past = store
            .create_memory(MemoryCreateInput {
                project_id: Some("p1".into()),
                category: Some("temporary".into()),
                durability: Some("temporary".into()),
                content: "tz_past_entry".into(),
                tags: vec![],
                source: None,
                importance: None,
                source_task_id: None,
                origin_time: None,
                expires_at: Some(past_plus8),
            })
            .unwrap();
        let exp_future = store
            .create_memory(MemoryCreateInput {
                project_id: Some("p1".into()),
                category: Some("temporary".into()),
                durability: Some("temporary".into()),
                content: "tz_future_entry".into(),
                tags: vec![],
                source: None,
                importance: None,
                source_task_id: None,
                origin_time: None,
                expires_at: Some(future_minus5),
            })
            .unwrap();
        assert!(is_expired(&exp_past, Utc::now()));
        assert!(!is_expired(&exp_future, Utc::now()));
        let active_p1 = store.list_memories(Some("p1"), None, None, 0).unwrap();
        assert!(!active_p1.iter().any(|m| m.id == exp_past.id));
        assert!(active_p1.iter().any(|m| m.id == exp_future.id));
    }

    #[test]
    fn fts5_rowid_survives_update_archive_restore_vacuum_and_special_queries() {
        let dir = std::env::temp_dir().join(format!("kerb-fts-{}", new_id()));
        let db = dir.join("kerb.db");
        let blobs = dir.join("blobs");
        let store = EventStore::open_with_blobs(&db, blobs.clone()).unwrap();

        let item = store
            .create_memory(MemoryCreateInput {
                project_id: Some("p1".into()),
                category: Some("schema".into()),
                durability: None,
                content: "old_token_alpha 表结构".into(),
                tags: vec!["alpha".into()],
                source: None,
                importance: None,
                source_task_id: None,
                origin_time: None,
                expires_at: None,
            })
            .unwrap();
        assert_eq!(
            store
                .list_memories(Some("p1"), None, Some("old_token_alpha"), 0)
                .unwrap()
                .len(),
            1
        );

        // Update removes old token and indexes new token
        store
            .update_memory(
                &item.id,
                MemoryUpdateInput {
                    content: "new_token_beta 表字段".into(),
                    category: None,
                    durability: None,
                    tags: Some(vec!["beta".into()]),
                    importance: None,
                },
            )
            .unwrap();
        assert!(store
            .list_memories(Some("p1"), None, Some("old_token_alpha"), 0)
            .unwrap()
            .is_empty());
        assert_eq!(
            store
                .list_memories(Some("p1"), None, Some("new_token_beta"), 0)
                .unwrap()
                .len(),
            1
        );

        // Archive removes from FTS; restore brings it back
        store.archive_memory(&item.id, "manual").unwrap();
        assert!(store
            .list_memories(Some("p1"), None, Some("new_token_beta"), 0)
            .unwrap()
            .is_empty());
        let arch_id = store.list_memory_archive(Some("p1"), 0).unwrap()[0]
            .id
            .clone();
        store.restore_memory_from_archive(&arch_id).unwrap();
        assert_eq!(
            store
                .list_memories(Some("p1"), None, Some("new_token_beta"), 0)
                .unwrap()
                .len(),
            1
        );

        // Special FTS operator / punctuation queries never error
        for q in ["OR NOT () *", "表", "new_token_beta"] {
            assert!(store.list_memories(Some("p1"), None, Some(q), 0).is_ok());
        }

        // VACUUM + reopen preserves search_id == memories_fts.rowid mapping
        store.conn().execute_batch("VACUUM;").unwrap();
        drop(store);
        let reopened = EventStore::open_with_blobs(&db, blobs).unwrap();
        let hits = reopened
            .list_memories(Some("p1"), None, Some("new_token_beta"), 0)
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].content.contains("new_token_beta"));

        drop(reopened);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn v5_to_v6_migration_normalizes_timezone_and_rebuilds_fts() {
        let dir = std::env::temp_dir().join(format!("kerb-v5-v6-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("kerb.db");
        let blobs = dir.join("blobs");
        {
            let conn = rusqlite::Connection::open(&db).unwrap();
            let v1 = include_str!("migrations/v001_init.sql");
            let v3 = include_str!("migrations/v003_cold_archive_index.sql");
            let v4 = include_str!("migrations/v004_protocol_v2_grants.sql");
            let v5 = include_str!("migrations/v005_memories.sql");
            conn.execute_batch(v1).unwrap();
            conn.execute_batch("ALTER TABLE projects ADD COLUMN adapter_override TEXT; ALTER TABLE tasks ADD COLUMN task_template TEXT;").unwrap();
            conn.execute_batch(v3).unwrap();
            conn.execute_batch("ALTER TABLE projects ADD COLUMN default_adapter TEXT NOT NULL DEFAULT 'opencode'; ALTER TABLE tasks ADD COLUMN template_kind TEXT NOT NULL DEFAULT 'feat'; ALTER TABLE tasks ADD COLUMN last_error_summary TEXT;").unwrap();
            conn.execute_batch(v4).unwrap();
            conn.execute_batch(v5).unwrap();
            let future_plus8 = (Utc::now() + Duration::hours(2))
                .with_timezone(&chrono::FixedOffset::east_opt(8 * 3600).unwrap())
                .to_rfc3339();
            conn.execute(
                "INSERT INTO memories (id, project_id, category, durability, content, tags, source, importance, access_count, source_task_id, origin_time, expires_at, created_at, updated_at)
                 VALUES ('legacy-1', 'p1', 'temporary', 'temporary', 'legacy_v5_token 迁移测试', '[\"mig\"]', 'manual', 0.8, 0, NULL, ?1, ?1, ?1, ?1)",
                [&future_plus8],
            ).unwrap();
            conn.execute_batch("PRAGMA user_version = 5;").unwrap();
        }

        let store = EventStore::open_with_blobs(&db, blobs).unwrap();
        let hits = store
            .list_memories(Some("p1"), None, Some("legacy_v5_token"), 0)
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert!(
            hits[0]
                .expires_at
                .as_deref()
                .is_some_and(|s| s.ends_with('Z')),
            "v6 migration should normalize expires_at to UTC Z"
        );
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

use crate::protocol::{new_id, now_rfc3339, EventKind, EventSource, NewEvent, TaskState};
use crate::store::{EventStore, StoreError};
use rusqlite::params;
use serde_json::json;

const SEED_KEY: &str = "seeded_v1";
const ONE_GB: i64 = 1024 * 1024 * 1024;

impl EventStore {
    /// Seeds a single realistic demo project aligned with `docs/prototype.html`
    /// only on the very first run. Once `seeded_v1` is written to `meta`,
    /// subsequent launches strictly reflect persisted SQLite state.
    pub(super) fn seed_demo_if_first_run(&self) -> Result<bool, StoreError> {
        if !self.is_demo() {
            return Err(StoreError::Mode("Live 模式禁止演示数据"));
        }
        {
            let conn = self.conn();
            let exists: Option<String> = conn
                .query_row(
                    "SELECT value FROM meta WHERE key = ?1",
                    params![SEED_KEY],
                    |row| row.get(0),
                )
                .ok();
            if exists.is_some() {
                return Ok(false);
            }
        }

        let now = now_rfc3339();
        let project_id = new_id();
        {
            let conn = self.conn();
            conn.execute(
                "INSERT INTO projects (id, name, repo_path, default_branch, coordinator_instructions, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    project_id,
                    "acme-api",
                    "demo://acme-api",
                    "main",
                    "先拆解成互不冲突的独立 Worktree 任务；平时静默运行，仅在 Blocked / Failed / Done 时汇报 3 句以内人话摘要。",
                    now
                ],
            )?;
        }

        // Coordinator intro events
        self.append_event(NewEvent {
            task_id: None,
            project_id: project_id.clone(),
            source: EventSource::Coordinator,
            kind: EventKind::Message,
            payload: json!({
                "role": "bot",
                "text": "演示模式 · 任务和告警仅在内存中模拟，退出后清空。"
            }),
        })?;
        self.append_event(NewEvent {
            task_id: None,
            project_id: project_id.clone(),
            source: EventSource::User,
            kind: EventKind::Message,
            payload: json!({
                "role": "user",
                "text": "帮我并行推进几件事：重构 webhook 重试队列、修 OAuth 刷新竞态、补齐限流中间件单元测试、拆分日志脱敏模块。"
            }),
        })?;
        self.append_event(NewEvent {
            task_id: None,
            project_id: project_id.clone(),
            source: EventSource::Coordinator,
            kind: EventKind::Message,
            payload: json!({
                "role": "bot",
                "text": "已拆解并异步派发 4 个独立 Worktree 任务，互不阻塞。平时静默运行，仅在需要拍板、报错或可验收时汇报。"
            }),
        })?;

        // Task 1: Blocked (Quota)
        let t_quota = self.insert_task_row(
            &project_id,
            "重构 webhook 重试队列",
            TaskState::Running,
            "初始化 Worktree",
            "demo://webhook-retry",
            "kerb/webhook-retry",
            ONE_GB,
            1084 * 1024 * 1024,
        )?;
        self.append_event(NewEvent {
            task_id: Some(t_quota.id.clone()),
            project_id: project_id.clone(),
            source: EventSource::AdapterOpencode,
            kind: EventKind::ToolCallBatch,
            payload: json!({
                "count": 9,
                "label": "09 TOOLS · 18.4s",
                "duration_ms": 18400,
                "summary": "read_file×5 · ripgrep×2 · cargo test×2",
                "items": [
                    { "tool": "read_file", "summary": "src/webhook/queue.rs", "status": "ok", "duration_ms": 12 },
                    { "tool": "ripgrep", "summary": "RetryPolicy src/", "status": "ok", "duration_ms": 44 },
                    { "tool": "edit_file", "summary": "src/webhook/queue.rs (+92/-31)", "status": "ok", "duration_ms": 19 },
                    { "tool": "run_cmd", "summary": "cargo test webhook --no-run", "status": "ok", "duration_ms": 14100 }
                ]
            }),
        })?;
        self.append_event(NewEvent {
            task_id: Some(t_quota.id.clone()),
            project_id: project_id.clone(),
            source: EventSource::Harness,
            kind: EventKind::CheckpointCreated,
            payload: json!({
                "checkpoint_id": new_id(),
                "sequence_num": 1,
                "label": "完成重试队列核心重构",
                "git_tree_oid": "tree:8f3a1c",
                "session_anchor": "sess:opencode/turn-14",
                "changed_files_count": 3,
                "disk_delta_bytes": 18 * 1024 * 1024
            }),
        })?;
        self.append_event(NewEvent {
            task_id: Some(t_quota.id.clone()),
            project_id: project_id.clone(),
            source: EventSource::Harness,
            kind: EventKind::DecisionRequired,
            payload: json!({
                "card_id": new_id(),
                "kind": "quota",
                "summary": "Worktree 磁盘增量已达 1,084 MB（超出默认 1,024 MB 上限），Harness 已暂停子进程。",
                "context_preview": "主要占用来源:\n  target/debug/deps/   892 MB\n  target/incremental/  174 MB\n触发命令: cargo test --workspace",
                "actions": [
                    { "id": "expand", "label": "批准 +1GB", "key": "Y", "style": "primary" },
                    { "id": "clean", "label": "清理旧缓存并继续", "key": "E", "style": "" },
                    { "id": "reject", "label": "拒绝并换方案", "key": "N", "style": "ghost" }
                ]
            }),
        })?;

        // Task 2: Blocked (Permission)
        let t_perm = self.insert_task_row(
            &project_id,
            "修复 OAuth 刷新竞态 Bug",
            TaskState::Running,
            "编写事务锁逻辑",
            "demo://fix-oauth-race",
            "kerb/fix-oauth-race",
            ONE_GB,
            142 * 1024 * 1024,
        )?;
        self.append_event(NewEvent {
            task_id: Some(t_perm.id.clone()),
            project_id: project_id.clone(),
            source: EventSource::AdapterOpencode,
            kind: EventKind::ToolCallBatch,
            payload: json!({
                "count": 6,
                "label": "06 TOOLS · 7.1s",
                "duration_ms": 7100,
                "summary": "read_file×4 · edit_file×2",
                "items": [
                    { "tool": "read_file", "summary": "src/auth/token_store.ts", "status": "ok", "duration_ms": 9 },
                    { "tool": "edit_file", "summary": "src/auth/token_store.ts (+24/-8)", "status": "ok", "duration_ms": 16 }
                ]
            }),
        })?;
        self.append_event(NewEvent {
            task_id: Some(t_perm.id.clone()),
            project_id: project_id.clone(),
            source: EventSource::AdapterOpencode,
            kind: EventKind::DecisionRequired,
            payload: json!({
                "card_id": new_id(),
                "kind": "permission",
                "summary": "Agent 请求执行数据库本地迁移脚本以验证 token_locks 表约束。",
                "context_preview": "$ pnpm db:migrate:test --reset\n作用范围: 仅本地 SQLite 测试库 (.tmp/test.db)",
                "actions": [
                    { "id": "allow", "label": "允许本次", "key": "Y", "style": "primary" },
                    { "id": "reject", "label": "拒绝", "key": "N", "style": "ghost" }
                ]
            }),
        })?;

        // Task 3: Running (Muted background)
        let t_run = self.insert_task_row(
            &project_id,
            "补齐限流中间件单元测试",
            TaskState::Running,
            "运行 vitest (14/18)",
            "demo://rate-limit-tests",
            "kerb/rate-limit-tests",
            ONE_GB,
            210 * 1024 * 1024,
        )?;
        self.append_event(NewEvent {
            task_id: Some(t_run.id.clone()),
            project_id: project_id.clone(),
            source: EventSource::AdapterOpencode,
            kind: EventKind::ToolCallBatch,
            payload: json!({
                "count": 11,
                "label": "11 TOOLS · 22.8s",
                "duration_ms": 22800,
                "summary": "read_file×3 · edit_file×4 · vitest×4",
                "items": [
                    { "tool": "edit_file", "summary": "tests/rate_limit.test.ts (+115/-0)", "status": "ok", "duration_ms": 21 },
                    { "tool": "run_cmd", "summary": "pnpm vitest tests/rate_limit.test.ts", "status": "ok", "duration_ms": 3400 }
                ]
            }),
        })?;

        // Task 4: Done (Ready for acceptance with Diff + inline review support)
        let t_done = self.insert_task_row(
            &project_id,
            "拆分日志脱敏模块与报错格式化",
            TaskState::Running,
            "收尾验证",
            "demo://log-redactor",
            "kerb/log-redactor",
            ONE_GB,
            412 * 1024 * 1024,
        )?;
        self.append_event(NewEvent {
            task_id: Some(t_done.id.clone()),
            project_id: project_id.clone(),
            source: EventSource::AdapterOpencode,
            kind: EventKind::ToolCallBatch,
            payload: json!({
                "count": 14,
                "label": "14 TOOLS · 31.6s",
                "duration_ms": 31600,
                "summary": "read_file×6 · edit_file×4 · pnpm test×4",
                "items": [
                    { "tool": "edit_file", "summary": "src/logging/redactor.ts (+18/-4)", "status": "ok", "duration_ms": 14 },
                    { "tool": "edit_file", "summary": "src/logging/error_format.ts (+11/-2)", "status": "ok", "duration_ms": 11 },
                    { "tool": "run_cmd", "summary": "pnpm test logging", "status": "ok", "duration_ms": 4200 }
                ]
            }),
        })?;
        self.append_event(NewEvent {
            task_id: Some(t_done.id.clone()),
            project_id: project_id.clone(),
            source: EventSource::Harness,
            kind: EventKind::CheckpointCreated,
            payload: json!({
                "checkpoint_id": new_id(),
                "sequence_num": 2,
                "label": "测试全部通过，准备验收",
                "git_tree_oid": "tree:c41d09",
                "session_anchor": "sess:opencode/turn-22",
                "changed_files_count": 2,
                "disk_delta_bytes": 412 * 1024 * 1024
            }),
        })?;
        self.append_event(NewEvent {
            task_id: Some(t_done.id.clone()),
            project_id: project_id.clone(),
            source: EventSource::Coordinator,
            kind: EventKind::AcceptanceReady,
            payload: json!({
                "summary": "已将敏感 Header 脱敏逻辑抽离至 redactor.ts，并统一输出脱敏字节长度方便排查；同时将报错格式化收敛为单行摘要。全部 26 个日志单元测试通过。",
                "changed_files": [
                    { "path": "src/logging/redactor.ts", "added": 18, "deleted": 4 },
                    { "path": "src/logging/error_format.ts", "added": 11, "deleted": 2 }
                ],
                "disk_usage_bytes": 412 * 1024 * 1024,
                "test_status": "passed",
                "test_label": "PASSED (26/26)",
                "diff_files": [
                    {
                        "path": "src/logging/redactor.ts",
                        "added": 18,
                        "deleted": 4,
                        "lines": [
                            { "num": 12, "kind": "ctx", "text": "export function redactHeader(key: string, value: string): string {" },
                            { "num": 13, "kind": "del", "text": "-  if (key.toLowerCase() === 'authorization') return '[REDACTED]';" },
                            { "num": 14, "kind": "add", "text": "+  const k = key.toLowerCase();" },
                            { "num": 15, "kind": "add", "text": "+  if (SENSITIVE_HEADERS.has(k)) {" },
                            { "num": 16, "kind": "add", "text": "+    return `[REDACTED:${value.length}B]`;" },
                            { "num": 17, "kind": "add", "text": "+  }" },
                            { "num": 18, "kind": "ctx", "text": "  return value;" },
                            { "num": 19, "kind": "ctx", "text": "}" }
                        ]
                    },
                    {
                        "path": "src/logging/error_format.ts",
                        "added": 11,
                        "deleted": 2,
                        "lines": [
                            { "num": 4, "kind": "ctx", "text": "export function formatCompactError(err: unknown): string {" },
                            { "num": 5, "kind": "del", "text": "-  return String(err);" },
                            { "num": 6, "kind": "add", "text": "+  if (err instanceof Error) {" },
                            { "num": 7, "kind": "add", "text": "+    return `${err.name}: ${err.message.split('\\n')[0]}`;" },
                            { "num": 8, "kind": "add", "text": "+  }" },
                            { "num": 9, "kind": "add", "text": "+  return String(err).slice(0, 160);" },
                            { "num": 10, "kind": "ctx", "text": "}" }
                        ]
                    }
                ]
            }),
        })?;

        {
            let conn = self.conn();
            let rules = [
                (
                    new_id(),
                    "guard_allow",
                    "pnpm test",
                    "Approved 4x in workspace",
                    6_i64,
                    "evolved",
                ),
                (
                    new_id(),
                    "verify_gate",
                    "cargo test --quiet",
                    "2",
                    4_i64,
                    "manual",
                ),
                (
                    new_id(),
                    "pitfall",
                    "Use pnpm add instead of npm install in this repo",
                    "Avoids lockfile mismatch",
                    3_i64,
                    "evolved",
                ),
            ];
            for (rid, kind, pattern, value, hits, source) in rules {
                conn.execute(
                    "INSERT OR IGNORE INTO harness_rules (id, project_id, kind, pattern, value, enabled, hit_count, last_hit_at, source, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6, ?7, ?8, ?7)",
                    params![rid, project_id, kind, pattern, value, hits, now, source],
                )?;
            }
            conn.execute(
                "INSERT INTO harness_proposals (id, project_id, kind, pattern, value, title, rationale, evidence_count, status, probe_status, probe_output, created_at)
                 VALUES (?1, ?2, 'guard_allow', 'cargo check', '', 'Auto-allow `cargo check`', 'Manually approved 3 times with zero rollbacks', 3, 'pending', 'none', '', ?3)",
                params![new_id(), project_id, now],
            )?;
            conn.execute(
                "INSERT OR IGNORE INTO agent_route_stats (project_id, scope_tag, adapter_kind, merged_count, first_pass_count, rework_count, failed_count, updated_at)
                 VALUES (?1, 'rust', 'codex', 5, 4, 1, 0, ?2)",
                params![project_id, now],
            )?;
            conn.execute(
                "INSERT OR IGNORE INTO agent_route_stats (project_id, scope_tag, adapter_kind, merged_count, first_pass_count, rework_count, failed_count, updated_at)
                 VALUES (?1, 'frontend', 'opencode', 3, 3, 0, 0, ?2)",
                params![project_id, now],
            )?;
            conn.execute(
                "INSERT INTO meta (key, value) VALUES (?1, ?2)",
                params![SEED_KEY, now],
            )?;
        }

        Ok(true)
    }

    pub fn simulate_event(
        &self,
        kind: &str,
        task_id: Option<&str>,
    ) -> Result<
        (crate::protocol::HarnessEvent, Option<crate::protocol::Task>),
        crate::store::StoreError,
    > {
        if !self.is_demo() {
            return Err(crate::store::StoreError::Mode("Live 模式禁止模拟事件"));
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
        .ok_or_else(|| {
            crate::store::StoreError::NotFound("no task available for simulation".to_string())
        })?;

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
}

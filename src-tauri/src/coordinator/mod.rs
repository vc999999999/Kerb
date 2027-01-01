//! Non-blocking project Coordinator Bot:
//! - Parses user messages into either status queries or parallel multi-task Worktree dispatches
//! - Injects customizable per-project `coordinator_instructions` into spawned ACP prompts
//! - Enforces silent discipline: emits structured 5-second transition cards to the coordinator
//!   stream ONLY on `Blocked`, `Failed`, or `Done` (never on `Running` / `ToolCallBatch`)

pub mod brain;
pub mod experience;
pub mod summarizer;
pub mod templates;

use crate::adapters::normalize_adapter_kind;
use crate::adapters::opencode_acp::{self, AcpSpawnConfig};
use crate::adapters::runtime::RuntimeManager;
use crate::event_hub::EventHub;
use crate::protocol::{
    new_id, EventKind, EventSource, GlobalSettings, HarnessEvent, HubEnvelope, NewEvent,
    PlanPreviewPayload, PlanTaskItem, Project, Task, TaskState,
};
use crate::store::{slugify_short, EventStore};
use crate::worktree;
use serde_json::json;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoordinatorAction {
    StatusQuery,
    PlanRequest(String),
    DispatchTasks(Vec<String>),
}

pub const DEFAULT_INSTRUCTIONS: &str =
    "平时静默不刷过程播报；仅在 Blocked / Failed / Done 时用 3 句以内人话汇报；改动保持最小并附验证结果。";

/// Scans up to 3 directory levels of a Git repo to hint likely module scopes for Plan Preview.
fn scan_repo_scopes(repo_root: &Path) -> Vec<String> {
    fn walk(dir: &Path, prefix: &str, depth: usize, out: &mut Vec<String>) {
        if depth > 3 || out.len() >= 24 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            if out.len() >= 24 {
                break;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.')
                || matches!(name.as_str(), "node_modules" | "target" | "dist" | "refs")
            {
                continue;
            }
            let path = entry.path();
            if path.is_dir() && !path.is_symlink() {
                let rel = if prefix.is_empty() {
                    format!("{name}/")
                } else {
                    format!("{prefix}{name}/")
                };
                out.push(rel.clone());
                walk(&path, &rel, depth + 1, out);
            }
        }
    }
    let mut scopes = Vec::new();
    walk(repo_root, "", 1, &mut scopes);
    scopes
}

fn recent_commit_titles(repo_root: &Path, limit: usize) -> Vec<String> {
    let out = worktree::git_command(repo_root)
        .args(["log", "-n", &limit.to_string(), "--pretty=format:%s"])
        .output();
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect(),
        _ => Vec::new(),
    }
}

fn collect_active_modified_files(
    store: &EventStore,
    project_id: &str,
) -> Vec<(String, Vec<String>)> {
    let Ok(project) = store.get_project(project_id) else {
        return Vec::new();
    };
    let Ok(tasks) = store.list_tasks_by_project(project_id) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for t in tasks {
        if !matches!(
            t.state,
            TaskState::Running | TaskState::Blocked | TaskState::Done | TaskState::Reviewing
        ) {
            continue;
        }
        let Ok(wt) = worktree::task_workspace(&project, &t) else {
            continue;
        };
        if let Ok(diff) = worktree::collect_worktree_diff(&wt) {
            let paths: Vec<String> = diff.changed_files.into_iter().map(|c| c.path).collect();
            if !paths.is_empty() {
                out.push((t.title, paths));
            }
        }
    }
    out
}

fn build_plan_preview(
    store: Option<&EventStore>,
    project_id: Option<&str>,
    repo_root: &Path,
    raw_prompt: &str,
    settings: &GlobalSettings,
    squad_pool: &[String],
) -> PlanPreviewPayload {
    let cleaned = raw_prompt
        .trim()
        .strip_prefix("/plan ")
        .or_else(|| raw_prompt.trim().strip_prefix("/plan："))
        .or_else(|| raw_prompt.trim().strip_prefix("/plan:"))
        .unwrap_or(raw_prompt.trim());

    let scopes = if store.is_some_and(EventStore::is_demo) {
        Vec::new()
    } else {
        scan_repo_scopes(repo_root)
    };
    let active_mods = match (store, project_id) {
        (Some(st), Some(pid)) if !st.is_demo() => collect_active_modified_files(st, pid),
        _ => Vec::new(),
    };
    let mut raw_parts: Vec<String> = Vec::new();
    for sep in ["顺便", "并且", "同时", "以及", "；", ";", "、"] {
        if cleaned.contains(sep) {
            let split: Vec<String> = cleaned
                .split(sep)
                .map(|s| s.trim().trim_matches(['，', ',', '。', '.']).to_string())
                .filter(|s| s.chars().count() >= 4)
                .collect();
            if split.len() >= 2 {
                raw_parts = split;
                break;
            }
        }
    }
    if raw_parts.is_empty() {
        raw_parts.push(cleaned.to_string());
    }
    raw_parts.truncate(4);

    let project_opt = match (store, project_id) {
        (Some(st), Some(pid)) => st.get_project(pid).ok(),
        _ => None,
    };
    let items: Vec<PlanTaskItem> = raw_parts
        .into_iter()
        .enumerate()
        .map(|(idx, part)| {
            let (explicit_tpl, body) = templates::parse_template_prefix(&part);
            let tpl = explicit_tpl.or_else(|| templates::infer_template_from_text(&body));
            let (disk_mb, timeout_secs, max_errors) =
                templates::effective_limits(tpl.as_ref(), settings);
            let scope_hint = scopes
                .iter()
                .find(|s| {
                    let key = s.trim_end_matches('/').split('/').next_back().unwrap_or("");
                    !key.is_empty()
                        && body
                            .to_ascii_lowercase()
                            .contains(&key.to_ascii_lowercase())
                })
                .cloned()
                .or_else(|| scopes.get(idx).cloned())
                .unwrap_or_else(|| "自动探测".to_string());
            let adapter_kind = match (store, project_opt.as_ref()) {
                (Some(st), Some(proj)) => Some(
                    if !squad_pool.is_empty() {
                        crate::harness::dna::choose_adapter_from_pool(
                            st,
                            proj,
                            settings,
                            &body,
                            &scope_hint,
                            squad_pool,
                            idx,
                        )
                    } else {
                        crate::harness::dna::resolve_routed_adapter(st, proj, settings, &body, None)
                    }
                    .to_string(),
                ),
                _ => squad_pool.get(idx % squad_pool.len().max(1)).cloned(),
            };

            PlanTaskItem {
                id: new_id(),
                title: body.chars().take(28).collect(),
                prompt: body,
                template: tpl.map(|t| t.id),
                adapter_kind,
                scope_hint,
                disk_limit_mb: disk_mb,
                timeout_secs,
                max_errors,
            }
        })
        .collect();

    let mut conflict_notes = Vec::new();
    for (task_title, paths) in &active_mods {
        for item in &items {
            if item.scope_hint == "自动探测" {
                continue;
            }
            if paths.iter().any(|p| p.starts_with(&item.scope_hint)) {
                conflict_notes.push(format!(
                    "注意：活跃任务「{task_title}」正在修改 {}，建议错开或先后合入。",
                    item.scope_hint
                ));
                break;
            }
        }
    }
    if conflict_notes.is_empty() && !active_mods.is_empty() {
        conflict_notes
            .push("已与当前活跃 Worktree 改动范围做交叉校验，无明显路径重叠。".to_string());
    }

    PlanPreviewPayload {
        plan_id: new_id(),
        original_prompt: raw_prompt.trim().to_string(),
        status: "pending".to_string(),
        items,
        conflict_notes,
    }
}

/// Returns the object holding `tasks` / `conflict_notes` from a planner reply.
///
/// `claude -p --output-format json` wraps the model's text in an envelope whose `result` is a
/// *string*: `{"type":"result","result":"{\"tasks\":[...]}","session_id":...}`. Reading
/// `result.tasks` off the envelope yields nothing, so the planner silently fell back to the
/// rule-based path every time.
fn extract_plan_object(raw: &str) -> Option<serde_json::Value> {
    let first = brain::extract_json_object(raw)?;
    if first.get("tasks").is_some() {
        return Some(first);
    }
    let inner = first.get("result").and_then(serde_json::Value::as_str)?;
    brain::extract_json_object(inner).filter(|v| v.get("tasks").is_some())
}

/// Optional read-only LLM planner with a strict 15s timeout and clean fallback to `build_plan_preview`.
pub async fn try_llm_plan_preview(
    project: &Project,
    store: &EventStore,
    raw_prompt: &str,
    settings: &GlobalSettings,
    squad_pool: &[String],
) -> Option<PlanPreviewPayload> {
    if store.is_demo() || std::env::var("KERB_DISABLE_LLM_PLANNER").is_ok() {
        return None;
    }
    let repo_root = worktree::expand_tilde(&project.repo_path);
    if repo_root.canonicalize().ok().as_ref() != Some(&repo_root)
        || !repo_root.join(".git").is_dir()
        || repo_root.join(".git").is_symlink()
    {
        return None;
    }
    let adapter_kind = resolve_effective_adapter(project, settings);
    if !matches!(adapter_kind, "claude_code" | "codex") {
        return None;
    }
    let bin = crate::adapters::probe_adapter_binary(adapter_kind, settings)?;

    let scopes = scan_repo_scopes(&repo_root);
    let commits = recent_commit_titles(&repo_root, 10);
    let active_mods = collect_active_modified_files(store, &project.id);
    let pool_hint = if squad_pool.is_empty() {
        adapter_kind.to_string()
    } else {
        squad_pool.join(", ")
    };
    let prompt = format!(
        "你是只读任务拆解规划器。仅输出严格 JSON，不要调用写文件工具。\n\
         输出格式: {{\"tasks\":[{{\"title\":\"...\",\"prompt\":\"...\",\"template\":\"feat|bug|refactor|test|brief|data\",\"adapter\":\"...\",\"paths_hint\":\"src/...\"}}],\"conflict_notes\":[\"...\"]}}\n\
         可用小队 Agent: {pool_hint}\n\
         仓库目录树(<=3层): {}\n\
         最近提交: {}\n\
         活跃任务改动文件: {:?}\n\
         用户需求: {}",
        scopes.join(", "),
        commits.join(" | "),
        active_mods,
        raw_prompt.trim()
    );

    let mut cmd = tokio::process::Command::new(&bin);
    cmd.current_dir(&repo_root)
        .env(
            "PATH",
            crate::security::sandbox::build_runtime_path(Some(&bin)),
        )
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .env_remove("BASH_ENV")
        .env_remove("ENV")
        .env_remove("CDPATH")
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    match adapter_kind {
        "claude_code" => {
            cmd.args([
                "-p",
                "--output-format",
                "json",
                "--tools",
                "",
                "--",
                &prompt,
            ]);
        }
        "codex" => {
            cmd.args(["exec", "--sandbox", "read-only", "--", &prompt]);
        }
        _ => return None,
    }

    let child = cmd.spawn().ok()?;
    let pid = child.id();
    let output =
        match tokio::time::timeout(std::time::Duration::from_secs(15), child.wait_with_output())
            .await
        {
            Ok(res) => res.ok()?,
            Err(_) => {
                #[cfg(unix)]
                if let Some(pid) = pid {
                    if pid > 1 {
                        unsafe {
                            libc::kill(-(pid as i32), libc::SIGKILL);
                        }
                    }
                }
                let _ = pid;
                return None;
            }
        };
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let parsed = extract_plan_object(&text)?;
    let arr = parsed.get("tasks").and_then(|v| v.as_array())?;
    let mut items = Vec::new();
    for (idx, entry) in arr.iter().take(4).enumerate() {
        let title = entry.get("title").and_then(|v| v.as_str())?.trim();
        let body = entry
            .get("prompt")
            .and_then(|v| v.as_str())
            .unwrap_or(title)
            .trim();
        let tpl_id = entry.get("template").and_then(|v| v.as_str());
        let tpl = tpl_id.and_then(|k| templates::parse_template_prefix(&format!("/{k} x")).0);
        let scope_hint = entry
            .get("paths_hint")
            .and_then(|v| v.as_str())
            .unwrap_or("自动探测")
            .to_string();
        let requested_adapter = entry
            .get("adapter")
            .and_then(|v| v.as_str())
            .map(normalize_adapter_kind)
            .filter(|k| {
                squad_pool.is_empty() || squad_pool.iter().any(|p| normalize_adapter_kind(p) == *k)
            });
        let assigned = requested_adapter.unwrap_or_else(|| {
            if !squad_pool.is_empty() {
                crate::harness::dna::choose_adapter_from_pool(
                    store,
                    project,
                    settings,
                    body,
                    &scope_hint,
                    squad_pool,
                    idx,
                )
            } else {
                crate::harness::dna::resolve_routed_adapter(store, project, settings, body, None)
            }
        });
        let (disk_mb, timeout_secs, max_errors) =
            templates::effective_limits(tpl.as_ref(), settings);
        items.push(PlanTaskItem {
            id: new_id(),
            title: title.chars().take(28).collect(),
            prompt: body.to_string(),
            template: tpl.map(|t| t.id),
            adapter_kind: Some(assigned.to_string()),
            scope_hint,
            disk_limit_mb: disk_mb,
            timeout_secs,
            max_errors,
        });
    }
    if items.is_empty() {
        return None;
    }
    let conflict_notes = parsed
        .get("conflict_notes")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();

    Some(PlanPreviewPayload {
        plan_id: new_id(),
        original_prompt: raw_prompt.trim().to_string(),
        status: "pending".to_string(),
        items,
        conflict_notes,
    })
}

pub fn resolve_effective_adapter(project: &Project, settings: &GlobalSettings) -> &'static str {
    if let Some(ov) = project.adapter_override.as_deref() {
        if !ov.trim().is_empty() {
            return normalize_adapter_kind(ov);
        }
    }
    normalize_adapter_kind(&settings.default_adapter)
}

pub fn broadcast_stored(
    store: &EventStore,
    hub: &EventHub,
    event: HarnessEvent,
    task: Option<Task>,
) -> HubEnvelope {
    let toast = crate::attention::evaluate_toast(&event, task.as_ref());
    let envelope = HubEnvelope {
        event: event.clone(),
        task: task.clone(),
        toast,
    };
    hub.publish(envelope.clone());
    report_task_transition(store, hub, &event, task.as_ref());
    envelope
}

pub fn append_and_broadcast(
    store: &EventStore,
    hub: &EventHub,
    new_ev: NewEvent,
) -> Result<HubEnvelope, String> {
    let (event, task) = store.append_event(new_ev).map_err(|e| e.to_string())?;
    Ok(broadcast_stored(store, hub, event, task))
}

pub fn resume_task_with_message(
    store: &EventStore,
    hub: &EventHub,
    runtime: &RuntimeManager,
    task_id: &str,
    source: EventSource,
    body: &str,
    stage: &str,
) -> Result<HubEnvelope, String> {
    let task = store.get_task(task_id).map_err(|e| e.to_string())?;
    if task.state.is_hidden_archive() {
        return Err("任务已归档".into());
    }
    let env = append_and_broadcast(
        store,
        hub,
        NewEvent {
            task_id: Some(task_id.to_string()),
            project_id: task.project_id.clone(),
            source,
            kind: EventKind::Message,
            payload: json!({ "role": "user", "text": body }),
        },
    )?;
    if !store.is_demo() {
        let recalled = store.recall_memories_for_prompt(&task.project_id, body, 3);
        let mem_block = crate::store::memory::format_memories_for_prompt(&recalled);
        let spawn_prompt = if mem_block.is_empty() {
            body.to_string()
        } else {
            format!("{mem_block}\n\n{body}")
        };
        let state_env = append_and_broadcast(
            store,
            hub,
            NewEvent {
                task_id: Some(task_id.to_string()),
                project_id: task.project_id,
                source: EventSource::Harness,
                kind: EventKind::StateChanged,
                payload: json!({ "to": "running", "stage": stage }),
            },
        )?;
        runtime.spawn_task_turn(state_env.task.ok_or("任务不存在")?, spawn_prompt, None)?;
    }
    Ok(env)
}

pub fn is_adapter_binary_available(adapter_kind: &str, settings: &GlobalSettings) -> bool {
    crate::adapters::probe_adapter_binary(adapter_kind, settings).is_some()
}

/// Classifies coordinator chat input into either a non-blocking status query
/// or a list of independent tasks to dispatch concurrently across Worktrees.
fn is_batch_keyword_head(head: &str) -> bool {
    let head = head.trim();
    head.contains("并行")
        || head.contains("拆")
        || head.contains("推进")
        || head.contains("一起")
        || head.to_ascii_lowercase().contains("parallel")
}

/// "并行 A、B、C" / "并行推进 A、B、C" / "parallel A、B、C" without a colon still counts as a batch.
fn strip_batch_prefix(input: &str) -> Option<String> {
    const PREFIXES: &[&str] = &[
        "并行推进",
        "并行处理",
        "并行",
        "一起推进",
        "一起",
        "parallel",
    ];
    let trimmed = input.trim();
    let lower = trimmed.to_ascii_lowercase();
    for prefix in PREFIXES {
        let rest = if prefix.is_ascii() {
            if !lower.starts_with(prefix) {
                continue;
            }
            trimmed.get(prefix.len()..).unwrap_or("")
        } else {
            match trimmed.strip_prefix(prefix) {
                Some(rest) => rest,
                None => continue,
            }
        };
        let rest = rest.trim_start_matches([':', '：', ' ', '\t']);
        if !rest.is_empty() {
            return Some(rest.to_string());
        }
    }
    None
}

pub fn classify_and_split_input(input: &str) -> CoordinatorAction {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return CoordinatorAction::StatusQuery;
    }

    let lower = trimmed.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "/status" | "status" | "查进度" | "进度" | "状态" | "汇总" | "看看进度" | "现在什么进度"
    ) {
        return CoordinatorAction::StatusQuery;
    }

    if lower.starts_with("/plan ")
        || trimmed.starts_with("/plan：")
        || trimmed.starts_with("/plan:")
    {
        return CoordinatorAction::PlanRequest(trimmed.to_string());
    }

    let (template, body) = templates::parse_template_prefix(trimmed);
    if let Some(t) = template.filter(|t| matches!(t.id.as_str(), "brief" | "data")) {
        if body.starts_with("并行：") || body.starts_with("并行:") {
            if let CoordinatorAction::DispatchTasks(parts) = classify_and_split_input(&body) {
                return CoordinatorAction::DispatchTasks(
                    parts
                        .into_iter()
                        .map(|part| format!("{} {part}", t.command))
                        .collect(),
                );
            }
        }
        return CoordinatorAction::DispatchTasks(vec![trimmed.to_owned()]);
    }

    // 1. Multi-line bullet / numbered list
    let lines: Vec<&str> = trimmed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.len() >= 2 {
        let stripped: Vec<String> = lines
            .iter()
            .filter_map(|l| strip_list_prefix(l))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if stripped.len() >= 2 {
            return CoordinatorAction::DispatchTasks(stripped);
        }
    }

    // 2. Single-line delimited batch (e.g., "并行推进：A；B；C" or "并行 A、B、C")
    let batch_head = trimmed
        .split_once('：')
        .or_else(|| trimmed.split_once(':'))
        .filter(|(head, _)| is_batch_keyword_head(head));
    let prefix_body = batch_head
        .is_none()
        .then(|| strip_batch_prefix(trimmed))
        .flatten();
    let dunhao_batch = batch_head.is_some() || prefix_body.is_some();
    let body = batch_head
        .map(|(_, rest)| rest.trim().to_string())
        .or(prefix_body)
        .unwrap_or_else(|| trimmed.to_string());

    // `、` is the Chinese enumeration comma: "修复登录、注册和退出的 bug" is ONE request. It only
    // separates tasks under an explicit batch head such as "并行推进：A、B、C" or "并行 A、B、C".
    for sep in ['；', ';', '、'] {
        if sep == '、' && !dunhao_batch {
            continue;
        }
        if body.contains(sep) {
            let parts: Vec<String> = body
                .split(sep)
                .map(str::trim)
                .filter(|s| s.chars().count() >= 2)
                .map(|s| s.trim_end_matches(['。', '.', '！', '!']).to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if parts.len() >= 2 {
                return CoordinatorAction::DispatchTasks(parts);
            }
        }
    }

    // 3. Explicit short template commands stay on the 0ms fast path
    if ["/bug ", "/feat ", "/refactor ", "/test "]
        .iter()
        .any(|p| lower.starts_with(p))
        && trimmed.chars().count() < 80
        && !trimmed.contains("顺便")
        && !trimmed.contains("并且")
        && !trimmed.contains("同时")
    {
        return CoordinatorAction::DispatchTasks(vec![trimmed.to_string()]);
    }

    // 4. Complex compound natural-language request (route to Plan Preview Card)
    let sentence_count = trimmed
        .split(['。', '!', '！', '?', '？'])
        .filter(|s| s.trim().chars().count() >= 4)
        .count();
    let has_compound = trimmed.contains("顺便")
        || trimmed.contains("并且")
        || trimmed.contains("同时")
        || trimmed.contains("以及");
    if (has_compound && trimmed.chars().count() >= 18 && !trimmed.starts_with("并行"))
        || (sentence_count >= 2 && trimmed.chars().count() >= 36)
    {
        return CoordinatorAction::PlanRequest(trimmed.to_string());
    }

    CoordinatorAction::DispatchTasks(vec![trimmed.to_string()])
}

fn strip_list_prefix(line: &str) -> Option<&str> {
    if let Some(rest) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
        return Some(rest);
    }
    let digits = line.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 {
        let after = &line[digits..];
        if let Some(rest) = after
            .strip_prefix(". ")
            .or_else(|| after.strip_prefix(") "))
            .or_else(|| after.strip_prefix("、"))
            .or_else(|| after.strip_prefix('.'))
        {
            return Some(rest);
        }
    }
    None
}

pub fn build_status_summary(store: &EventStore, project_id: &str) -> String {
    let tasks = store.list_tasks_by_project(project_id).unwrap_or_default();
    let blocked: Vec<&Task> = tasks
        .iter()
        .filter(|t| t.state == TaskState::Blocked || t.state == TaskState::Failed)
        .collect();
    let running: Vec<&Task> = tasks
        .iter()
        .filter(|t| {
            matches!(
                t.state,
                TaskState::Queued | TaskState::Running | TaskState::Reviewing
            )
        })
        .collect();
    let done: Vec<&Task> = tasks
        .iter()
        .filter(|t| t.state == TaskState::Done)
        .collect();
    let total_mb: i64 = tasks
        .iter()
        .filter(|t| !t.state.is_hidden_archive())
        .map(|t| t.disk_usage_bytes / (1024 * 1024))
        .sum();

    let mut lines = vec![format!(
        "当前状态汇总：待拍板/报错 {} · 后台运行 {} · 待验收 {} · 活跃占盘 {} MB",
        blocked.len(),
        running.len(),
        done.len(),
        total_mb
    )];

    if !blocked.is_empty() {
        lines.push(format!(
            "阻塞项：{}",
            blocked
                .iter()
                .map(|t| format!("{}（{}）", t.title, t.stage))
                .collect::<Vec<_>>()
                .join(" / ")
        ));
    }
    if !done.is_empty() {
        lines.push(format!(
            "待验收：{}",
            done.iter()
                .map(|t| t.title.as_str())
                .collect::<Vec<_>>()
                .join(" / ")
        ));
    }
    if !running.is_empty() {
        lines.push(format!(
            "运行中（静音）：{}",
            running
                .iter()
                .map(|t| t.title.as_str())
                .collect::<Vec<_>>()
                .join(" / ")
        ));
    }
    lines.join("\n")
}

/// Strictly enforces the Coordinator's silent discipline:
/// emits a compact structured transition card ONLY on `Blocked`, `Failed`, or `Done`.
/// Never emits a toast here (the underlying task event already handles toast routing).
pub fn report_task_transition(
    store: &EventStore,
    hub: &EventHub,
    event: &HarnessEvent,
    task: Option<&Task>,
) {
    if event.task_id.is_none() {
        return;
    }
    let Some(task) = task else {
        return;
    };

    let (transition, blocked_kind, summary, changed_files_count, disk_usage_bytes) =
        match event.kind {
            EventKind::DecisionRequired => {
                let kind = event
                    .payload
                    .get("kind")
                    .and_then(|v| v.as_str())
                    .unwrap_or("question");
                let text = event
                    .payload
                    .get("summary")
                    .and_then(|v| v.as_str())
                    .unwrap_or("任务卡住等待你拍板。");
                (
                    "blocked",
                    Some(kind),
                    text.to_string(),
                    None,
                    Some(task.disk_usage_bytes),
                )
            }
            EventKind::Error => {
                let text = event
                    .payload
                    .get("summary")
                    .or_else(|| event.payload.get("message"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("任务执行报错已暂停。");
                (
                    "failed",
                    Some("error"),
                    text.to_string(),
                    None,
                    Some(task.disk_usage_bytes),
                )
            }
            EventKind::AcceptanceReady => {
                let text = event
                    .payload
                    .get("summary")
                    .and_then(|v| v.as_str())
                    .unwrap_or("任务已完成，等待你的验收。");
                let count = event
                    .payload
                    .get("changed_files")
                    .and_then(|v| v.as_array())
                    .map(|a| a.len() as i64);
                let disk = event
                    .payload
                    .get("disk_usage_bytes")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(task.disk_usage_bytes);
                ("done", None, text.to_string(), count, Some(disk))
            }
            _ => return,
        };

    let mut payload = json!({
        "role": "transition",
        "transition": transition,
        "target_task_id": task.id,
        "target_task_title": task.title,
        "summary": summary,
        "disk_usage_bytes": disk_usage_bytes.unwrap_or(0)
    });
    if let Some(bk) = blocked_kind {
        payload["blocked_kind"] = json!(bk);
    }
    if let Some(cnt) = changed_files_count {
        payload["changed_files_count"] = json!(cnt);
    }

    if let Ok((coord_ev, _)) = store.append_event(NewEvent {
        task_id: None,
        project_id: task.project_id.clone(),
        source: EventSource::Coordinator,
        kind: EventKind::Message,
        payload,
    }) {
        hub.publish(HubEnvelope {
            event: coord_ev,
            task: None,
            toast: None,
        });
    }
}

fn publish_coord_msg(
    store: &EventStore,
    hub: &EventHub,
    project_id: &str,
    source: EventSource,
    payload: serde_json::Value,
) {
    if let Ok((ev, _)) = store.append_event(NewEvent {
        task_id: None,
        project_id: project_id.to_string(),
        source,
        kind: EventKind::Message,
        payload,
    }) {
        hub.publish(HubEnvelope {
            event: ev,
            task: None,
            toast: None,
        });
    }
}

fn publish_user_message(store: &EventStore, hub: &EventHub, project_id: &str, text: &str) {
    publish_coord_msg(
        store,
        hub,
        project_id,
        EventSource::User,
        json!({ "role": "user", "text": text }),
    );
}

pub fn build_prompt_with_instructions(instructions: &str, task_prompt: &str) -> String {
    let trimmed = instructions.trim();
    if trimmed.is_empty() {
        task_prompt.to_string()
    } else {
        format!("[项目主控约束]\n{trimmed}\n\n[任务目标]\n{task_prompt}")
    }
}

fn publish_plan_proposed(
    store: &EventStore,
    hub: &EventHub,
    project_id: &str,
    plan: &PlanPreviewPayload,
) {
    if let Ok((ev, _)) = store.append_event(NewEvent {
        task_id: None,
        project_id: project_id.to_string(),
        source: EventSource::Coordinator,
        kind: EventKind::PlanProposed,
        payload: json!({
            "role": "plan_preview",
            "plan_id": plan.plan_id,
            "user_prompt": plan.original_prompt,
            "tasks": plan.items,
            "conflict_notes": plan.conflict_notes,
            "text": format!("已结合仓库结构与活跃任务边界拆解出 {} 个候选子任务，确认后并发创建 Worktree：", plan.items.len()),
            "plan": plan
        }),
    }) {
        hub.publish(HubEnvelope {
            event: ev,
            task: None,
            toast: None,
        });
    }
}

#[derive(serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CoordinatorReply {
    Tasks { tasks: Vec<Task> },
    Plan { plan: PlanPreviewPayload },
    Status { text: String },
    Reply { text: String },
}

/// Builds the acceptance_ready payload using the deterministic summarizer and experience loop,
/// enhanced by the Magpie Lead Brain when connected (8s timeout, graceful fallback).
pub async fn finalize_acceptance_payload(
    store: &EventStore,
    task: &Task,
    diff: &worktree::WorktreeDiffSummary,
    assistant_text: &str,
    test_status: &str,
) -> serde_json::Value {
    let fallback_summary = summarizer::summarize_acceptance(diff, assistant_text, test_status);
    let review = if store.is_demo() {
        brain::WorkerReview {
            summary: fallback_summary,
            verdict: "pass".to_string(),
            rework_note: None,
        }
    } else {
        brain::verify_worker_output(task, assistant_text, diff, &fallback_summary).await
    };
    let experience_suggestion =
        experience::extract_contrastive_lesson(store, &task.id, assistant_text);
    let test_label = match test_status {
        "passed" => "PASS",
        "failed" => "FAIL",
        "skipped" => "SKIP",
        _ => "PENDING",
    };
    let mut payload = json!({
        "summary": review.summary,
        "changed_files": diff.changed_files,
        "disk_usage_bytes": diff.disk_usage_bytes,
        "test_status": test_status,
        "test_label": test_label,
        "diff_files": diff.diff_files
    });
    if let Some(lesson) = experience_suggestion {
        payload["experience_suggestion"] =
            serde_json::to_value(lesson).unwrap_or(serde_json::Value::Null);
    }
    if review.verdict == "needs_more_evidence" {
        payload["lead_review"] = json!({
            "verdict": review.verdict,
            "rework_note": review.rework_note
        });
    }
    payload
}

#[allow(clippy::too_many_arguments)]
fn spec_to_plan_item(
    spec: brain::LeadTaskSpec,
    settings: &GlobalSettings,
    store: &EventStore,
    project: &Project,
    squad_pool: &[String],
    idx: usize,
) -> PlanTaskItem {
    let tpl = spec
        .template
        .as_deref()
        .and_then(templates::find_template)
        .or_else(|| templates::infer_template_from_text(&spec.brief));
    let (disk_mb, timeout_secs, max_errors) = templates::effective_limits(tpl.as_ref(), settings);
    // The Lead's plan must keep the squad the user picked, exactly like the rule-based
    // paths do; leaving this None silently fell back to default/DNA routing on confirm.
    let adapter_kind = (!squad_pool.is_empty()).then(|| {
        crate::harness::dna::choose_adapter_from_pool(
            store,
            project,
            settings,
            &spec.brief,
            "",
            squad_pool,
            idx,
        )
        .to_string()
    });
    PlanTaskItem {
        id: new_id(),
        title: spec.title,
        prompt: spec.brief,
        template: tpl.map(|t| t.id),
        adapter_kind,
        scope_hint: String::new(),
        disk_limit_mb: disk_mb,
        timeout_secs,
        max_errors,
    }
}

fn build_squad_dispatch_items(
    store: &EventStore,
    project: &Project,
    settings: &GlobalSettings,
    parts: Vec<String>,
    squad_pool: &[String],
) -> Vec<PlanTaskItem> {
    parts
        .into_iter()
        .enumerate()
        .map(|(idx, raw)| {
            let (tpl, body) = templates::parse_template_prefix(&raw);
            let (disk_mb, timeout_secs, max_errors) =
                templates::effective_limits(tpl.as_ref(), settings);
            let assigned = crate::harness::dna::choose_adapter_from_pool(
                store, project, settings, &body, "", squad_pool, idx,
            );
            PlanTaskItem {
                id: new_id(),
                title: body.chars().take(28).collect(),
                prompt: body,
                template: tpl.map(|t| t.id),
                adapter_kind: Some(assigned.to_string()),
                scope_hint: String::new(),
                disk_limit_mb: disk_mb,
                timeout_secs,
                max_errors,
            }
        })
        .collect()
}

pub async fn handle_coordinator_chat_with_squad(
    store: &EventStore,
    hub: &EventHub,
    runtime: &RuntimeManager,
    project_id: &str,
    message: &str,
    squad_adapters: Option<&[String]>,
) -> Result<CoordinatorReply, String> {
    let squad_pool: Vec<String> = squad_adapters
        .unwrap_or(&[])
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let project = store.get_project(project_id).map_err(|e| e.to_string())?;
    let settings = store.get_global_settings();
    let trimmed = message.trim();

    // Preserve explicit slash-command fast paths without invoking the Lead Brain
    let explicit_slash = trimmed.starts_with('/');
    let mut action = classify_and_split_input(message);
    if squad_pool.len() >= 2 && !explicit_slash {
        if let CoordinatorAction::DispatchTasks(ref parts) = action {
            if parts.len() == 1 {
                action = CoordinatorAction::PlanRequest(trimmed.to_string());
            }
        }
    }
    if !explicit_slash && !matches!(action, CoordinatorAction::StatusQuery) && !store.is_demo() {
        if let Some(decision) = brain::lead_decide(store, &project, trimmed).await {
            match decision {
                brain::LeadDecision::Reply { text } => {
                    publish_user_message(store, hub, project_id, trimmed);
                    publish_coord_msg(
                        store,
                        hub,
                        project_id,
                        EventSource::Coordinator,
                        json!({ "role": "bot", "text": text, "brain": true }),
                    );
                    return Ok(CoordinatorReply::Reply { text });
                }
                brain::LeadDecision::Plan {
                    reply,
                    tasks,
                    conflict_notes,
                } => {
                    publish_user_message(store, hub, project_id, trimmed);
                    let items: Vec<PlanTaskItem> = tasks
                        .into_iter()
                        .enumerate()
                        .map(|(idx, s)| {
                            spec_to_plan_item(s, &settings, store, &project, &squad_pool, idx)
                        })
                        .collect();
                    let plan = PlanPreviewPayload {
                        plan_id: new_id(),
                        original_prompt: trimmed.to_string(),
                        status: "pending".to_string(),
                        items,
                        conflict_notes,
                    };
                    if !reply.is_empty() {
                        publish_coord_msg(
                            store,
                            hub,
                            project_id,
                            EventSource::Coordinator,
                            json!({ "role": "bot", "text": reply, "brain": true }),
                        );
                    }
                    publish_plan_proposed(store, hub, project_id, &plan);
                    return Ok(CoordinatorReply::Plan { plan });
                }
                brain::LeadDecision::Dispatch { reply, tasks } => {
                    publish_user_message(store, hub, project_id, trimmed);
                    let items: Vec<PlanTaskItem> = tasks
                        .into_iter()
                        .enumerate()
                        .map(|(idx, s)| {
                            spec_to_plan_item(s, &settings, store, &project, &squad_pool, idx)
                        })
                        .collect();
                    let created = dispatch_plan_items_inner::<
                        fn(&Task, usize) -> Option<opencode_acp::AcpSpawnConfig>,
                    >(
                        store,
                        hub,
                        runtime,
                        project_id,
                        &items,
                        None,
                        Some(&reply),
                        None,
                        &squad_pool,
                    )?;
                    return Ok(CoordinatorReply::Tasks { tasks: created });
                }
                brain::LeadDecision::FollowUp {
                    task_id,
                    reply,
                    message: body,
                } => {
                    // The Lead wants to continue an existing task. When that is impossible, say
                    // so and stop: falling through would hand the user's follow-up to the local
                    // classifier, which dispatches it as a brand-new task in a new worktree.
                    let target = store.get_task(&task_id).ok().filter(|target| {
                        target.project_id == project_id
                            && !target.state.is_hidden_archive()
                            && !runtime.is_task_running(&task_id)
                    });
                    let Some(target) = target else {
                        let text = format!(
                            "任务 {task_id} 当前无法追加指令（不存在、不属于本项目、已归档或正在运行），未执行任何操作。"
                        );
                        publish_user_message(store, hub, project_id, trimmed);
                        publish_coord_msg(
                            store,
                            hub,
                            project_id,
                            EventSource::Coordinator,
                            json!({
                                "role": "bot",
                                "text": text,
                                "brain": true,
                            }),
                        );
                        return Ok(CoordinatorReply::Reply { text });
                    };
                    publish_user_message(store, hub, project_id, trimmed);
                    resume_task_with_message(
                        store,
                        hub,
                        runtime,
                        &task_id,
                        EventSource::User,
                        &body,
                        "继续执行主脑转交指令...",
                    )?;
                    publish_coord_msg(
                        store,
                        hub,
                        project_id,
                        EventSource::Coordinator,
                        json!({
                            "role": "bot",
                            "text": reply,
                            "brain": true,
                            "dispatched_tasks": [{
                                "id": target.id,
                                "title": target.title,
                                "branch": target.branch_name,
                                "template": target.task_template
                            }]
                        }),
                    );
                    return Ok(CoordinatorReply::Reply { text: reply });
                }
            }
        }
    }

    match action {
        CoordinatorAction::StatusQuery => {
            publish_user_message(store, hub, project_id, trimmed);
            let summary = build_status_summary(store, project_id);
            publish_coord_msg(
                store,
                hub,
                project_id,
                EventSource::Coordinator,
                json!({ "role": "bot", "text": summary }),
            );
            Ok(CoordinatorReply::Status { text: summary })
        }
        CoordinatorAction::PlanRequest(raw_prompt) => {
            publish_user_message(store, hub, project_id, raw_prompt.trim());
            let repo_root = worktree::expand_tilde(&project.repo_path);
            let plan =
                match try_llm_plan_preview(&project, store, &raw_prompt, &settings, &squad_pool)
                    .await
                {
                    Some(p) => p,
                    None => build_plan_preview(
                        Some(store),
                        Some(project_id),
                        &repo_root,
                        &raw_prompt,
                        &settings,
                        &squad_pool,
                    ),
                };
            publish_plan_proposed(store, hub, project_id, &plan);
            Ok(CoordinatorReply::Plan { plan })
        }
        CoordinatorAction::DispatchTasks(parts) => {
            publish_user_message(store, hub, project_id, trimmed);
            let plan_items = if !squad_pool.is_empty() {
                build_squad_dispatch_items(store, &project, &settings, parts, &squad_pool)
            } else {
                raw_prompts_to_plan_items(parts, &settings)
            };
            let tasks = dispatch_plan_items_inner::<fn(&Task, usize) -> Option<AcpSpawnConfig>>(
                store,
                hub,
                runtime,
                project_id,
                &plan_items,
                None,
                None,
                None,
                &squad_pool,
            )?;
            Ok(CoordinatorReply::Tasks { tasks })
        }
    }
}

fn raw_prompts_to_plan_items(parts: Vec<String>, settings: &GlobalSettings) -> Vec<PlanTaskItem> {
    parts
        .into_iter()
        .map(|raw| {
            let (tpl, body) = templates::parse_template_prefix(&raw);
            let (disk_mb, timeout_secs, max_errors) =
                templates::effective_limits(tpl.as_ref(), settings);
            PlanTaskItem {
                id: new_id(),
                title: body.chars().take(28).collect(),
                prompt: body,
                template: tpl.map(|t| t.id),
                adapter_kind: None,
                scope_hint: String::new(),
                disk_limit_mb: disk_mb,
                timeout_secs,
                max_errors,
            }
        })
        .collect()
}

pub fn handle_coordinator_chat<F>(
    store: &EventStore,
    hub: &EventHub,
    runtime: &RuntimeManager,
    project_id: &str,
    message: &str,
    spawn_factory: Option<F>,
) -> Result<Vec<Task>, String>
where
    F: Fn(&Task, usize) -> Option<AcpSpawnConfig>,
{
    let project = store.get_project(project_id).map_err(|e| e.to_string())?;
    let settings = store.get_global_settings();

    match classify_and_split_input(message) {
        CoordinatorAction::StatusQuery => {
            publish_user_message(store, hub, project_id, message.trim());
            let summary = build_status_summary(store, project_id);
            publish_coord_msg(
                store,
                hub,
                project_id,
                EventSource::Coordinator,
                json!({ "role": "bot", "text": summary }),
            );
            Ok(Vec::new())
        }
        CoordinatorAction::PlanRequest(raw_prompt) => {
            publish_user_message(store, hub, project_id, raw_prompt.trim());
            let repo_root = worktree::expand_tilde(&project.repo_path);
            let plan = build_plan_preview(
                Some(store),
                Some(project_id),
                &repo_root,
                &raw_prompt,
                &settings,
                &[],
            );
            publish_plan_proposed(store, hub, project_id, &plan);
            Ok(Vec::new())
        }
        CoordinatorAction::DispatchTasks(items) => {
            publish_user_message(store, hub, project_id, message.trim());
            let plan_items = raw_prompts_to_plan_items(items, &settings);
            dispatch_plan_items(store, hub, runtime, project_id, &plan_items, spawn_factory)
        }
    }
}

pub fn dispatch_plan_items<F>(
    store: &EventStore,
    hub: &EventHub,
    runtime: &RuntimeManager,
    project_id: &str,
    items: &[PlanTaskItem],
    spawn_factory: Option<F>,
) -> Result<Vec<Task>, String>
where
    F: Fn(&Task, usize) -> Option<AcpSpawnConfig>,
{
    dispatch_plan_items_inner(
        store,
        hub,
        runtime,
        project_id,
        items,
        spawn_factory,
        None,
        None,
        &[],
    )
    .map_err(|error| partial_dispatch_message(error, items))
}

/// A batch that stopped part-way is not a total failure: say so, and say that retrying the
/// same plan is safe because already dispatched items are reused rather than duplicated.
fn partial_dispatch_message(error: String, items: &[PlanTaskItem]) -> String {
    if items.len() < 2 {
        return error;
    }
    format!("{error}（批次可能已部分派发；用同一计划重试会复用已派发的计划项，不会重复派发）")
}

pub fn dispatch_plan_items_with_adapter<F>(
    store: &EventStore,
    hub: &EventHub,
    runtime: &RuntimeManager,
    project_id: &str,
    items: &[PlanTaskItem],
    spawn_factory: Option<F>,
    adapter_override: Option<&str>,
) -> Result<Vec<Task>, String>
where
    F: Fn(&Task, usize) -> Option<AcpSpawnConfig>,
{
    dispatch_plan_items_inner(
        store,
        hub,
        runtime,
        project_id,
        items,
        spawn_factory,
        None,
        adapter_override,
        &[],
    )
    .map_err(|error| partial_dispatch_message(error, items))
}

#[allow(clippy::too_many_arguments)]
fn resolve_item_adapter(
    store: &EventStore,
    project: &Project,
    settings: &GlobalSettings,
    item: Option<&PlanTaskItem>,
    adapter_override: Option<&str>,
    squad_pool: &[String],
    idx: usize,
) -> &'static str {
    if let Some(ov) = adapter_override.filter(|s| !s.trim().is_empty()) {
        return normalize_adapter_kind(ov);
    }
    if let Some(ak) = item
        .and_then(|i| i.adapter_kind.as_deref())
        .filter(|s| !s.trim().is_empty())
    {
        return normalize_adapter_kind(ak);
    }
    let prompt = item.map(|i| i.prompt.as_str()).unwrap_or("");
    let scope_hint = item.map(|i| i.scope_hint.as_str()).unwrap_or("");
    if !squad_pool.is_empty() {
        crate::harness::dna::choose_adapter_from_pool(
            store, project, settings, prompt, scope_hint, squad_pool, idx,
        )
    } else {
        crate::harness::dna::resolve_routed_adapter(store, project, settings, prompt, None)
    }
}

// Nine parameters is a smell (see the sibling `#[allow]`s in this crate); the real fix is a
// `DispatchRequest` struct, which is a refactor of the dispatch core best done on its own.
#[allow(clippy::too_many_arguments)]
fn dispatch_plan_items_inner<F>(
    store: &EventStore,
    hub: &EventHub,
    runtime: &RuntimeManager,
    project_id: &str,
    items: &[PlanTaskItem],
    spawn_factory: Option<F>,
    custom_reply: Option<&str>,
    adapter_override: Option<&str>,
    squad_pool: &[String],
) -> Result<Vec<Task>, String>
where
    F: Fn(&Task, usize) -> Option<AcpSpawnConfig>,
{
    let project = store.get_project(project_id).map_err(|e| e.to_string())?;
    let settings = store.get_global_settings();
    let default_adapter_kind = resolve_item_adapter(
        store,
        &project,
        &settings,
        items.first(),
        adapter_override,
        squad_pool,
        0,
    );
    if items.is_empty()
        || items
            .iter()
            .any(|item| item.prompt.trim().is_empty() || item.title.trim().is_empty())
    {
        return Err("请填写任务名称和内容".into());
    }
    let repo_info = if store.is_demo() {
        None
    } else {
        let repo = worktree::validate_workspace(&project.repo_path).map_err(|e| e.to_string())?;
        if repo.root != worktree::expand_tilde(&project.repo_path)
            || repo.default_branch != project.default_branch
        {
            return Err("工作目录或当前分支与项目绑定不一致".into());
        }
        if spawn_factory.is_none() && !is_adapter_binary_available(default_adapter_kind, &settings)
        {
            return Err(format!(
                "未找到可执行的 {default_adapter_kind} CLI，请检查全局设置"
            ));
        }
        if items.len() > 1 && !worktree::is_git_workspace(&repo.root) {
            return Err(
                "当前目录不是 Git 仓库，不支持并行派发多个任务；请先 git init 或改为逐条派发。"
                    .into(),
            );
        }
        Some(repo)
    };
    let is_live = repo_info.is_some();
    let is_git_repo = repo_info
        .as_ref()
        .is_some_and(|r| worktree::is_git_workspace(&r.root));

    let mut created = Vec::new();
    let allow_direct_mode = settings.default_workspace_mode == "direct" && items.len() == 1;
    let mut used_adapters: Vec<&'static str> = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        // Idempotent retry: a plan item that already produced a task must not dispatch again,
        // so retrying a partially dispatched plan fills the gaps instead of duplicating work.
        if let Some(existing_id) = store.plan_item_task(&item.id).map_err(|e| e.to_string())? {
            // Only reuse a task that still exists and is still visible: a plan item whose
            // task was deleted or archived must dispatch again instead of blocking the plan.
            if let Ok(existing) = store.get_task(&existing_id) {
                if !existing.state.is_hidden_archive() {
                    created.push(existing);
                    continue;
                }
            }
        }
        let item_adapter = resolve_item_adapter(
            store,
            &project,
            &settings,
            Some(item),
            adapter_override,
            squad_pool,
            idx,
        );
        let adapter_kind = if spawn_factory.is_some()
            || store.is_demo()
            || is_adapter_binary_available(item_adapter, &settings)
        {
            item_adapter
        } else {
            default_adapter_kind
        };
        if !used_adapters.contains(&adapter_kind) {
            used_adapters.push(adapter_kind);
        }
        let title: String = item.title.trim().chars().take(28).collect();
        let branch = format!("kerb/{}", slugify_short(&title));
        let (wt_display, br_display) = if let Some(repo) = &repo_info {
            if !worktree::is_git_workspace(&repo.root) {
                (repo.root.to_string_lossy().to_string(), "local".to_string())
            } else {
                let direct_pair = if allow_direct_mode {
                    let active_tasks = store
                        .list_tasks_by_project(project_id)
                        .map_err(|e| e.to_string())?;
                    let busy = worktree::find_busy_direct_checkout_tasks(
                        &repo.root,
                        active_tasks
                            .iter()
                            .filter(|t| {
                                !t.state.is_hidden_archive()
                                    && t.state != TaskState::Done
                                    && t.state != TaskState::Failed
                            })
                            .map(|t| (t.title.as_str(), t.worktree_path.as_str())),
                    );
                    if busy.is_empty() {
                        Some((
                            repo.root.to_string_lossy().to_string(),
                            repo.default_branch.clone(),
                        ))
                    } else {
                        None
                    }
                } else {
                    None
                };

                if let Some(pair) = direct_pair {
                    pair
                } else {
                    let wt_root = worktree::default_worktree_root();
                    let wt = worktree::create_worktree_with_setup(
                        &repo.root,
                        &repo.name,
                        &repo.default_branch,
                        &branch,
                        &wt_root,
                        Some(&settings.worktree_setup_command),
                    )
                    .map_err(|e| format!("创建 Git Worktree 失败 ({title}): {e}"))?;
                    (wt.path.to_string_lossy().to_string(), wt.branch)
                }
            }
        } else {
            (format!("demo://{}", slugify_short(&title)), branch)
        };

        let disk_limit_bytes = item.disk_limit_mb.max(64).saturating_mul(1024 * 1024);
        let task = store
            .insert_task_row_full(
                project_id,
                &title,
                TaskState::Running,
                if is_live {
                    "启动中..."
                } else {
                    "已派发 · 演示模式"
                },
                &wt_display,
                &br_display,
                adapter_kind,
                item.template.as_deref(),
                disk_limit_bytes,
                item.timeout_secs.max(10),
                item.max_errors.max(1),
                if is_live { 0 } else { 42 * 1024 * 1024 },
            )
            .map_err(|e| e.to_string())?;
        // Persist the mapping before the turn starts: a crash after dispatch then still lets
        // a retry recognise this plan item instead of dispatching it a second time.
        if let Err(error) = store.record_plan_item_dispatch(&item.id, project_id, &task.id) {
            eprintln!("记录计划项派发映射失败（重试可能重复派发）: {error}");
        }

        let (ev, fresh) = store
            .append_event(NewEvent {
                task_id: Some(task.id.clone()),
                project_id: project_id.to_string(),
                source: EventSource::Harness,
                kind: EventKind::StateChanged,
                payload: json!({"to":"running","stage":task.stage}),
            })
            .map_err(|e| e.to_string())?;
        hub.publish(HubEnvelope {
            event: ev,
            task: fresh,
            toast: None,
        });

        if is_live {
            let pitfall_block =
                crate::harness::dna::format_pitfalls_for_prompt(store, project_id, 5);
            let recalled = store.recall_memories_for_prompt(project_id, &item.prompt, 6);
            let memory_block = crate::store::memory::format_memories_for_prompt(&recalled);
            let tpl_constraint = item
                .template
                .as_deref()
                .and_then(templates::find_template)
                .map(|t| format!("[模板约束: {}]\n{}", t.label, t.constraint))
                .unwrap_or_default();
            let mut sections = Vec::new();
            if !pitfall_block.is_empty() {
                sections.push(pitfall_block);
            }
            if !memory_block.is_empty() {
                sections.push(memory_block);
            }
            if !tpl_constraint.is_empty() {
                sections.push(tpl_constraint);
            }
            sections.push(item.prompt.clone());
            let combined = sections.join("\n\n");
            let instructions = if matches!(item.template.as_deref(), Some("brief" | "data"))
                && project.coordinator_instructions.trim() == DEFAULT_INSTRUCTIONS
            {
                "按数据模板分批汇报，附验证结果。"
            } else {
                &project.coordinator_instructions
            };
            let full_prompt = build_prompt_with_instructions(instructions, &combined);
            let override_cfg = spawn_factory.as_ref().and_then(|f| f(&task, idx));
            runtime.spawn_task_turn(task.clone(), full_prompt, override_cfg)?;
        }

        created.push(task);
    }

    let dispatched_meta: Vec<serde_json::Value> = created
        .iter()
        .map(|t| {
            json!({
                "id": t.id,
                "title": t.title,
                "branch": t.branch_name,
                "template": t.task_template
            })
        })
        .collect();

    let adapter_summary = used_adapters.join(" / ");
    let reply_text = if let Some(custom) = custom_reply.filter(|s| !s.trim().is_empty()) {
        custom.trim().to_string()
    } else if is_live {
        if !is_git_repo {
            format!(
                "已准备本地工作区（{} · {}）并在后台执行。按任务约定汇报进度。",
                created[0].title, adapter_summary
            )
        } else if created.len() == 1 {
            format!(
                "已为「{}」准备工作区（{} · {}）并在后台静音执行。按任务约定汇报进度。",
                created[0].title, created[0].branch_name, adapter_summary
            )
        } else {
            format!(
                "已拆解并异步并行派发 {} 个独立 Worktree 任务（{}），互不阻塞。平时静默，仅在 Blocked / Failed / Done 时汇报。",
                created.len(),
                adapter_summary
            )
        }
    } else {
        format!(
            "已创建 {} 个演示任务。模拟 {} 执行，不访问本地仓库。",
            created.len(),
            adapter_summary
        )
    };

    publish_coord_msg(
        store,
        hub,
        project_id,
        EventSource::Coordinator,
        json!({
            "role": "bot",
            "text": reply_text,
            "dispatched_tasks": dispatched_meta
        }),
    );

    Ok(created)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::new_id;
    use std::path::PathBuf;
    use std::process::Command as StdCommand;
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn planner_reply_envelopes_are_unwrapped() {
        // What `claude -p --output-format json` prints: the plan is a JSON *string* inside `result`.
        let claude = r#"{"type":"result","subtype":"success","is_error":false,"duration_ms":1234,"result":"{\"tasks\":[{\"title\":\"Add tests\",\"prompt\":\"cover the parser\",\"template\":\"test\"}],\"conflict_notes\":[]}","session_id":"abc"}"#;
        let plan = extract_plan_object(claude).expect("claude envelope must be unwrapped");
        let tasks = plan["tasks"].as_array().expect("tasks array");
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0]["title"], "Add tests");
        assert_eq!(tasks[0]["template"], "test");

        // `codex exec` prints the object directly, possibly amid log lines or a code fence.
        let codex = "planner: thinking\n{\"tasks\":[{\"title\":\"A\",\"prompt\":\"a\"}],\"conflict_notes\":[\"overlaps #12\"]}\n";
        let plan = extract_plan_object(codex).expect("bare object must parse");
        assert_eq!(plan["conflict_notes"][0], "overlaps #12");
        let fenced = "```json\n{\"tasks\":[{\"title\":\"A\",\"prompt\":\"a\"}]}\n```";
        assert!(extract_plan_object(fenced).unwrap().get("tasks").is_some());

        // An envelope without a plan, or plain prose, is not a plan.
        assert!(
            extract_plan_object(r#"{"type":"result","result":"I could not produce a plan."}"#)
                .is_none()
        );
        assert!(extract_plan_object("no json here").is_none());
    }

    #[test]
    fn parse_multi_task_dispatch_and_status_query() {
        for input in [
            "/brief 统计订单、退款和净收入",
            "/data 统计 GMV，同时给出近七天分渠道退款数量趋势",
        ] {
            assert_eq!(
                classify_and_split_input(input),
                CoordinatorAction::DispatchTasks(vec![input.into()])
            );
        }
        assert_eq!(
            classify_and_split_input("/data 并行：查订单；查退款"),
            CoordinatorAction::DispatchTasks(vec!["/data 查订单".into(), "/data 查退款".into()])
        );
        assert_eq!(
            classify_and_split_input("查进度"),
            CoordinatorAction::StatusQuery
        );
        assert_eq!(
            classify_and_split_input("/status"),
            CoordinatorAction::StatusQuery
        );

        assert_eq!(
            classify_and_split_input("并行推进：修登录竞态、重构重试队列、补齐限流单测"),
            CoordinatorAction::DispatchTasks(vec![
                "修登录竞态".to_string(),
                "重构重试队列".to_string(),
                "补齐限流单测".to_string()
            ])
        );
        assert_eq!(
            classify_and_split_input("并行 修登录、补测试、改文档"),
            CoordinatorAction::DispatchTasks(vec![
                "修登录".to_string(),
                "补测试".to_string(),
                "改文档".to_string()
            ])
        );
        assert_eq!(
            classify_and_split_input("并行推进 修登录、补测试、改文档"),
            CoordinatorAction::DispatchTasks(vec![
                "修登录".to_string(),
                "补测试".to_string(),
                "改文档".to_string()
            ])
        );
        // Without a batch head, `、` is an enumeration comma and must not spawn one task per item.
        assert_eq!(
            classify_and_split_input("修复登录、注册和退出的 bug"),
            CoordinatorAction::DispatchTasks(vec!["修复登录、注册和退出的 bug".to_string()])
        );
        assert_eq!(
            classify_and_split_input("注意：修复登录、注册和退出"),
            CoordinatorAction::DispatchTasks(vec!["注意：修复登录、注册和退出".to_string()])
        );

        assert_eq!(
            classify_and_split_input("1. 优化 SQL 索引\n2. 补齐超时告警\n3. 更新 README"),
            CoordinatorAction::DispatchTasks(vec![
                "优化 SQL 索引".to_string(),
                "补齐超时告警".to_string(),
                "更新 README".to_string()
            ])
        );

        assert_eq!(
            classify_and_split_input("修复 OAuth 回调解析 bug"),
            CoordinatorAction::DispatchTasks(vec!["修复 OAuth 回调解析 bug".to_string()])
        );
        assert_eq!(
            classify_and_split_input("/BRIEF 统计订单、退款"),
            CoordinatorAction::DispatchTasks(vec!["/BRIEF 统计订单、退款".to_string()])
        );
    }

    #[test]
    fn brief_overrides_default_silence_but_preserves_custom_instructions() {
        let default_eff = if DEFAULT_INSTRUCTIONS.trim() == DEFAULT_INSTRUCTIONS {
            "按数据模板分批汇报，附验证结果。"
        } else {
            DEFAULT_INSTRUCTIONS
        };
        let brief_prompt = build_prompt_with_instructions(default_eff, "统计昨日订单");
        assert!(brief_prompt.contains("分批汇报"));
        assert!(!brief_prompt.contains("平时静默"));

        let custom = "始终用英文输出 SQL 注释";
        let custom_eff = if custom.trim() == DEFAULT_INSTRUCTIONS {
            "按数据模板分批汇报，附验证结果。"
        } else {
            custom
        };
        let custom_prompt = build_prompt_with_instructions(custom_eff, "统计昨日订单");
        assert!(custom_prompt.contains(custom));
    }

    #[tokio::test]
    async fn e2e_parallel_three_worktrees_and_coordinator_transition_discipline() {
        let tmp = std::env::temp_dir().join(format!("kerb-m3-{}", new_id()));
        let repo = tmp.join("repo");
        let wt_root = tmp.join("wt");
        let db_path = tmp.join("kerb.db");
        std::fs::create_dir_all(&repo).unwrap();
        let repo = repo.canonicalize().unwrap();
        std::env::set_var("KERB_WORKTREE_ROOT", &wt_root);

        let git = |args: &[&str]| {
            let out = StdCommand::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {:?} failed", args);
        };
        git(&["init", "-b", "main"]);
        git(&["config", "user.email", "kerb@test.local"]);
        git(&["config", "user.name", "Kerb M3"]);
        std::fs::write(repo.join("README.md"), "# kerb m3\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-m", "init"]);

        // 3 distinct mock ACP behaviors: done, permission->done, 3-error circuit breaker
        let s_done = tmp.join("mock-done.mjs");
        std::fs::write(
            &s_done,
            r#"
import fs from "node:fs";
import path from "node:path";
import readline from "node:readline";
const send = (o) => process.stdout.write(JSON.stringify(o) + "\n");
const rl = readline.createInterface({ input: process.stdin });
rl.on("line", (line) => {
  const m = JSON.parse(line);
  if (m.method === "initialize") return send({ jsonrpc: "2.0", id: m.id, result: { protocolVersion: 1 } });
  if (m.method === "session/new") return send({ jsonrpc: "2.0", id: m.id, result: { sessionId: "s-done" } });
  if (m.method === "session/prompt") {
    send({ jsonrpc: "2.0", method: "session/update", params: { sessionId: "s-done", update: { sessionUpdate: "tool_call", toolCallId: "t1", name: "write", title: "task1.txt", status: "completed" } } });
    fs.writeFileSync(path.join(process.cwd(), "task1.txt"), "done-1\n");
    send({ jsonrpc: "2.0", method: "session/update", params: { sessionId: "s-done", update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "任务 1 完成。" } } } });
    send({ jsonrpc: "2.0", id: m.id, result: { stopReason: "end_turn" } });
  }
});
"#,
        )
        .unwrap();

        let s_perm = tmp.join("mock-perm.mjs");
        std::fs::write(
            &s_perm,
            r#"
import fs from "node:fs";
import path from "node:path";
import readline from "node:readline";
const send = (o) => process.stdout.write(JSON.stringify(o) + "\n");
let promptId = null;
const rl = readline.createInterface({ input: process.stdin });
rl.on("line", (line) => {
  const m = JSON.parse(line);
  if (m.method === "initialize") return send({ jsonrpc: "2.0", id: m.id, result: { protocolVersion: 1 } });
  if (m.method === "session/new") return send({ jsonrpc: "2.0", id: m.id, result: { sessionId: "s-perm" } });
  if (m.method === "session/prompt") {
    promptId = m.id;
    send({
      jsonrpc: "2.0",
      id: 77,
      method: "session/request_permission",
      params: {
        sessionId: "s-perm",
        toolCall: { toolCallId: "p1", name: "write", title: "写 task2.txt" },
        options: [{ optionId: "once", kind: "allow_once", name: "允许" }, { optionId: "reject", kind: "reject_once", name: "拒绝" }]
      }
    });
    return;
  }
  if (m.id === 77) {
    fs.writeFileSync(path.join(process.cwd(), "task2.txt"), "done-2\n");
    send({ jsonrpc: "2.0", method: "session/update", params: { sessionId: "s-perm", update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "任务 2 已在授权后完成。" } } } });
    send({ jsonrpc: "2.0", id: promptId, result: { stopReason: "end_turn" } });
  }
});
"#,
        )
        .unwrap();

        let s_err = tmp.join("mock-err.mjs");
        std::fs::write(
            &s_err,
            r#"
import readline from "node:readline";
const send = (o) => process.stdout.write(JSON.stringify(o) + "\n");
const rl = readline.createInterface({ input: process.stdin });
rl.on("line", (line) => {
  const m = JSON.parse(line);
  if (m.method === "initialize") return send({ jsonrpc: "2.0", id: m.id, result: { protocolVersion: 1 } });
  if (m.method === "session/new") return send({ jsonrpc: "2.0", id: m.id, result: { sessionId: "s-err" } });
  if (m.method === "session/prompt") {
    for (let i = 1; i <= 3; i++) {
      send({ jsonrpc: "2.0", method: "session/update", params: { sessionId: "s-err", update: { sessionUpdate: "tool_call_update", toolCallId: `e${i}`, name: "run", title: `fail ${i}`, status: "failed", rawOutput: { error: `err ${i}` } } } });
    }
  }
});
"#,
        )
        .unwrap();

        let store = Arc::new(EventStore::open(&db_path).unwrap());
        let mut s = store.get_global_settings();
        s.permission_policy = "strict".to_string();
        store.save_global_settings(&s).unwrap();
        let hub = Arc::new(EventHub::new(128));
        let mut rx = hub.subscribe();
        let runtime = RuntimeManager::new(store.clone(), hub.clone());

        let project = store
            .create_project("repo", repo.to_str().unwrap(), "main", "保持精简输出")
            .unwrap();

        let scripts = [s_done, s_perm, s_err];
        let tasks = handle_coordinator_chat(
            &store,
            &hub,
            &runtime,
            &project.id,
            "并行推进：任务一改文件；任务二需权限；任务三触发熔断",
            Some(move |task: &Task, idx: usize| {
                Some(AcpSpawnConfig {
                    program: PathBuf::from("node"),
                    args: vec![scripts[idx].to_string_lossy().to_string()],
                    cwd: PathBuf::from(&task.worktree_path),
                    env: Vec::new(),
                })
            }),
        )
        .expect("dispatch 3 parallel worktrees");

        assert_eq!(tasks.len(), 3);
        // Verify all 3 worktrees are distinct and isolated
        assert_ne!(tasks[0].worktree_path, tasks[1].worktree_path);
        assert_ne!(tasks[1].worktree_path, tasks[2].worktree_path);
        assert_ne!(tasks[0].branch_name, tasks[1].branch_name);

        // Non-blocking status query while tasks are running concurrently
        let q_res = handle_coordinator_chat::<fn(&Task, usize) -> Option<AcpSpawnConfig>>(
            &store,
            &hub,
            &runtime,
            &project.id,
            "查进度",
            None,
        )
        .expect("status query must never block");
        assert!(q_res.is_empty());

        // Approve task 2's permission request once it arrives
        let mut approved_task2 = false;
        let mut transitions = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(400), rx.recv()).await {
                if env.event.task_id.as_deref() == Some(tasks[1].id.as_str())
                    && env.event.kind == EventKind::DecisionRequired
                    && !approved_task2
                {
                    let cid = env
                        .event
                        .payload
                        .get("card_id")
                        .and_then(|v| v.as_str())
                        .unwrap();
                    assert!(runtime.resolve_decision(cid, "once"));
                    approved_task2 = true;
                }
                if env.event.task_id.is_none()
                    && env.event.payload.get("role").and_then(|v| v.as_str()) == Some("transition")
                {
                    transitions.push(env.event);
                    let done_t1 = transitions.iter().any(|e| {
                        e.payload.get("target_task_id").and_then(|v| v.as_str())
                            == Some(tasks[0].id.as_str())
                            && e.payload.get("transition").and_then(|v| v.as_str()) == Some("done")
                    });
                    let done_t2 = transitions.iter().any(|e| {
                        e.payload.get("target_task_id").and_then(|v| v.as_str())
                            == Some(tasks[1].id.as_str())
                            && e.payload.get("transition").and_then(|v| v.as_str()) == Some("done")
                    });
                    let blocked_t3 = transitions.iter().any(|e| {
                        e.payload.get("target_task_id").and_then(|v| v.as_str())
                            == Some(tasks[2].id.as_str())
                            && e.payload.get("transition").and_then(|v| v.as_str())
                                == Some("blocked")
                    });
                    if done_t1 && done_t2 && blocked_t3 {
                        break;
                    }
                }
            }
        }

        assert!(
            approved_task2,
            "task 2 permission should have been approved"
        );
        assert!(
            transitions.len() >= 4,
            "expected done(t1), blocked(t2), done(t2), blocked(t3); got {}",
            transitions.len()
        );

        // Strict coordinator silence check: no running/tool_call_batch in coordinator stream
        let boot = store.get_bootstrap_state().unwrap();
        for ev in &boot.coordinator_events {
            assert_eq!(ev.kind, EventKind::Message);
            let tr = ev.payload.get("transition").and_then(|v| v.as_str());
            assert_ne!(tr, Some("running"));
        }

        // Verify worktree file isolation
        assert!(PathBuf::from(&tasks[0].worktree_path)
            .join("task1.txt")
            .exists());
        assert!(!PathBuf::from(&tasks[0].worktree_path)
            .join("task2.txt")
            .exists());
        assert!(PathBuf::from(&tasks[1].worktree_path)
            .join("task2.txt")
            .exists());
        assert!(!PathBuf::from(&tasks[1].worktree_path)
            .join("task1.txt")
            .exists());

        for t in &tasks {
            let _ = worktree::remove_worktree(&repo, &PathBuf::from(&t.worktree_path), true);
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn plan_preview_generation_and_confirm_dispatch() {
        let tmp = std::env::temp_dir().join(format!("kerb-plan-{}", new_id()));
        let db_path = tmp.join("kerb.db");
        let repo = tmp.join("repo");
        std::fs::create_dir_all(repo.join("src/auth")).unwrap();
        std::fs::create_dir_all(repo.join("src/tests")).unwrap();

        let store = Arc::new(EventStore::open(&db_path).unwrap());
        let hub = Arc::new(EventHub::new(32));
        let runtime = RuntimeManager::new(store.clone(), hub.clone());
        let proj = store
            .create_project("repo", repo.to_str().unwrap(), "main", "")
            .unwrap();

        let action =
            classify_and_split_input("给 auth 模块加上登录刷新令牌，顺便修一下旧的单元测试");
        assert!(matches!(action, CoordinatorAction::PlanRequest(_)));
        let fast_tpl = classify_and_split_input("/bug 修复登录态判空");
        assert!(matches!(fast_tpl, CoordinatorAction::DispatchTasks(_)));

        let dispatched = handle_coordinator_chat::<fn(&Task, usize) -> Option<AcpSpawnConfig>>(
            &store,
            &hub,
            &runtime,
            &proj.id,
            "/plan 修复 auth 登录竞态，顺便补齐限流单元测试",
            None,
        )
        .unwrap();
        assert!(
            dispatched.is_empty(),
            "plan_preview must await human confirmation before dispatching"
        );

        let boot = store.get_bootstrap_state().unwrap();
        let preview_ev = boot
            .coordinator_events
            .iter()
            .find(|e| e.kind == EventKind::PlanProposed)
            .expect("expected plan_proposed card event");
        let plan: PlanPreviewPayload =
            serde_json::from_value(preview_ev.payload.get("plan").cloned().unwrap()).unwrap();
        assert_eq!(plan.items.len(), 2);

        assert!(
            dispatch_plan_items::<fn(&Task, usize) -> Option<AcpSpawnConfig>>(
                &store,
                &hub,
                &runtime,
                &proj.id,
                &plan.items,
                None
            )
            .is_err()
        );
        assert!(store.list_tasks_by_project(&proj.id).unwrap().is_empty());
        let store = Arc::new(EventStore::demo().unwrap());
        let runtime = RuntimeManager::new(store.clone(), hub.clone());
        let proj = store.list_projects().unwrap().remove(0);
        let created = dispatch_plan_items::<fn(&Task, usize) -> Option<AcpSpawnConfig>>(
            &store,
            &hub,
            &runtime,
            &proj.id,
            &plan.items,
            None,
        )
        .unwrap();
        assert_eq!(created.len(), 2);
        assert_eq!(created[0].task_template.as_deref(), Some("bug"));
        assert_eq!(created[1].task_template.as_deref(), Some("test"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn dispatch_plan_items_works_in_plain_non_git_directory() {
        let tmp = std::env::temp_dir().join(format!("kerb-plain-dir-{}", new_id()));
        let ws = tmp.join("data-folder");
        std::fs::create_dir_all(&ws).unwrap();
        let canon = ws.canonicalize().unwrap();

        let mock = tmp.join("codex_ok.mjs");
        std::fs::write(&mock, include_str!("../../tests/fixtures/codex_server.mjs")).unwrap();

        let store = Arc::new(EventStore::open(&tmp.join("kerb.db")).unwrap());
        let mut settings = store.get_global_settings();
        settings.default_adapter = "codex".into();
        store.save_global_settings(&settings).unwrap();
        let hub = Arc::new(EventHub::new(32));
        let runtime = RuntimeManager::new(store.clone(), hub.clone());
        let proj = store
            .create_project(
                "data-folder",
                canon.to_str().unwrap(),
                "local",
                DEFAULT_INSTRUCTIONS,
            )
            .unwrap();
        let item = PlanTaskItem {
            id: new_id(),
            title: "查订单".into(),
            prompt: "统计昨日订单".into(),
            template: Some("data".into()),
            adapter_kind: None,
            scope_hint: String::new(),
            disk_limit_mb: 512,
            timeout_secs: 60,
            max_errors: 3,
        };
        let created = dispatch_plan_items(
            &store,
            &hub,
            &runtime,
            &proj.id,
            &[item],
            Some(move |_: &Task, _| {
                Some(AcpSpawnConfig {
                    program: PathBuf::from("node"),
                    args: vec![mock.to_string_lossy().to_string(), "batches".into()],
                    cwd: canon.clone(),
                    env: Vec::new(),
                })
            }),
        )
        .expect("plain non-git folder should dispatch cleanly");
        assert_eq!(created.len(), 1);
        assert_eq!(created[0].branch_name, "local");
        assert_eq!(created[0].worktree_path, proj.repo_path);

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while runtime.is_task_running(&created[0].id) && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!runtime.is_task_running(&created[0].id));
        assert_eq!(
            store.get_task(&created[0].id).unwrap().state,
            TaskState::Done
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

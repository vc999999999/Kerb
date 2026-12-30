use crate::adapters::runtime::RuntimeManager;
use crate::adapters::{self, claude_code, codex, cursor, opencode_acp, pi_cli};
use crate::attention::evaluate_toast;
use crate::coordinator;
use crate::event_hub::EventHub;
use crate::protocol::{
    new_id, Autopilot, AutopilotCreateInput, BlockedKind, BootstrapState, CompactionReport,
    DiffFileSnapshot, EventKind, EventSource, GlobalSettings, HarnessDnaSnapshot, HarnessEvent,
    HarnessProposal, HarnessRule, HarnessRuleCreateInput, HubEnvelope, NewEvent, PlanTaskItem,
    ProbeResult, Project, ReviewComment, Task, TaskDetail,
};
use crate::quota;
use crate::store::{blobs, EventStore};
use crate::worktree::{self, OrphanWorktreeInfo, SafetyCheckReport, WorktreeError};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use tauri::State;
use tauri_plugin_dialog::DialogExt;

pub struct AppState {
    pub store: Arc<EventStore>,
    pub hub: Arc<EventHub>,
    pub runtime: Arc<RuntimeManager>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RuntimeStatus {
    pub opencode_available: bool,
    pub opencode_path: Option<String>,
    pub claude_available: bool,
    pub claude_path: Option<String>,
    pub codex_available: bool,
    pub codex_path: Option<String>,
    #[serde(default)]
    pub cursor_available: bool,
    #[serde(default)]
    pub cursor_path: Option<String>,
    #[serde(default)]
    pub pi_available: bool,
    #[serde(default)]
    pub pi_path: Option<String>,
    #[serde(default)]
    pub gemini_available: bool,
    #[serde(default)]
    pub gemini_path: Option<String>,
    pub repo_valid: bool,
    pub repo_root: Option<String>,
    pub repo_error: Option<String>,
    #[serde(default)]
    pub brain_connected: bool,
    #[serde(default)]
    pub brain_model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SteerTaskResult {
    pub delivered: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetProjectRepoResult {
    pub project: Project,
    pub runtime_status: RuntimeStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetGlobalSettingsResult {
    pub global_settings: GlobalSettings,
    pub runtime_status: RuntimeStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuickInitResult {
    pub project: Project,
    pub global_settings: GlobalSettings,
    pub runtime_status: RuntimeStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeSafetyStatus {
    pub is_real_worktree: bool,
    #[serde(default)]
    pub is_direct_checkout: bool,
    pub disk_usage_bytes: i64,
    pub report: SafetyCheckReport,
}

fn require_idle(state: &AppState, task_id: &str) -> Result<(), String> {
    if state.runtime.is_task_running(task_id) {
        return Err("任务正在运行或退出，请稍后重试".into());
    }
    Ok(())
}

fn workspace(store: &EventStore, task: &Task) -> Result<std::path::PathBuf, String> {
    store.require_live()?;
    let project = store
        .get_project(&task.project_id)
        .map_err(|e| e.to_string())?;
    worktree::task_workspace(&project, task)
}

fn build_runtime_status(store: &EventStore, repo_path: &str) -> RuntimeStatus {
    if store.is_demo() {
        return RuntimeStatus::default();
    }
    let settings = store.get_global_settings();
    let oc_ov =
        (!settings.opencode_bin.trim().is_empty()).then_some(settings.opencode_bin.as_str());
    let cl_ov = (!settings.claude_bin.trim().is_empty()).then_some(settings.claude_bin.as_str());
    let cx_ov = (!settings.codex_bin.trim().is_empty()).then_some(settings.codex_bin.as_str());
    let cur_ov = (!settings.cursor_bin.trim().is_empty()).then_some(settings.cursor_bin.as_str());
    let pi_ov = (!settings.pi_bin.trim().is_empty()).then_some(settings.pi_bin.as_str());

    let oc = opencode_acp::resolve_opencode_binary_with_override(oc_ov);
    let cl = claude_code::resolve_claude_binary(cl_ov);
    let cx = codex::resolve_codex_binary(cx_ov);
    let cur = cursor::resolve_cursor_binary(cur_ov);
    let pi = pi_cli::resolve_pi_binary(pi_ov);
    let gem = adapters::resolve_gemini_binary();

    let brain_cfg = coordinator::brain::MagpieConfig::load();
    let brain_connected = brain_cfg.is_some();
    let brain_model = brain_cfg.map(|c| c.model);

    match worktree::validate_workspace(repo_path) {
        Ok(info) => RuntimeStatus {
            opencode_available: oc.is_some(),
            opencode_path: oc.map(|p| p.to_string_lossy().to_string()),
            claude_available: cl.is_some(),
            claude_path: cl.map(|p| p.to_string_lossy().to_string()),
            codex_available: cx.is_some(),
            codex_path: cx.map(|p| p.to_string_lossy().to_string()),
            cursor_available: cur.is_some(),
            cursor_path: cur.map(|p| p.to_string_lossy().to_string()),
            pi_available: pi.is_some(),
            pi_path: pi.map(|p| p.to_string_lossy().to_string()),
            gemini_available: gem.is_some(),
            gemini_path: gem.map(|p| p.to_string_lossy().to_string()),
            repo_valid: true,
            repo_root: Some(info.root.to_string_lossy().to_string()),
            repo_error: None,
            brain_connected,
            brain_model,
        },
        Err(err) => RuntimeStatus {
            opencode_available: oc.is_some(),
            opencode_path: oc.map(|p| p.to_string_lossy().to_string()),
            claude_available: cl.is_some(),
            claude_path: cl.map(|p| p.to_string_lossy().to_string()),
            codex_available: cx.is_some(),
            codex_path: cx.map(|p| p.to_string_lossy().to_string()),
            cursor_available: cur.is_some(),
            cursor_path: cur.map(|p| p.to_string_lossy().to_string()),
            pi_available: pi.is_some(),
            pi_path: pi.map(|p| p.to_string_lossy().to_string()),
            gemini_available: gem.is_some(),
            gemini_path: gem.map(|p| p.to_string_lossy().to_string()),
            repo_valid: false,
            repo_root: None,
            repo_error: Some(err.to_string()),
            brain_connected,
            brain_model,
        },
    }
}

fn emit_pair(
    store: &EventStore,
    hub: &EventHub,
    event: HarnessEvent,
    task: Option<Task>,
) -> HubEnvelope {
    let toast = evaluate_toast(&event, task.as_ref());
    let envelope = HubEnvelope {
        event: event.clone(),
        task: task.clone(),
        toast,
    };
    hub.publish(envelope.clone());
    coordinator::report_task_transition(store, hub, &event, task.as_ref());
    envelope
}

#[tauri::command]
pub fn get_bootstrap_state(state: State<'_, AppState>) -> Result<BootstrapState, String> {
    state.store.get_bootstrap_state().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_runtime_status(
    state: State<'_, AppState>,
    project_id: Option<String>,
) -> Result<RuntimeStatus, String> {
    let repo_path = if let Some(pid) = project_id {
        state
            .store
            .get_project(&pid)
            .map_err(|e| e.to_string())?
            .repo_path
    } else {
        let projects = state.store.list_projects().map_err(|e| e.to_string())?;
        projects
            .first()
            .map(|p| p.repo_path.clone())
            .unwrap_or_default()
    };
    Ok(build_runtime_status(&state.store, &repo_path))
}

#[tauri::command]
pub fn get_all_runtime_statuses(
    state: State<'_, AppState>,
) -> Result<HashMap<String, RuntimeStatus>, String> {
    let projects = state.store.list_projects().map_err(|e| e.to_string())?;
    let mut map = HashMap::with_capacity(projects.len());
    for p in projects {
        let status = build_runtime_status(&state.store, &p.repo_path);
        map.insert(p.id, status);
    }
    Ok(map)
}

#[tauri::command]
pub fn get_global_settings(state: State<'_, AppState>) -> Result<GlobalSettings, String> {
    Ok(state.store.get_global_settings())
}

#[tauri::command]
pub fn update_global_settings(
    state: State<'_, AppState>,
    settings: GlobalSettings,
) -> Result<SetGlobalSettingsResult, String> {
    state.store.require_live()?;
    let saved = state
        .store
        .save_global_settings(&settings)
        .map_err(|e| e.to_string())?;
    let projects = state.store.list_projects().map_err(|e| e.to_string())?;
    let first_repo = projects.first().map(|p| p.repo_path.as_str()).unwrap_or("");
    let runtime_status = build_runtime_status(&state.store, first_repo);
    Ok(SetGlobalSettingsResult {
        global_settings: saved,
        runtime_status,
    })
}

#[tauri::command]
pub fn update_project_adapter(
    state: State<'_, AppState>,
    project_id: String,
    adapter_override: Option<String>,
) -> Result<Project, String> {
    state.store.require_live()?;
    state
        .store
        .update_project_adapter(&project_id, adapter_override.as_deref())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn pick_directory(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<Option<String>, String> {
    state.store.require_live()?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_folder(move |folder| {
        let path = folder
            .and_then(|f| f.into_path().ok())
            .map(|p| p.to_string_lossy().to_string());
        let _ = tx.send(path);
    });
    rx.await.map_err(|_| "目录选择对话框已取消".to_string())
}

#[tauri::command]
pub fn scan_orphan_worktrees(
    state: State<'_, AppState>,
) -> Result<Vec<OrphanWorktreeInfo>, String> {
    state.store.require_live()?;
    let boot = state
        .store
        .get_bootstrap_state()
        .map_err(|e| e.to_string())?;
    let active_paths: Vec<String> = boot
        .tasks
        .into_iter()
        .filter(|t| !t.state.is_hidden_archive())
        .map(|t| t.worktree_path)
        .collect();
    Ok(worktree::scan_orphan_worktrees(
        &worktree::default_worktree_root(),
        &active_paths,
    ))
}

#[tauri::command]
pub fn clean_orphan_worktrees(state: State<'_, AppState>) -> Result<(usize, i64), String> {
    state.store.require_live()?;
    let boot = state
        .store
        .get_bootstrap_state()
        .map_err(|e| e.to_string())?;
    let active_paths: Vec<String> = boot
        .tasks
        .into_iter()
        .filter(|t| !t.state.is_hidden_archive())
        .map(|t| t.worktree_path)
        .collect();
    Ok(worktree::clean_orphan_worktrees(
        &worktree::default_worktree_root(),
        &active_paths,
    ))
}

#[tauri::command]
pub fn get_task_live_diff(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<Vec<DiffFileSnapshot>, String> {
    state.store.require_live()?;
    let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
    let wt_path = workspace(&state.store, &task)?;
    if !worktree::is_real_worktree(&wt_path.to_string_lossy()) {
        return Ok(Vec::new());
    }
    let summary = worktree::collect_worktree_diff(&wt_path).map_err(|e| e.to_string())?;
    Ok(summary.diff_files)
}

#[tauri::command]
pub async fn confirm_dispatch_plan(
    state: State<'_, AppState>,
    project_id: String,
    items: Vec<PlanTaskItem>,
    plan_id: Option<String>,
) -> Result<Vec<Task>, String> {
    let tasks = coordinator::dispatch_plan_items::<
        fn(&Task, usize) -> Option<opencode_acp::AcpSpawnConfig>,
    >(
        &state.store,
        &state.hub,
        &state.runtime,
        &project_id,
        &items,
        None,
    )?;
    if let Ok((ev, _)) = state.store.append_event(NewEvent {
        task_id: None,
        project_id,
        source: EventSource::User,
        kind: EventKind::PlanConfirmed,
        payload: json!({
            "plan_id": plan_id.unwrap_or_default(),
            "dispatched_task_ids": tasks.iter().map(|t| t.id.clone()).collect::<Vec<_>>(),
            "text": format!("已确认拆解计划，派发 {} 个任务。", tasks.len())
        }),
    }) {
        state.hub.publish(HubEnvelope {
            event: ev,
            task: None,
            toast: None,
        });
    }
    Ok(tasks)
}

#[tauri::command]
pub fn cancel_dispatch_plan(
    state: State<'_, AppState>,
    project_id: String,
    plan_id: String,
) -> Result<(), String> {
    let (ev, _) = state
        .store
        .append_event(NewEvent {
            task_id: None,
            project_id,
            source: EventSource::User,
            kind: EventKind::Message,
            payload: json!({
                "role": "bot",
                "text": format!("已取消派发计划 ({})。", plan_id.chars().take(8).collect::<String>())
            }),
        })
        .map_err(|e| e.to_string())?;
    state.hub.publish(HubEnvelope {
        event: ev,
        task: None,
        toast: None,
    });
    Ok(())
}

#[tauri::command]
pub fn compact_cold_events(
    state: State<'_, AppState>,
    retention_days: Option<i64>,
) -> Result<CompactionReport, String> {
    state.store.require_live()?;
    state
        .store
        .compact_cold_events(retention_days.unwrap_or(30))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn read_event_blob(state: State<'_, AppState>, raw_ref: String) -> Result<String, String> {
    state.store.require_live()?;
    blobs::read_blob_confined(&raw_ref, state.store.blobs_dir())
}

#[tauri::command]
pub fn update_coordinator_instructions(
    state: State<'_, AppState>,
    project_id: String,
    instructions: String,
) -> Result<Project, String> {
    state.store.require_live()?;
    state
        .store
        .update_coordinator_instructions(&project_id, &instructions)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_project_repo(
    state: State<'_, AppState>,
    project_id: String,
    repo_path: String,
) -> Result<SetProjectRepoResult, String> {
    state.store.require_live()?;
    let info = worktree::validate_workspace(&repo_path).map_err(|e| e.to_string())?;
    let root_str = info.root.to_string_lossy().to_string();
    let existing = state.store.list_projects().map_err(|e| e.to_string())?;
    if existing
        .iter()
        .any(|p| p.id != project_id && p.repo_path == root_str)
    {
        return Err("目录已绑定至另一项目".into());
    }
    if state
        .store
        .list_tasks_by_project(&project_id)
        .map_err(|e| e.to_string())?
        .iter()
        .any(|t| !t.state.is_hidden_archive())
    {
        return Err("项目尚有未归档任务，无法重新绑定目录".into());
    }
    let project = state
        .store
        .update_project_repo(&project_id, &info.name, &root_str, &info.default_branch)
        .map_err(|e| e.to_string())?;
    let runtime_status = build_runtime_status(&state.store, &project.repo_path);
    Ok(SetProjectRepoResult {
        project,
        runtime_status,
    })
}

#[tauri::command]
pub fn add_project(
    state: State<'_, AppState>,
    repo_path: String,
    coordinator_instructions: Option<String>,
) -> Result<SetProjectRepoResult, String> {
    state.store.require_live()?;
    let info = worktree::validate_workspace(&repo_path).map_err(|e| e.to_string())?;
    let root_str = info.root.to_string_lossy().to_string();
    let existing = state.store.list_projects().map_err(|e| e.to_string())?;
    if existing.iter().any(|p| p.repo_path == root_str) {
        return Err(format!("目录 {} 已在项目列表中", info.name));
    }
    let instr = coordinator_instructions
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| crate::coordinator::DEFAULT_INSTRUCTIONS.to_string());
    let project = state
        .store
        .create_project(&info.name, &root_str, &info.default_branch, &instr)
        .map_err(|e| e.to_string())?;
    let runtime_status = build_runtime_status(&state.store, &project.repo_path);
    Ok(SetProjectRepoResult {
        project,
        runtime_status,
    })
}

#[tauri::command]
pub fn quick_init_workspace(state: State<'_, AppState>) -> Result<QuickInitResult, String> {
    state.store.require_live()?;
    let ws_dir = worktree::expand_tilde("~/.kerb/workspace");
    std::fs::create_dir_all(&ws_dir).map_err(|e| format!("创建默认工作区失败: {e}"))?;
    let info = worktree::validate_workspace(&ws_dir.to_string_lossy()).map_err(|e| e.to_string())?;
    let root_str = info.root.to_string_lossy().to_string();

    let existing = state.store.list_projects().map_err(|e| e.to_string())?;
    let project = if let Some(found) = existing.into_iter().find(|p| p.repo_path == root_str) {
        found
    } else {
        state
            .store
            .create_project(
                "默认工作区",
                &root_str,
                &info.default_branch,
                crate::coordinator::DEFAULT_INSTRUCTIONS,
            )
            .map_err(|e| e.to_string())?
    };

    let mut settings = state.store.get_global_settings();
    let rt_before = build_runtime_status(&state.store, &project.repo_path);
    let preferred = if rt_before.codex_available {
        Some(("codex", "Codex CLI 默认"))
    } else if rt_before.claude_available {
        Some(("claude_code", "Claude Code 默认"))
    } else if rt_before.opencode_available {
        Some(("opencode", "OpenCode ACP 默认"))
    } else {
        None
    };
    if let Some((adapter, label)) = preferred {
        settings.default_adapter = adapter.to_string();
        if settings.model_label.trim().is_empty() || settings.model_label.contains("默认") {
            settings.model_label = label.to_string();
        }
        settings = state
            .store
            .save_global_settings(&settings)
            .map_err(|e| e.to_string())?;
    }

    let runtime_status = build_runtime_status(&state.store, &project.repo_path);
    Ok(QuickInitResult {
        project,
        global_settings: settings,
        runtime_status,
    })
}

#[tauri::command]
pub fn remove_project(state: State<'_, AppState>, project_id: String) -> Result<(), String> {
    state.store.require_live()?;
    for task in state
        .store
        .list_tasks_by_project(&project_id)
        .map_err(|e| e.to_string())?
    {
        require_idle(&state, &task.id)?;
    }
    state
        .store
        .delete_project(&project_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn send_coordinator_message(
    state: State<'_, AppState>,
    project_id: String,
    message: String,
    squad_adapters: Option<Vec<String>>,
) -> Result<coordinator::CoordinatorReply, String> {
    coordinator::handle_coordinator_chat_with_squad(
        &state.store,
        &state.hub,
        &state.runtime,
        &project_id,
        &message,
        squad_adapters.as_deref(),
    )
    .await
}

#[tauri::command]
pub fn get_task_detail(state: State<'_, AppState>, task_id: String) -> Result<TaskDetail, String> {
    state
        .store
        .get_task_detail(&task_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn ack_task_alert(state: State<'_, AppState>, task_id: String) -> Result<Task, String> {
    state
        .store
        .ack_task_alert(&task_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn toggle_task_mute(state: State<'_, AppState>, task_id: String) -> Result<Task, String> {
    state
        .store
        .toggle_task_mute(&task_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_task(
    state: State<'_, AppState>,
    project_id: String,
    title: String,
    prompt: String,
) -> Result<Task, String> {
    let settings = state.store.get_global_settings();
    let item = PlanTaskItem {
        id: new_id(),
        title,
        prompt,
        template: None,
        adapter_kind: None,
        scope_hint: String::new(),
        disk_limit_mb: settings.default_disk_limit_mb,
        timeout_secs: settings.default_timeout_secs,
        max_errors: settings.default_max_errors,
    };
    coordinator::dispatch_plan_items::<fn(&Task, usize) -> Option<opencode_acp::AcpSpawnConfig>>(
        &state.store,
        &state.hub,
        &state.runtime,
        &project_id,
        &[item],
        None,
    )?
    .pop()
    .ok_or_else(|| "未能创建任务".into())
}

#[tauri::command]
pub async fn send_task_message(
    state: State<'_, AppState>,
    task_id: String,
    body: String,
) -> Result<HubEnvelope, String> {
    let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
    require_idle(&state, &task_id)?;
    if task.state.is_hidden_archive() {
        return Err("任务已归档".into());
    }
    let (ev, updated) = state
        .store
        .append_event(NewEvent {
            task_id: Some(task_id.clone()),
            project_id: task.project_id.clone(),
            source: EventSource::User,
            kind: EventKind::Message,
            payload: json!({ "role": "user", "text": body }),
        })
        .map_err(|e| e.to_string())?;

    let env = emit_pair(&state.store, &state.hub, ev, updated);
    if !state.store.is_demo() {
        let recalled = state
            .store
            .recall_memories_for_prompt(&task.project_id, &body, 3);
        let memory_block = crate::store::memory::format_memories_for_prompt(&recalled);
        let spawn_prompt = if memory_block.is_empty() {
            body
        } else {
            format!("{memory_block}\n\n{body}")
        };
        let (ev, fresh) = state
            .store
            .append_event(NewEvent {
                task_id: Some(task_id),
                project_id: task.project_id,
                source: EventSource::Harness,
                kind: EventKind::StateChanged,
                payload: json!({ "to":"running","stage":"继续执行补充指令..." }),
            })
            .map_err(|e| e.to_string())?;
        emit_pair(&state.store, &state.hub, ev, fresh.clone());
        state
            .runtime
            .spawn_task_turn(fresh.ok_or("任务不存在")?, spawn_prompt, None)?;
    }
    Ok(env)
}

#[tauri::command]
pub fn list_memories(
    state: State<'_, AppState>,
    project_id: Option<String>,
    category: Option<String>,
    query: Option<String>,
    offset: Option<usize>,
) -> Result<Vec<crate::protocol::MemoryItem>, String> {
    state.store.require_live()?;
    state
        .store
        .list_memories(
            project_id.as_deref(),
            category.as_deref(),
            query.as_deref(),
            offset.unwrap_or(0),
        )
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn create_memory(
    state: State<'_, AppState>,
    input: crate::protocol::MemoryCreateInput,
) -> Result<crate::protocol::MemoryItem, String> {
    state.store.require_live()?;
    state.store.create_memory(input).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn update_memory(
    state: State<'_, AppState>,
    id: String,
    input: crate::protocol::MemoryUpdateInput,
) -> Result<crate::protocol::MemoryItem, String> {
    state.store.require_live()?;
    state
        .store
        .update_memory(&id, input)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn archive_memory(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.store.require_live()?;
    state
        .store
        .archive_memory(&id, "manual")
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_memory_archive(
    state: State<'_, AppState>,
    project_id: Option<String>,
    offset: Option<usize>,
) -> Result<Vec<crate::protocol::MemoryArchiveItem>, String> {
    state.store.require_live()?;
    state
        .store
        .list_memory_archive(project_id.as_deref(), offset.unwrap_or(0))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn restore_memory(
    state: State<'_, AppState>,
    archive_id: String,
) -> Result<crate::protocol::MemoryItem, String> {
    state.store.require_live()?;
    state
        .store
        .restore_memory_from_archive(&archive_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn run_memory_sleep(
    state: State<'_, AppState>,
) -> Result<crate::protocol::MemorySleepReport, String> {
    state.store.require_live()?;
    state
        .store
        .run_memory_sleep_tidy()
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn add_project_sql_guard(
    state: State<'_, AppState>,
    project_id: String,
    table_name: String,
) -> Result<(), String> {
    state.store.require_live()?;
    let table = table_name.trim().to_ascii_lowercase();
    if table.is_empty()
        || !table
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
    {
        return Err("表名无效".into());
    }
    state
        .store
        .conn()
        .execute(
            "INSERT OR IGNORE INTO project_sql_guards(project_id, table_name) VALUES(?1, ?2)",
            [project_id, table],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn resolve_decision(
    state: State<'_, AppState>,
    task_id: String,
    card_id: String,
    kind: BlockedKind,
    action_id: String,
    action_label: String,
) -> Result<HubEnvelope, String> {
    let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
    let is_real = !state.store.is_demo();
    let detail = state
        .store
        .get_task_detail(&task_id)
        .map_err(|e| e.to_string())?;
    let card = detail
        .events
        .iter()
        .rev()
        .find(|ev| {
            matches!(
                ev.kind,
                EventKind::DecisionRequired | EventKind::Error | EventKind::DecisionResolved
            )
        })
        .filter(|ev| {
            ev.kind != EventKind::DecisionResolved
                && ev.payload["card_id"] == card_id
                && ev.payload["kind"] == kind.as_str()
        })
        .ok_or("无效或已过期的决策卡")?;
    if !matches!(
        task.state,
        crate::protocol::TaskState::Blocked | crate::protocol::TaskState::Failed
    ) || !card.payload["actions"].as_array().is_some_and(|list| {
        list.iter()
            .any(|action| action["id"] == action_id && action["label"] == action_label)
    }) {
        return Err("无效的决策操作".into());
    }
    if is_real && action_id != "dismiss" && action_id != "abort" && action_id != "keep_manual" {
        workspace(&state.store, &task)?;
    }
    if action_id == "clean" && is_real {
        require_idle(&state, &task_id)?;
    }
    let mut disk_override: Option<i64> = None;
    if action_id == "clean" && is_real {
        let wt_path = workspace(&state.store, &task)?;
        let _reclaimed = quota::clean_worktree_caches(&wt_path);
        let remaining = worktree::estimate_dir_bytes(&wt_path, 6);
        let _ = state.store.update_task_disk_usage(&task_id, remaining);
        disk_override = Some(remaining);
    }

    let woke_permission = state.runtime.is_waiting_for_decision(&card_id);
    if is_real && !woke_permission {
        require_idle(&state, &task_id)?;
    }
    if !woke_permission
        && (card.payload["live_request"] == true
            || matches!(action_id.as_str(), "allow_once" | "allow_task"))
    {
        return Err("审批请求已失效，不会自动重放操作".into());
    }
    let can_spawn_resume = !woke_permission && is_real;
    let reject_replan = action_id == "reject"
        && can_spawn_resume
        && matches!(kind, BlockedKind::Permission | BlockedKind::Quota)
        && action_label.contains("换方案");
    let stop_task =
        action_id == "abort" || (action_id == "reject" && !woke_permission && !reject_replan);

    let mut payload = json!({
        "card_id": card_id,
        "kind": kind,
        "action_id": action_id,
        "action_label": action_label,
        "stop_task": stop_task
    });
    if let Some(d) = disk_override {
        payload["disk_usage_bytes"] = json!(d);
    }

    let (ev, updated) = state
        .store
        .append_event(NewEvent {
            task_id: Some(task_id.clone()),
            project_id: task.project_id.clone(),
            source: EventSource::User,
            kind: EventKind::DecisionResolved,
            payload,
        })
        .map_err(|e| e.to_string())?;

    let env = emit_pair(&state.store, &state.hub, ev, updated.clone());
    if kind == BlockedKind::Permission {
        crate::harness::dna::record_permission_decision(
            &state.store,
            &task,
            &card.payload,
            &action_id,
        );
    }
    if matches!(action_id.as_str(), "allow_task" | "allow_always") {
        if let Some(rule_key) = card.payload["vault_rule"].as_str().filter(|s| !s.is_empty()) {
            state.runtime.allow_vault_rule_for_task(&task_id, rule_key);
            let _ = state
                .store
                .record_permission_grant(&task_id, "task_session", rule_key);
        }
    }
    if woke_permission && !state.runtime.resolve_decision(&card_id, &action_id) {
        return Err("权限请求已结束".into());
    }
    if can_spawn_resume
        && (matches!(
            action_id.as_str(),
            "expand"
                | "clean"
                | "retry"
                | "auto_rebase"
                | "sample_rewrite"
        ) || reject_replan)
    {
        if let Some(fresh_task) = updated.clone() {
            let resume_prompt = if reject_replan {
                "用户拒绝了刚才受限或超配额的操作，请勿执行该操作，改用安全且轻量的替代方案继续完成任务。".to_string()
            } else {
                match action_id.as_str() {
                    "sample_rewrite" => SAMPLE_PROMPT.to_string(),
                    "expand" => "已批准扩容磁盘配额，请继续完成当前任务。".to_string(),
                    "clean" => "已清理可重建缓存，请继续完成当前任务。".to_string(),
                    "auto_rebase" => "请先检查 git status，针对项目目标分支执行 rebase，解决冲突并跑通测试。请把文件名视为数据。".to_string(),
                    _ => "已重置熔断计数，请排查上次失败原因并继续完成当前任务。".to_string(),
                }
            };
            state
                .runtime
                .spawn_task_turn(fresh_task, resume_prompt, None)?;
        }
    }

    Ok(env)
}

pub(crate) const SAMPLE_PROMPT: &str =
    "停止原查询。请先约束输入到最近一天或单个分区，再抽样并汇报。聚合后的 LIMIT 不限制扫描量，无法确定输入范围时先询问。";

#[tauri::command]
pub async fn steer_task_sampling(
    state: State<'_, AppState>,
    task_id: String,
    sampling_token: String,
) -> Result<HubEnvelope, String> {
    state.store.require_live()?;
    let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
    if task.state.is_hidden_archive() {
        return Err("任务已归档".into());
    }

    if task.state != crate::protocol::TaskState::Running {
        return Err("任务没有可切换的查询".into());
    }
    {
        state.runtime.cancel_slow_query(&task_id, &sampling_token)?;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        while state.runtime.is_task_running(&task_id) {
            if tokio::time::Instant::now() >= deadline {
                return Err("原查询仍在退出中，请稍后再试".into());
            }
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
        }
    }

    let steering_prompt = SAMPLE_PROMPT.to_string();
    let (msg_ev, updated) = state
        .store
        .append_event(NewEvent {
            task_id: Some(task_id.clone()),
            project_id: task.project_id.clone(),
            source: EventSource::User,
            kind: EventKind::Message,
            payload: json!({ "role": "user", "text": steering_prompt }),
        })
        .map_err(|e| e.to_string())?;
    let env = emit_pair(&state.store, &state.hub, msg_ev, updated);

    let (st_ev, fresh) = state
        .store
        .append_event(NewEvent {
            task_id: Some(task_id),
            project_id: task.project_id,
            source: EventSource::Harness,
            kind: EventKind::StateChanged,
            payload: json!({ "to": "running", "stage": "已切换抽样快查..." }),
        })
        .map_err(|e| e.to_string())?;
    emit_pair(&state.store, &state.hub, st_ev, fresh.clone());
    state
        .runtime
        .spawn_task_turn(fresh.ok_or("任务不存在")?, steering_prompt, None)?;

    Ok(env)
}

#[tauri::command]
pub fn cancel_task(state: State<'_, AppState>, task_id: String) -> Result<HubEnvelope, String> {
    let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
    if !task.state.is_active_background() && task.state != crate::protocol::TaskState::Blocked {
        return Err("任务已停止".into());
    }
    state.runtime.cancel_task(&task_id);
    let (ev, updated) = state
        .store
        .append_event(NewEvent {
            task_id: Some(task_id),
            project_id: task.project_id.clone(),
            source: EventSource::User,
            kind: EventKind::StateChanged,
            payload: json!({
                "from": task.state.as_str(),
                "to": "failed",
                "stage": "已手动中止"
            }),
        })
        .map_err(|e| e.to_string())?;
    let env = emit_pair(&state.store, &state.hub, ev, updated.clone());
    crate::harness::dna::record_task_outcome(&state.store, &task, "failed", &[]);
    Ok(env)
}

#[tauri::command]
pub async fn retry_task(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<HubEnvelope, String> {
    let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
    require_idle(&state, &task_id)?;
    if task.state != crate::protocol::TaskState::Failed {
        return Err("仅失败任务可重试".into());
    }
    let (ev, updated) = state
        .store
        .append_event(NewEvent {
            task_id: Some(task_id.clone()),
            project_id: task.project_id,
            source: EventSource::User,
            kind: EventKind::StateChanged,
            payload: json!({
                "from": task.state.as_str(),
                "to": "running",
                "stage": "正在重试执行..."
            }),
        })
        .map_err(|e| e.to_string())?;

    let env = emit_pair(&state.store, &state.hub, ev, updated.clone());
    if !state.store.is_demo() {
        state.runtime.spawn_task_turn(
            updated.ok_or("任务不存在")?,
            "请排查上次中断原因并继续完成本任务。".into(),
            None,
        )?;
    }
    Ok(env)
}

#[tauri::command]
pub fn archive_task(
    state: State<'_, AppState>,
    task_id: String,
    force: Option<bool>,
) -> Result<Vec<HubEnvelope>, String> {
    let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
    let project = state
        .store
        .get_project(&task.project_id)
        .map_err(|e| e.to_string())?;
    require_idle(&state, &task_id)?;

    // Only delete linked worktrees (`.git` is a file); never remove a direct main repo checkout!
    if !state.store.is_demo()
        && task.worktree_path != project.repo_path
        && worktree::is_linked_worktree(&task.worktree_path)
    {
        let wt_path = workspace(&state.store, &task)?;
        let repo_root = worktree::expand_tilde(&project.repo_path);
        worktree::remove_worktree(&repo_root, &wt_path, force.unwrap_or(false))
            .map_err(|e| format!("清理 Worktree 失败: {e}"))?;
    }

    let emitted = state
        .store
        .archive_task(&task_id)
        .map_err(|e| e.to_string())?;
    Ok(emitted
        .into_iter()
        .map(|(ev, t)| emit_pair(&state.store, &state.hub, ev, t))
        .collect())
}

#[tauri::command]
pub async fn delete_task(
    state: State<'_, AppState>,
    task_id: String,
    force: Option<bool>,
) -> Result<HubEnvelope, String> {
    let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
    let project = state
        .store
        .get_project(&task.project_id)
        .map_err(|e| e.to_string())?;

    if !state.store.is_demo() && state.runtime.is_task_running(&task_id) {
        state.runtime.cancel_task(&task_id);
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        while state.runtime.is_task_running(&task_id) {
            if tokio::time::Instant::now() >= deadline {
                return Err("任务仍在退出中，请稍后再试".into());
            }
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
        }
    }

    // Only delete linked worktrees (`.git` is a file); never remove a direct main repo checkout!
    if !state.store.is_demo()
        && task.worktree_path != project.repo_path
        && worktree::is_linked_worktree(&task.worktree_path)
    {
        let wt_path = workspace(&state.store, &task)?;
        let repo_root = worktree::expand_tilde(&project.repo_path);
        worktree::remove_worktree(&repo_root, &wt_path, force.unwrap_or(true))
            .map_err(|e| format!("清理 Worktree 失败: {e}"))?;
    }

    let (ev, updated) = state
        .store
        .soft_delete_task(&task_id)
        .map_err(|e| e.to_string())?;
    Ok(emit_pair(&state.store, &state.hub, ev, updated))
}

#[tauri::command]
pub fn diff_checkpoint(
    state: State<'_, AppState>,
    task_id: String,
    checkpoint_id: String,
) -> Result<Vec<DiffFileSnapshot>, String> {
    state.store.require_live()?;
    let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
    let cps = state
        .store
        .list_checkpoints(&task_id)
        .map_err(|e| e.to_string())?;
    let idx = cps
        .iter()
        .position(|c| c.id == checkpoint_id)
        .ok_or_else(|| format!("未找到 Checkpoint {checkpoint_id}"))?;
    let target = &cps[idx];
    let from_oid = if idx > 0 {
        cps[idx - 1].git_tree_oid.as_str()
    } else {
        "HEAD"
    };
    let wt_path = workspace(&state.store, &task)?;
    worktree::checkpoint::diff_between_trees(&wt_path, from_oid, &target.git_tree_oid)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn restore_checkpoint(
    state: State<'_, AppState>,
    task_id: String,
    checkpoint_id: String,
) -> Result<HubEnvelope, String> {
    state.store.require_live()?;
    let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
    let cp = state
        .store
        .get_checkpoint(&checkpoint_id)
        .map_err(|e| e.to_string())?;

    if cp.task_id != task_id {
        return Err("快照不属于当前任务".into());
    }
    require_idle(&state, &task_id)?;

    let wt_path = workspace(&state.store, &task)?;
    worktree::checkpoint::restore_shadow_checkpoint(&wt_path, &cp.git_tree_oid)
        .map_err(|e| format!("回退快照失败: {e}"))?;

    let short_oid = &cp.git_tree_oid[..cp.git_tree_oid.len().min(10)];
    let anchor = cp.session_anchor.as_deref().unwrap_or("无会话锚点");
    let (ev, updated) = state
        .store
        .append_event(NewEvent {
            task_id: Some(task_id),
            project_id: task.project_id,
            source: EventSource::Harness,
            kind: EventKind::Message,
            payload: json!({
                "role": "bot",
                "text": format!("已回退代码快照至「{}」（tree:{short_oid} · 会话锚点：{anchor}）。", cp.label)
            }),
        })
        .map_err(|e| e.to_string())?;
    Ok(emit_pair(&state.store, &state.hub, ev, updated))
}

#[tauri::command]
pub fn get_merge_safety(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<MergeSafetyStatus, String> {
    let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
    let project = state
        .store
        .get_project(&task.project_id)
        .map_err(|e| e.to_string())?;

    if state.store.is_demo() {
        return Ok(MergeSafetyStatus {
            is_real_worktree: false,
            is_direct_checkout: false,
            disk_usage_bytes: task.disk_usage_bytes,
            report: SafetyCheckReport {
                managed_by_kerb: true,
                clean_working_tree: true,
                merged_or_pushed: true,
                no_running_processes: true,
                not_locked: true,
            },
        });
    }

    let wt_path = workspace(&state.store, &task)?;
    if wt_path == worktree::expand_tilde(&project.repo_path) {
        // Direct main-repo checkout: changes live directly on the working branch.
        return Ok(MergeSafetyStatus {
            is_real_worktree: true,
            is_direct_checkout: true,
            disk_usage_bytes: 0,
            report: SafetyCheckReport {
                managed_by_kerb: true,
                clean_working_tree: true,
                merged_or_pushed: true,
                no_running_processes: !state.runtime.is_task_running(&task_id),
                not_locked: true,
            },
        });
    }

    let repo_root = worktree::expand_tilde(&project.repo_path);
    let report = worktree::check_merge_safety(
        &repo_root,
        &wt_path,
        &task.branch_name,
        &project.default_branch,
        state.runtime.is_task_running(&task_id),
    );
    Ok(MergeSafetyStatus {
        is_real_worktree: true,
        is_direct_checkout: false,
        disk_usage_bytes: worktree::estimate_dir_bytes(&wt_path, 6),
        report,
    })
}

#[tauri::command]
pub fn save_review_comment(
    state: State<'_, AppState>,
    task_id: String,
    file_path: String,
    line_number: i64,
    side: String,
    body: String,
) -> Result<ReviewComment, String> {
    state
        .store
        .save_review_comment(&task_id, &file_path, line_number, &side, &body)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_review_comment(state: State<'_, AppState>, comment_id: String) -> Result<(), String> {
    state
        .store
        .delete_review_comment(&comment_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn submit_review_comments(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<HubEnvelope, String> {
    require_idle(&state, &task_id)?;
    let (ev, updated) = state
        .store
        .submit_review_comments(&task_id)
        .map_err(|e| e.to_string())?;

    let env = emit_pair(&state.store, &state.hub, ev.clone(), updated.clone());
    if let Some(ref t) = updated {
        crate::harness::dna::record_review_feedback(&state.store, t, &ev.payload);
    }
    if !state.store.is_demo() {
        if let Some(task) = updated {
            let mut prompt_lines = vec!["请根据以下行内代码审阅批注继续修改：".to_string()];
            if let Some(comments) = ev.payload.get("comments").and_then(|v| v.as_array()) {
                for c in comments {
                    let path = c.get("path").and_then(|v| v.as_str()).unwrap_or("");
                    let line = c.get("line").and_then(|v| v.as_i64()).unwrap_or(0);
                    let body = c.get("body").and_then(|v| v.as_str()).unwrap_or("");
                    prompt_lines.push(format!("- {path}:{line} — {body}"));
                }
            }
            state
                .runtime
                .spawn_task_turn(task, prompt_lines.join("\n"), None)?;
        }
    }

    Ok(env)
}

#[tauri::command]
pub fn merge_task(state: State<'_, AppState>, task_id: String) -> Result<Vec<HubEnvelope>, String> {
    let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
    let project = state
        .store
        .get_project(&task.project_id)
        .map_err(|e| e.to_string())?;

    require_idle(&state, &task_id)?;
    if task.state != crate::protocol::TaskState::Done {
        return Err("仅待验收任务可合并".into());
    }
    let linked = if state.store.is_demo() {
        None
    } else {
        let wt = workspace(&state.store, &task)?;
        (wt != worktree::expand_tilde(&project.repo_path)).then_some(wt)
    };
    if let Some(wt_path) = linked {
        let repo_root = worktree::expand_tilde(&project.repo_path);
        let commit_msg = format!("kerb: merge {}", task.title);
        let outcome = match worktree::merge_and_recycle(
            &repo_root,
            &wt_path,
            &task.branch_name,
            &project.default_branch,
            &commit_msg,
            state.runtime.is_task_running(&task_id),
        ) {
            Ok(out) => out,
            Err(WorktreeError::MergeConflict { files, detail }) => {
                let card_id = new_id();
                let conflict_list = files.join("、");
                if let Ok((cev, cupdated)) = state.store.append_event(NewEvent {
                    task_id: Some(task_id.clone()),
                    project_id: task.project_id.clone(),
                    source: EventSource::Harness,
                    kind: EventKind::ConflictDetected,
                    payload: json!({
                        "target_branch": project.default_branch,
                        "conflict_files": files,
                        "card_id": card_id
                    }),
                }) {
                    emit_pair(&state.store, &state.hub, cev, cupdated);
                }
                if let Ok((ev, updated)) = state.store.append_event(NewEvent {
                    task_id: Some(task_id.clone()),
                    project_id: task.project_id.clone(),
                    source: EventSource::Harness,
                    kind: EventKind::DecisionRequired,
                    payload: json!({
                        "card_id": card_id,
                        "kind": "error",
                        "target_branch": project.default_branch,
                        "conflict_files": files,
                        "summary": format!("合入 `{}` 时发生冲突（{}），已自动中止合并保持主分支干净。", project.default_branch, conflict_list),
                        "context_preview": format!("冲突文件:\n{}\n\n{}", files.join("\n"), detail),
                        "actions": [
                            { "id": "auto_rebase", "label": "交给 Agent 自动 Rebase 解决", "key": "Y", "style": "primary" },
                            { "id": "keep_manual", "label": "暂不合并，保留 Worktree", "key": "N", "style": "ghost" }
                        ]
                    }),
                }) {
                    emit_pair(&state.store, &state.hub, ev, updated);
                }
                return Err(format!(
                    "合并冲突（{conflict_list}），已生成拍板卡可交给 Agent 自动 Rebase"
                ));
            }
            Err(e) => return Err(e.to_string()),
        };

        if !outcome.recycled {
            return Err(
                "代码已合入主分支，但未全部满足 5 条件安全回收判据，Worktree 已保留供手动确认"
                    .to_string(),
            );
        }
    }

    crate::harness::dna::record_merge_outcome(&state.store, &task);
    let emitted = state
        .store
        .merge_task(&task_id)
        .map_err(|e| e.to_string())?;
    Ok(emitted
        .into_iter()
        .map(|(ev, t)| emit_pair(&state.store, &state.hub, ev, t))
        .collect())
}

#[tauri::command]
pub fn open_task_workspace(
    state: State<'_, AppState>,
    task_id: String,
    target: String,
) -> Result<(), String> {
    state.store.require_live()?;
    let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
    worktree::open_in_external_target(&workspace(&state.store, &task)?, &target)
}

#[tauri::command]
pub fn steer_task(
    state: State<'_, AppState>,
    task_id: String,
    body: String,
) -> Result<SteerTaskResult, String> {
    state.store.require_live()?;
    let clean = body.trim();
    if clean.is_empty() {
        return Err("纠偏指令不能为空".into());
    }
    let delivered_live = state
        .runtime
        .steer_running_task(&task_id, clean.to_string())?;
    Ok(SteerTaskResult {
        delivered: if delivered_live {
            "live_steer".to_string()
        } else {
            "queued".to_string()
        },
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutopilotRunResult {
    pub outcome: String,
    #[serde(default)]
    pub task: Option<Task>,
    #[serde(default)]
    pub precheck_output: Option<String>,
}

pub(crate) async fn dispatch_autopilot_task(
    store: &Arc<EventStore>,
    hub: &Arc<EventHub>,
    runtime: &Arc<RuntimeManager>,
    ap: &Autopilot,
) -> Result<AutopilotRunResult, String> {
    let project = store.get_project(&ap.project_id).map_err(|e| e.to_string())?;
    let repo = worktree::validate_workspace(&project.repo_path).map_err(|e| e.to_string())?;

    let mut effective_prompt = ap.prompt.clone();
    let mut precheck_status: Option<&str> = None;
    let mut precheck_output: Option<String> = None;

    if let Some(cmd) = ap
        .precheck_command
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let probe = crate::harness::verify_gate::run_shell_probe(&repo.root, cmd, 120, 4000).await?;
        let (ok, code, tail) = (probe.passed, probe.exit_code, probe.output_tail);
        if ok {
            let _ = store.mark_autopilot_precheck_passed(&ap.id);
            return Ok(AutopilotRunResult {
                outcome: "precheck_passed".to_string(),
                task: None,
                precheck_output: (!tail.is_empty()).then_some(tail),
            });
        }
        precheck_status = Some("failed_woke_agent");
        precheck_output = (!tail.is_empty()).then_some(tail.clone());
        effective_prompt = format!(
            "[Autopilot Pre-check Failed]\nCommand: `{cmd}`\nExit code: {code}\nOutput tail:\n```\n{tail}\n```\n\n{}\nFix the root cause cleanly and verify `{cmd}` passes.",
            ap.prompt.trim()
        );
    }

    let settings = store.get_global_settings();
    let item = PlanTaskItem {
        id: new_id(),
        title: format!("[Auto] {}", ap.name),
        prompt: effective_prompt,
        template: Some("feat".to_string()),
        adapter_kind: None,
        scope_hint: String::new(),
        disk_limit_mb: settings.default_disk_limit_mb,
        timeout_secs: settings.default_timeout_secs,
        max_errors: settings.default_max_errors,
    };
    let mut created = coordinator::dispatch_plan_items::<
        fn(&Task, usize) -> Option<opencode_acp::AcpSpawnConfig>,
    >(store, hub, runtime, &project.id, &[item], None)?;
    let task = created
        .pop()
        .ok_or_else(|| "未能创建 Autopilot 任务".to_string())?;
    let _ = store.mark_autopilot_dispatched(&ap.id, &task.id, precheck_status);
    Ok(AutopilotRunResult {
        outcome: "task_dispatched".to_string(),
        task: Some(task),
        precheck_output,
    })
}

#[tauri::command]
pub fn list_autopilots(state: State<'_, AppState>) -> Result<Vec<Autopilot>, String> {
    state.store.list_autopilots().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn create_autopilot(
    state: State<'_, AppState>,
    input: AutopilotCreateInput,
) -> Result<Autopilot, String> {
    state.store.require_live()?;
    if input.name.trim().is_empty() || input.prompt.trim().is_empty() {
        return Err("请填写名称与指令".into());
    }
    state
        .store
        .create_autopilot(&input)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn toggle_autopilot(
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
) -> Result<Autopilot, String> {
    state.store.require_live()?;
    state
        .store
        .toggle_autopilot(&id, enabled)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_autopilot(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.store.require_live()?;
    state.store.delete_autopilot(&id).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn run_autopilot_now(
    state: State<'_, AppState>,
    id: String,
) -> Result<AutopilotRunResult, String> {
    state.store.require_live()?;
    let ap = state.store.get_autopilot(&id).map_err(|e| e.to_string())?;
    if let Some(last_id) = ap.last_task_id.as_deref() {
        if state.runtime.is_task_running(last_id) {
            return Err("该 Autopilot 上一轮任务仍在运行中".into());
        }
    }
    dispatch_autopilot_task(&state.store, &state.hub, &state.runtime, &ap).await
}

#[cfg(test)]
mod autopilot_precheck_tests {
    use super::*;

    #[tokio::test]
    async fn autopilot_precheck_pass_spends_zero_tokens_and_creates_no_task() {
        let dir = std::env::temp_dir().join(format!("kerb-ap-zero-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store =
            Arc::new(EventStore::open_with_blobs(&dir.join("test.db"), dir.join("blobs")).unwrap());
        let hub = Arc::new(EventHub::new(16));
        let runtime = Arc::new(RuntimeManager::new(store.clone(), hub.clone()));
        let mut settings = store.get_global_settings();
        settings.opencode_bin = dir.join("missing-cli").to_string_lossy().to_string();
        settings.claude_bin = dir.join("missing-cli").to_string_lossy().to_string();
        settings.codex_bin = dir.join("missing-cli").to_string_lossy().to_string();
        settings.cursor_bin = dir.join("missing-cli").to_string_lossy().to_string();
        settings.pi_bin = dir.join("missing-cli").to_string_lossy().to_string();
        store.save_global_settings(&settings).unwrap();

        let proj = store
            .create_project("plain", dir.to_str().unwrap(), "local", "")
            .unwrap();
        let ap = store
            .create_autopilot(&AutopilotCreateInput {
                project_id: proj.id,
                name: "Zero-token check".into(),
                prompt: "Fix failures".into(),
                adapter_override: None,
                precheck_command: Some("true".into()),
                interval_minutes: 60,
            })
            .unwrap();

        let res = dispatch_autopilot_task(&store, &hub, &runtime, &ap)
            .await
            .expect("precheck pass should succeed without requiring any CLI");
        assert_eq!(res.outcome, "precheck_passed");
        assert!(res.task.is_none());
        assert!(store.get_bootstrap_state().unwrap().tasks.is_empty());
        assert_eq!(
            store
                .get_autopilot(&ap.id)
                .unwrap()
                .last_precheck_status
                .as_deref(),
            Some("passed_0_token")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn autopilot_precheck_failure_captures_output() {
        let dir = std::env::temp_dir().join(format!("kerb-ap-fail-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let probe = crate::harness::verify_gate::run_shell_probe(
            &dir,
            "echo \"ERR_SENTINEL_99\" >&2; exit 2",
            120,
            4000,
        )
        .await
        .unwrap();
        assert!(!probe.passed);
        assert_eq!(probe.exit_code, 2);
        assert!(probe.output_tail.contains("ERR_SENTINEL_99"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[tauri::command]
pub fn get_harness_dna(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<HarnessDnaSnapshot, String> {
    crate::harness::dna::list_harness_snapshot(&state.store, &project_id)
}

#[tauri::command]
pub fn list_harness_proposals(
    state: State<'_, AppState>,
    project_id: Option<String>,
) -> Result<Vec<HarnessProposal>, String> {
    crate::harness::dna::list_pending_proposals(&state.store, project_id.as_deref())
}

#[tauri::command]
pub fn create_harness_rule(
    state: State<'_, AppState>,
    input: HarnessRuleCreateInput,
) -> Result<HarnessRule, String> {
    crate::harness::dna::create_harness_rule(&state.store, input)
}

#[tauri::command]
pub fn toggle_harness_rule(
    state: State<'_, AppState>,
    rule_id: String,
    enabled: bool,
) -> Result<HarnessRule, String> {
    crate::harness::dna::toggle_harness_rule(&state.store, &rule_id, enabled)
}

#[tauri::command]
pub fn delete_harness_rule(state: State<'_, AppState>, rule_id: String) -> Result<(), String> {
    crate::harness::dna::delete_harness_rule(&state.store, &rule_id)
}

#[tauri::command]
pub fn resolve_harness_proposal(
    state: State<'_, AppState>,
    proposal_id: String,
    adopt: bool,
) -> Result<HarnessProposal, String> {
    crate::harness::dna::resolve_harness_proposal(&state.store, &proposal_id, adopt)
}

#[tauri::command]
pub async fn probe_harness_proposal(
    state: State<'_, AppState>,
    proposal_id: String,
) -> Result<HarnessProposal, String> {
    let prop = crate::harness::dna::get_proposal(&state.store, &proposal_id)?;
    if state.store.is_demo() {
        return crate::harness::dna::update_proposal_probe(
            &state.store,
            &proposal_id,
            true,
            "Demo mode: probe simulated as passed",
        );
    }
    let project = state
        .store
        .get_project(&prop.project_id)
        .map_err(|e| e.to_string())?;
    let repo = worktree::validate_workspace(&project.repo_path).map_err(|e| e.to_string())?;
    let res = crate::harness::verify_gate::run_shell_probe(&repo.root, &prop.pattern, 120, 3000)
        .await?;
    crate::harness::dna::update_proposal_probe(&state.store, &proposal_id, res.passed, &res.output_tail)
}

#[tauri::command]
pub async fn probe_verify_gate_command(
    state: State<'_, AppState>,
    project_id: String,
    command: String,
) -> Result<ProbeResult, String> {
    let clean = command.trim();
    if clean.is_empty() {
        return Err("校验命令不能为空".into());
    }
    if state.store.is_demo() {
        return Ok(ProbeResult {
            passed: true,
            exit_code: 0,
            output_tail: format!("Demo mode: simulated `{clean}` → ok"),
        });
    }
    let project = state
        .store
        .get_project(&project_id)
        .map_err(|e| e.to_string())?;
    let repo = worktree::validate_workspace(&project.repo_path).map_err(|e| e.to_string())?;
    crate::harness::verify_gate::run_shell_probe(&repo.root, clean, 120, 3000).await
}

#[tauri::command]
pub fn export_harness_dna(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<String, String> {
    crate::harness::dna::export_harness_file(&state.store, &project_id)
}

#[tauri::command]
pub fn simulate_event(
    state: State<'_, AppState>,
    kind: String,
    task_id: Option<String>,
) -> Result<HubEnvelope, String> {
    let (ev, updated) = state
        .store
        .simulate_event(&kind, task_id.as_deref())
        .map_err(|e| e.to_string())?;
    Ok(emit_pair(&state.store, &state.hub, ev, updated))
}

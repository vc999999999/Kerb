use crate::adapters::runtime::RuntimeManager;
use crate::adapters::{self, opencode_acp};
use crate::coordinator;
use crate::coordinator::squad;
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
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tauri::State;
use tauri_plugin_dialog::DialogExt;

mod autopilot;
pub use autopilot::{AutopilotRunResult, AutopilotRunner};

#[derive(Clone)]
pub struct AppState {
    pub store: Arc<EventStore>,
    pub hub: Arc<EventHub>,
    pub runtime: Arc<RuntimeManager>,
    pub autopilot: Arc<AutopilotRunner>,
}

impl AppState {
    pub fn new(store: Arc<EventStore>, hub: Arc<EventHub>, runtime: Arc<RuntimeManager>) -> Self {
        let autopilot = Arc::new(AutopilotRunner::new(
            store.clone(),
            hub.clone(),
            runtime.clone(),
        ));
        Self {
            store,
            hub,
            runtime,
            autopilot,
        }
    }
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

/// Runs a blocking command body on the blocking thread pool.
///
/// A plain `#[tauri::command]` runs on the main thread, and `#[tauri::command(async)]` on a
/// plain sync fn merely moves the same blocking work onto a tokio worker (the body still runs
/// synchronously inside the spawned future). Anything that spawns git, walks directories or
/// does batch database work must go through here instead, so neither the UI thread nor the
/// async runtime is held hostage.
///
/// `AppState` is a bag of `Arc`s, so the body owns its clones and nothing borrows the invoke.
async fn run_blocking<T, F>(state: &AppState, work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(AppState) -> Result<T, String> + Send + 'static,
{
    let state = AppState {
        store: Arc::clone(&state.store),
        hub: Arc::clone(&state.hub),
        runtime: Arc::clone(&state.runtime),
        autopilot: Arc::clone(&state.autopilot),
    };
    tauri::async_runtime::spawn_blocking(move || work(state))
        .await
        .map_err(|e| format!("后台任务异常终止: {e}"))?
}

fn workspace(store: &EventStore, task: &Task) -> Result<std::path::PathBuf, String> {
    store.require_live()?;
    let project = store
        .get_project(&task.project_id)
        .map_err(|e| e.to_string())?;
    worktree::task_workspace(&project, task)
}

struct HostProbe {
    opencode: Option<std::path::PathBuf>,
    claude: Option<std::path::PathBuf>,
    codex: Option<std::path::PathBuf>,
    cursor: Option<std::path::PathBuf>,
    pi: Option<std::path::PathBuf>,
    gemini: Option<std::path::PathBuf>,
    brain_connected: bool,
    brain_model: Option<String>,
}

impl HostProbe {
    fn detect(store: &EventStore) -> Self {
        let settings = store.get_global_settings();
        let brain_cfg = coordinator::brain::MagpieConfig::load();
        Self {
            opencode: adapters::probe_adapter_binary("opencode", &settings),
            claude: adapters::probe_adapter_binary("claude_code", &settings),
            codex: adapters::probe_adapter_binary("codex", &settings),
            cursor: adapters::probe_adapter_binary("cursor", &settings),
            pi: adapters::probe_adapter_binary("pi", &settings),
            gemini: adapters::resolve_gemini_binary(),
            brain_connected: brain_cfg.is_some(),
            brain_model: brain_cfg.map(|c| c.model),
        }
    }

    fn status_for_repo(&self, repo_path: &str) -> RuntimeStatus {
        let (repo_valid, repo_root, repo_error) = match worktree::validate_workspace(repo_path) {
            Ok(info) => (true, Some(info.root.to_string_lossy().to_string()), None),
            Err(err) => (false, None, Some(err.to_string())),
        };
        RuntimeStatus {
            opencode_available: self.opencode.is_some(),
            opencode_path: self
                .opencode
                .as_ref()
                .map(|p| p.to_string_lossy().to_string()),
            claude_available: self.claude.is_some(),
            claude_path: self
                .claude
                .as_ref()
                .map(|p| p.to_string_lossy().to_string()),
            codex_available: self.codex.is_some(),
            codex_path: self.codex.as_ref().map(|p| p.to_string_lossy().to_string()),
            cursor_available: self.cursor.is_some(),
            cursor_path: self
                .cursor
                .as_ref()
                .map(|p| p.to_string_lossy().to_string()),
            pi_available: self.pi.is_some(),
            pi_path: self.pi.as_ref().map(|p| p.to_string_lossy().to_string()),
            gemini_available: self.gemini.is_some(),
            gemini_path: self
                .gemini
                .as_ref()
                .map(|p| p.to_string_lossy().to_string()),
            repo_valid,
            repo_root,
            repo_error,
            brain_connected: self.brain_connected,
            brain_model: self.brain_model.clone(),
        }
    }
}

fn build_runtime_status(store: &EventStore, repo_path: &str) -> RuntimeStatus {
    if store.is_demo() {
        return RuntimeStatus::default();
    }
    HostProbe::detect(store).status_for_repo(repo_path)
}

fn emit_pair(
    store: &EventStore,
    hub: &EventHub,
    event: HarnessEvent,
    task: Option<Task>,
) -> HubEnvelope {
    coordinator::broadcast_stored(store, hub, event, task)
}

/// The linked worktree owned by `task`, if any. A direct main checkout is never returned.
fn linked_task_worktree(
    store: &EventStore,
    project: &Project,
    task: &Task,
) -> Result<Option<std::path::PathBuf>, String> {
    // Only delete linked worktrees (`.git` is a file); never remove a direct main repo checkout!
    if !store.is_demo()
        && task.worktree_path != project.repo_path
        && worktree::is_linked_worktree(&task.worktree_path)
    {
        return workspace(store, task).map(Some);
    }
    Ok(None)
}

fn remove_linked_worktree_if_needed(
    store: &EventStore,
    project: &Project,
    task: &Task,
    force: bool,
) -> Result<(), String> {
    if let Some(wt_path) = linked_task_worktree(store, project, task)? {
        let repo_root = worktree::expand_tilde(&project.repo_path);
        worktree::remove_worktree(&repo_root, &wt_path, force)
            .map_err(|e| format!("清理 Worktree 失败: {e}"))?;
    }
    Ok(())
}

/// Stable marker inside the error text: lets the UI tell "this worktree holds uncommitted
/// work" apart from other failures without matching on display copy.
const DIRTY_WORKTREE_MARKER: &str = "[dirty_worktree]";

/// Stable marker inside the error text: lets the UI tell "merge would introduce a
/// secret path" apart from other failures without matching on display copy.
const MERGE_SECRET_MARKER: &str = "[merge_secret]";

/// `merge_and_recycle` commits dirty files via `git add -A` and then merges the task
/// branch. Vault Guard only ever sees tool-call paths, so vet every path that would
/// enter permanent history: unique branch commits plus the dirty tree.
///
/// Paths already tracked on the default branch are skipped: the repository chose to
/// keep them, and blocking would make a legal `.env` permanently unmergeable.
fn guard_merge_secrets(
    repo_root: &std::path::Path,
    wt_path: &std::path::Path,
    default_branch: &str,
    force: bool,
) -> Result<(), String> {
    if force {
        return Ok(());
    }
    let paths =
        worktree::list_paths_pending_merge(wt_path, default_branch).map_err(|e| e.to_string())?;
    let already_tracked: HashSet<String> =
        worktree::list_tracked_files_on_branch(repo_root, default_branch)
            .map_err(|e| e.to_string())?
            .into_iter()
            .collect();
    let new_paths: Vec<String> = paths
        .into_iter()
        .filter(|path| !already_tracked.contains(path))
        .collect();
    match crate::security::vault_guard::inspect_secret_paths(&new_paths) {
        Some(risk) => Err(format!(
            "{MERGE_SECRET_MARKER} 已阻止合并：Worktree 中存在疑似凭证文件「{}」（{}）。请先移出该文件或加入 .gitignore。",
            risk.detail, risk.reason
        )),
        None => Ok(()),
    }
}

fn refuse_dirty_worktree_unless_forced(
    store: &EventStore,
    project: &Project,
    task: &Task,
    force: Option<bool>,
) -> Result<(), String> {
    if force.unwrap_or(false) {
        return Ok(());
    }
    let Some(wt_path) = linked_task_worktree(store, project, task)? else {
        return Ok(());
    };
    let dirty = worktree::has_uncommitted_changes(&wt_path).map_err(|e| e.to_string())?;
    if dirty {
        return Err(format!(
            "{DIRTY_WORKTREE_MARKER}该任务的 Worktree 存在未提交或未跟踪的改动，删除后将丢失。"
        ));
    }
    Ok(())
}

#[tauri::command(async)]
pub fn get_bootstrap_state(state: State<'_, AppState>) -> Result<BootstrapState, String> {
    state.store.get_bootstrap_state().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_runtime_status(
    state: State<'_, AppState>,
    project_id: Option<String>,
) -> Result<RuntimeStatus, String> {
    run_blocking(&state, move |state| {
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
    })
    .await
}

#[tauri::command]
pub async fn get_all_runtime_statuses(
    state: State<'_, AppState>,
) -> Result<HashMap<String, RuntimeStatus>, String> {
    run_blocking(&state, move |state| {
        let projects = state.store.list_projects().map_err(|e| e.to_string())?;
        let mut map = HashMap::with_capacity(projects.len());
        if state.store.is_demo() {
            for p in projects {
                map.insert(p.id, RuntimeStatus::default());
            }
            return Ok(map);
        }
        let probe = HostProbe::detect(&state.store);
        for p in projects {
            map.insert(p.id, probe.status_for_repo(&p.repo_path));
        }
        Ok(map)
    })
    .await
}

#[tauri::command(async)]
pub fn get_global_settings(state: State<'_, AppState>) -> Result<GlobalSettings, String> {
    Ok(state.store.get_global_settings())
}

#[tauri::command]
pub async fn update_global_settings(
    state: State<'_, AppState>,
    settings: GlobalSettings,
) -> Result<SetGlobalSettingsResult, String> {
    run_blocking(&state, move |state| {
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
    })
    .await
}

#[tauri::command(async)]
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
pub async fn scan_orphan_worktrees(
    state: State<'_, AppState>,
) -> Result<Vec<OrphanWorktreeInfo>, String> {
    run_blocking(&state, move |state| {
        state.store.require_live()?;
        let active_paths = state
            .store
            .list_active_worktree_paths()
            .map_err(|e| e.to_string())?;
        Ok(worktree::scan_orphan_worktrees(
            &worktree::default_worktree_root(),
            &active_paths,
        ))
    })
    .await
}

#[tauri::command]
pub async fn clean_orphan_worktrees(state: State<'_, AppState>) -> Result<(usize, i64), String> {
    run_blocking(&state, move |state| {
        state.store.require_live()?;
        let active_paths = state
            .store
            .list_active_worktree_paths()
            .map_err(|e| e.to_string())?;
        Ok(worktree::clean_orphan_worktrees(
            &worktree::default_worktree_root(),
            &active_paths,
        ))
    })
    .await
}

#[tauri::command]
pub async fn get_task_live_diff(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<Vec<DiffFileSnapshot>, String> {
    run_blocking(&state, move |state| {
        state.store.require_live()?;
        let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
        let wt_path = workspace(&state.store, &task)?;
        if !worktree::is_real_worktree(&wt_path.to_string_lossy()) {
            return Ok(Vec::new());
        }
        if task.squad_role.is_some() {
            let start = squad::initial(
                &state.store,
                task.parent_task_id.as_deref().unwrap_or(&task.id),
            )?;
            return Ok(worktree::squad_snapshot(
                &wt_path,
                start["start_oid"].as_str().ok_or("缺少起始版本")?,
            )?
            .1
            .diff_files);
        }
        let summary = worktree::collect_worktree_diff(&wt_path).map_err(|e| e.to_string())?;
        Ok(summary.diff_files)
    })
    .await
}

#[tauri::command]
pub async fn confirm_dispatch_plan(
    state: State<'_, AppState>,
    project_id: String,
    items: Vec<PlanTaskItem>,
    plan_id: Option<String>,
) -> Result<Vec<Task>, String> {
    let lead_id = plan_id
        .as_deref()
        .filter(|id| {
            state
                .store
                .get_task(id)
                .is_ok_and(|t| t.squad_role.as_deref() == Some("lead"))
        })
        .map(str::to_owned);
    if let Some(id) = &lead_id {
        state
            .runtime
            .wait_until_stopped(
                id,
                std::time::Duration::from_secs(5),
                "指挥官尚未结束侦察，请稍后确认",
            )
            .await?;
    }
    run_blocking(&state, move |state| {
        let tasks = if let Some(id) = &lead_id {
            vec![squad::confirm(&state.store, &state.hub, &state.runtime, &project_id, id, &items)?]
        } else {
            coordinator::dispatch_plan_items::<fn(&Task, usize) -> Option<opencode_acp::AcpSpawnConfig>>(
                &state.store, &state.hub, &state.runtime, &project_id, &items, None,
            )?
        };
        if let Ok((ev, _)) = state.store.append_event(NewEvent {
            task_id: None,
            project_id,
            source: EventSource::User,
            kind: EventKind::PlanConfirmed,
            payload: json!({
                "plan_id": plan_id.unwrap_or_default(),
                "dispatched_task_ids": tasks.iter().map(|t| t.id.clone()).collect::<Vec<_>>(),
                "text": if lead_id.is_some() { "已确认小队计划，交由指挥官执行。".to_owned() } else { format!("已确认计划，派发 {} 个任务。", tasks.len()) }
            }),
        }) {
            state.hub.publish(HubEnvelope {
                event: ev,
                task: None,
                toast: None,
            });
        }
        Ok(tasks)
    })
    .await
}

#[tauri::command]
pub async fn cancel_dispatch_plan(
    state: State<'_, AppState>,
    project_id: String,
    plan_id: String,
) -> Result<(), String> {
    if let Ok(parent) = state.store.get_task(&plan_id) {
        if parent.project_id != project_id || parent.squad_phase.as_deref() != Some("plan_pending")
        {
            return Err("计划已过期或不属于该项目".into());
        }
        squad::stop(&state.store, &state.hub, &state.runtime, &plan_id).await?;
    }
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
pub async fn compact_cold_events(
    state: State<'_, AppState>,
    retention_days: Option<i64>,
) -> Result<CompactionReport, String> {
    run_blocking(&state, move |state| {
        state.store.require_live()?;
        state
            .store
            .compact_cold_events(retention_days.unwrap_or(30))
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command(async)]
pub fn read_event_blob(state: State<'_, AppState>, raw_ref: String) -> Result<String, String> {
    state.store.require_live()?;
    blobs::read_blob_confined(&raw_ref, state.store.blobs_dir())
}

#[tauri::command(async)]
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
pub async fn set_project_repo(
    state: State<'_, AppState>,
    project_id: String,
    repo_path: String,
) -> Result<SetProjectRepoResult, String> {
    run_blocking(&state, move |state| {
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
    })
    .await
}

#[tauri::command]
pub async fn add_project(
    state: State<'_, AppState>,
    repo_path: String,
    coordinator_instructions: Option<String>,
) -> Result<SetProjectRepoResult, String> {
    run_blocking(&state, move |state| {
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
    })
    .await
}

#[tauri::command]
pub async fn quick_init_workspace(state: State<'_, AppState>) -> Result<QuickInitResult, String> {
    run_blocking(&state, move |state| {
        state.store.require_live()?;
        let ws_dir = worktree::expand_tilde("~/.kerb/workspace");
        std::fs::create_dir_all(&ws_dir).map_err(|e| format!("创建默认工作区失败: {e}"))?;
        let info =
            worktree::validate_workspace(&ws_dir.to_string_lossy()).map_err(|e| e.to_string())?;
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
    })
    .await
}

#[tauri::command]
pub async fn remove_project(state: State<'_, AppState>, project_id: String) -> Result<(), String> {
    run_blocking(&state, move |state| {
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
    })
    .await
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
pub async fn get_task_detail(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<TaskDetail, String> {
    run_blocking(&state, move |state| {
        state
            .store
            .get_task_detail(&task_id)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command(async)]
pub fn ack_task_alert(state: State<'_, AppState>, task_id: String) -> Result<Task, String> {
    state
        .store
        .ack_task_alert(&task_id)
        .map_err(|e| e.to_string())
}

#[tauri::command(async)]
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
    run_blocking(&state, move |state| {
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
    })
    .await
}

#[tauri::command]
pub async fn send_task_message(
    state: State<'_, AppState>,
    task_id: String,
    body: String,
) -> Result<HubEnvelope, String> {
    run_blocking(&state, move |state| {
        require_idle(&state, &task_id)?;
        coordinator::resume_task_with_message(
            &state.store,
            &state.hub,
            &state.runtime,
            &task_id,
            EventSource::User,
            &body,
            "继续执行补充指令...",
        )
    })
    .await
}

#[tauri::command(async)]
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

#[tauri::command(async)]
pub fn create_memory(
    state: State<'_, AppState>,
    input: crate::protocol::MemoryCreateInput,
) -> Result<crate::protocol::MemoryItem, String> {
    state.store.require_live()?;
    state.store.create_memory(input).map_err(|e| e.to_string())
}

#[tauri::command(async)]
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

#[tauri::command(async)]
pub fn archive_memory(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.store.require_live()?;
    state
        .store
        .archive_memory(&id, "manual")
        .map_err(|e| e.to_string())
}

#[tauri::command(async)]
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

#[tauri::command(async)]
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
pub async fn run_memory_sleep(
    state: State<'_, AppState>,
) -> Result<crate::protocol::MemorySleepReport, String> {
    run_blocking(&state, move |state| {
        state.store.require_live()?;
        state
            .store
            .run_memory_sleep_tidy()
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command(async)]
pub fn add_project_sql_guard(
    state: State<'_, AppState>,
    project_id: String,
    table_name: String,
) -> Result<(), String> {
    state.store.require_live()?;
    state.store.add_project_sql_guard(&project_id, &table_name)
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
    // Deciding can clean worktree caches (git + `remove_dir_all`), so it runs on the
    // blocking pool; the body itself is synchronous.
    run_blocking(&state, move |state| {
        resolve_decision_inner(state, task_id, card_id, kind, action_id, action_label)
    })
    .await
}

fn resolve_decision_inner(
    state: AppState,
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
    // Look for the newest event that belongs to *this* card. Only testing the single
    // newest decision event made every older card unresolvable as soon as a second
    // permission request arrived, and let an already resolved card be resolved again.
    let card = detail
        .events
        .iter()
        .rev()
        .find(|ev| {
            matches!(
                ev.kind,
                EventKind::DecisionRequired | EventKind::Error | EventKind::DecisionResolved
            ) && ev.payload["card_id"] == card_id
        })
        .ok_or("无效或已过期的决策卡")?;
    if card.kind == EventKind::DecisionResolved || card.payload["kind"] != kind.as_str() {
        return Err("无效或已过期的决策卡".into());
    }
    if !matches!(
        task.state,
        crate::protocol::TaskState::Blocked | crate::protocol::TaskState::Failed
    ) || !card.payload["actions"].as_array().is_some_and(|list| {
        list.iter()
            .any(|action| action["id"] == action_id && action["label"] == action_label)
    }) {
        return Err("无效的决策操作".into());
    }
    if action_id == "abort"
        && task.squad_role.as_deref() == Some("lead")
        && card.payload["squad_child_id"].is_null()
    {
        return tokio::runtime::Handle::current().block_on(squad::stop(
            &state.store,
            &state.hub,
            &state.runtime,
            &task_id,
        ));
    }
    if let Some(child_id) = card.payload["squad_child_id"].as_str() {
        let child = state.store.get_task(child_id).map_err(|e| e.to_string())?;
        if task.squad_role.as_deref() != Some("lead")
            || child.parent_task_id.as_deref() != Some(&task_id)
        {
            return Err("审批不属于当前小队".into());
        }
        resolve_decision_inner(
            state.clone(),
            child_id.into(),
            card_id.clone(),
            kind,
            action_id.clone(),
            action_label.clone(),
        )?;
        // Record the response on the Lead as well, without expanding its quota
        // or granting the Lead the permissions of the worker.
        let env = coordinator::append_and_broadcast(
            &state.store,
            &state.hub,
            NewEvent {
                task_id: Some(task_id.clone()),
                project_id: task.project_id.clone(),
                source: EventSource::User,
                kind: EventKind::DecisionResolved,
                payload: json!({
                    "card_id": card_id,
                    "kind": kind,
                    "action_id": "squad_child_resolved",
                    "action_label": action_label,
                    "child_action_id": action_id,
                    "squad_child_id": child_id,
                    "quota_delta_bytes": 0,
                    "stop_task": false
                }),
            },
        )?;
        let waiting = state
            .store
            .list_children(&task_id)
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|child| {
                child.state == crate::protocol::TaskState::Blocked
                    && matches!(
                        child.blocked_kind,
                        Some(BlockedKind::Permission | BlockedKind::Quota)
                    )
            });
        if let Some(waiting) = waiting {
            return coordinator::append_and_broadcast(
                &state.store,
                &state.hub,
                NewEvent {
                    task_id: Some(task_id),
                    project_id: task.project_id,
                    source: EventSource::Harness,
                    kind: EventKind::StateChanged,
                    payload: json!({
                        "to": "blocked",
                        "stage": "等待其他小队审批",
                        "blocked_kind": waiting.blocked_kind.map(|kind| kind.as_str()),
                    }),
                },
            );
        }
        // The Lead turn may already have ended while the human was deciding.
        // Resume coordination only when no process is still inside wait.
        let lead = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
        if !state.store.is_demo()
            && !state.runtime.is_task_running(&task_id)
            && matches!(lead.squad_phase.as_deref(), Some("executing" | "reviewing"))
            && lead.state == crate::protocol::TaskState::Running
        {
            coordinator::resume_task_with_message(
                &state.store,
                &state.hub,
                &state.runtime,
                &task_id,
                EventSource::Coordinator,
                "用户已处理子任务审批，请继续协调小队。",
                "审批已处理，指挥官继续协调",
            )?;
        }
        return Ok(env);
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
        let remaining = worktree::estimate_dir_bytes(&wt_path, worktree::DISK_SCAN_MAX_DEPTH);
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
        if let Some(rule_key) = card.payload["vault_rule"]
            .as_str()
            .filter(|s| !s.is_empty())
        {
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
            "expand" | "clean" | "retry" | "auto_rebase" | "sample_rewrite"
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
        state
            .runtime
            .wait_until_stopped(
                &task_id,
                std::time::Duration::from_secs(3),
                "原查询仍在退出中，请稍后再试",
            )
            .await?;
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
pub async fn cancel_task(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<HubEnvelope, String> {
    let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
    if task.squad_role.as_deref() == Some("lead") {
        return squad::stop(&state.store, &state.hub, &state.runtime, &task_id).await;
    }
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
    run_blocking(&state, move |state| {
        let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
        require_idle(&state, &task_id)?;
        if task.parent_task_id.is_some() {
            return Err("由指挥官协调子任务重试".into());
        }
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
    })
    .await
}

#[tauri::command]
pub async fn archive_task(
    state: State<'_, AppState>,
    task_id: String,
    force: Option<bool>,
) -> Result<Vec<HubEnvelope>, String> {
    run_blocking(&state, move |state| {
        let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
        let project = state
            .store
            .get_project(&task.project_id)
            .map_err(|e| e.to_string())?;
        require_idle(&state, &task_id)?;

        let force = force.unwrap_or(false);
        refuse_dirty_worktree_unless_forced(&state.store, &project, &task, Some(force))?;
        remove_linked_worktree_if_needed(&state.store, &project, &task, force)?;

        let emitted = state
            .store
            .archive_task(&task_id)
            .map_err(|e| e.to_string())?;
        Ok(emitted
            .into_iter()
            .map(|(ev, t)| emit_pair(&state.store, &state.hub, ev, t))
            .collect())
    })
    .await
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
    let force = force.unwrap_or(false);

    // Refuse a dirty worktree before stopping a running agent. Otherwise the first
    // discard click would kill the turn, then ask the user to confirm the delete.
    if !force {
        let task_for_check = task.clone();
        let project_for_check = project.clone();
        run_blocking(&state, move |state| {
            refuse_dirty_worktree_unless_forced(
                &state.store,
                &project_for_check,
                &task_for_check,
                Some(false),
            )
        })
        .await?;
    }

    if task.squad_role.as_deref() == Some("lead") && !task.state.is_hidden_archive() {
        squad::stop(&state.store, &state.hub, &state.runtime, &task_id).await?;
    } else if !state.store.is_demo() && state.runtime.is_task_running(&task_id) {
        state.runtime.cancel_task(&task_id);
        state
            .runtime
            .wait_until_stopped(
                &task_id,
                std::time::Duration::from_secs(3),
                "任务仍在退出中，请稍后再试",
            )
            .await?;
    }

    // Recheck after the turn stops: the agent may have written more files while exiting.
    // Force still wins, so a confirmed discard is not blocked by that last write.
    run_blocking(&state, move |state| {
        refuse_dirty_worktree_unless_forced(&state.store, &project, &task, Some(force))?;
        remove_linked_worktree_if_needed(&state.store, &project, &task, force)?;
        let (ev, updated) = state
            .store
            .soft_delete_task(&task_id)
            .map_err(|e| e.to_string())?;
        Ok(emit_pair(&state.store, &state.hub, ev, updated))
    })
    .await
}

#[tauri::command]
pub async fn diff_checkpoint(
    state: State<'_, AppState>,
    task_id: String,
    checkpoint_id: String,
) -> Result<Vec<DiffFileSnapshot>, String> {
    run_blocking(&state, move |state| {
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
    })
    .await
}

#[tauri::command]
pub async fn restore_checkpoint(
    state: State<'_, AppState>,
    task_id: String,
    checkpoint_id: String,
) -> Result<HubEnvelope, String> {
    run_blocking(&state, move |state| {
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

        // Restoring overwrites every change made since the snapshot. Snapshot the current state
        // first, so the overwrite itself can be undone from the same checkpoint list. A failed
        // capture must abort the restore: without a backup the overwrite cannot be undone.
        let mut pre_backup_oid: Option<String> = None;
        if worktree::is_real_worktree(&wt_path.to_string_lossy()) {
            let pre_id = new_id();
            let snap = worktree::checkpoint::capture_shadow_checkpoint(
                &wt_path,
                &task_id,
                &pre_id,
                None,
            )
            .map_err(|e| format!("回退前自动快照失败，已中止回退以免丢失当前修改: {e}"))?;
            if snap.git_tree_oid != cp.git_tree_oid {
                let (cev, cupdated) = state
                    .store
                    .append_event(NewEvent {
                        task_id: Some(task_id.clone()),
                        project_id: task.project_id.clone(),
                        source: EventSource::Harness,
                        kind: EventKind::CheckpointCreated,
                        payload: json!({
                            "checkpoint_id": pre_id,
                            "label": "回退前自动快照",
                            "git_tree_oid": snap.git_tree_oid,
                            "session_anchor": task.session_id,
                            "changed_files_count": snap.changed_files_count,
                            "disk_delta_bytes": snap.disk_delta_bytes
                        }),
                    })
                    .map_err(|e| e.to_string())?;
                emit_pair(&state.store, &state.hub, cev, cupdated);
                pre_backup_oid = Some(snap.git_tree_oid);
            }
        }

        if let Err(err) =
            worktree::checkpoint::restore_shadow_checkpoint(&wt_path, &cp.git_tree_oid)
        {
            // The restore deletes files before checking them out, so a failure can leave a
            // half-applied tree. Put the pre-restore state back before reporting.
            if let Some(backup_oid) = &pre_backup_oid {
                let _ = worktree::checkpoint::restore_shadow_checkpoint(&wt_path, backup_oid);
            }
            return Err(format!("回退快照失败: {err}"));
        }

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
                    "text": match &pre_backup_oid {
                    Some(_) => format!("已回退代码快照至「{}」（tree:{short_oid} · 会话锚点：{anchor}）。回退前的工作区已保存为「回退前自动快照」，可随时再回退。", cp.label),
                    None => format!("已回退代码快照至「{}」（tree:{short_oid} · 会话锚点：{anchor}）。回退前工作区与目标快照一致，未生成额外快照。", cp.label),
                }
                }),
            })
            .map_err(|e| e.to_string())?;
        Ok(emit_pair(&state.store, &state.hub, ev, updated))
    })
    .await
}

#[tauri::command]
pub async fn get_merge_safety(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<MergeSafetyStatus, String> {
    run_blocking(&state, move |state| {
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
            disk_usage_bytes: worktree::estimate_dir_bytes(&wt_path, worktree::DISK_SCAN_MAX_DEPTH),
            report,
        })
    })
    .await
}

#[tauri::command(async)]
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

#[tauri::command(async)]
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
    run_blocking(&state, move |state| {
        require_idle(&state, &task_id)?;
        let current = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
        if current.parent_task_id.is_some() {
            return Err("请通过指挥官提交审查意见".into());
        }
        if current.squad_role.as_deref() == Some("lead") {
            squad::transition(&state.store, &task_id, "ready", "executing")?;
        }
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
    })
    .await
}

#[tauri::command]
pub async fn merge_task(
    state: State<'_, AppState>,
    task_id: String,
    force: Option<bool>,
) -> Result<Vec<HubEnvelope>, String> {
    run_blocking(&state, move |state| {
        merge_task_inner(state, task_id, force.unwrap_or(false))
    })
    .await
}

fn merge_task_inner(
    state: AppState,
    task_id: String,
    force: bool,
) -> Result<Vec<HubEnvelope>, String> {
    {
        let _guard = squad::lock(&task_id)?;
        let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
        if task.parent_task_id.is_some() {
            return Err("小队子任务不能直接合入主分支".into());
        }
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
            guard_merge_secrets(&repo_root, &wt_path, &project.default_branch, force)?;
            let reviewed = if task.squad_role.as_deref() == Some("lead") {
                if task.squad_phase.as_deref() != Some("ready") {
                    return Err("小队尚未完成审查".into());
                }
                Some(
                    squad::acceptance(&state.store, &task)?["head_oid"]
                        .as_str()
                        .ok_or("缺少审查版本")?
                        .to_owned(),
                )
            } else {
                None
            };
            let commit_msg = format!("kerb: merge {}", task.title);
            let outcome = match worktree::merge_reviewed_and_recycle(
                &repo_root,
                &wt_path,
                &task.branch_name,
                &project.default_branch,
                &commit_msg,
                state.runtime.is_task_running(&task_id),
                reviewed.as_deref(),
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
                    "代码已合入主分支，但未满足自动回收条件（安全判据未全部通过，或 Worktree 仍含被 .gitignore 忽略的本地文件），Worktree 已保留供手动确认"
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
}

#[tauri::command]
pub async fn open_task_workspace(
    state: State<'_, AppState>,
    task_id: String,
    target: String,
) -> Result<(), String> {
    run_blocking(&state, move |state| {
        state.store.require_live()?;
        let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
        worktree::open_in_external_target(&workspace(&state.store, &task)?, &target)
    })
    .await
}

#[tauri::command(async)]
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
    let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
    if task.squad_role.is_some() {
        coordinator::append_and_broadcast(
            &state.store,
            &state.hub,
            NewEvent {
                task_id: Some(task_id),
                project_id: task.project_id,
                kind: EventKind::Message,
                source: EventSource::User,
                payload: json!({"role":"user","text":clean,"steer":true}),
            },
        )?;
    }
    Ok(SteerTaskResult {
        delivered: if delivered_live {
            "live_steer".to_string()
        } else {
            "queued".to_string()
        },
    })
}

#[tauri::command(async)]
pub fn list_autopilots(state: State<'_, AppState>) -> Result<Vec<Autopilot>, String> {
    state.store.list_autopilots().map_err(|e| e.to_string())
}

#[tauri::command(async)]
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

#[tauri::command(async)]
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

#[tauri::command(async)]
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
    state.autopilot.run_manual(&id).await
}

#[tauri::command(async)]
pub fn get_harness_dna(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<HarnessDnaSnapshot, String> {
    crate::harness::dna::list_harness_snapshot(&state.store, &project_id)
}

#[tauri::command(async)]
pub fn list_harness_proposals(
    state: State<'_, AppState>,
    project_id: Option<String>,
) -> Result<Vec<HarnessProposal>, String> {
    crate::harness::dna::list_pending_proposals(&state.store, project_id.as_deref())
}

#[tauri::command(async)]
pub fn create_harness_rule(
    state: State<'_, AppState>,
    input: HarnessRuleCreateInput,
) -> Result<HarnessRule, String> {
    crate::harness::dna::create_harness_rule(&state.store, input)
}

#[tauri::command(async)]
pub fn toggle_harness_rule(
    state: State<'_, AppState>,
    rule_id: String,
    enabled: bool,
) -> Result<HarnessRule, String> {
    crate::harness::dna::toggle_harness_rule(&state.store, &rule_id, enabled)
}

#[tauri::command(async)]
pub fn delete_harness_rule(state: State<'_, AppState>, rule_id: String) -> Result<(), String> {
    crate::harness::dna::delete_harness_rule(&state.store, &rule_id)
}

#[tauri::command(async)]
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
    // Only a verify gate is a command. Other kinds carry free text distilled from agent output
    // (pitfalls are truncated error summaries), which must never reach a shell.
    if prop.kind != "verify_gate" {
        return Err(format!(
            "只有 verify_gate 提案可以试跑，当前类型为 {}",
            prop.kind
        ));
    }
    let res = crate::harness::verify_gate::probe_command_for_project(
        &state.store,
        &prop.project_id,
        &prop.pattern,
    )
    .await?;
    crate::harness::dna::update_proposal_probe(
        &state.store,
        &proposal_id,
        res.passed,
        &res.output_tail,
    )
}

#[tauri::command]
pub async fn probe_verify_gate_command(
    state: State<'_, AppState>,
    project_id: String,
    command: String,
) -> Result<ProbeResult, String> {
    crate::harness::verify_gate::probe_command_for_project(&state.store, &project_id, &command)
        .await
}

#[tauri::command(async)]
pub fn export_harness_dna(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<String, String> {
    crate::harness::dna::export_harness_file(&state.store, &project_id)
}

#[tauri::command(async)]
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::TaskState;
    use std::path::PathBuf;

    fn git(dir: &std::path::Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn temp_git_repo() -> PathBuf {
        // Canonicalise: `task_workspace` insists on canonical paths and /tmp is a symlink on macOS.
        let dir = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kerb-cmd-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["config", "user.email", "kerb@example.com"]);
        git(&repo, &["config", "user.name", "Kerb Test"]);
        std::fs::write(repo.join("hello.txt"), "line1\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "init"]);
        dir
    }

    #[test]
    fn merge_guard_blocks_untracked_credentials_but_not_ordinary_or_ignored_files() {
        let dir = temp_git_repo();
        let repo = dir.join("repo");

        assert_eq!(guard_merge_secrets(&repo, &repo, "main", false), Ok(()));

        // An agent wrote a key file; the merge must refuse to sweep it into the main branch.
        std::fs::write(repo.join(".env"), "API_KEY=1\n").unwrap();
        let err = guard_merge_secrets(&repo, &repo, "main", false).unwrap_err();
        assert!(err.contains("已阻止合并") && err.contains(".env"), "{err}");
        assert_eq!(
            guard_merge_secrets(&repo, &repo, "main", true),
            Ok(()),
            "force must be an escape hatch for a blocked merge"
        );

        std::fs::remove_file(repo.join(".env")).unwrap();
        std::fs::write(repo.join("notes.txt"), "nothing sensitive\n").unwrap();
        assert_eq!(guard_merge_secrets(&repo, &repo, "main", false), Ok(()));

        // Ignored files are never added by `git add -A`, so they are not the merge's problem.
        std::fs::write(repo.join(".gitignore"), ".env\n").unwrap();
        std::fs::write(repo.join(".env"), "API_KEY=1\n").unwrap();
        assert_eq!(guard_merge_secrets(&repo, &repo, "main", false), Ok(()));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_guard_allows_secrets_already_tracked_on_the_default_branch() {
        let dir = temp_git_repo();
        let repo = dir.join("repo");

        std::fs::write(repo.join(".env"), "API_KEY=old\n").unwrap();
        git(&repo, &["add", ".env"]);
        git(&repo, &["commit", "-m", "track env"]);
        std::fs::write(repo.join(".env"), "API_KEY=rotated\n").unwrap();
        assert_eq!(
            guard_merge_secrets(&repo, &repo, "main", false),
            Ok(()),
            "a secret the default branch already tracks is not a new leak"
        );

        git(&repo, &["checkout", "--", ".env"]);
        git(&repo, &["checkout", "-b", "kerb/secret-branch"]);
        std::fs::write(repo.join(".env"), "API_KEY=committed\n").unwrap();
        git(&repo, &["add", ".env"]);
        git(&repo, &["commit", "-m", "commit env on task branch"]);
        assert_eq!(
            guard_merge_secrets(&repo, &repo, "main", false),
            Ok(()),
            "editing a default-branch secret on the task branch must still merge"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_guard_blocks_credentials_introduced_only_on_the_task_branch() {
        let dir = temp_git_repo();
        let repo = dir.join("repo");

        git(&repo, &["checkout", "-b", "kerb/secret-branch"]);
        std::fs::write(repo.join(".env"), "API_KEY=committed\n").unwrap();
        git(&repo, &["add", ".env"]);
        git(&repo, &["commit", "-m", "commit env on task branch"]);
        let err = guard_merge_secrets(&repo, &repo, "main", false).unwrap_err();
        assert!(
            err.contains("已阻止合并") && err.contains(".env"),
            "secret introduced only on the task branch must be blocked: {err}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// End-to-end through the command's own logic (not the helper): an agent left a key file
    /// in the worktree, the user presses M. The merge must refuse and the key must stay out
    /// of the main branch's history.
    #[test]
    fn merge_command_refuses_to_commit_an_untracked_key_file_into_main() {
        let dir = temp_git_repo();
        let info = worktree::validate_git_repo(dir.join("repo").to_str().unwrap()).unwrap();
        let wt = worktree::create_worktree(
            &info.root,
            &info.name,
            &info.default_branch,
            "kerb/cmd-merge-test",
            // Outside the repository: a worktree inside it shows up as an untracked file
            // in the main checkout and would make every merge refuse on "dirty main".
            &dir.join("wt"),
        )
        .unwrap();
        let store = EventStore::open_with_blobs(&dir.join("test.db"), dir.join("blobs")).unwrap();
        let project = store
            .create_project(
                "repo",
                info.root.to_str().unwrap(),
                &info.default_branch,
                "",
            )
            .unwrap();
        let task = store
            .insert_task_row_full(
                &project.id,
                "Merge me",
                TaskState::Done,
                "待验收",
                wt.path.to_str().unwrap(),
                &wt.branch,
                "codex",
                None,
                1 << 30,
                10,
                3,
                0,
            )
            .unwrap();
        let store = Arc::new(store);
        let hub = Arc::new(EventHub::new(16));
        let runtime = Arc::new(RuntimeManager::new(store.clone(), hub.clone()));
        let autopilot = Arc::new(AutopilotRunner::new(
            store.clone(),
            hub.clone(),
            runtime.clone(),
        ));
        let state = AppState {
            store: store.clone(),
            hub,
            runtime,
            autopilot,
        };

        // The agent's real work, plus a key file it had no business writing.
        std::fs::write(wt.path.join("feature.rs"), "pub fn f() {}\n").unwrap();
        std::fs::write(wt.path.join(".env"), "OPENAI_API_KEY=sk-live\n").unwrap();

        let err = merge_task_inner(state, task.id.clone(), false).unwrap_err();
        assert!(err.contains("已阻止合并") && err.contains(".env"), "{err}");

        // Nothing reached main, and the worktree is untouched so the user can fix it up.
        let main_log = std::process::Command::new("git")
            .arg("-C")
            .arg(&info.root)
            .args(["log", "--oneline", "-n", "5"])
            .output()
            .unwrap();
        let main_log = String::from_utf8_lossy(&main_log.stdout);
        assert!(
            !main_log.contains("Merge me"),
            "merge must not have happened: {main_log}"
        );
        assert!(
            wt.path.join(".env").exists(),
            "worktree must be left intact"
        );
        assert_eq!(
            store.get_task(&task.id).unwrap().state,
            TaskState::Done,
            "task must still await acceptance"
        );

        // With the key file gone, the same merge goes through.
        std::fs::remove_file(wt.path.join(".env")).unwrap();
        let hub = Arc::new(EventHub::new(16));
        let runtime = Arc::new(RuntimeManager::new(store.clone(), hub.clone()));
        let autopilot = Arc::new(AutopilotRunner::new(
            store.clone(),
            hub.clone(),
            runtime.clone(),
        ));
        let state = AppState {
            store: store.clone(),
            hub,
            runtime,
            autopilot,
        };
        merge_task_inner(state, task.id.clone(), false)
            .expect("merge without secrets must succeed");
        let main_log = std::process::Command::new("git")
            .arg("-C")
            .arg(&info.root)
            .args(["log", "--oneline", "-n", "5"])
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&main_log.stdout).contains("Merge me"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_refuses_a_dirty_worktree_unless_forced() {
        let dir = temp_git_repo();
        let info = worktree::validate_git_repo(dir.join("repo").to_str().unwrap()).unwrap();
        let wt = worktree::create_worktree(
            &info.root,
            &info.name,
            &info.default_branch,
            "kerb/cmd-delete-test",
            &dir.join("wt"),
        )
        .unwrap();

        let store = EventStore::open_with_blobs(&dir.join("test.db"), dir.join("blobs")).unwrap();
        let project = store
            .create_project(
                "repo",
                info.root.to_str().unwrap(),
                &info.default_branch,
                "",
            )
            .unwrap();
        let task = store
            .insert_task_row_full(
                &project.id,
                "Dirty task",
                TaskState::Running,
                "running",
                wt.path.to_str().unwrap(),
                &wt.branch,
                "codex",
                None,
                1 << 30,
                10,
                3,
                0,
            )
            .unwrap();

        // A fresh worktree is deletable without any opt-in.
        assert_eq!(
            refuse_dirty_worktree_unless_forced(&store, &project, &task, None),
            Ok(())
        );

        // Uncommitted work stops the delete, and the error carries the marker the UI keys on.
        std::fs::write(wt.path.join("wip.rs"), "fn main() {}\n").unwrap();
        let err = refuse_dirty_worktree_unless_forced(&store, &project, &task, None).unwrap_err();
        assert!(err.contains(DIRTY_WORKTREE_MARKER), "{err}");
        assert_eq!(
            refuse_dirty_worktree_unless_forced(&store, &project, &task, Some(false)),
            Err(err.clone())
        );
        assert!(
            wt.path.join("wip.rs").exists(),
            "a refused delete must leave the dirty worktree intact"
        );
        assert_eq!(
            store.get_task(&task.id).unwrap().state,
            TaskState::Running,
            "a refused delete must not hide the task"
        );

        // Explicit opt-in wins.
        assert_eq!(
            refuse_dirty_worktree_unless_forced(&store, &project, &task, Some(true)),
            Ok(())
        );

        let _ = worktree::remove_worktree(&info.root, &wt.path, true);
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn squad_seat(store: &EventStore, project_id: &str, role: &str, parent: Option<&str>) -> Task {
        store
            .insert_task_row_squad(
                project_id,
                role,
                TaskState::Running,
                "squad",
                "/tmp/squad",
                "kerb/squad",
                "codex",
                None,
                1 << 30,
                60,
                3,
                0,
                parent,
                Some(role),
                None,
                parent.is_none().then_some("executing"),
            )
            .unwrap()
    }

    fn permission_card(card_id: &str) -> serde_json::Value {
        json!({
            "card_id": card_id,
            "kind": "permission",
            "summary": "需要执行命令",
            "actions": [
                {"id": "reject", "label": "拒绝", "key": "N", "style": "ghost"},
                {"id": "abort", "label": "中止", "key": "X", "style": "ghost"}
            ]
        })
    }

    #[test]
    fn mirrored_child_approval_stays_on_the_lead_until_the_human_decides() {
        let store = Arc::new(EventStore::demo().unwrap());
        let hub = Arc::new(EventHub::new(32));
        let runtime = Arc::new(RuntimeManager::new(store.clone(), hub.clone()));
        let state = AppState::new(store.clone(), hub.clone(), runtime);
        let project = store
            .create_project("repo", "/tmp/squad", "main", "")
            .unwrap();
        let lead = squad_seat(&store, &project.id, "lead", None);
        let first = squad_seat(&store, &project.id, "engineer", Some(&lead.id));
        let second = squad_seat(&store, &project.id, "engineer", Some(&lead.id));

        for (child, card_id) in [(&first, "card-a"), (&second, "card-b")] {
            let (event, _) = store
                .append_event(NewEvent {
                    task_id: Some(child.id.clone()),
                    project_id: project.id.clone(),
                    source: EventSource::Harness,
                    kind: EventKind::DecisionRequired,
                    payload: permission_card(card_id),
                })
                .unwrap();
            coordinator::report_task_transition(&store, &hub, &event, Some(child));
        }
        assert_eq!(store.get_task(&lead.id).unwrap().state, TaskState::Blocked);

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime
            .block_on(crate::harness::verify_gate::complete_turn_or_rework(
                &store,
                &hub,
                &lead,
                std::path::Path::new("/tmp/squad"),
                "still coordinating",
                0,
                0,
                None,
            ))
            .unwrap();
        let lead_events = store.get_task_detail(&lead.id).unwrap().events;
        assert_eq!(
            lead_events
                .iter()
                .filter(|event| event.kind == EventKind::DecisionRequired)
                .count(),
            2
        );
        assert_eq!(store.get_task(&lead.id).unwrap().state, TaskState::Blocked);

        resolve_decision_inner(
            state.clone(),
            lead.id.clone(),
            "card-a".into(),
            BlockedKind::Permission,
            "reject".into(),
            "拒绝".into(),
        )
        .unwrap();
        assert_eq!(store.get_task(&first.id).unwrap().state, TaskState::Failed);
        assert_eq!(
            store.get_task(&second.id).unwrap().state,
            TaskState::Blocked
        );
        assert_eq!(store.get_task(&lead.id).unwrap().state, TaskState::Blocked);
        assert_eq!(
            store.get_task(&lead.id).unwrap().squad_phase.as_deref(),
            Some("executing")
        );

        resolve_decision_inner(
            state,
            lead.id.clone(),
            "card-b".into(),
            BlockedKind::Permission,
            "abort".into(),
            "中止".into(),
        )
        .unwrap();
        assert_eq!(store.get_task(&second.id).unwrap().state, TaskState::Failed);
        let lead = store.get_task(&lead.id).unwrap();
        assert_eq!(lead.squad_phase.as_deref(), Some("executing"));
        assert_ne!(lead.state, TaskState::Failed);
    }
}
